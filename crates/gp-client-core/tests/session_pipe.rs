//! The backend's life on Windows, where it serves a named pipe and nothing starts it: a backend that comes,
//! leaves, is replaced, is refused or does not answer, against gp-mock-service or a fake backend of the test.
//! These take the place of the tests of D-Bus activation in `session_lifecycle.rs`.
#![cfg(windows)]

#[path = "session_harness.rs"]
mod harness;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gp_client_core::identity::AuthMethod;
use gp_client_core::protocol::{DisconnectReason, FailureKind, Secret};
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot, Phase, Step};
use gp_client_core::session::{ChallengeAnswer, Notice, ProxyRefusal};
use gp_client_core::system::test_support::FakeHost;
use gp_client_core::system::{BackendGate, InstallKind, InstallOutcome, test_support};
use gp_client_core::{Bus, CoreOptions, Trust, Zeroizing};
use gp_mock_service::Event;
use harness::{
  NAME, PORTAL, PROXY_PASSWORD, PROXY_USER, Session, Setup, WAIT, connected_state, dir, emit, expect, gate_is,
  identity, isolated, isolated_with, log, password_connect, password_prompt, pipe_name, recheck, reply, saml_prompt,
  session_info, sso_starts, start_core, store_engine, user_disconnect,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use tokio::sync::mpsc;

const NOTHING: &str = "// no steps";

fn failed(kind: FailureKind) -> impl Fn(&DisconnectReason) -> bool {
  move |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == kind)
}

fn ended(notice: &Notice) -> bool {
  matches!(notice, Notice::Ended(_))
}

/// The backend leaves, and core has seen it: what a connect sends before that goes to the one that left.
async fn leave(s: &mut Session) {
  let seen = || log().matches("the pipe to the backend ended").count();
  let before = seen();
  s.stop_mock().await;
  let deadline = Instant::now() + WAIT;
  while seen() == before {
    assert!(Instant::now() < deadline, "core never saw the backend leave");
    tokio::time::sleep(Duration::from_millis(10)).await;
  }
}

/// One connect and its disconnect.
fn one_round() -> String {
  [
    password_connect(1, 0),
    emit(1, connected_state(session_info(), "interactive")),
    user_disconnect(1),
  ]
  .join("\n")
}

// ---- a backend of the test's own

fn free_pipe() -> NamedPipeServer {
  ServerOptions::new()
    .create(format!(r"\\.\pipe\{}", pipe_name()))
    .unwrap()
}

/// The next message; `None` at the end of the pipe.
async fn receive(pipe: &mut NamedPipeServer) -> Option<Value> {
  let length = pipe.read_u32_le().await.ok()?;
  let mut message = vec![0; length as usize];
  pipe.read_exact(&mut message).await.ok()?;
  Some(serde_json::from_slice(&message).unwrap())
}

async fn send(pipe: &mut NamedPipeServer, message: &str) {
  let length = u32::try_from(message.len()).unwrap();
  pipe.write_all(&length.to_le_bytes()).await.unwrap();
  pipe.write_all(message.as_bytes()).await.unwrap();
}

async fn answer(pipe: &mut NamedPipeServer, request: &Value, result: Value) {
  send(pipe, &json!({"id": request["id"], "result": result}).to_string()).await;
}

/// Waits for the app and answers its `Hello`.
async fn greet(pipe: &mut NamedPipeServer) {
  pipe.connect().await.unwrap();
  welcome(pipe).await;
}

async fn welcome(pipe: &mut NamedPipeServer) {
  let hello = receive(pipe).await.unwrap();
  assert_eq!(hello["method"], "Hello");
  let reply = json!({"range": [6, 6], "version": "1.8.0 (fake)", "features": []});
  answer(pipe, &hello, reply).await;
}

/// Answers as a backend in `state` until the app calls `method`, and returns that request.
async fn until_called(pipe: &mut NamedPipeServer, state: &Value, method: &str) -> Value {
  loop {
    let request = receive(pipe).await.unwrap();
    let result = match request["method"].as_str().unwrap() {
      called if called == method => return request,
      "State" => state.clone(),
      "Probe" => json!({"kind": "prompt", "prompt":
        {"kind": "password", "usernameLabel": "Username", "passwordLabel": "Password"}}),
      _ => json!([]),
    };
    answer(pipe, &request, result).await;
  }
}

