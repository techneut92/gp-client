//! Design 7.4 scenarios 11 to 18, 20 and 23, and R2 and R25: cancels, recovery, the tunnel's life, the
//! backend's life and the gate, against gp-mock-service and gp-fake-sso. The tests without a scenario
//! number bring their own scenario, a backend that D-Bus activation starts, or a fake backend of their
//! own. `session_pipe.rs` has what takes the place of those on Windows.

#[path = "session_harness.rs"]
mod harness;

use std::time::{Duration, Instant};
#[cfg(unix)]
use std::{
  collections::HashMap,
  os::unix::process::CommandExt,
  sync::atomic::{AtomicBool, AtomicUsize, Ordering},
  sync::{Arc, Mutex, PoisonError},
};

use gp_client_core::Zeroizing;
use gp_client_core::config::SsoGraphics;
use gp_client_core::identity::{AUTH_VIEW_BROWSER, AuthMethod, Identity};
use gp_client_core::protocol::{DisconnectReason, Extension, FailureKind, FileField};
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot, Phase, Step};
use gp_client_core::session::{ChallengeAnswer, Notice, ProbeForm, ProbeOutcome};
use gp_client_core::system::{BackendGate, BackendInfo};
#[cfg(unix)]
use gp_client_core::{
  Bus, Core, CoreOptions,
  notify::{Notifier, Text},
  protocol::Secret,
  session::{ProxyRefusal, snapshot::CoreEvent},
};
use gp_mock_service::fake_sso::{self, SsoRecord};
use gp_mock_service::{Event, Record};
use harness::{
  NAME, PORTAL, Session, Setup, WAIT, connected_state, emit, expect, identity, isolated, isolated_with,
  password_connect, password_prompt, reply, reply_error, role, saml_prompt, session_info, sso_record, sso_starts,
  start_mock, stopped, user_disconnect,
};
#[cfg(unix)]
use harness::{
  activatable, activatable_dying, activated_records, activations, activations_settled, assert_activated_clean,
  assert_one_sender, backend_starts, dir, gate_is, kill_backend, recheck, start_backend, until_activated,
};
use serde_json::{Value, json};
#[cfg(unix)]
use zbus::{OwnedVariant, object_server::SignalEmitter};

fn failed(kind: FailureKind) -> impl Fn(&DisconnectReason) -> bool {
  move |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == kind)
}

async fn until_sso(what: &str, wanted: impl Fn(&[SsoRecord]) -> bool) {
  let deadline = Instant::now() + WAIT;
  while !wanted(&fake_sso::read_records(sso_record()).unwrap()) {
    assert!(Instant::now() < deadline, "the helper record never showed {what}");
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

fn eofs(records: &[SsoRecord]) -> usize {
  records.iter().filter(|r| matches!(r, SsoRecord::Eof { .. })).count()
}

fn starts(records: &[SsoRecord]) -> usize {
  records.iter().filter(|r| matches!(r, SsoRecord::Start { .. })).count()
}

#[cfg(unix)]
const BACKEND: &str = "io.github.techneut92.GPService";
#[cfg(unix)]
const OBJECT_PATH: &str = "/io/github/techneut92/GPService";
#[cfg(unix)]
const INTERFACE: &str = "io.github.techneut92.GPService2";

/// The unique name a recorded call came from: core's.
#[cfg(unix)]
fn caller(record: &Record) -> String {
  match &record.event {
    Event::Call {
      sender: Some(sender), ..
    } => sender.clone(),
    other => panic!("not a call with a sender: {other:?}"),
  }
}

/// Waits until core logged `what` `count` times: a signal sent straight to core reached it and was
/// dropped there.
#[cfg(unix)]
async fn logged(what: &str, count: usize) {
  let deadline = Instant::now() + WAIT;
  while harness::log().matches(what).count() < count {
    assert!(Instant::now() < deadline, "core never logged {what:?} {count} times");
    tokio::time::sleep(Duration::from_millis(20)).await;
  }
}

/// The `state.kind` of each recorded `StateChanged`, with its time.
fn state_signals(records: &[Record]) -> Vec<(u64, String)> {
  records
    .iter()
    .filter_map(|r| match &r.event {
      Event::Signal { member, body } if member == "GPService2.StateChanged" => {
        let body: Value = serde_json::from_str(body).ok()?;
        Some((r.at_ms, body["state"]["kind"].as_str()?.to_owned()))
      }
      _ => None,
    })
    .collect()
}

#[test]
fn s11a_cancel_preparing() {
  isolated("s11a_cancel_preparing", Some("wait-for-eof.jsonl"), || async {
    let mut s = Session::start("11a-cancel-preparing.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;

    s.core.connect(NAME);
    s.call("Probe").await;
    s.until("checking the portal", |c| {
      c.phase == Phase::Preparing && c.step == Some(Step::CheckingPortal)
    })
    .await;
    s.core.disconnect();
    s.ended_by_user().await;

    s.core.connect(NAME);
    s.until("signing in", |c| c.step == Some(Step::SigningIn)).await;
    until_sso("a launch", |r| starts(r) == 1).await;
    s.core.disconnect();
    s.ended_by_user().await;
    until_sso("stdin EOF", |r| eofs(r) == 1).await;
    assert_eq!(s.core.app().borrow().system.sso_helper_exit, Some(1));
    let launch = sso_starts();
    let SsoRecord::Start {
      request: Some(request), ..
    } = &launch[0]
    else {
      panic!("{launch:?}")
    };
    assert_eq!(
      request["samlRequest"], "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL-2",
      "the helper got the reply of the cancelled probe"
    );

    let mut browser = identity(AuthMethod::Saml);
    browser.auth_view = AUTH_VIEW_BROWSER.into();
    s.save(browser).await;
    s.core.connect(NAME);
    let url = s.open_url().await;
    s.until("the browser wait", |c| {
      matches!(c.challenge, Some(Challenge::BrowserWait { .. }))
    })
    .await;
    s.core.disconnect();
    s.ended_by_user().await;
    stopped(&url).await;
    assert!(s.calls("Disconnect").is_empty() && s.calls("ConnectAuth").is_empty());
    s.finish().await;
  });
}

/// R2: a cancel during `ConnectAuth` waits for its reply, then sends `Disconnect`.
#[test]
fn s11b_cancel_connect_auth_in_flight() {
  isolated("s11b_cancel_connect_auth_in_flight", None, || async {
    let mut s = Session::start("11b-cancel-connect-auth-in-flight.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    let auth = s.call("ConnectAuth").await;
    s.core.disconnect();
    s.ended_by_user().await;
    let disconnect = s.call("Disconnect").await;
    assert!(
      disconnect.at_ms >= auth.at_ms + 900,
      "Disconnect went out before the ConnectAuth reply"
    );
    s.finish().await;
  });
}

#[test]
fn s11c_cancel_backend_phases() {
  isolated("s11c_cancel_backend_phases", Some("wait-for-eof.jsonl"), || async {
    let mut s = Session::start("11c-cancel-backend-phases.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    type Check = fn(&ConnSnapshot) -> bool;
    let phases: [(&str, Check); 9] = [
      ("prelogin", |c| {
        c.phase == Phase::Authenticating && c.step == Some(Step::CheckingPortal)
      }),
      ("portal config", |c| c.step == Some(Step::GettingGateways)),
      ("trying a gateway", |c| {
        matches!(c.step, Some(Step::TryingGateway { index: 1, total: 3, .. }))
      }),
      ("MFA", |c| {
        matches!(c.challenge, Some(Challenge::Mfa { prompt_id: 1, .. }))
      }),
      ("gateway select", |c| {
        matches!(c.challenge, Some(Challenge::Gateway { prompt_id: 2, .. }))
      }),
      ("gateway SAML", |c| {
        c.step == Some(Step::SigningIn) && matches!(c.challenge, Some(Challenge::GatewaySignIn { prompt_id: 3, .. }))
      }),
      ("connecting", |c| {
        c.phase == Phase::Connecting && c.step == Some(Step::BringingUpTunnel)
      }),
      ("reconnecting", |c| {
        matches!(c.phase, Phase::Reconnecting { retry: 1, .. })
      }),
      ("gateway login", |c| {
        c.phase == Phase::Authenticating && c.step == Some(Step::SigningInToGateway)
      }),
    ];
    for (what, check) in phases {
      s.core.connect(NAME);
      s.until(what, check).await;
      if what == "gateway SAML" {
        until_sso("the gateway launch", |r| starts(r) == 1).await;
      }
      s.core.disconnect();
      let cancelling = s
        .until("disconnecting", |c| {
          matches!(c.phase, Phase::Disconnecting { .. }) || c.phase == Phase::Idle
        })
        .await;
      assert!(
        cancelling.challenge.is_none(),
        "{what}: a challenge stayed while cancelling"
      );
      s.ended_by_user().await;
    }
    until_sso("stdin EOF of the gateway launch", |r| eofs(r) == 1).await;

    s.core.connect(NAME);
    s.call("Answer").await;
    s.core.disconnect();
    s.ended_by_user().await;

    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    assert!(
      !s.notices().iter().any(|n| matches!(n, Notice::Ended(_))),
      "a cancel notified"
    );
    s.finish().await;
  });
}

#[test]
fn s12a_sso_retry() {
  isolated("s12a_sso_retry", Some("retry-then-success.jsonl"), || async {
    let mut s = Session::start("12a-sso-retry.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;
    s.connect_and_wait().await;
    let launches = sso_starts();
    assert_eq!(launches.len(), 2);
    let SsoRecord::Start {
      request: Some(request), ..
    } = &launches[1]
    else {
      panic!("{launches:?}")
    };
    assert_eq!(request["attempt"], 2);
    assert_eq!(
      request["samlRequest"],
      "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL-2"
    );
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[cfg(unix)]
#[test]
fn s12b_render_recovery() {
  isolated("s12b_render_recovery", Some("error-71-then-success.jsonl"), || async {
    let mut s = Session::start("12b-render-recovery.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;
    s.connect_and_wait().await;
    let launches = sso_starts();
    assert_eq!(launches.len(), 2);
    let SsoRecord::Start {
      request: Some(request),
      env,
      ..
    } = &launches[1]
    else {
      panic!("{launches:?}")
    };
    assert_eq!(request["attempt"], 2);
    assert_eq!(
      request["samlRequest"],
      "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL-2"
    );
    assert_eq!(env.get("WEBKIT_DISABLE_DMABUF_RENDERER").map(String::as_str), Some("1"));
    let SsoRecord::Start { env: first, .. } = &launches[0] else {
      unreachable!()
    };
    assert!(first.is_empty(), "the first launch had render settings: {first:?}");
    assert_eq!(s.core.app().borrow().config.sso_graphics, SsoGraphics::DmabufOff);
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s13_reconnect_then_dropped() {
  isolated("s13_reconnect_then_dropped", None, || async {
    let mut s = Session::start("13-reconnect-then-dropped.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    s.ended("dropped", |r| matches!(r, DisconnectReason::Dropped { retries: 3, .. }))
      .await;
    let retries: Vec<u32> = s
      .seen()
      .iter()
      .filter_map(|c| match c.phase {
        Phase::Reconnecting { retry, .. } => Some(retry),
        _ => None,
      })
      .collect();
    let mut distinct = retries.clone();
    distinct.dedup();
    assert_eq!(distinct, [1, 2, 3], "{retries:?}");
    assert!(
      s.seen()
        .iter()
        .any(|c| matches!(c.phase, Phase::Reconnecting { .. }) && c.connected.is_some())
    );
    s.notice("dropped", |n| {
      matches!(n, Notice::Ended(DisconnectReason::Dropped { retries: 3, .. }))
    })
    .await;
    s.finish().await;
  });
}

#[test]
fn s14_session_ended() {
  isolated("s14_session_ended", None, || async {
    let mut s = Session::start("14-session-ended.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    let ended = DisconnectReason::SessionEnded {
      message: Some("Your session was ended by the administrator.".into()),
    };
    s.ended("sessionEnded", |r| *r == ended).await;
    s.notice("sessionEnded", |n| *n == Notice::Ended(ended.clone())).await;
    s.finish().await;
  });
}

/// The fake `org.freedesktop.Notifications` server: records each `Notify` and hands out ids from 1.
#[cfg(unix)]
#[derive(Default, Clone)]
struct Desktop {
  shown: Arc<Mutex<Vec<Shown>>>,
  /// Whether it reads markup in a body.
  markup: Arc<AtomicBool>,
}

#[cfg(unix)]
#[derive(Debug, Clone)]
struct Shown {
  id: u32,
  app_name: String,
  replaces_id: u32,
  app_icon: String,
  summary: String,
  body: String,
  actions: Vec<String>,
  desktop_entry: Option<String>,
  urgency: Option<u8>,
}

#[cfg(unix)]
#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Desktop {
  fn get_capabilities(&self) -> Vec<String> {
    let markup = self.markup.load(Ordering::SeqCst).then_some("body-markup");
    ["body", "actions"]
      .into_iter()
      .chain(markup)
      .map(str::to_owned)
      .collect()
  }

  #[allow(clippy::too_many_arguments, reason = "the method's D-Bus signature")]
  async fn notify(
    &self,
    app_name: String,
    replaces_id: u32,
    app_icon: String,
    summary: String,
    body: String,
    actions: Vec<String>,
    hints: HashMap<String, OwnedVariant>,
    _expire_timeout: i32,
  ) -> u32 {
    let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
    let id = if replaces_id == 0 {
      u32::try_from(shown.len()).unwrap() + 1
    } else {
      replaces_id
    };
    shown.push(Shown {
      id,
      app_name,
      replaces_id,
      app_icon,
      summary,
      body,
      actions,
      desktop_entry: hints
        .get("desktop-entry")
        .and_then(|v| <&str>::try_from(v).ok())
        .map(str::to_owned),
      urgency: hints.get("urgency").and_then(|v| u8::try_from(v).ok()),
    });
    id
  }
}

#[cfg(unix)]
impl Desktop {
  fn shown(&self) -> Vec<Shown> {
    self.shown.lock().unwrap_or_else(PoisonError::into_inner).clone()
  }

  async fn until(&self, what: &str, wanted: impl Fn(&Shown) -> bool) -> Shown {
    let deadline = Instant::now() + WAIT;
    loop {
      if let Some(shown) = self.shown().into_iter().find(|s| wanted(s)) {
        return shown;
      }
      assert!(Instant::now() < deadline, "no notification {what}: {:?}", self.shown());
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }
}

/// The body of a failure can carry text of the backend, which no server may take for markup.
#[cfg(unix)]
#[test]
fn a_notification_body_is_never_markup() {
  isolated("a_notification_body_is_never_markup", None, || async {
    let desktop = Desktop::default();
    let _server = zbus::connection::Builder::session()
      .name("org.freedesktop.Notifications")
      .serve_at("/org/freedesktop/Notifications", desktop.clone())
      .build()
      .await
      .unwrap();
    let s = Session::with_mock_elsewhere().await;
    let notifier = Notifier::start(&s.core);
    for (markup, body) in [
      (false, "a <b>bold</b> & b"),
      (true, "a &lt;b&gt;bold&lt;/b&gt; &amp; b"),
    ] {
      desktop.markup.store(markup, Ordering::SeqCst);
      let text = Text {
        summary: format!("markup {markup}"),
        body: "a <b>bold</b> & b".into(),
        extend: None,
      };
      notifier.show(&Notice::Ended(DisconnectReason::ControllerLost), text.clone());
      let shown = desktop.until("of an end", |n| n.summary == text.summary).await;
      assert_eq!(shown.body, body);
    }
  });
}

/// Checks the expiry warning and calls its action; returns the id of the warning.
#[cfg(unix)]
async fn extend_in_the_warning(desktop: &Desktop, server: &zbus::Connection) -> u32 {
  let shown = desktop
    .until("expiring", |n| n.summary.starts_with("SessionExpiring"))
    .await;
  assert_eq!(shown.app_name, "GP Client");
  assert_eq!(shown.app_icon, gp_client_core::APP_ID);
  assert_eq!(shown.desktop_entry.as_deref(), Some(gp_client_core::APP_ID));
  assert_eq!(shown.urgency, Some(1));
  assert_eq!(shown.actions, ["extend", "Extend"]);
  server
    .emit_signal(
      None::<()>,
      "/org/freedesktop/Notifications",
      "org.freedesktop.Notifications",
      "ActionInvoked",
      &(shown.id, "extend"),
    )
    .await
    .unwrap();
  shown.id
}

/// Scenario 15 through the notification task: the expiry warning's Extend action calls
/// `ExtendSession`, the result replaces the warning, and an automatic extension shows no warning. Windows has
/// no notification server for a test, so there the action is called without one.
#[test]
fn s15_session_extension() {
  isolated("s15_session_extension", None, || async {
    #[cfg(unix)]
    let desktop = Desktop::default();
    #[cfg(unix)]
    let server = zbus::connection::Builder::session()
      .name("org.freedesktop.Notifications")
      .serve_at("/org/freedesktop/Notifications", desktop.clone())
      .build()
      .await
      .unwrap();
    let mut s = Session::start("15-session-extension.jsonl", &[]).await;
    #[cfg(unix)]
    let notifier = Notifier::start(&s.core);
    #[cfg(unix)]
    tokio::spawn({
      let mut events = s.core.events();
      async move {
        while let Ok(event) = events.recv().await {
          if let CoreEvent::Notify(notice) = event {
            let extend = matches!(notice, Notice::SessionExpiring { .. }).then(|| "Extend".to_owned());
            let text = Text {
              summary: format!("{notice:?}"),
              body: String::new(),
              extend,
            };
            notifier.show(&notice, text);
          }
        }
      }
    });
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;

    let warning = s
      .notice("expiring", |n| matches!(n, Notice::SessionExpiring { .. }))
      .await;
    let Notice::SessionExpiring {
      message, can_extend, ..
    } = warning
    else {
      unreachable!()
    };
    assert_eq!(message, "Your session expires in 10 minutes.");
    assert!(can_extend);
    #[cfg(unix)]
    let shown = extend_in_the_warning(&desktop, &server).await;
    #[cfg(windows)]
    s.core.extend_session();
    s.call("ExtendSession").await;
    s.notice("extended", |n| *n == Notice::SessionExtended).await;
    #[cfg(unix)]
    {
      let replaced = desktop.until("extended", |n| n.summary == "SessionExtended").await;
      assert_eq!(replaced.replaces_id, shown, "the result did not replace the warning");
    }

    s.core.extend_session();
    s.notice("extend failed", |n| matches!(n, Notice::SessionExtendFailed(_)))
      .await;
    s.disconnect_and_wait().await;

    let mut auto = identity(AuthMethod::Password);
    auto.auto_extend_session = true;
    s.save(auto).await;
    s.connect_and_wait().await;
    s.until("the automatic extension", |c| {
      c.connected
        .as_ref()
        .and_then(|i| i.session.as_ref())
        .is_some_and(|x| matches!(x.extension, Extension::Extended { .. }))
    })
    .await;
    let notices = s.notices_until(2, |n| *n == Notice::SessionExtended).await;
    let count = |wanted: fn(&Notice) -> bool| notices.iter().filter(|n| wanted(n)).count();
    assert_eq!(count(|n| matches!(n, Notice::SessionExpiring { .. })), 1, "{notices:?}");
    assert_eq!(count(|n| *n == Notice::SessionExtended), 2, "{notices:?}");
    assert_eq!(count(|n| matches!(n, Notice::SessionExtendFailed(_))), 1, "{notices:?}");
    assert_eq!(s.calls("ExtendSession").len(), 2);
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s16_backend_restart() {
  isolated("s16_backend_restart", None, || async {
    let mut s = Session::start("16-backend-restart.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    s.ended("backendStopped", failed(FailureKind::BackendStopped)).await;
    s.notice("backendStopped", |n| {
      matches!(n, Notice::Ended(DisconnectReason::Failed { failure }) if failure.kind == FailureKind::BackendStopped)
    })
    .await;
    let deadline = Instant::now() + WAIT;
    loop {
      let records = s.mock().records();
      let ready = records.iter().rposition(|r| matches!(r.event, Event::Ready { .. }));
      let readies = records
        .iter()
        .filter(|r| matches!(r.event, Event::Ready { .. }))
        .count();
      let resynced = ready.is_some_and(|at| {
        records[at..]
          .iter()
          .any(|r| matches!(&r.event, Event::Call { member, .. } if member == "GPService2.State"))
      });
      if readies == 2 && resynced {
        break;
      }
      assert!(Instant::now() < deadline, "core never resynced with the new owner");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::Ok));
    assert_eq!(s.core.app().borrow().system.backend, Some(mock_backend(MOCK_RANGE)));
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    let notices = s.notices();
    assert_eq!(
      notices.iter().filter(|n| matches!(n, Notice::Ended(_))).count(),
      1,
      "{notices:?}"
    );
    s.finish().await;
  });
}

/// A pipe has no protocol 5.
const MOCK_RANGE: (u32, u32) = if cfg!(windows) { (6, 6) } else { (5, 6) };

fn mock_backend(protocol: (u32, u32)) -> BackendInfo {
  BackendInfo {
    version: "1.7.0 (mock)".into(),
    protocol,
    features: Vec::new(),
  }
}

/// Scenario 17 and R25: the GUI process dies while connected; the backend sees its controller leave
/// within 2.5 s.
#[test]
fn s17_controller_lost() {
  isolated("s17_controller_lost", None, || async {
    if role().as_deref() == Some("gui") {
      let mut s = Session::with_mock_elsewhere().await;
      s.save(identity(AuthMethod::Password)).await;
      s.connect_and_wait().await;
      println!("gui connected");
      std::future::pending::<()>().await;
    }
    let mock = start_mock("17-controller-lost.jsonl", &[]).await;
    let mut gui = std::process::Command::new(std::env::current_exe().unwrap());
    gui
      .args(["--exact", "s17_controller_lost", "--nocapture", "--test-threads=1"])
      .env(harness::ROLE_ENV, "gui")
      .stdout(std::process::Stdio::null())
      .stderr(std::process::Stdio::inherit());
    #[cfg(unix)]
    gui.process_group(0);
    #[cfg(windows)]
    gui.stdin(std::process::Stdio::piped());
    let mut gui = gui.spawn().unwrap();
    // The GUI makes a vault first.
    let connected = mock
      .wait_for(
        harness::VAULT_WAIT + WAIT,
        |r| matches!(&r.event, Event::Signal { body, .. } if body.contains("\"kind\":\"connected\"")),
      )
      .await;
    assert!(connected.is_some(), "the GUI never connected");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let killed = Instant::now();
    harness::kill(&mut gui);
    let _ = gui.wait();
    let lost = mock
      .wait_for(WAIT, |r| matches!(r.event, Event::ControllerLost { .. }))
      .await;
    assert!(lost.is_some(), "the backend never saw the controller leave");
    assert!(killed.elapsed() < Duration::from_millis(2500), "{:?}", killed.elapsed());
    let finished = mock.wait_for(WAIT, |r| r.event == Event::Finished).await;
    let records = mock.records();
    assert!(finished.is_some(), "{records:#?}");
    assert!(!records.iter().any(|r| r.event.is_violation()), "{records:#?}");
    harness::assert_one_sender(&records);
    mock.stop().await;
  });
}

#[test]
fn s18_external_disconnect() {
  isolated("s18_external_disconnect", None, || async {
    let mut s = Session::start("18-external-disconnect.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    s.ended("externalRequest", |r| *r == DisconnectReason::ExternalRequest)
      .await;
    s.notice("externalRequest", |n| {
      *n == Notice::Ended(DisconnectReason::ExternalRequest)
    })
    .await;
    s.finish().await;
  });
}

/// `backend`: what the gate read keeps of the backend's answer for diagnostics (1.17).
async fn refused_by_gate(file: Option<&str>, gate: BackendGate, backend: Option<BackendInfo>) {
  let mut s = match file {
    Some(file) => Session::start(file, &[]).await,
    None => Session::with_mock_elsewhere().await,
  };
  s.save(identity(AuthMethod::Password)).await;
  let mut app = s.core.app();
  tokio::time::timeout(WAIT, app.wait_for(|a| a.system.gate.is_some()))
    .await
    .expect("no gate in time")
    .unwrap();
  assert_eq!(s.core.app().borrow().system.gate, Some(gate));
  assert_eq!(s.core.app().borrow().system.backend, backend);
  s.core.connect(NAME);
  s.ended("a refused connect", |r| matches!(r, DisconnectReason::Failed { .. }))
    .await;
  if file.is_some() {
    for member in ["Probe", "ConnectAuth", "State"] {
      assert!(s.calls(member).is_empty(), "{member} reached a refused backend");
    }
    s.finish().await;
  }
}

#[test]
fn s20a_gate_range_5_5() {
  isolated("s20a_gate_range_5_5", None, || async {
    refused_by_gate(
      Some("20a-gate-range-5-5.jsonl"),
      BackendGate::TooOld,
      Some(mock_backend((5, 5))),
    )
    .await;
  });
}

#[test]
fn s20b_gate_range_7_7() {
  isolated("s20b_gate_range_7_7", None, || async {
    refused_by_gate(
      Some("20b-gate-range-7-7.jsonl"),
      BackendGate::TooNew,
      Some(mock_backend((7, 7))),
    )
    .await;
  });
}

#[cfg(unix)]
#[test]
fn s20c_gate_v5_only() {
  isolated("s20c_gate_v5_only", None, || async {
    refused_by_gate(Some("20c-gate-v5-only.jsonl"), BackendGate::TooOld, None).await;
  });
}

#[test]
fn s20d_gate_not_activatable() {
  isolated("s20d_gate_not_activatable", None, || async {
    refused_by_gate(None, BackendGate::Missing, None).await;
  });
}

#[test]
fn s23_statistics() {
  isolated("s23_statistics", None, || async {
    let mut s = Session::start("23-statistics.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(s.calls("Statistics").is_empty(), "polled while the details were closed");
    assert_eq!(s.conn.borrow().statistics, None);
    s.core.set_details_open(true);
    let first = s.until("statistics", |c| c.statistics.is_some()).await;
    assert_eq!(first.statistics.unwrap().rx_bytes, 1_048_576);
    let reconnecting = s
      .until("reconnecting", |c| matches!(c.phase, Phase::Reconnecting { .. }))
      .await;
    assert_eq!(reconnecting.statistics, None, "statistics stayed while reconnecting");
    s.connected().await;
    let second = s
      .until("new statistics", |c| {
        c.statistics.is_some_and(|v| v.rx_bytes == 2_097_152)
      })
      .await;
    assert_eq!(second.statistics.unwrap().tx_packets, 1024);
    tokio::time::sleep(Duration::from_millis(2500)).await;
    s.core.set_details_open(false);
    s.until("no statistics", |c| c.statistics.is_none()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let closed = s.calls("Statistics").len();
    tokio::time::sleep(Duration::from_millis(4500)).await;
    assert_eq!(s.calls("Statistics").len(), closed, "polled after the details closed");
    s.disconnect_and_wait().await;

    let records = s.mock().records();
    let states = state_signals(&records);
    let connected: Vec<u64> = states
      .iter()
      .filter(|(_, k)| k == "connected")
      .map(|(t, _)| *t)
      .collect();
    let reconnecting = states.iter().find(|(_, k)| k == "reconnecting").unwrap().0;
    let calls: Vec<u64> = s.calls("Statistics").iter().map(|r| r.at_ms).collect();
    let (before, after): (Vec<u64>, Vec<u64>) = calls.iter().partition(|t| **t < reconnecting + 100);
    assert!(before.len() >= 2 && after.len() >= 2, "{calls:?}");
    for window in [&before, &after] {
      for pair in window.windows(2) {
        let gap = pair[1] - pair[0];
        assert!((1700..=2400).contains(&gap), "calls {gap} ms apart: {calls:?}");
      }
    }
    assert!(after[0] >= connected[1], "polled while reconnecting: {calls:?}");
    s.finish().await;
  });
}

/// Scenario 23, `Disconnected`: an end the backend reports while the details are open stops the
/// `Statistics()` calls and clears the counters.
#[test]
fn s23_statistics_stop_when_the_attempt_ends() {
  isolated("s23_statistics_stop_when_the_attempt_ends", None, || async {
    let counters = json!({"rxBytes": 1, "txBytes": 2, "rxPackets": 3, "txPackets": 4, "ageMs": 5});
    let external = json!({"kind": "disconnected", "reason": {"kind": "externalRequest"}});
    let scenario = [
      json!({"property": "Statistics", "value": counters}).to_string(),
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      json!({"emit": {"attempt": 1, "state": external}, "afterMs": 3000}).to_string(),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.set_details_open(true);
    s.connect_and_wait().await;
    s.until("statistics", |c| c.statistics.is_some()).await;
    let end = s
      .ended("externalRequest", |r| *r == DisconnectReason::ExternalRequest)
      .await;
    assert_eq!(end.statistics, None);
    tokio::time::sleep(Duration::from_millis(4500)).await;
    let states = state_signals(&s.mock().records());
    let disconnected = states.iter().find(|(_, k)| k == "disconnected").unwrap().0;
    let calls: Vec<u64> = s.calls("Statistics").iter().map(|r| r.at_ms).collect();
    assert!(calls.len() >= 2, "{calls:?}");
    assert!(
      calls.iter().all(|t| *t < disconnected),
      "polled after the end at {disconnected} ms: {calls:?}"
    );
    assert_eq!(s.conn.borrow().statistics, None);
    s.finish().await;
  });
}

/// An update replaces a backend this version refused. A backend leaving starts nothing (1.7); the next
/// one is checked when it appears, which starts nothing either, and on connect, which may start it.
#[cfg(unix)]
#[test]
fn s20e_gate_read_again_on_a_new_owner_and_on_connect() {
  isolated("s20e_gate_read_again_on_a_new_owner_and_on_connect", None, || async {
    let mut s = Session::start("20c-gate-v5-only.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::TooOld).await;
    let connect = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ]
    .join("\n");
    activatable(&connect).await;
    s.stop_mock().await;
    assert_eq!(activations_settled(Duration::from_millis(500)).await, 0);
    assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::TooOld));
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    until_activated("the end of the scenario", |r| {
      r.iter().any(|r| r.event == Event::Finished)
    })
    .await;
    assert_eq!(activations(), 1);

    activatable(r#"{"serve":["GPService1"]}"#).await;
    kill_backend().await;
    start_backend().await;
    gate_is(&s, BackendGate::TooOld).await;
    activatable(&connect).await;
    kill_backend().await;
    assert_eq!(activations_settled(Duration::from_millis(500)).await, 2);
    start_backend().await;
    gate_is(&s, BackendGate::Ok).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    assert_eq!(activations(), 3);
    assert_activated_clean();
  });
}

/// An older backend takes the place of one that left idle: what the gate read said of the first does not
/// let a proxy go to the second, which the connect itself starts.
#[cfg(unix)]
#[test]
fn a_backend_replaced_while_idle_is_asked_again_for_the_proxy() {
  isolated(
    "a_backend_replaced_while_idle_is_asked_again_for_the_proxy",
    None,
    || async {
      activatable(r#"{"property":"Features","value":["proxy"]}"#).await;
      let mut s = Session::with_mock_elsewhere().await;
      let mut proxied = identity(AuthMethod::Password);
      proxied.proxy = Secret::new("http://proxy.example.com:3128");
      s.save(proxied).await;
      gate_is(&s, BackendGate::Ok).await;
      assert!(s.core.app().borrow().system.backend.as_ref().unwrap().has("proxy"));
      activatable(r#"{"property":"Features","value":[]}"#).await;
      kill_backend().await;
      s.core.connect(NAME);
      s.until("a refused proxy", |c| c.proxy_refused == Some(ProxyRefusal::Backend))
        .await;
      // The second backend answers before its record is written.
      until_activated("a start for the connect", |r| backend_starts(r) >= 2).await;
      assert_eq!(activations(), 2);
      assert_activated_clean();
    },
  );
}

/// Backend 1.6.1 exits after 60 s idle. Its leaving is not a reason to start it again, which would
/// repeat every minute for as long as the app runs; the next connect reads the gate again.
#[cfg(unix)]
#[test]
fn a_refused_backend_that_exits_is_not_started_again() {
  isolated("a_refused_backend_that_exits_is_not_started_again", None, || async {
    activatable(r#"{"serve":["GPService1"]}"#).await;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::TooOld).await;
    until_activated("one start", |r| backend_starts(r) >= 1).await;
    kill_backend().await;
    assert_eq!(activations_settled(Duration::from_secs(1)).await, 1);
    assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::TooOld));
    s.core.connect(NAME);
    s.ended("a refused connect", |r| matches!(r, DisconnectReason::Failed { .. }))
      .await;
    until_activated("a start for the connect", |r| backend_starts(r) == 2).await;
    kill_backend().await;
    assert_eq!(activations_settled(Duration::from_secs(1)).await, 2);
    assert_activated_clean();
  });
}

/// A backend that dies during its start: its owner changes start no other one, and commands are not held
/// up behind them. Only the reads 1.7 and 1.18 name start the backend: the gate at the start and on a
/// connect or a re-check, the script list after an unlock and after each identity change, and the calls
/// of an attempt. Each step below therefore makes an exact number of starts, however the dying backend's
/// last moments and core's reads interleave.
#[cfg(unix)]
#[test]
fn a_backend_that_dies_at_start_is_not_started_again() {
  isolated("a_backend_that_dies_at_start_is_not_started_again", None, || async {
    // A 1.6.x backend that dies at once: its gate reads too old or not at all, so nothing reads more.
    activatable_dying(r#"{"serve":["GPService1"]}"#).await;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    until_activated("one start", |r| backend_starts(r) >= 1).await;
    assert_eq!(activations_settled(Duration::from_millis(1500)).await, 1);
    let asked = Instant::now();
    s.core.connect(NAME);
    s.ended("a refused connect", |r| matches!(r, DisconnectReason::Failed { .. }))
      .await;
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
    assert_eq!(
      activations_settled(Duration::from_millis(1500)).await,
      2,
      "the connect reads the gate once"
    );

    // A backend whose gate and script list were read, which then leaves; the next one dies at the start
    // the connect's Probe causes.
    activatable("// no steps").await;
    assert_eq!(recheck(&s).await, BackendGate::Ok);
    until_activated("the script list", |r| {
      r.iter()
        .any(|r| matches!(&r.event, Event::Call { member, .. } if member == "GPService2.VpncScripts"))
    })
    .await;
    activatable_dying("// no steps").await;
    kill_backend().await;
    assert_eq!(activations_settled(Duration::from_millis(1500)).await, 3);
    let asked = Instant::now();
    s.core.connect(NAME);
    s.ended("a failed connect", |r| matches!(r, DisconnectReason::Failed { .. }))
      .await;
    assert!(asked.elapsed() < Duration::from_secs(5), "{:?}", asked.elapsed());
    assert_eq!(
      activations_settled(Duration::from_millis(1500)).await,
      4,
      "the Probe starts it once"
    );
    assert_one_sender(&activated_records());
  });
}

/// Re-check after an install (3.1, 6.5): `gpservice --stop-idle` starts no new owner, so only Re-check
/// reads the gate again, from `Missing` after a first install and from `TooOld` after an update that
/// replaced a resident 1.6.x process.
#[cfg(unix)]
#[test]
fn recheck_reads_the_gate_after_an_install() {
  isolated("recheck_reads_the_gate_after_an_install", None, || async {
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Missing).await;
    let connect = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ]
    .join("\n");
    activatable(&connect).await;
    assert_eq!(activations_settled(Duration::from_millis(500)).await, 0);
    assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::Missing));
    assert_eq!(recheck(&s).await, BackendGate::Ok);
    let system = s.core.app().borrow().system.clone();
    assert_eq!(
      (system.gate, system.backend),
      (Some(BackendGate::Ok), Some(mock_backend(MOCK_RANGE)))
    );
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    until_activated("the end of the scenario", |r| {
      r.iter().any(|r| r.event == Event::Finished)
    })
    .await;

    activatable(r#"{"serve":["GPService1"]}"#).await;
    kill_backend().await;
    assert_eq!(recheck(&s).await, BackendGate::TooOld);
    activatable(&connect).await;
    kill_backend().await;
    assert_eq!(activations_settled(Duration::from_millis(500)).await, 2);
    assert_eq!(s.core.app().borrow().system.gate, Some(BackendGate::TooOld));
    assert_eq!(recheck(&s).await, BackendGate::Ok);
    gate_is(&s, BackendGate::Ok).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    assert_eq!(activations(), 3);
    assert_activated_clean();
  });
}

/// A refused `Disconnect` leaves the attempt as it was, says so, and the next disconnect goes out.
#[test]
fn refused_disconnect_keeps_the_attempt() {
  isolated("refused_disconnect_keeps_the_attempt", None, || async {
    let scenario = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      expect("Disconnect"),
      json!({"reply": {"error": "NotAuthorized"}}).to_string(),
      user_disconnect(1),
    ]
    .join("\n");
    let mut s = Session::start_text(&scenario).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    s.core.disconnect();
    s.notice(
      "the refusal",
      |n| matches!(n, Notice::DisconnectFailed(failure) if failure.kind == FailureKind::NotAuthorized),
    )
    .await;
    s.until("connected again", |c| c.phase == Phase::Connected).await;
    assert!(
      s.seen()
        .iter()
        .any(|c| c.phase == Phase::Disconnecting { cancelling: false })
    );
    s.disconnect_and_wait().await;
    assert!(!s.notices().iter().any(|n| matches!(n, Notice::Ended(_))));
    s.finish().await;
  });
}

/// Quit answers within its 3 s while the actor still waits for `ConnectAuth`, as for a polkit prompt
/// nobody answers; the disconnect goes out once the reply is in.
#[test]
fn quit_is_bounded_while_a_call_waits() {
  isolated("quit_is_bounded_while_a_call_waits", None, || async {
    let mut s = Session::start_text(&[password_connect(1, 6000), user_disconnect(1)].join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    s.call("ConnectAuth").await;
    let start = Instant::now();
    tokio::time::timeout(WAIT, s.core.quit())
      .await
      .expect("quit never answered")
      .unwrap();
    let took = start.elapsed();
    assert!(
      took >= Duration::from_millis(2900) && took < Duration::from_millis(4500),
      "{took:?}"
    );
    s.ended_by_user().await;
    s.finish().await;
  });
}

/// A file that opens and never gives a byte.
#[cfg(unix)]
struct Hanging(std::path::PathBuf);

#[cfg(unix)]
impl Hanging {
  fn new() -> Self {
    let fifo = dir().join("cert.fifo");
    assert!(
      std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success()
    );
    Self(fifo)
  }

  fn path(&self) -> String {
    self.0.display().to_string()
  }
}

/// A file that opens and never gives a byte: a pipe whose server is silent, once for each read.
#[cfg(windows)]
struct Hanging {
  path: String,
  _reads: [tokio::net::windows::named_pipe::NamedPipeServer; 2],
}

#[cfg(windows)]
impl Hanging {
  fn new() -> Self {
    let path = format!(r"\\.\pipe\{}.cert", harness::pipe_name());
    let read = || {
      tokio::net::windows::named_pipe::ServerOptions::new()
        .create(&path)
        .unwrap()
    };
    let _reads = [read(), read()];
    Self { path, _reads }
  }

  fn path(&self) -> String {
    self.path.clone()
  }
}

/// A certificate read that hangs, as on a mount that stopped answering, ends at once on cancel (1.7:
/// cancel at any step); Detect gives the file up after its 10 s bound.
#[test]
fn a_hanging_certificate_read_ends_on_cancel() {
  isolated("a_hanging_certificate_read_ends_on_cancel", None, || async {
    let file = Hanging::new();
    let mut s = Session::start("05b-cert-file-unreadable.jsonl", &[]).await;
    let mut files = identity(AuthMethod::CertFile);
    files.cert_file = file.path();
    s.save(files.clone()).await;
    s.core.connect(NAME);
    s.until("preparing", |c| c.phase == Phase::Preparing).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let cancelled = Instant::now();
    s.core.disconnect();
    s.ended_by_user().await;
    assert!(
      cancelled.elapsed() < Duration::from_secs(2),
      "{:?}",
      cancelled.elapsed()
    );
    assert!(!s.notices().iter().any(|n| matches!(n, Notice::Ended(_))));

    let detect = Instant::now();
    let outcome = s.core.probe(ProbeForm { draft: files }).await.unwrap();
    let took = detect.elapsed();
    assert!(
      matches!(&outcome, ProbeOutcome::Failed(failure) if failure.kind == FailureKind::FileUnreadable { field: FileField::Certificate }),
      "{outcome:?}"
    );
    assert!(
      took >= Duration::from_millis(9500) && took < Duration::from_secs(15),
      "{took:?}"
    );
    s.finish().await;
  });
}

/// A cancel that waits behind a call which then fails ends the attempt as the cancel, without an error
/// (1.7, Q6): behind `ConnectAuth`, where no attempt was made, and behind `Answer`, where the attempt is
/// stopped.
#[test]
fn a_cancel_queued_behind_a_failing_call_ends_as_user() {
  isolated("a_cancel_queued_behind_a_failing_call_ends_as_user", None, || async {
    let mfa = json!({"kind": "mfaChallenge", "promptId": 1, "portal": PORTAL,
      "gateway": {"name": "EU-West", "address": "gw1.example.com"}, "message": "code"});
    let scenario = [
      expect("Probe"),
      password_prompt(),
      expect("ConnectAuth"),
      reply_error("NotAuthorized", 1500),
      password_connect(1, 0),
      emit(1, mfa),
      expect("Answer"),
      reply_error("InvalidRequest", 1500),
      user_disconnect(1),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    s.call("ConnectAuth").await;
    s.core.disconnect();
    s.ended_by_user().await;
    assert!(
      s.calls("Disconnect").is_empty(),
      "a Disconnect for an attempt never made"
    );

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
    s.answer(ChallengeAnswer::Cancel);
    s.ended_by_user().await;
    assert!(
      !s.notices().iter().any(|n| matches!(n, Notice::Ended(_))),
      "{:?}",
      s.notices()
    );
    s.finish().await;
  });
}

/// A cancel given while `PromptDetails` waits for polkit ends the attempt: the stored password is not
/// sent after it and no helper starts for a gateway's SAML (1.7, Q6).
#[test]
fn a_cancel_during_prompt_details_answers_nothing() {
  isolated("a_cancel_during_prompt_details_answers_nothing", None, || async {
    let gateway = json!({"name": "EU-West", "address": "gw1.example.com"});
    let auth_required = |prompt_id: u64, kind: &str| {
      json!({"kind": "authRequired", "promptId": prompt_id, "portal": PORTAL, "gateway": gateway,
        "promptKind": kind, "rejected": false})
    };
    let password = json!({"kind": "password", "usernameLabel": "Username", "passwordLabel": "Password"});
    let saml = json!({"kind": "saml", "samlRequest": "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL",
      "samlMethod": "REDIRECT", "supportsBrowser": false});
    let scenario = [
      password_connect(1, 0),
      emit(1, auth_required(1, "password")),
      expect("PromptDetails"),
      reply(password, 1000),
      user_disconnect(1),
      password_connect(2, 0),
      emit(2, auth_required(2, "saml")),
      expect("PromptDetails"),
      reply(saml, 1000),
      user_disconnect(2),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    for round in 1..=2 {
      s.core.connect(NAME);
      s.called("PromptDetails", round).await;
      s.core.disconnect();
      s.ended_by_user().await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(s.calls("Answer").is_empty(), "an answer went out after the cancel");
    assert!(sso_starts().is_empty(), "a helper started after the cancel");
    assert!(!s.notices().iter().any(|n| matches!(n, Notice::Ended(_))));
    s.finish().await;
  });
}

/// The quit cap holds from the first moment: while the bus does not answer core's connection yet, quit
/// still answers within its 3 s.
#[cfg(unix)]
#[test]
fn quit_is_bounded_while_the_bus_does_not_answer() {
  isolated("quit_is_bounded_while_the_bus_does_not_answer", None, || async {
    struct Stopped(u32);
    impl Drop for Stopped {
      fn drop(&mut self) {
        let _ = std::process::Command::new("kill")
          .args(["-CONT", &self.0.to_string()])
          .status();
      }
    }
    let conn = zbus::Connection::session().await.unwrap();
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    let bus = dbus
      .get_connection_unix_process_id(zbus::names::BusName::try_from("org.freedesktop.DBus").unwrap())
      .await
      .unwrap();
    let stopped = std::process::Command::new("kill")
      .args(["-STOP", &bus.to_string()])
      .status()
      .unwrap();
    assert!(stopped.success());
    let stopped = Stopped(bus);
    let core = Core::start(CoreOptions {
      bus: Bus::Session,
      helper: "/nonexistent/gp-client-sso".into(),
    })
    .unwrap();
    let start = Instant::now();
    let quit = tokio::time::timeout(WAIT, core.quit()).await;
    let took = start.elapsed();
    drop(stopped);
    quit.expect("quit never answered").unwrap();
    assert!(
      took >= Duration::from_millis(2900) && took < Duration::from_millis(4500),
      "{took:?}"
    );
  });
}

/// A fake backend whose first `State()` reply is older than the `StateChanged` it sent just before
/// that reply, as when the attempt moves between reading the state and sending the reply (3.7); later
/// replies give the newer state.
#[cfg(unix)]
struct Reordering {
  older: String,
  newer: String,
  states: Arc<AtomicUsize>,
}

#[cfg(unix)]
#[zbus::interface(name = "io.github.techneut92.GPService2")]
impl Reordering {
  #[zbus(property)]
  fn protocol_range(&self) -> (u32, u32) {
    (5, 6)
  }

  #[zbus(property)]
  fn version(&self) -> String {
    "1.7.0 (fake)".into()
  }

  async fn state(&self, #[zbus(signal_emitter)] emitter: SignalEmitter<'_>) -> String {
    if self.states.fetch_add(1, Ordering::SeqCst) == 0 {
      Self::state_changed(&emitter, &self.newer).await.unwrap();
      return self.older.clone();
    }
    self.newer.clone()
  }

  fn vpnc_scripts(&self) -> Vec<String> {
    Vec::new()
  }

  #[zbus(signal)]
  async fn state_changed(emitter: &SignalEmitter<'_>, state: &str) -> zbus::Result<()>;
}

/// A state the backend sent before a `State()` reply that says something else may be the newer one:
/// core reads `State()` again instead of keeping the older reply, here an attempt of another client
/// shown as connected after it ended.
#[cfg(unix)]
#[test]
fn a_state_sent_ahead_of_an_older_reply_is_read_again() {
  isolated("a_state_sent_ahead_of_an_older_reply_is_read_again", None, || async {
    let mut connected = connected_state(Value::Null, "interactive");
    connected["info"]["establishedAt"] = json!(1);
    let ended = json!({"kind": "disconnected", "reason": {"kind": "externalRequest"}});
    let states = Arc::new(AtomicUsize::new(0));
    let fake = Reordering {
      older: json!({"attempt": 7, "state": connected}).to_string(),
      newer: json!({"attempt": 7, "state": ended}).to_string(),
      states: Arc::clone(&states),
    };
    let _backend = zbus::connection::Builder::session()
      .name(BACKEND)
      .serve_at(OBJECT_PATH, fake)
      .build()
      .await
      .unwrap();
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

/// A gated call waits for polkit, whose dialog takes as long as the user does (3.3): a `ConnectAuth`
/// answered later than any call bound still runs as this app's own attempt, not one shown read-only.
#[test]
fn a_slow_connect_auth_is_waited_for() {
  isolated("a_slow_connect_auth_is_waited_for", None, || async {
    let mfa = json!({"kind": "mfaChallenge", "promptId": 1, "portal": PORTAL,
      "gateway": {"name": "EU-West", "address": "gw1.example.com"}, "message": "code"});
    let scenario = [
      password_connect(1, 27_000),
      emit(1, mfa),
      expect("Answer"),
      reply(Value::Null, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    let prompt = tokio::time::timeout(
      Duration::from_secs(60),
      s.conn
        .wait_for(|c| matches!(c.challenge, Some(Challenge::Mfa { prompt_id: 1, .. }))),
    )
    .await
    .is_ok_and(|seen| seen.is_ok());
    assert!(prompt, "no MFA prompt: {:?}", *s.conn.borrow());
    s.answer(ChallengeAnswer::Mfa {
      prompt_id: 1,
      response: Zeroizing::new("mfa-424242".into()),
    });
    s.connected().await;
    s.notice("connected", |n| matches!(n, Notice::Connected { .. })).await;
    s.disconnect_and_wait().await;
    assert!(!s.notices().iter().any(|n| matches!(n, Notice::Ended(_))));
    s.finish().await;
  });
}

/// R2's other half: `StateChanged` that a client which does not own the name sends straight to core,
/// which the bus delivers whatever core subscribed to, is dropped, also as a flood while `ConnectAuth` is
/// in flight, which fills the stream's queue and stalls the connection unless it is read during the call.
#[cfg(unix)]
#[test]
fn a_spoofed_state_flood_changes_nothing() {
  isolated("a_spoofed_state_flood_changes_nothing", None, || async {
    const FLOOD: usize = 1000;
    let scenario = [
      password_connect(1, 1500),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ]
    .join("\n");
    let mut s = Session::start_text(&scenario).await;
    s.save(identity(AuthMethod::Password)).await;
    let rogue = zbus::Connection::session().await.unwrap();
    s.core.connect(NAME);
    let core = caller(&s.call("ConnectAuth").await);
    let body = json!({"attempt": 1, "state": {"kind": "disconnected", "reason": {"kind": "user"}}}).to_string();
    for _ in 0..FLOOD {
      rogue
        .emit_signal(
          Some(core.as_str()),
          OBJECT_PATH,
          INTERFACE,
          "StateChanged",
          &(body.as_str(),),
        )
        .await
        .unwrap();
    }
    s.connected().await;
    let rogue_name = rogue.unique_name().unwrap().to_string();
    logged(&format!("StateChanged from {rogue_name}, which does not own"), FLOOD).await;
    assert!(
      s.seen().iter().all(|c| c.ended.is_none()),
      "a spoofed state ended the attempt"
    );
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// Only the bus reports owners (the class of GLib CVE-2024-34397): a `NameOwnerChanged` another client
/// sends straight to core, saying the backend left or a rogue took the name, neither ends the attempt nor
/// moves the owner whose states core follows. The rogue's `StateChanged` after them, which core logs as
/// dropped, shows that core read past them.
#[cfg(unix)]
#[test]
fn a_spoofed_owner_change_changes_nothing() {
  isolated("a_spoofed_owner_change_changes_nothing", None, || async {
    let scenario = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ]
    .join("\n");
    let mut s = Session::start_text(&scenario).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    let core = caller(&s.call("ConnectAuth").await);
    let backend = s
      .mock()
      .records()
      .into_iter()
      .find_map(|r| match r.event {
        Event::Ready { unique_name } => Some(unique_name),
        _ => None,
      })
      .unwrap();
    let rogue = zbus::Connection::session().await.unwrap();
    let rogue_name = rogue.unique_name().unwrap().to_string();
    for (old, new) in [(backend.as_str(), ""), ("", rogue_name.as_str())] {
      rogue
        .emit_signal(
          Some(core.as_str()),
          "/org/freedesktop/DBus",
          "org.freedesktop.DBus",
          "NameOwnerChanged",
          &(BACKEND, old, new),
        )
        .await
        .unwrap();
    }
    let ended = json!({"attempt": 1, "state": {"kind": "disconnected", "reason": {"kind": "user"}}}).to_string();
    rogue
      .emit_signal(
        Some(core.as_str()),
        OBJECT_PATH,
        INTERFACE,
        "StateChanged",
        &(ended.as_str(),),
      )
      .await
      .unwrap();
    logged(&format!("StateChanged from {rogue_name}, which does not own"), 1).await;
    assert_eq!(s.conn.borrow().phase, Phase::Connected);
    assert!(
      s.seen().iter().all(|c| c.ended.is_none()),
      "a spoofed owner change ended the attempt"
    );
    s.disconnect_and_wait().await;
    assert!(
      !s.notices().iter().any(|n| matches!(n, Notice::Ended(_))),
      "{:?}",
      s.notices()
    );
    s.finish().await;
  });
}

/// A backend `ConnectAuth` starts can send the attempt's states before its reply, and so before core
/// reads `State()` of the new owner. Those older states do not undo that reply: an attempt that failed by
/// then stays this app's failure, and is not taken for another client's attempt and ended without a word.
#[cfg(unix)]
#[test]
fn older_states_do_not_undo_a_state_reply() {
  let setup = Setup {
    sso_script: Some(SLOW_SIGN_IN_THEN_HANG),
    ..Setup::default()
  };
  isolated_with("older_states_do_not_undo_a_state_reply", setup, || async {
    activatable(&[expect("Probe"), saml_prompt("saml-request-SENTINEL")].join("\n")).await;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Saml)).await;
    s.core.connect(NAME);
    until_sso("the sign-in", |r| starts(r) == 1).await;
    let offline = json!({"kind": "disconnected", "reason": {"kind": "failed", "failure": {
      "kind": {"code": "network"}, "detail": "no route to the gateway", "server": "gw1.example.com"}}});
    let failing = [
      json!({"emit": {"attempt": 1, "state": {"kind": "authenticating", "portal": PORTAL, "step": "gatewayLogin"}}})
        .to_string(),
      json!({"emit": {"attempt": 1, "state": offline}}).to_string(),
      expect("ConnectAuth"),
      reply(json!(1), 0),
    ];
    activatable(&failing.join("\n")).await;
    kill_backend().await;
    s.ended("network", failed(FailureKind::Network)).await;
    until_activated("the scenario's end", |r| {
      r.iter().filter(|r| r.event == Event::Finished).count() == 2
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let last = s.conn.borrow().clone();
    assert_eq!(last.phase, Phase::Idle);
    assert_eq!(last.identity.as_deref(), Some(NAME), "{last:?}");
    assert!(
      last.ended.as_ref().is_some_and(failed(FailureKind::Network)),
      "{last:?}"
    );
    let ended: Vec<Notice> = s
      .notices()
      .into_iter()
      .filter(|n| matches!(n, Notice::Ended(_)))
      .collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_activated_clean();
  });
}

const SLOW_SIGN_IN_THEN_HANG: &str = r#"[{"sleepMs":1500},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":[]}}]
[{"hang":true}]
"#;

/// Another client's attempt that runs while this app prepares its own is shown once that one ends,
/// whether `ConnectAuth` answers `Busy` or the user cancels: its states came while this app ignored them,
/// so `State()` shows it.
#[test]
fn an_attempt_started_elsewhere_while_preparing_is_shown_after() {
  isolated_with(
    "an_attempt_started_elsewhere_while_preparing_is_shown_after",
    Setup {
      sso_script: Some(SLOW_SIGN_IN_THEN_HANG),
      ..Setup::default()
    },
    || async {
      let foreign = |attempt: u64| {
        [
          emit(
            attempt,
            json!({"kind": "authenticating", "portal": PORTAL, "step": "prelogin"}),
          ),
          emit(attempt, connected_state(session_info(), "interactive")),
        ]
        .join("\n")
      };
      let scenario = [
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL"),
        foreign(7),
        expect("ConnectAuth"),
        reply_error("Busy", 0),
        user_disconnect(7),
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL-2"),
        foreign(8),
        user_disconnect(8),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(identity(AuthMethod::Saml)).await;
      let shown = |c: &ConnSnapshot| c.phase == Phase::Connected && c.identity.is_none() && c.ended.is_none();

      s.core.connect(NAME);
      s.until("attempt 7 after Busy", shown).await;
      s.core.disconnect();
      s.until("attempt 7 stopped", |c| c.phase == Phase::Idle).await;

      s.core.connect(NAME);
      until_sso("the second launch", |r| starts(r) == 2).await;
      let connected_8 = s
        .mock()
        .wait_for(WAIT, |r| {
          matches!(&r.event, Event::Signal { body, .. } if body.contains("\"attempt\":8") && body.contains("\"kind\":\"connected\""))
        })
        .await;
      assert!(connected_8.is_some(), "attempt 8 never connected");
      s.core.disconnect();
      s.until("attempt 8 after the cancel", shown).await;
      s.core.disconnect();
      s.until("attempt 8 stopped", |c| c.phase == Phase::Idle).await;

      let notices = s.notices();
      assert_eq!(notices.len(), 1, "{notices:?}");
      assert!(
        matches!(&notices[0], Notice::Ended(DisconnectReason::Failed { failure })
          if failure.kind == FailureKind::Internal && failure.detail.ends_with("Error.Busy")),
        "{notices:?}"
      );
      s.finish().await;
    },
  );
}

/// The bus connection closing is the backend leaving: a connected attempt ends as stopped, instead of
/// showing `Connected` over a tunnel the backend took down once its controller left, the gate says the
/// backend is missing, and a connect is refused at once.
#[cfg(unix)]
#[test]
fn losing_the_bus_ends_the_attempt() {
  isolated("losing_the_bus_ends_the_attempt", None, || async {
    let scenario = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.connect_and_wait().await;
    let conn = zbus::Connection::session().await.unwrap();
    let dbus = zbus::fdo::DBusProxy::new(&conn).await.unwrap();
    let bus = dbus
      .get_connection_unix_process_id(zbus::names::BusName::try_from("org.freedesktop.DBus").unwrap())
      .await
      .unwrap();
    let killed = std::process::Command::new("kill")
      .args(["-KILL", &bus.to_string()])
      .status()
      .unwrap();
    assert!(killed.success());
    s.ended("backendStopped", |r| {
      matches!(r, DisconnectReason::Dropped { failure: Some(failure), .. } if failure.kind == FailureKind::BackendStopped)
    })
    .await;
    gate_is(&s, BackendGate::Missing).await;
    let asked = Instant::now();
    s.core.connect(NAME);
    s.ended("a refused connect", failed(FailureKind::Internal)).await;
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    let ended = |n: &Notice| matches!(n, Notice::Ended(_));
    let notices = s.notices_until(2, ended).await;
    assert_eq!(notices.iter().filter(|n| ended(n)).count(), 2, "{notices:?}");
  });
}

/// A connect starts a backend that had exited. The attempt belongs to the backend that answered, so each
/// such connect gets its `Connected` notice.
#[cfg(unix)]
#[test]
fn connects_that_start_the_backend_each_notify() {
  isolated("connects_that_start_the_backend_each_notify", None, || async {
    let round = [
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ];
    activatable(&round.join("\n")).await;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Ok).await;
    for round in 0..3 {
      if round > 0 {
        kill_backend().await;
      }
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
    }
    assert_eq!(activations(), 3);
    let notices = s.notices_until(3, |n| matches!(n, Notice::Connected { .. })).await;
    let connected = notices.iter().filter(|n| matches!(n, Notice::Connected { .. })).count();
    assert_eq!(connected, 3, "{notices:?}");
    assert_activated_clean();
  });
}

/// The backend dies while an answer waits: the attempt ends with `backendStopped`, and nothing after
/// that starts a new backend.
#[cfg(unix)]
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
    activatable(&scenario.join("\n")).await;
    let mut s = Session::with_mock_elsewhere().await;
    s.save(identity(AuthMethod::Password)).await;
    gate_is(&s, BackendGate::Ok).await;
    s.core.connect(NAME);
    s.until("the MFA prompt", |c| {
      matches!(c.challenge, Some(Challenge::Mfa { prompt_id: 1, .. }))
    })
    .await;
    s.answer(ChallengeAnswer::Mfa {
      prompt_id: 1,
      response: Zeroizing::new("mfa-424242".into()),
    });
    until_activated("the answer", |r| {
      r.iter()
        .any(|r| matches!(&r.event, Event::Call { member, .. } if member == "GPService2.Answer"))
    })
    .await;
    kill_backend().await;
    s.ended("backendStopped", failed(FailureKind::BackendStopped)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(activations(), 1, "a call after the backend left started a new one");
    assert_activated_clean();
  });
}

/// An attempt another client started is shown and nothing more: no challenge, no notice, no
/// `PromptDetails`, and quit leaves it running. The user's own disconnect still stops it.
#[test]
fn an_adopted_attempt_is_read_only() {
  isolated("an_adopted_attempt_is_read_only", None, || async {
    let gateway = json!({"name": "EU-West", "address": "gw1.example.com"});
    let due_now = json!({"expiresAt": "${now+600}", "lifetimeWarning": {"priorSecs": 600, "message": ""},
      "canExtend": true, "extension": {"kind": "extended", "at": "${now}"}});
    let scenario = [
      json!({"emit": {"attempt": 1, "state": {"kind": "authenticating", "portal": PORTAL, "step": "prelogin"}}, "afterMs": 500}).to_string(),
      emit(1, json!({"kind": "mfaChallenge", "promptId": 1, "portal": PORTAL, "gateway": gateway, "message": "code"})),
      emit(1, json!({"kind": "authRequired", "promptId": 2, "portal": PORTAL, "gateway": gateway, "promptKind": "password", "rejected": false})),
      emit(1, connected_state(due_now, "interactive")),
      user_disconnect(1),
      emit(2, connected_state(session_info(), "interactive")),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    s.save(identity(AuthMethod::Password)).await;
    s.until("the adopted attempt connected", |c| c.phase == Phase::Connected)
      .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.core.disconnect();
    s.call("Disconnect").await;
    let finished = s.mock().wait_for(WAIT, |r| r.event == Event::Finished).await;
    assert!(finished.is_some(), "the scenario did not finish");
    s.until("attempt 2 connected", |c| c.phase == Phase::Connected).await;
    let start = Instant::now();
    tokio::time::timeout(WAIT, s.core.quit())
      .await
      .expect("quit never answered")
      .unwrap();
    assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
      s.calls("Disconnect").len(),
      1,
      "quit stopped an attempt this app did not start"
    );
    let shown: Vec<ConnSnapshot> = s.seen().into_iter().filter(|c| c.challenge.is_some()).collect();
    assert!(shown.is_empty(), "{shown:?}");
    assert!(s.seen().iter().all(|c| c.ended.is_none()));
    let notices = s.notices();
    assert!(notices.is_empty(), "{notices:?}");
    s.finish().await;
  });
}

/// An attempt another client starts after this app's own failed one is the current attempt: no identity
/// of this app's and no end of its own, also once it ended.
#[test]
fn an_attempt_adopted_after_a_failure_shows_neither_its_identity_nor_its_end() {
  isolated(
    "an_attempt_adopted_after_a_failure_shows_neither_its_identity_nor_its_end",
    None,
    || async {
      let scenario = [
        expect("Probe"),
        password_prompt(),
        expect("ConnectAuth"),
        reply_error("Busy", 0),
        json!({"emit": {"attempt": 7, "state": {"kind": "authenticating", "portal": PORTAL, "step": "prelogin"}}, "afterMs": 500}).to_string(),
        emit(7, connected_state(session_info(), "interactive")),
        json!({"emit": {"attempt": 7, "state": {"kind": "disconnected", "reason": {"kind": "externalRequest"}}}, "afterMs": 500}).to_string(),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(identity(AuthMethod::Password)).await;
      s.core.connect(NAME);
      let failed = s
        .ended("the refused connect", |r| matches!(r, DisconnectReason::Failed { .. }))
        .await;
      assert_eq!(failed.identity.as_deref(), Some(NAME));
      let adopted = s.until("the adopted attempt", |c| c.phase == Phase::Connected).await;
      assert_eq!((adopted.identity, adopted.ended), (None, None));
      let end = s.until("its end", |c| c.phase == Phase::Idle).await;
      assert_eq!((end.identity, end.ended), (None, None));
      let notices = s.notices();
      assert_eq!(notices.len(), 1, "{notices:?}");
      assert!(matches!(notices[0], Notice::Ended(DisconnectReason::Failed { .. })));
      s.finish().await;
    },
  );
}

const FORGET_SCRIPT: &str = r#"[{"sleepMs":100},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":["https://idp.example.com"]}}]
[{"stderr":"Gdk-Message: 10:00:00.000: Error 71 (Protocol error) dispatching to Wayland display."},{"exit":1}]
[{"sleepMs":100},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":["https://idp.example.com"]}}]
"#;

/// Forget sign-in is done by the launch that starts: a launch that crashes hands the origins to the
/// relaunch, and the identity forgets them only after that.
#[test]
fn s12c_forget_survives_a_crashed_launch() {
  isolated_with(
    "s12c_forget_survives_a_crashed_launch",
    Setup {
      sso_script: Some(FORGET_SCRIPT),
      ..Setup::default()
    },
    || async {
      let saml = saml_prompt;
      let scenario = [
        expect("Probe"),
        saml("saml-request-SENTINEL"),
        expect("ConnectAuth"),
        reply(json!(1), 0),
        emit(1, connected_state(session_info(), "interactive")),
        user_disconnect(1),
        expect("Probe"),
        saml("saml-request-SENTINEL"),
        expect("Probe"),
        saml("saml-request-SENTINEL-2"),
        expect("ConnectAuth"),
        reply(json!(2), 0),
        emit(2, connected_state(session_info(), "interactive")),
        user_disconnect(2),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(identity(AuthMethod::Saml)).await;
      s.connect_and_wait().await;
      s.stored_until("the sign-in origin", |i| i.sso_origins == ["https://idp.example.com"])
        .await;
      s.disconnect_and_wait().await;
      s.core.forget_sign_in(NAME).await.unwrap().unwrap();
      assert!(s.stored().await.sso_forget_pending);
      s.connect_and_wait().await;
      let launches = sso_starts();
      assert_eq!(launches.len(), 3);
      for launch in &launches[1..] {
        let SsoRecord::Start {
          request: Some(request), ..
        } = launch
        else {
          panic!("{launch:?}")
        };
        assert_eq!(
          request["forgetOrigins"],
          json!(["https://idp.example.com"]),
          "{request}"
        );
      }
      s.stored_until("the origins forgotten and recorded again", |i| {
        !i.sso_forget_pending && i.sso_origins == ["https://idp.example.com"]
      })
      .await;
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

const COOKIE: &str = r#"{"name":"idp_session","value":"session-SENTINEL","domain":"idp.example.com","path":"/","secure":true,"httpOnly":true,"sameSite":"none"}"#;

/// A launch of the sign-in window that is open for a while, then signs in and leaves [`COOKIE`].
fn signed_in_after(ms: u64) -> String {
  format!(
    r#"[{{"sleepMs":{ms}}},{{"result":{{"result":"success","data":{{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"}},"origins":["https://idp.example.com"],"sessionCookies":[{COOKIE}]}}}}]"#
  )
}

/// How many session cookies each launch of the sign-in window got.
fn cookies_handed_over() -> Vec<usize> {
  sso_starts()
    .iter()
    .map(|launch| match launch {
      SsoRecord::Start {
        request: Some(request), ..
      } => request
        .get("sessionCookies")
        .and_then(|cookies| cookies.as_array())
        .map_or(0, Vec::len),
      other => panic!("{other:?}"),
    })
    .collect()
}

/// Disconnect and connect again needs no new sign-in: the identity provider's session cookies go to the next sign-in
/// of the same identity, and only from memory. Forget sign-in and a rejected sign-in end that.
#[test]
fn s12h_session_cookies_reach_the_next_sign_in() {
  let signed_in = signed_in_after(0);
  let rejected = r#"[{"result":{"result":"rejected","status":"-1","origins":["https://idp.example.com"]}}]"#;
  let script = [&signed_in, &signed_in, &signed_in, &signed_in, rejected, &signed_in].join("\n") + "\n";
  isolated_with(
    "s12h_session_cookies_reach_the_next_sign_in",
    Setup {
      sso_script: Some(&script),
      ..Setup::default()
    },
    || async {
      let sign_in = || [expect("Probe"), saml_prompt("saml-request-SENTINEL")];
      let connected = |n: u64| {
        [
          expect("ConnectAuth"),
          reply(json!(n), 0),
          emit(n, connected_state(session_info(), "interactive")),
          user_disconnect(n),
        ]
      };
      let mut scenario = Vec::new();
      for n in 1..=4 {
        scenario.extend(sign_in());
        scenario.extend(connected(n));
      }
      scenario.extend(sign_in());
      scenario.extend(sign_in());
      scenario.extend(connected(5));
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(identity(AuthMethod::Saml)).await;
      for run in 1..=4 {
        if run == 3 {
          s.core.forget_sign_in(NAME).await.unwrap().unwrap();
        }
        s.connect_and_wait().await;
        s.disconnect_and_wait().await;
      }
      s.core.connect(NAME);
      s.ended(
        "ended = samlRejected",
        failed(FailureKind::SamlRejected { status: "-1".into() }),
      )
      .await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;

      let cookie: serde_json::Value = serde_json::from_str(COOKIE).unwrap();
      let handed_over: Vec<_> = sso_starts()
        .iter()
        .map(|launch| match launch {
          SsoRecord::Start {
            request: Some(request), ..
          } => request.get("sessionCookies").cloned().unwrap_or(json!([])),
          other => panic!("{other:?}"),
        })
        .collect();
      let (none, kept) = (json!([]), json!([cookie]));
      assert_eq!(
        handed_over,
        [&none, &kept, &none, &kept, &kept, &none].map(Clone::clone),
        "first, again, after forget sign-in, again, rejected, after the rejection"
      );
      s.finish().await;
    },
  );
}

/// An edit that signs in as before, also under a new name, keeps the session of the identity provider. One for
/// another user does not.
#[test]
fn an_edit_keeps_the_session_cookies_while_the_sign_in_stays_the_same() {
  let signed_in = signed_in_after(0);
  let script = [signed_in.as_str(); 3].join("\n") + "\n";
  isolated_with(
    "an_edit_keeps_the_session_cookies_while_the_sign_in_stays_the_same",
    Setup {
      sso_script: Some(&script),
      ..Setup::default()
    },
    || async {
      let mut scenario = Vec::new();
      for n in 1..=3 {
        scenario.extend([
          expect("Probe"),
          saml_prompt("saml-request-SENTINEL"),
          expect("ConnectAuth"),
          reply(json!(n), 0),
          emit(n, connected_state(session_info(), "interactive")),
          user_disconnect(n),
        ]);
      }
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let first = identity(AuthMethod::Saml);
      s.save(first.clone()).await;
      let renamed = Identity {
        name: "Renamed".into(),
        hip: !first.hip,
        ..first.clone()
      };
      let another_user = Identity {
        username: "bob".into(),
        ..renamed.clone()
      };
      let edits = [
        None,
        Some((first.name.clone(), renamed)),
        Some(("Renamed".into(), another_user)),
      ];
      for edit in edits {
        let mut name = first.name.clone();
        if let Some((before, after)) = edit {
          name.clone_from(&after.name);
          s.core.save_identity(Some(before), after).await.unwrap().unwrap();
        }
        s.core.connect(&name);
        s.connected().await;
        s.disconnect_and_wait().await;
      }
      assert_eq!(
        cookies_handed_over(),
        [0, 1, 0],
        "first, after a harmless edit, for another user"
      );
      s.finish().await;
    },
  );
}

/// The identity is edited while its sign-in window is open. What the sign-in brings, the session and the origins that
/// "Forget sign-in" needs, stays with an identity that signs in as before, also under a new name, and with no other.
#[test]
fn an_edit_during_a_sign_in_keeps_its_cookies_only_for_the_same_sign_in() {
  let script = [1_500, 1_500, 1_500, 0].map(signed_in_after).join("\n") + "\n";
  isolated_with(
    "an_edit_during_a_sign_in_keeps_its_cookies_only_for_the_same_sign_in",
    Setup {
      sso_script: Some(&script),
      ..Setup::default()
    },
    || async {
      let mut scenario = Vec::new();
      for n in 1..=4 {
        scenario.extend([
          expect("Probe"),
          saml_prompt("saml-request-SENTINEL"),
          expect("ConnectAuth"),
          reply(json!(n), 0),
          emit(n, connected_state(session_info(), "interactive")),
          user_disconnect(n),
        ]);
      }
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let first = identity(AuthMethod::Saml);
      s.save(first.clone()).await;
      let elsewhere = Identity {
        portal: "other.example.com".into(),
        ..first.clone()
      };
      let renamed = Identity {
        name: "Renamed".into(),
        hip: !first.hip,
        ..elsewhere.clone()
      };
      let edits = [
        (NAME, elsewhere.clone()),
        (NAME, renamed.clone()),
        (
          "Renamed",
          Identity {
            hip: first.hip,
            portal: first.portal.clone(),
            ..renamed
          },
        ),
      ];
      for (launch, (name, edited)) in edits.into_iter().enumerate() {
        s.core.connect(name);
        until_sso("the sign-in window", |records| {
          let starts = records.iter().filter(|r| matches!(r, SsoRecord::Start { .. }));
          starts.count() > launch
        })
        .await;
        let after = edited.name.clone();
        s.core.save_identity(Some(name.into()), edited).await.unwrap().unwrap();
        assert_eq!(s.conn.borrow().step, Some(Step::SigningIn), "the window is still open");
        s.connected().await;
        let stored = s.core.identity(&after).await.unwrap().unwrap();
        let origins: &[&str] = if launch == 0 { &[] } else { &["https://idp.example.com"] };
        assert_eq!(stored.sso_origins, origins, "launch {launch}");
        s.disconnect_and_wait().await;
      }
      s.core.connect("Renamed");
      s.connected().await;
      s.disconnect_and_wait().await;
      assert_eq!(
        cookies_handed_over(),
        [0, 0, 1, 0],
        "first, after another portal, after a new name, after another portal again"
      );
      s.finish().await;
    },
  );
}

/// What WebKit's web process writes when its DMA-BUF renderer gets no GBM buffer: the window stays blank.
#[cfg(unix)]
const GBM_LINE: &str = "(WebKitWebProcess:42): Failed to create GBM buffer of size 280x404: Invalid argument";
#[cfg(unix)]
const SIGNED_IN: &str = r#"[{"sleepMs":100},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":["https://idp.example.com"]}}]"#;

/// A script whose first launch prints the GBM line, then ends with `then`; later launches sign in.
#[cfg(unix)]
fn gbm_then(then: &str) -> String {
  format!("[{{\"stderr\":\"{GBM_LINE}\"}},{then}]\n{SIGNED_IN}\n")
}

/// Two probes, the second for the relaunch, then the connection and its disconnect.
#[cfg(unix)]
fn recovered_scenario() -> String {
  [
    expect("Probe"),
    saml_prompt("saml-request-SENTINEL"),
    expect("Probe"),
    saml_prompt("saml-request-SENTINEL-2"),
    expect("ConnectAuth"),
    reply(json!(1), 0),
    emit(1, connected_state(session_info(), "interactive")),
    user_disconnect(1),
  ]
  .join("\n")
}

/// Two launches: the first with the default graphics, the relaunch with `var`, as attempt 2 with the SAML
/// request of the second probe.
#[cfg(unix)]
fn assert_relaunched_with(var: &str) {
  let launches = sso_starts();
  assert_eq!(launches.len(), 2, "{launches:?}");
  let SsoRecord::Start { env: first, .. } = &launches[0] else {
    unreachable!()
  };
  assert!(first.is_empty(), "the first launch had render settings: {first:?}");
  let SsoRecord::Start {
    request: Some(request),
    env,
    ..
  } = &launches[1]
  else {
    panic!("{launches:?}")
  };
  assert_eq!(request["attempt"], 2);
  assert_eq!(
    request["samlRequest"],
    "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL-2"
  );
  assert_eq!(env.get(var).map(String::as_str), Some("1"), "{env:?}");
  assert_eq!(env.len(), 1, "{env:?}");
}

/// Design 2.5: a helper that dies after WebKit's GBM failure is relaunched once with shared-memory
/// rendering, which is kept after the sign-in.
#[cfg(unix)]
#[test]
fn s12d_gbm_failure_then_a_crash() {
  let script = gbm_then(r#"{"exit":134}"#);
  isolated_with(
    "s12d_gbm_failure_then_a_crash",
    Setup {
      sso_script: Some(&script),
      ..Setup::default()
    },
    || async {
      let mut s = Session::start_text(&recovered_scenario()).await;
      s.save(identity(AuthMethod::Saml)).await;
      s.connect_and_wait().await;
      assert_relaunched_with("WEBKIT_DMABUF_RENDERER_FORCE_SHM");
      assert_eq!(s.core.app().borrow().config.sso_graphics, SsoGraphics::ForceShm);
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

/// The GBM line alone starts the recovery: the blank window that would stay open is closed by GP Client,
/// through the helper's stdin.
#[cfg(unix)]
#[test]
fn s12e_gbm_failure_in_a_window_left_open() {
  let script = gbm_then(r#"{"hang":true}"#);
  isolated_with(
    "s12e_gbm_failure_in_a_window_left_open",
    Setup {
      sso_script: Some(&script),
      ..Setup::default()
    },
    || async {
      let mut s = Session::start_text(&recovered_scenario()).await;
      s.save(identity(AuthMethod::Saml)).await;
      s.connect_and_wait().await;
      assert_relaunched_with("WEBKIT_DMABUF_RENDERER_FORCE_SHM");
      let records = fake_sso::read_records(sso_record()).unwrap();
      assert!(records.contains(&SsoRecord::Eof { launch: 0 }), "{records:?}");
      assert_eq!(s.core.app().borrow().config.sso_graphics, SsoGraphics::ForceShm);
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

/// A blank window the user closes is relaunched once with shared-memory rendering. Closing the relaunch
/// as well ends the attempt as cancelled, with no third launch, and the setting stays as it was, since
/// no sign-in showed that it works.
#[cfg(unix)]
#[test]
fn s12f_gbm_failure_then_the_window_closed() {
  let closed = format!("[{{\"stderr\":\"{GBM_LINE}\"}},{{\"result\":{{\"result\":\"cancelled\"}}}}]\n");
  isolated_with(
    "s12f_gbm_failure_then_the_window_closed",
    Setup {
      sso_script: Some(&closed),
      ..Setup::default()
    },
    || async {
      let scenario = [
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL"),
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL-2"),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(identity(AuthMethod::Saml)).await;
      s.core.connect(NAME);
      s.ended_by_user().await;
      assert_relaunched_with("WEBKIT_DMABUF_RENDERER_FORCE_SHM");
      assert_eq!(s.core.app().borrow().config.sso_graphics, SsoGraphics::Default);
      s.finish().await;
    },
  );
}

/// Without a render failure on stderr the graphics stay the default. A crash and a lost web process open the window
/// once more, with a fresh SAML request; a second crash ends the attempt, and a closed window ends it at once.
#[test]
fn s12g_a_crash_opens_the_window_once_more() {
  const SCRIPT: &str = r#"[{"stderr":"Gtk-WARNING: unrelated"},{"result":{"result":"cancelled"}}]
[{"stderr":"Gtk-WARNING: unrelated"},{"exit":134}]
[{"stderr":"Gtk-WARNING: unrelated"},{"exit":134}]
[{"stderr":"Gtk-WARNING: unrelated"},{"result":{"result":"failed","failure":{"kind":{"code":"signInCrashed"},"detail":"the web process ended"}}}]
[{"result":{"result":"cancelled"}}]
"#;
  isolated_with(
    "s12g_a_crash_opens_the_window_once_more",
    Setup {
      sso_script: Some(SCRIPT),
      ..Setup::default()
    },
    || async {
      let probe = [expect("Probe"), saml_prompt("saml-request-SENTINEL")].join("\n");
      let mut s = Session::start_text(&[probe.as_str(); 5].join("\n")).await;
      s.save(identity(AuthMethod::Saml)).await;
      s.core.connect(NAME);
      s.ended_by_user().await;
      assert_eq!(sso_starts().len(), 1, "a closed window is not a crash");
      s.core.connect(NAME);
      s.ended("ended = signInCrashed", failed(FailureKind::SignInCrashed))
        .await;
      assert_eq!(sso_starts().len(), 3, "one relaunch");
      assert!(
        !s.core.app().borrow().system.updated_while_running,
        "nothing was updated here"
      );
      s.core.connect(NAME);
      s.ended_by_user().await;
      let launches = sso_starts();
      assert_eq!(launches.len(), 5, "{launches:?}");
      for (launch, attempt) in launches.iter().zip([1, 1, 2, 1, 2]) {
        let SsoRecord::Start {
          request: Some(request),
          env,
          ..
        } = launch
        else {
          panic!("{launch:?}")
        };
        assert_eq!(request["attempt"], attempt);
        assert!(env.is_empty(), "{env:?}");
      }
      assert_eq!(s.core.app().borrow().config.sso_graphics, SsoGraphics::Default);
      s.finish().await;
    },
  );
}