async fn state_changed(pipe: &mut NamedPipeServer, state: &Value) {
  send(pipe, &json!({"event": "StateChanged", "data": state}).to_string()).await;
}

fn idle() -> Value {
  json!({"attempt": 0, "state": {"kind": "disconnected", "reason": {"kind": "idle"}}})
}

/// The state of an `attempt` with a tunnel to `gateway`.
fn up(attempt: u64, gateway: &str) -> Value {
  let mut state = connected_state(Value::Null, "interactive");
  state["info"]["establishedAt"] = json!(1);
  state["info"]["gateway"]["name"] = json!(gateway);
  json!({"attempt": attempt, "state": state})
}

/// The end of the pipe is the backend leaving: a connected attempt ends as stopped instead of showing
/// `Connected` over a tunnel that went down with the backend. The gate waits for one that restarts before it
/// says that the backend is missing; from then on a connect is refused at once, until the next one comes.
#[test]
fn a_backend_that_leaves_ends_the_attempt_and_is_missing_after_a_while() {
  isolated(
    "a_backend_that_leaves_ends_the_attempt_and_is_missing_after_a_while",
    None,
    || async {
      let connected = [
        password_connect(1, 0),
        emit(1, connected_state(session_info(), "interactive")),
      ];
      let mut s = Session::start_text(&connected.join("\n")).await;
      s.save(identity(AuthMethod::Password)).await;
      s.connect_and_wait().await;
      s.stop_mock().await;
      s.ended("backendStopped", |r| {
        matches!(r, DisconnectReason::Dropped { failure: Some(failure), .. } if failure.kind == FailureKind::BackendStopped)
      })
      .await;
      assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::Ok));
      gate_is(&s, BackendGate::Missing).await;
      let asked = Instant::now();
      s.core.connect(NAME);
      s.ended("a refused connect", failed(FailureKind::Internal)).await;
      assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
      let notices = s.notices_until(2, ended).await;
      assert_eq!(notices.iter().filter(|n| ended(n)).count(), 2, "{notices:?}");

      s.start_mock(&one_round()).await;
      gate_is(&s, BackendGate::Ok).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

/// A session on a core that finds backend 1.9.1, whose program then runs until the test sends its exit code. The
/// receiver tells that it runs.
async fn updating(scenario: &str, api: &str) -> (Session, mpsc::UnboundedReceiver<()>, std::sync::mpsc::Sender<i32>) {
  let (began, runs) = mpsc::unbounded_channel();
  let (end, ended) = std::sync::mpsc::channel();
  let ended = Mutex::new(ended);
  let host = FakeHost {
    elevated: Some(Box::new(move |_, arguments| {
      assert_eq!(arguments, "update");
      began.send(()).unwrap();
      Ok(ended.lock().unwrap().recv().unwrap())
    })),
    ..test_support::windows()
  };
  let bus = Bus::Pipe {
    name: pipe_name(),
    trust: Trust::SameUser,
  };
  let start = |helper| test_support::start_with_updates(&dir(), CoreOptions { bus, helper }, host, api);
  let s = Session::start_text_on(scenario, start).await;
  let mut app = s.core.app();
  tokio::time::timeout(
    WAIT,
    app.wait_for(|a| a.backend_update().is_some_and(|r| r.version == "1.9.1")),
  )
  .await
  .expect("no update found")
  .unwrap();
  (s, runs, end)
}

/// The scenario of a backend of `version`.
fn of_version(version: &str, steps: &str) -> String {
  let version = json!({"property": "Version", "value": format!("{version} (mock)")});
  format!("{version}\n{steps}")
}

/// An update ends the tunnel and the backend, as its user was told: the attempt ends as theirs, and however long it
/// takes the app does not say that the backend is missing. It goes on with the new one by itself.
#[test]
fn an_update_of_the_backend_is_no_fault_and_the_app_goes_on_with_the_new_one() {
  isolated(
    "an_update_of_the_backend_is_no_fault_and_the_app_goes_on_with_the_new_one",
    None,
    || async {
      let releases = test_support::serve(test_support::program_release("1.9.1", b"the program")).await;
      let connected = [
        password_connect(1, 0),
        emit(1, connected_state(session_info(), "interactive")),
      ];
      let (mut s, mut runs, end) = updating(&of_version("1.9.0", &connected.join("\n")), &releases.url()).await;
      s.save(identity(AuthMethod::Password)).await;
      s.connect_and_wait().await;

      let outcome = s.core.install_backend(InstallKind::Windows);
      runs.recv().await.unwrap();
      assert_eq!(
        s.core.conn().borrow().phase,
        Phase::Connected,
        "until the program ends it"
      );
      s.stop_mock().await;
      s.ended_by_user().await;
      // The gate of a backend that left by itself says after 5 s that it is missing.
      tokio::time::sleep(Duration::from_secs(8)).await;
      assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::Ok));

      s.start_mock(&of_version("1.9.1", &one_round())).await;
      end.send(0).unwrap();
      assert_eq!(outcome.await.unwrap(), InstallOutcome::Installed { reboot: false });
      let app = s.core.app().borrow().clone();
      assert_eq!(app.system.gate, Some(BackendGate::Ok));
      assert_eq!(app.system.backend.as_ref().unwrap().version, "1.9.1 (mock)");
      assert_eq!(app.backend_update(), None);
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
      assert!(!s.notices().iter().any(ended), "{:?}", s.notices());
      s.finish().await;
    },
  );
}

/// After an update that left no backend, the app says so and finds the one that somebody repairs.
#[test]
fn an_update_that_leaves_no_backend_says_that_it_is_missing() {
  isolated(
    "an_update_that_leaves_no_backend_says_that_it_is_missing",
    None,
    || async {
      let releases = test_support::serve(test_support::program_release("1.9.1", b"the program")).await;
      let (mut s, mut runs, end) = updating(&of_version("1.9.0", NOTHING), &releases.url()).await;
      let outcome = s.core.install_backend(InstallKind::Windows);
      runs.recv().await.unwrap();
      leave(&mut s).await;
      end.send(3).unwrap();
      assert_eq!(outcome.await.unwrap(), InstallOutcome::NotRunning);
      gate_is(&s, BackendGate::Missing).await;
      s.start_mock(&of_version("1.9.0", NOTHING)).await;
      gate_is(&s, BackendGate::Ok).await;
      assert!(
        s.core.app().borrow().backend_update().is_some(),
        "it is still to be installed"
      );
      s.finish().await;
    },
  );
}

/// A connect in the gap of a restart waits for the backend that comes back.
#[test]
fn a_connect_while_the_backend_restarts_waits_for_it() {
  isolated("a_connect_while_the_backend_restarts_waits_for_it", None, || async {
    let mut s = Session::start_text(NOTHING).await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Ok).await;
    leave(&mut s).await;
    // After a change of the identities the session asks the backend for its scripts. That holds up nothing.
    let mut other = identity(AuthMethod::Password);
    other.name = "other".into();
    s.save(other).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let asked = Instant::now();
    s.core.connect(NAME);
    s.until("preparing", |c| c.phase == Phase::Preparing).await;
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    tokio::time::sleep(Duration::from_millis(500)).await;
    s.start_mock(&one_round()).await;
    s.connected().await;
    s.disconnect_and_wait().await;
    assert!(!s.notices().iter().any(ended), "{:?}", s.notices());
    s.finish().await;
  });
}

/// An older backend takes the place of one that left idle: what the first said does not let a proxy go to the
/// second.
#[test]
fn a_backend_replaced_while_idle_is_asked_again_for_the_proxy() {
  isolated(
    "a_backend_replaced_while_idle_is_asked_again_for_the_proxy",
    None,
    || async {
      let mut s = Session::start_text(r#"{"property":"Features","value":["proxy"]}"#).await;
      let mut proxied = identity(AuthMethod::Password);
      proxied.proxy = Secret::new("http://proxy.example.com:3128");
      s.save(proxied).await;
      gate_is(&s, BackendGate::Ok).await;
      assert!(s.core.app().borrow().system.backend.as_ref().unwrap().has("proxy"));
      leave(&mut s).await;
      s.core.connect(NAME);
      s.start_mock(NOTHING).await;
      s.until("a refused proxy", |c| c.proxy_refused == Some(ProxyRefusal::Backend))
        .await;
      assert!(s.calls("Probe").is_empty() && s.calls("ConnectAuth").is_empty());
      s.finish().await;
    },
  );
}

/// The sign-in window has no login for a SOCKS5 proxy, so it does not open. The browser stays possible.
#[test]
fn a_socks5_login_is_refused_for_the_window_and_not_for_the_browser() {
  isolated(
    "a_socks5_login_is_refused_for_the_window_and_not_for_the_browser",
    None,
    || async {
      let scenario = [
        json!({"property": "Features", "value": ["proxy"]}).to_string(),
        expect("Probe"),
        saml_prompt("one"),
        expect("Probe"),
        saml_prompt("two"),
        expect("Probe"),
        saml_prompt("three").replace("\"supportsBrowser\":true", "\"supportsBrowser\":false"),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let mut proxied = identity(AuthMethod::Saml);
      proxied.proxy = Secret::new("socks5://proxy.example.com:1080");
      proxied.proxy_username = Secret::new(PROXY_USER);
      proxied.proxy_password = Secret::new(PROXY_PASSWORD);
      s.save(proxied.clone()).await;
      gate_is(&s, BackendGate::Ok).await;
      s.core.connect(NAME);
      s.until("a refused proxy", |c| {
        c.proxy_refused == Some(ProxyRefusal::SignInWindow)
      })
      .await;
      assert!(sso_starts().is_empty() && s.calls("ConnectAuth").is_empty());

      proxied.auth_view = "browser".into();
      s.save(proxied).await;
      s.core.connect(NAME);
      s.open_url().await;
      s.answer(ChallengeAnswer::Cancel);
      s.ended_by_user().await;

      // A portal without the browser: nothing announces a window that then does not open.
      s.core.connect(NAME);
      s.until("a refused proxy", |c| {
        c.proxy_refused == Some(ProxyRefusal::SignInWindowOnly)
      })
      .await;
      let notices = s.notices_until(2, |n| matches!(n, Notice::ProxyRefused(_))).await;
      assert!(!notices.contains(&Notice::BrowserSignInUnsupported), "{notices:?}");
      assert!(sso_starts().is_empty());
      s.finish().await;
    },
  );
}

/// The gateway asks for a sign-in of its own when the backend has the attempt, which lets go of it.
#[test]
fn a_socks5_login_is_refused_for_the_sign_in_at_a_gateway() {
  isolated(
    "a_socks5_login_is_refused_for_the_sign_in_at_a_gateway",
    None,
    || async {
      let gateway = json!({"name": "EU-West", "address": "gw1.example.com"});
      let scenario = [
        json!({"property": "Features", "value": ["proxy"]}).to_string(),
        password_connect(1, 0),
        emit(
          1,
          json!({"kind": "authRequired", "promptId": 1, "portal": PORTAL, "gateway": gateway, "promptKind": "saml",
          "rejected": false}),
        ),
        expect("PromptDetails"),
        reply(
          json!({"kind": "saml", "samlRequest": "https://idp.example.com/sso", "samlMethod": "REDIRECT",
          "supportsBrowser": false}),
          0,
        ),
        user_disconnect(1),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let mut proxied = identity(AuthMethod::Password);
      proxied.proxy = Secret::new("socks5://proxy.example.com:1080");
      proxied.proxy_username = Secret::new(PROXY_USER);
      s.save(proxied).await;
      gate_is(&s, BackendGate::Ok).await;
      s.core.connect(NAME);
      let refused = Some(ProxyRefusal::SignInWindowOnly);
      s.until("a refused proxy", |c| {
        c.phase == Phase::Idle && c.proxy_refused == refused
      })
      .await;
      assert!(sso_starts().is_empty() && s.calls("Answer").is_empty());
      assert_eq!(s.calls("Disconnect").len(), 1);
      s.finish().await;
    },
  );
}

/// An identity that chose openconnect in 2.1.0, with a proxy, connects on the engine that the backend chooses.
#[test]
fn a_stored_openconnect_with_a_proxy_connects() {
  isolated("a_stored_openconnect_with_a_proxy_connects", None, || async {
    let address = "http://proxy.example.com:3128";
    let request = json!({"target": {"server": PORTAL, "proxy": {"url": address}}, "tunnel": {"engine": null}});
    let scenario = [
      json!({"property": "Features", "value": ["tunnelEngine", "proxy"]}).to_string(),
      expect("Probe"),
      password_prompt(),
      json!({"expect": "GPService2.ConnectAuth", "args": {"request": request}}).to_string(),
      reply(json!(1), 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    let mut stored = identity(AuthMethod::Password);
    stored.proxy = Secret::new(address);
    s.save(stored).await;
    store_engine(&s, "openconnect").await;
    let connected = s.connect_and_wait().await;
    assert_eq!(connected.proxy_refused, None);
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// Re-check after an install finds the backend at once, from `Missing` as well as from `TooOld`, and an update
/// is found without it too. A refused backend gets nothing but the `Hello`.
#[test]
fn an_installed_or_updated_backend_is_found() {
  isolated("an_installed_or_updated_backend_is_found", None, || async {
    const OLD: &str = r#"{"property":"ProtocolRange","value":[5,5]}"#;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Missing).await;
    s.start_mock(&one_round()).await;
    let asked = Instant::now();
    assert_eq!(recheck(&s).await, BackendGate::Ok);
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;

    s.start_mock(OLD).await;
    gate_is(&s, BackendGate::TooOld).await;
    s.core.connect(NAME);
    s.ended("a refused connect", failed(FailureKind::Internal)).await;
    let calls: Vec<String> = s
      .mock()
      .records()
      .into_iter()
      .filter_map(|r| match r.event {
        Event::Call { member, .. } if member != "GPService2.Hello" => Some(member),
        _ => None,
      })
      .collect();
    assert!(calls.is_empty(), "{calls:?} reached a refused backend");

    s.start_mock(NOTHING).await;
    let asked = Instant::now();
    assert_eq!(recheck(&s).await, BackendGate::Ok);
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());

    s.start_mock(OLD).await;
    gate_is(&s, BackendGate::TooOld).await;
    s.start_mock(&one_round()).await;
    gate_is(&s, BackendGate::Ok).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// A backend that dies at each start is looked for now and then, and holds up no command. `greets`: it answers
/// the `Hello`, and dies at the first call after that.
fn dies_at_each_start(name: &str, greets: bool) {
  isolated(name, None, || async move {
    let starts = Arc::new(AtomicUsize::new(0));
    let mut free = free_pipe();
    tokio::spawn({
      let starts = Arc::clone(&starts);
      async move {
        loop {
          free.connect().await.unwrap();
          starts.fetch_add(1, Ordering::SeqCst);
          // There is always one, so that a look finds it.
          let mut dying = std::mem::replace(&mut free, free_pipe());
          if greets {
            welcome(&mut dying).await;
            receive(&mut dying).await;
          }
        }
      }
    });
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Missing).await;
    let before = starts.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let looks = starts.load(Ordering::SeqCst) - before;
    assert!((1..=4).contains(&looks), "{looks} looks in 5 s");
    let asked = Instant::now();
    s.core.connect(NAME);
    let refused = |r: &DisconnectReason| {
      // It dies with the probe in hand.
      failed(FailureKind::Internal)(r) || greets && failed(FailureKind::BackendStopped)(r)
    };
    s.ended("a refused connect", refused).await;
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
  });
}

#[test]
fn a_backend_that_dies_at_start_is_not_looked_for_all_the_time() {
  dies_at_each_start("a_backend_that_dies_at_start_is_not_looked_for_all_the_time", false);
}

#[test]
fn a_backend_that_dies_after_its_hello_is_not_looked_for_all_the_time() {
  dies_at_each_start(
    "a_backend_that_dies_after_its_hello_is_not_looked_for_all_the_time",
    true,
  );
}

/// Only the connection ends, and the backend runs on. The attempt of this app is over then, and stays so while
/// the backend still ends it: it is not shown again as that of another client. One that is of another client
/// comes back.
#[test]
fn an_attempt_that_ended_with_its_connection_does_not_come_back() {
  isolated(
    "an_attempt_that_ended_with_its_connection_does_not_come_back",
    None,
    || async {
      let (cut, mut cuts) = tokio::sync::mpsc::unbounded_channel();
      let served = tokio::spawn(async move {
        // Above the limit for a message: the app gives the connection up.
        let mut again = async |mut pipe: NamedPipeServer| {
          cuts.recv().await.unwrap();
          let mut next = free_pipe();
          pipe.write_all(&(2u32 << 20).to_le_bytes()).await.unwrap();
          while receive(&mut pipe).await.is_some() {}
          drop(pipe);
          greet(&mut next).await;
          next
        };
        let mut pipe = free_pipe();
        greet(&mut pipe).await;
        let request = until_called(&mut pipe, &idle(), "ConnectAuth").await;
        answer(&mut pipe, &request, json!(1)).await;
        state_changed(&mut pipe, &up(1, "ours")).await;

        let mut pipe = again(pipe).await;
        let request = until_called(&mut pipe, &idle(), "State").await;
        answer(&mut pipe, &request, up(1, "ours")).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let ending = json!({"attempt": 1, "state": {"kind": "disconnecting", "cancelling": false}});
        state_changed(&mut pipe, &ending).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        let lost = json!({"attempt": 1, "state": {"kind": "disconnected", "reason": {"kind": "controllerLost"}}});
        state_changed(&mut pipe, &lost).await;
        state_changed(&mut pipe, &up(2, "other")).await;

        let mut pipe = again(pipe).await;
        let request = until_called(&mut pipe, &idle(), "State").await;
        answer(&mut pipe, &request, up(2, "other")).await;
        cuts.recv().await;
      });
      let mut s = Session::with_mock_elsewhere().await;
      s.save(identity(AuthMethod::Password)).await;
      s.connect_and_wait().await;
      cut.send(()).unwrap();
      let stopped = |r: &DisconnectReason| {
        matches!(r, DisconnectReason::Dropped { failure: Some(failure), .. }
          if failure.kind == FailureKind::BackendStopped)
      };
      s.ended("backendStopped", stopped).await;
      let gateway = |c: &ConnSnapshot| c.connected.as_ref().map(|info| info.gateway.name.clone());
      let other = |c: &ConnSnapshot| gateway(c).as_deref() == Some("other");
      s.until("the attempt of another client", other).await;
      let seen = s.seen();
      let end = seen.iter().position(|c| c.ended.is_some()).unwrap();
      let wrong: Vec<_> = seen[end..].iter().filter(|c| c.ended.is_none() && !other(c)).collect();
      assert!(wrong.is_empty(), "{wrong:?}");

      cut.send(()).unwrap();
      s.until("the end of the connection", |c| c.phase == Phase::Idle).await;
      let back = s.until("the attempt of another client again", other).await;
      assert_eq!((back.identity, back.ended), (None, None));
      drop(cut);
      served.await.unwrap();
      let ends = s.notices().into_iter().filter(ended).count();
      assert_eq!(ends, 1, "{:?}", s.notices());
    },
  );
}

/// The quit cap holds from the first moment: while a backend that took the pipe does not answer the `Hello`,
/// quit still answers within its 3 s, and the app then gives that backend up.
#[test]
fn quit_is_bounded_while_the_backend_does_not_answer() {
  isolated("quit_is_bounded_while_the_backend_does_not_answer", None, || async {
    let mut silent = free_pipe();
    let core = start_core("nonexistent/gp-client-sso.exe".into());
    silent.connect().await.unwrap();
    assert_eq!(receive(&mut silent).await.unwrap()["method"], "Hello");
    let start = Instant::now();
    tokio::time::timeout(WAIT, core.quit())
      .await
      .expect("quit never answered")
      .unwrap();
    let took = start.elapsed();
    assert!(took < Duration::from_millis(4500), "{took:?}");
    let more = tokio::time::timeout(WAIT, receive(&mut silent)).await;
    assert_eq!(more.expect("the app still waits for the answer"), None);
  });
}

/// A state the backend sent before a `State()` reply that says something else may be the newer one:
/// core reads `State()` again instead of keeping the older reply, here an attempt of another client
/// shown as connected after it ended.
#[test]
fn a_state_sent_ahead_of_an_older_reply_is_read_again() {
  isolated("a_state_sent_ahead_of_an_older_reply_is_read_again", None, || async {
    let mut connected = connected_state(Value::Null, "interactive");
    connected["info"]["establishedAt"] = json!(1);
    let older = json!({"attempt": 7, "state": connected});
    let newer = json!({"attempt": 7, "state": {"kind": "disconnected", "reason": {"kind": "externalRequest"}}});
    let states = Arc::new(AtomicUsize::new(0));
    let mut backend = free_pipe();
    tokio::spawn({
      let states = Arc::clone(&states);
      async move {
        greet(&mut backend).await;
        while let Some(request) = receive(&mut backend).await {
          if request["method"] != "State" {
            answer(&mut backend, &request, json!([])).await;
          } else if states.fetch_add(1, Ordering::SeqCst) == 0 {
            send(
              &mut backend,
              &json!({"event": "StateChanged", "data": newer}).to_string(),
            )
            .await;
            answer(&mut backend, &request, older.clone()).await;
          } else {
            answer(&mut backend, &request, newer.clone()).await;
          }
        }
      }
    });
    let mut s = Session::with_mock_elsewhere().await;
    let deadline = Instant::now() + WAIT;
    while states.load(Ordering::SeqCst) < 2 {
      assert!(Instant::now() < deadline, "State() was not read again");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let idle = s.until("the newer state", |c| c.phase == Phase::Idle).await;
    assert_eq!((idle.identity, idle.ended), (None, None));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.conn.borrow().phase, Phase::Idle);
    assert!(s.notices().is_empty(), "{:?}", s.notices());
  });
}

const SLOW_SIGN_IN: &str = r#"[{"sleepMs":1500},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":[]}}]
"#;

/// A backend that comes back can have the state of an attempt that failed while `ConnectAuth` is on its way.
/// That does not undo the reply of the call: the attempt stays this app's failure, and is not taken for
/// another client's attempt and ended without a word.
#[test]
fn older_states_do_not_undo_the_reply_of_a_connect() {
  let setup = Setup {
    sso_script: Some(SLOW_SIGN_IN),
    ..Setup::default()
  };
  isolated_with("older_states_do_not_undo_the_reply_of_a_connect", setup, || async {
    let first = [expect("Probe"), saml_prompt("saml-request-SENTINEL")];
    let mut s = Session::start_text(&first.join("\n")).await;
    s.save(identity(AuthMethod::Saml)).await;
    s.core.connect(NAME);
    s.until("the sign-in", |c| c.step == Some(Step::SigningIn)).await;
    let offline = json!({"kind": "disconnected", "reason": {"kind": "failed", "failure": {
      "kind": {"code": "network"}, "detail": "no route to the gateway", "server": "gw1.example.com"}}});
    let failing = [
      json!({"emit": {"attempt": 1, "state": {"kind": "authenticating", "portal": PORTAL, "step": "gatewayLogin"}}})
        .to_string(),
      json!({"emit": {"attempt": 1, "state": offline}}).to_string(),
      expect("ConnectAuth"),
      reply(json!(1), 0),
    ];
    leave(&mut s).await;
    s.until("the connect", |c| c.step == Some(Step::ContactingService))
      .await;
    s.start_mock(&failing.join("\n")).await;
    s.ended("network", failed(FailureKind::Network)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let last = s.conn.borrow().clone();
    assert_eq!((&last.phase, last.identity.as_deref()), (&Phase::Idle, Some(NAME)));
    assert!(
      last.ended.as_ref().is_some_and(failed(FailureKind::Network)),
      "{last:?}"
    );
    let ends = s.notices().into_iter().filter(ended).count();
    assert_eq!(ends, 1, "{:?}", s.notices());
    s.finish().await;
  });
}

/// The attempt belongs to the backend that answered, so a connect on each new one gets its notice.
#[test]
fn connects_on_new_backends_each_notify() {
  isolated("connects_on_new_backends_each_notify", None, || async {
    let mut s = Session::start_text(&one_round()).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    for _ in 0..2 {
      leave(&mut s).await;
      s.start_mock(&one_round()).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
    }
    let connected = |n: &Notice| matches!(n, Notice::Connected { .. });
    let notices = s.notices_until(3, connected).await;
    assert_eq!(notices.iter().filter(|n| connected(n)).count(), 3, "{notices:?}");
    s.finish().await;
  });
}

/// The backend dies while an answer waits: the attempt ends with `backendStopped`, and the next backend hears
/// nothing of it.
#[test]
fn a_backend_gone_during_an_answer_stays_gone() {
  isolated("a_backend_gone_during_an_answer_stays_gone", None, || async {
    let mfa = json!({"kind": "mfaChallenge", "promptId": 1, "portal": PORTAL,
      "gateway": {"name": "EU-West", "address": "gw1.example.com"}, "message": "code"});
    let scenario = [
      password_connect(1, 0),
      emit(1, mfa),
      expect("Answer"),
      reply(Value::Null, 10_000),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    s.until("the MFA prompt", |c| {
      matches!(c.challenge, Some(Challenge::Mfa { prompt_id: 1, .. }))
    })
    .await;
    s.answer(ChallengeAnswer::Mfa {
      prompt_id: 1,
      response: Zeroizing::new("mfa-424242".into()),
    });
    s.call("Answer").await;
    s.start_mock(NOTHING).await;
    s.ended("backendStopped", failed(FailureKind::BackendStopped)).await;
    s.call("State").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(s.calls("Answer").is_empty() && s.calls("Disconnect").is_empty());
    s.finish().await;
  });
}

/// A backend that breaks the protocol is left, and what it sent, here the request with the password, is in no
/// log: every session test fails with a canary in it.
#[test]
fn an_undecodable_message_ends_the_attempt_and_stays_out_of_the_log() {
  isolated(
    "an_undecodable_message_ends_the_attempt_and_stays_out_of_the_log",
    None,
    || async {
      let mut backend = free_pipe();
      let served = tokio::spawn(async move {
        greet(&mut backend).await;
        let request = until_called(&mut backend, &idle(), "ConnectAuth").await;
        // The error of serde quotes a text that is in the wrong place.
        let echo = request.to_string();
        assert!(echo.contains("hunter2-pw"), "the request has no password");
        send(&mut backend, &json!({"id": echo}).to_string()).await;
        receive(&mut backend).await
      });
      let mut s = Session::with_mock_elsewhere().await;
      s.save(identity(AuthMethod::Password)).await;
      s.core.connect(NAME);
      s.ended("backendStopped", failed(FailureKind::BackendStopped)).await;
      assert_eq!(served.await.unwrap(), None, "the connection went on");
      let log = harness::log();
      assert!(log.contains("an undecodable message"), "the end was not logged");
    },
  );
}

/// A program that took the name of the service gets nothing, and the app does not say that the service is missing.
#[test]
fn another_program_under_the_name_of_the_service_gets_nothing() {
  isolated(
    "another_program_under_the_name_of_the_service_gets_nothing",
    None,
    || async {
      let mut pipe = free_pipe();
      let options = CoreOptions {
        bus: Bus::Pipe {
          name: pipe_name(),
          trust: Trust::Service,
        },
        helper: "nonexistent/gp-client-sso.exe".into(),
      };
      let core = test_support::start(&dir(), options).unwrap();
      pipe.connect().await.unwrap();
      assert_eq!(receive(&mut pipe).await, None, "something was sent to it");
      let gate = tokio::time::timeout(WAIT, core.check_backend()).await.unwrap().unwrap();
      assert_eq!(gate, BackendGate::Untrusted);
      assert!(log().contains("nothing sent to what serves the pipe of the backend"));
      tokio::time::timeout(WAIT, core.quit()).await.unwrap().unwrap();
    },
  );
}
