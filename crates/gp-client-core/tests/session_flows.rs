//! Design 7.4 scenarios 1 to 10, 21 and 22, the tunnel engine option, the proxy, R21 and `vpnc_script_rejected`:
//! sign-in flows from connect to disconnect against gp-mock-service and gp-fake-sso.

#[path = "session_harness.rs"]
mod harness;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use gp_client_core::Zeroizing;
use gp_client_core::identity::Identity;
use gp_client_core::identity::{
  AUTH_VIEW_BROWSER, AuthMethod, EngineSetting, GatewayModeSetting, LastCert, RekeySetting,
};
use gp_client_core::protocol::features::{PROXY, TUNNEL_ENGINE};
use gp_client_core::protocol::{
  DisconnectReason, Extension, FailureKind, FileField, IpPreference, Secret, SignInUse, TunnelEngine,
};
#[cfg(unix)]
use gp_client_core::session::snapshot::AppSnapshot;
use gp_client_core::session::snapshot::{
  Challenge, ConnSnapshot, CoreEvent, GatewaySignInPrompt, HandlerStatus, Latency, Phase, Step,
};
use gp_client_core::session::{ChallengeAnswer, Notice, ProbeForm, ProbeOutcome, ProxyRefusal};
use gp_client_core::single_instance::{self, Instance};
use gp_mock_service::fake_sso::SsoRecord;
use gp_mock_service::{Blackhole, Event};
use gp_sso::proxy::{ProxyError, ProxyKind};
use harness::{
  KEY_FILE, KEY_FILE_B64, NAME, PORTAL, PROXY_PASSWORD, PROXY_USER, Session, Setup, WAIT, connected_state, dir, emit,
  expect, http, identity, isolated, isolated_with, password_connect, password_prompt, reply, saml_prompt, session_info,
  sso_starts, user_disconnect,
};
#[cfg(unix)]
use harness::{applications, config_home, desktop_id};
use serde_json::{Value, json};
use tokio::sync::broadcast;

fn request(start: &SsoRecord) -> &Value {
  match start {
    SsoRecord::Start {
      request: Some(request),
      request_error: None,
      ..
    } => request,
    other => panic!("not a valid helper launch: {other:?}"),
  }
}

fn failed(kind: FailureKind) -> impl Fn(&DisconnectReason) -> bool {
  move |reason| matches!(reason, DisconnectReason::Failed { failure } if failure.kind == kind)
}

fn no_ended_notice(s: &Session) {
  let ended: Vec<Notice> = s
    .notices()
    .into_iter()
    .filter(|n| matches!(n, Notice::Ended(_)))
    .collect();
  assert!(ended.is_empty(), "a user disconnect notified: {ended:?}");
}

#[test]
fn s01_portal_saml_helper() {
  isolated("s01_portal_saml_helper", Some("success.jsonl"), || async {
    let mut s = Session::start("01-portal-saml-helper.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;
    let connected = s.connect_and_wait().await;
    assert_eq!(connected.connected.as_ref().unwrap().gateway.name, "EU-West");
    assert_eq!(connected.identity.as_deref(), Some(NAME));
    let starts = sso_starts();
    assert_eq!(starts.len(), 1);
    let launch = request(&starts[0]);
    assert_eq!(launch["server"], "https://vpn.example.com");
    assert_eq!(launch["gateway"], false);
    assert_eq!(launch["attempt"], 1);
    assert_eq!(launch["lang"], "en");
    assert_eq!(
      launch["samlRequest"],
      "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL"
    );
    let agent = launch["userAgent"]["prefix"].as_str().unwrap();
    if cfg!(windows) {
      assert!(
        agent.starts_with("PAN GlobalProtect/6.3.3-650 (Microsoft Windows "),
        "{agent}"
      );
    } else {
      assert_eq!(agent, "PAN GlobalProtect/6.3.3-619 (Linux)");
    }
    assert!(
      s.seen()
        .iter()
        .any(|c| c.phase == Phase::Preparing && c.step == Some(Step::SigningIn))
    );
    s.notice(
      "connected",
      |n| matches!(n, Notice::Connected { portal } if portal == PORTAL),
    )
    .await;
    s.stored_until("the sign-in origin", |i| i.sso_origins == ["https://idp.example.com"])
      .await;
    assert_eq!(s.core.app().borrow().system.sso_helper_exit, Some(0));
    s.disconnect_and_wait().await;
    no_ended_notice(&s);
    s.finish().await;
  });
}

#[test]
fn s02_portal_saml_browser() {
  isolated("s02_portal_saml_browser", None, || async {
    let mut s = Session::start("02-portal-saml-browser.jsonl", &[]).await;
    let mut browser = identity(AuthMethod::Saml);
    browser.auth_view = AUTH_VIEW_BROWSER.into();
    s.save(browser).await;
    s.core.connect(NAME);
    let url = s.open_url().await;
    assert!(url.starts_with("http://127.0.0.1:"), "{url}");
    let waiting = s
      .until("the browser wait", |c| {
        matches!(c.challenge, Some(Challenge::BrowserWait { .. }))
      })
      .await;
    assert_eq!(
      waiting.challenge,
      Some(Challenge::BrowserWait {
        paste_error: false,
        handler: HandlerStatus::Registered
      })
    );
    assert_eq!(waiting.step, Some(Step::SigningIn));
    #[cfg(unix)]
    {
      let defaults = std::fs::read_to_string(config_home().join("mimeapps.list")).unwrap();
      let entry = format!("x-scheme-handler/globalprotectcallback={}", desktop_id());
      let section = defaults.find("[Default Applications]");
      assert!(
        section.is_some_and(|at| defaults[at..].lines().any(|line| line == entry)),
        "{defaults}"
      );
    }
    let page = http(&url, "GET").await.unwrap();
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(
      page.contains("saml-request-SENTINEL") && page.contains("submit()"),
      "{page}"
    );
    let again = http(&url, "GET").await;
    assert!(
      again.as_ref().map_or(true, |r| r.starts_with("HTTP/1.1 403")),
      "served twice: {again:?}"
    );
    s.answer(ChallengeAnswer::PastedCallback(
      "https://example.com/not-a-callback".into(),
    ));
    s.until("the paste error", |c| {
      matches!(c.challenge, Some(Challenge::BrowserWait { paste_error: true, .. }))
    })
    .await;
    s.answer(ChallengeAnswer::PastedCallback(
      "globalprotectcallback:un=alice&prelogin-cookie=cookie-ABCDEF".into(),
    ));
    s.connected().await;
    assert!(sso_starts().is_empty(), "the helper ran for a browser sign-in");
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

fn browser_wait(c: &ConnSnapshot) -> bool {
  matches!(c.challenge, Some(Challenge::BrowserWait { .. }))
}

/// Scenario 2's `cb:` path (2.8 step 5, R14): a `globalprotectcallback:` start forwarded through the
/// single-instance socket reaches the waiting sign-in, and its reply byte says whether it was taken.
/// Runs in a network namespace of its own, where no other GP Client holds the socket. Windows has none, so
/// the pipe there has a name of the test's own.
#[test]
fn s02b_callback_through_the_single_instance() {
  isolated_with(
    "s02b_callback_through_the_single_instance",
    Setup {
      private_net: true,
      ..Setup::default()
    },
    || async {
      let mut s = Session::start("02-portal-saml-browser.jsonl", &[]).await;
      let mut browser = identity(AuthMethod::Saml);
      browser.auth_view = AUTH_VIEW_BROWSER.into();
      s.save(browser).await;
      #[cfg(unix)]
      let start = single_instance::acquire;
      #[cfg(windows)]
      let start = |args: Vec<String>| single_instance::acquire_as(&format!("{}.start", harness::pipe_name()), args);
      let Instance::Primary(listener) = start(vec!["gp-client".to_owned()]) else {
        panic!("the namespace had a GP Client already");
      };
      let reveals = Arc::new(AtomicUsize::new(0));
      single_instance::serve(listener, &s.core, {
        let reveals = Arc::clone(&reveals);
        move || {
          reveals.fetch_add(1, Ordering::SeqCst);
        }
      });
      let forward = |url: &str| {
        let args = vec!["gp-client".to_owned(), url.to_owned()];
        async move {
          match tokio::task::spawn_blocking(move || start(args)).await.unwrap() {
            Instance::Forwarded { accepted } => accepted,
            _ => panic!("the callback start did not forward"),
          }
        }
      };
      let valid = "globalprotectcallback:un=alice&prelogin-cookie=cookie-ABCDEF";
      assert!(!forward(valid).await, "a callback nobody waits for was taken");

      s.core.connect(NAME);
      s.open_url().await;
      s.until("the browser wait", browser_wait).await;
      assert!(!forward("globalprotectcallback:no-sign-in-data").await);
      let deadline = tokio::time::Instant::now() + WAIT;
      loop {
        match tokio::time::timeout_at(deadline, s.events.recv()).await {
          Ok(Ok(CoreEvent::CallbackRejected)) => break,
          Ok(Ok(_) | Err(broadcast::error::RecvError::Lagged(_))) => {}
          _ => panic!("no CallbackRejected in time"),
        }
      }
      assert!(browser_wait(&s.conn.borrow()), "an invalid callback ended the wait");

      assert!(forward(valid).await, "the waiting sign-in refused its callback");
      s.connected().await;
      assert_eq!(reveals.load(Ordering::SeqCst), 3);
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

#[cfg(unix)]
fn handler_shown(c: &ConnSnapshot) -> Option<HandlerStatus> {
  match &c.challenge {
    Some(Challenge::BrowserWait { handler, .. }) => Some(handler.clone()),
    _ => None,
  }
}

/// Scenario 2's other outcomes, with the real xdg-mime: a `<desktop>-mimeapps.list` naming another
/// handler is reported with its line and left as it is, and a default xdg-mime does not take, here for a
/// desktop file it cannot find, is reported against `mimeapps.list`.
#[cfg(unix)]
#[test]
fn a_link_handler_xdg_mime_does_not_take_is_reported() {
  isolated("a_link_handler_xdg_mime_does_not_take_is_reported", None, || async {
    let round = [expect("Probe"), saml_prompt("saml-request-SENTINEL")].join("\n");
    let mut s = Session::start_text(&[round.clone(), round].join("\n")).await;
    let mut browser = identity(AuthMethod::Saml);
    browser.auth_view = AUTH_VIEW_BROWSER.into();
    s.save(browser).await;
    std::fs::write(
      applications().join("other.desktop"),
      "[Desktop Entry]\nType=Application\nName=Other\nExec=gp-client %u\n",
    )
    .unwrap();
    let overrides = config_home().join("gp-test-mimeapps.list");
    let listed = "[Added Associations]\ntext/plain=other.desktop;\n\n[Default Applications]\ntext/html=other.desktop\nx-scheme-handler/globalprotectcallback=other.desktop\n";
    std::fs::write(&overrides, listed).unwrap();

    s.core.connect(NAME);
    let waiting = s.until("the browser wait", browser_wait).await;
    assert_eq!(
      handler_shown(&waiting),
      Some(HandlerStatus::Override {
        file: overrides.clone(),
        line: 6
      })
    );
    assert_eq!(
      std::fs::read_to_string(&overrides).unwrap(),
      listed,
      "the override was edited"
    );
    s.core.disconnect();
    s.ended_by_user().await;

    std::fs::remove_file(&overrides).unwrap();
    std::fs::remove_file(applications().join(desktop_id())).unwrap();
    s.core.connect(NAME);
    let waiting = s.until("the browser wait", browser_wait).await;
    assert_eq!(
      handler_shown(&waiting),
      Some(HandlerStatus::Override {
        file: config_home().join("mimeapps.list"),
        line: 0
      })
    );
    s.core.disconnect();
    s.ended_by_user().await;
    s.finish().await;
  });
}

#[test]
fn s03_password_portal() {
  isolated("s03_password_portal", None, || async {
    let mut s = Session::start("03-password-portal.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    let connected = s.connect_and_wait().await;
    assert_eq!(connected.connected.as_ref().unwrap().sign_in, SignInUse::Interactive);
    let steps: Vec<Step> = s.seen().into_iter().filter_map(|c| c.step).collect();
    assert!(steps.contains(&Step::BringingUpTunnel), "{steps:?}");
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
#[cfg_attr(
  windows,
  ignore = "the request has no kind for a certificate of Windows yet, see `session_card.rs`"
)]
fn s04_smart_card() {
  isolated("s04_smart_card", Some("success.jsonl"), || async {
    let mut card = identity(AuthMethod::SmartCard);
    card.cert_manufacturer = "piv_II".into();
    card.cert_id = "01".into();
    card.pin = Secret::new("S3cr3t-PIN-4711");
    let uri = card.cert_uri().unwrap();
    let typed = "S3cr3t-PIN-4711";
    let vars = [("CERT_URI", uri.clone()), ("WRONG_PIN", typed.to_owned())];
    let mut s = Session::start("04-smart-card.jsonl", &vars).await;
    s.save(card.clone()).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;

    card.ask_pin = true;
    card.ask_cert = true;
    s.save(card).await;
    let pin_prompt =
      |c: &gp_client_core::session::snapshot::ConnSnapshot| matches!(c.challenge, Some(Challenge::Pin { .. }));
    s.core.connect(NAME);
    let prompt = s.until("the PIN prompt", pin_prompt).await;
    assert_eq!(prompt.phase, Phase::Preparing);
    let Some(Challenge::Pin {
      card: label, preselect, ..
    }) = prompt.challenge
    else {
      unreachable!()
    };
    assert_eq!(label, "piv_II");
    assert_eq!(preselect.as_deref(), Some(uri.as_str()));
    s.answer(ChallengeAnswer::Pin {
      pin: Zeroizing::new(typed.into()),
      cert_uri: String::new(),
    });
    s.ended("pinIncorrect", failed(FailureKind::PinIncorrect)).await;
    s.notice(
      "pinIncorrect",
      |n| matches!(n, Notice::Ended(DisconnectReason::Failed { failure }) if failure.kind == FailureKind::PinIncorrect),
    )
    .await;
    s.stored_until("last_cert", |i| {
      i.last_cert
        == Some(LastCert {
          id: "01".into(),
          manufacturer: "piv_II".into(),
        })
    })
    .await;

    s.core.connect(NAME);
    s.until("the PIN prompt", pin_prompt).await;
    s.answer(ChallengeAnswer::Pin {
      pin: Zeroizing::new("1234".into()),
      cert_uri: uri.clone(),
    });
    s.ended("pinLocked", failed(FailureKind::PinLocked)).await;

    s.core.connect(NAME);
    s.until("the PIN prompt", pin_prompt).await;
    s.answer(ChallengeAnswer::Cancel);
    s.ended_by_user().await;
    s.finish().await;
  });
}

#[test]
fn s05a_cert_file() {
  isolated("s05a_cert_file", None, || async {
    let cert = dir().join("cert.pem");
    let key = dir().join("key.pem");
    std::fs::write(&cert, "gp-mock-service test certificate\n").unwrap();
    std::fs::write(&key, KEY_FILE).unwrap();
    let mut s = Session::start("05a-cert-file.jsonl", &[("KEY_B64", KEY_FILE_B64.to_owned())]).await;
    let mut files = identity(AuthMethod::CertFile);
    files.cert_file = cert.display().to_string();
    files.key_file = key.display().to_string();
    files.key_password = Secret::new("hunter2-pw");
    s.save(files).await;
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s05b_cert_file_unreadable() {
  isolated("s05b_cert_file_unreadable", None, || async {
    let mut s = Session::start("05b-cert-file-unreadable.jsonl", &[]).await;
    let mut files = identity(AuthMethod::CertFile);
    files.cert_file = dir().join("missing.pem").display().to_string();
    s.save(files).await;
    s.core.connect(NAME);
    s.ended(
      "fileUnreadable",
      failed(FailureKind::FileUnreadable {
        field: FileField::Certificate,
      }),
    )
    .await;
    assert!(s.calls("Probe").is_empty() && s.calls("ConnectAuth").is_empty());
    s.finish().await;
  });
}

#[test]
fn s06_mfa() {
  isolated("s06_mfa", None, || async {
    let mut s = Session::start("06-mfa.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    let mfa = |id: u64| move |c: &gp_client_core::session::snapshot::ConnSnapshot| matches!(&c.challenge, Some(Challenge::Mfa { prompt_id, .. }) if *prompt_id == id);
    let first = s.until("MFA prompt 1", mfa(1)).await;
    assert_eq!(
      first.challenge,
      Some(Challenge::Mfa {
        prompt_id: 1,
        message: "Enter the code from your authenticator app".into()
      })
    );
    for (prompt_id, response) in [(1, "123456"), (2, "654321"), (3, "111111"), (4, "")] {
      s.until(&format!("MFA prompt {prompt_id}"), mfa(prompt_id)).await;
      s.answer(ChallengeAnswer::Mfa {
        prompt_id,
        response: Zeroizing::new(response.into()),
      });
    }
    s.connected().await;
    assert!(
      s.seen().iter().all(|c| c.ended.is_none() || c.seq == 0),
      "the stale answer ended the attempt"
    );
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s07_gateway_select() {
  isolated("s07_gateway_select", None, || async {
    let gw1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hole = Blackhole::bind().await.unwrap();
    let (a1, a2, a3) = (
      gw1.local_addr().unwrap().to_string(),
      gw2.local_addr().unwrap().to_string(),
      hole.address().to_string(),
    );
    let vars = [("GW1", a1.clone()), ("GW2", a2.clone()), ("GW3", a3.clone())];
    let mut s = Session::start("07-gateway-select.jsonl", &vars).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    let picker = s
      .until("all latencies", |c| match &c.challenge {
        Some(Challenge::Gateway { gateways, .. }) => {
          gateways.len() == 3
            && matches!(gateways[0].latency, Latency::Millis(_))
            && matches!(gateways[1].latency, Latency::Millis(_))
            && gateways[2].latency == Latency::Unreachable
        }
        _ => false,
      })
      .await;
    let Some(Challenge::Gateway {
      prompt_id, preferred, ..
    }) = picker.challenge
    else {
      unreachable!()
    };
    assert_eq!((prompt_id, preferred.as_str()), (1, a1.as_str()));
    let filled_first = s.seen().iter().any(|c| match &c.challenge {
      Some(Challenge::Gateway { gateways, .. }) => {
        matches!(gateways[0].latency, Latency::Millis(_)) && gateways[2].latency == Latency::Pending
      }
      _ => false,
    });
    assert!(filled_first, "the rows did not fill as the pings answered");
    s.answer(ChallengeAnswer::Gateway {
      prompt_id: 1,
      address: a2.clone(),
      always: true,
    });
    s.connected().await;
    s.disconnect_and_wait().await;
    let stored = s
      .stored_until("gateway_fixed", |i| {
        i.gateway_fixed
          .as_ref()
          .is_some_and(|g| g.address == a2 && g.name == "US-East")
      })
      .await;
    assert_eq!(stored.gateway_mode(), GatewayModeSetting::Fixed);
    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    s.finish().await;
    drop((gw1, gw2, hole));
  });
}

#[test]
fn s08_auto_gateway() {
  isolated("s08_auto_gateway", None, || async {
    let mut s = Session::start("08-auto-gateway.jsonl", &[]).await;
    let mut auto = identity(AuthMethod::Password);
    auto.set_gateway_mode(GatewayModeSetting::Auto);
    s.save(auto).await;
    let connected = s.connect_and_wait().await;
    let info = connected.connected.unwrap();
    assert_eq!(info.gateway.name, "AP-South");
    assert_eq!(info.skipped.len(), 2);
    let tried = s
      .seen()
      .into_iter()
      .any(|c| matches!(c.step, Some(Step::TryingGateway { ref name, index: 3, total: 3 }) if name == "AP-South"));
    assert!(tried, "no trying-gateway step seen");
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s09a_auth_required_saml() {
  isolated("s09a_auth_required_saml", Some("success.jsonl"), || async {
    let mut s = Session::start("09a-auth-required-saml.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;
    s.connect_and_wait().await;
    let starts = sso_starts();
    assert_eq!(starts.len(), 2, "one launch for the portal and one for the gateway");
    let gateway = request(&starts[1]);
    assert_eq!(gateway["gateway"], true);
    assert_eq!(gateway["server"], "https://gw1.example.com");
    assert_eq!(
      gateway["samlRequest"],
      "https://idp.example.com/sso?SAMLRequest=gateway-saml-request-SENTINEL"
    );
    assert!(s.seen().iter().any(|c| matches!(
      &c.challenge,
      Some(Challenge::GatewaySignIn {
        prompt_id: 1,
        prompt: GatewaySignInPrompt::Saml,
        ..
      })
    )));
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s09b_auth_required_password() {
  isolated("s09b_auth_required_password", None, || async {
    let mut s = Session::start("09b-auth-required-password.jsonl", &[]).await;
    s.save(identity(AuthMethod::Password)).await;
    s.core.connect(NAME);
    let card = s
      .until("the gateway password card", |c| {
        matches!(&c.challenge, Some(Challenge::GatewaySignIn { prompt_id: 2, .. }))
      })
      .await;
    assert_eq!(
      card.challenge,
      Some(Challenge::GatewaySignIn {
        prompt_id: 2,
        gateway: gp_client_core::protocol::Gateway {
          name: "EU-West".into(),
          address: "gw1.example.com".into()
        },
        prompt: GatewaySignInPrompt::Password {
          username_label: "Gateway user".into(),
          password_label: "Gateway password".into(),
          rejected: true
        }
      })
    );
    let asked_first = s
      .seen()
      .iter()
      .any(|c| matches!(&c.challenge, Some(Challenge::GatewaySignIn { prompt_id: 1, .. })));
    assert!(!asked_first, "the stored password was not sent first");
    s.answer(ChallengeAnswer::GatewayPassword {
      prompt_id: 2,
      username: "alice".into(),
      password: Zeroizing::new("gateway-pw-3141".into()),
    });
    s.connected().await;
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

#[test]
fn s09c_prompt_details_stale() {
  isolated("s09c_prompt_details_stale", Some("success.jsonl"), || async {
    let mut s = Session::start("09c-prompt-details-stale.jsonl", &[]).await;
    s.save(identity(AuthMethod::Saml)).await;
    s.connect_and_wait().await;
    assert_eq!(sso_starts().len(), 2);
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// Scenario 10 and R21: a rejected saved sign-in is cleared and replaced by one interactive sign-in.
#[test]
fn s10_remember_sign_in() {
  isolated("s10_remember_sign_in", Some("success.jsonl"), || async {
    let mut s = Session::start("10-remember-sign-in.jsonl", &[]).await;
    let mut remember = identity(AuthMethod::Saml);
    remember.remember_sign_in = true;
    s.save(remember).await;

    s.connect_and_wait().await;
    let issued = s.stored_until("a saved sign-in", |i| i.saved_sign_in.is_some()).await;
    let saved = issued.saved_sign_in.unwrap();
    assert_eq!(saved.host_id, "host-id-0001");
    assert_eq!(saved.user_auth_cookie.expose(), "cookie-ABCDEF");
    assert_eq!(saved.last_gateway.name, "EU-West");
    s.disconnect_and_wait().await;

    let reused = s.connect_and_wait().await;
    assert_eq!(reused.connected.unwrap().sign_in, SignInUse::Saved);
    assert!(s.seen().iter().any(|c| c.step == Some(Step::UsingSavedSignIn)));
    s.disconnect_and_wait().await;
    assert_eq!(sso_starts().len(), 1, "a saved sign-in launched the helper");

    s.connect_and_wait().await;
    s.disconnect_and_wait().await;
    let rewritten = s
      .stored_until("the rewritten last gateway", |i| {
        i.saved_sign_in
          .as_ref()
          .is_some_and(|x| x.last_gateway.name == "US-East")
      })
      .await;
    assert_eq!(rewritten.saved_sign_in.unwrap().last_gateway.address, "gw2.example.com");

    let notices_before = s.notices().len();
    s.core.connect(NAME);
    s.called("Probe", 2).await;
    let cleared = s.stored().await.saved_sign_in.is_none();
    assert_eq!(
      s.calls("TakeIssuedSignIn").len(),
      1,
      "the retry took its sign-in before the vault was read"
    );
    assert!(
      cleared,
      "the rejected saved sign-in stayed in the vault during the retry"
    );
    s.connected().await;
    let starts = sso_starts();
    assert_eq!(starts.len(), 2, "one interactive sign-in after the rejection");
    assert_eq!(
      request(&starts[1])["samlRequest"],
      "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL-2"
    );
    let ended: Vec<Notice> = s.notices()[notices_before..]
      .iter()
      .filter(|n| matches!(n, Notice::Ended(_)))
      .cloned()
      .collect();
    assert!(ended.is_empty(), "the rejection notified: {ended:?}");
    s.stored_until("the new saved sign-in", |i| {
      i.saved_sign_in
        .as_ref()
        .is_some_and(|x| x.last_gateway.name == "EU-West")
    })
    .await;
    s.disconnect_and_wait().await;
    assert_eq!(s.calls("Probe").len(), 2);
    s.finish().await;
  });
}

const ISSUE_THEN_HANG: &str = r#"[{"sleepMs":100},{"result":{"result":"success","data":{"username":"alice","preloginCookie":"cookie-ABCDEF","source":"callback"},"origins":["https://idp.example.com"]}}]
[{"hang":true}]
"#;

/// R21 when the interactive sign-in after a rejection never completes: the rejected sign-in stays out
/// of the vault.
#[test]
fn r21_a_rejected_sign_in_stays_forgotten_when_the_retry_is_cancelled() {
  isolated_with(
    "r21_a_rejected_sign_in_stays_forgotten_when_the_retry_is_cancelled",
    Setup {
      sso_script: Some(ISSUE_THEN_HANG),
      ..Setup::default()
    },
    || async {
      let issued = json!({"server": PORTAL, "username": "alice", "hostId": "host-id-0001",
        "lastGateway": {"name": "EU-West", "address": "gw1.example.com"},
        "userAuthCookie": "cookie-ABCDEF", "prelogonUserAuthCookie": "cookie-PRELOGON"});
      let rejected = json!({"kind": "disconnected", "reason": {"kind": "failed", "failure": {
        "kind": {"code": "savedSignInRejected"}, "detail": "gateway login refused the saved cookie", "server": "gw1.example.com"}}});
      let scenario = [
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL"),
        expect("ConnectAuth"),
        reply(json!(1), 0),
        emit(1, connected_state(session_info(), "issued")),
        expect("TakeIssuedSignIn"),
        reply(issued, 0),
        user_disconnect(1),
        expect("ConnectAuth"),
        reply(json!(2), 0),
        emit(
          2,
          json!({"kind": "authenticating", "portal": PORTAL, "step": "savedSignIn"}),
        ),
        emit(2, rejected),
        expect("Probe"),
        saml_prompt("saml-request-SENTINEL-2"),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let mut remember = identity(AuthMethod::Saml);
      remember.remember_sign_in = true;
      s.save(remember).await;
      s.connect_and_wait().await;
      s.stored_until("a saved sign-in", |i| i.saved_sign_in.is_some()).await;
      s.disconnect_and_wait().await;

      s.core.connect(NAME);
      let deadline = std::time::Instant::now() + WAIT;
      while sso_starts().len() < 2 {
        assert!(
          std::time::Instant::now() < deadline,
          "the retry never launched the helper"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
      }
      assert!(s.stored().await.saved_sign_in.is_none(), "the rejection left it stored");
      s.core.disconnect();
      s.ended_by_user().await;
      assert!(s.stored().await.saved_sign_in.is_none(), "the cancel brought it back");
      no_ended_notice(&s);
      s.finish().await;
    },
  );
}

/// 6.3 rule 7: an issued sign-in is kept only while the stored identity still remembers sign-ins for the
/// portal, user, method and certificate the attempt signed in with. An edit during the attempt that
/// changes any of them leaves it out, as the edit cleared any sign-in saved before.
#[test]
fn a_sign_in_issued_after_its_target_changed_is_not_kept() {
  isolated(
    "a_sign_in_issued_after_its_target_changed_is_not_kept",
    None,
    || async {
      type Change = fn(&mut Identity);
      let changes: [(&str, Change); 3] = [
        ("remember off", |i| i.remember_sign_in = false),
        ("key file", |i| i.key_file = "/etc/pki/gp-client/other.key".into()),
        ("method", |i| i.set_auth_method(AuthMethod::Saml)),
      ];
      let connected =
        json!({"emit": {"attempt": 1, "state": connected_state(session_info(), "issued")}, "afterMs": 1500});
      let round = [password_connect(1, 0), connected.to_string(), user_disconnect(1)].join("\n");
      let mut s = Session::start_text(&vec![round; changes.len()].join("\n")).await;
      let mut remember = identity(AuthMethod::Password);
      remember.remember_sign_in = true;
      for (round, (what, change)) in changes.into_iter().enumerate() {
        s.save(remember.clone()).await;
        s.core.connect(NAME);
        s.called("ConnectAuth", round + 1).await;
        let mut changed = remember.clone();
        change(&mut changed);
        s.save(changed).await;
        s.connected().await;
        assert!(s.calls("TakeIssuedSignIn").is_empty(), "{what}: the cookies were taken");
        assert!(s.stored().await.saved_sign_in.is_none(), "{what}");
        s.disconnect_and_wait().await;
      }
      s.finish().await;
    },
  );
}

#[cfg(unix)]
const ALLOWED: &str = "/etc/gpservice/vpnc-scripts/ok";
#[cfg(unix)]
const ALLOWED_LATER: &str = "/etc/gpservice/vpnc-scripts/new";

#[cfg(unix)]
fn with_script(name: &str, script: &str) -> Identity {
  let mut identity = identity(AuthMethod::Password);
  identity.name = name.into();
  identity.vpnc_script = script.into();
  identity
}

#[cfg(unix)]
async fn rejected_scripts(s: &Session, wanted: &[(&str, bool)]) {
  let flags = |app: &AppSnapshot| {
    let mut flags: Vec<(String, bool)> = app
      .identities
      .iter()
      .map(|i| (i.name.clone(), i.vpnc_script_rejected))
      .collect();
    flags.sort();
    flags
  };
  let mut wanted: Vec<(String, bool)> = wanted.iter().map(|(n, r)| ((*n).to_owned(), *r)).collect();
  wanted.sort();
  let mut app = s.core.app();
  let found = tokio::time::timeout(WAIT, app.wait_for(|a| flags(a) == wanted)).await;
  assert!(
    found.is_ok(),
    "the flags never became {wanted:?}: {:?}",
    flags(&s.core.app().borrow())
  );
}

/// 1.18: `vpnc_script_rejected` comes from the backend's `VpncScripts()`, read again when the identities
/// change, and follows each save. Windows has no script to reject.
#[cfg(unix)]
#[test]
fn vpnc_script_rejected_follows_the_backend_list() {
  isolated("vpnc_script_rejected_follows_the_backend_list", None, || async {
    let scenario = [
      json!({"property": "VpncScripts", "value": [ALLOWED]}).to_string(),
      expect("Probe"),
      password_prompt(),
      json!({"property": "VpncScripts", "value": [ALLOWED_LATER]}).to_string(),
    ];
    let s = Session::start_text(&scenario.join("\n")).await;
    s.save(with_script(NAME, ALLOWED)).await;
    s.save(with_script("other", "/opt/evil.sh")).await;
    rejected_scripts(&s, &[(NAME, false), ("other", true)]).await;

    let outcome = s
      .core
      .probe(ProbeForm {
        draft: identity(AuthMethod::Password),
      })
      .await
      .unwrap();
    assert!(matches!(outcome, ProbeOutcome::Password { .. }), "{outcome:?}");
    let changed = s.mock().wait_for(WAIT, |r| r.event == Event::Finished).await;
    assert!(changed.is_some(), "the backend's list did not change");
    s.save(with_script("third", "")).await;
    rejected_scripts(&s, &[(NAME, true), ("other", true), ("third", false)]).await;
    s.save(with_script("other", ALLOWED_LATER)).await;
    rejected_scripts(&s, &[(NAME, true), ("other", false), ("third", false)]).await;
    assert!(!s.calls("VpncScripts").is_empty());
    s.finish().await;
  });
}

#[test]
fn s21_hip() {
  isolated("s21_hip", None, || async {
    let mut s = Session::start("21-hip.jsonl", &[]).await;
    for hip in [true, false] {
      let mut toggled = identity(AuthMethod::Password);
      toggled.hip = hip;
      s.save(toggled).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
    }
    s.finish().await;
  });
}

/// The mock checks what each connect asks for; the snapshots carry what the backend answers.
#[test]
fn tunnel_engine_option() {
  isolated("tunnel_engine_option", None, || async {
    let mut scenario = std::fs::read_to_string(harness::scenario_path("tunnel-engine.jsonl")).unwrap();
    if cfg!(windows) {
      // Windows has no openconnect to ask for.
      scenario = scenario.replace(r#""engine":"openconnect","rekey""#, r#""engine":null,"rekey""#);
    }
    let mut s = Session::start_text(&scenario).await;
    let reason = Some("no common TLS version");
    let native = Some(TunnelEngine::Native);
    let engine = |engine: EngineSetting, policy: RekeySetting| {
      let mut chosen = identity(AuthMethod::Password);
      chosen.tunnel_engine = engine.as_str().into();
      chosen.rekey_policy = policy.as_str().into();
      chosen.rekey_minutes = 90;
      chosen
    };

    s.save(engine(EngineSetting::Native, RekeySetting::Minutes)).await;
    let connected = s.connect_and_wait().await.connected.unwrap();
    assert_eq!((connected.engine, connected.advised_engine), (native, None));
    let backend = s.core.app().borrow().system.backend.clone().unwrap();
    assert!(backend.has(TUNNEL_ENGINE) && !backend.has(PROXY));
    let report = s.core.diagnostics().await.unwrap();
    let protocol = if cfg!(windows) { "6-6" } else { "5-6" };
    let backend =
      format!("protocol {protocol}, features tunnelEngine, gate ok\nState: connected, engine native, transport esp");
    assert!(
      report.contains(&backend) && report.contains("\nTunnel options: engine native, rekey every 5400 s\n"),
      "{report}"
    );
    s.disconnect_and_wait().await;

    s.save(engine(EngineSetting::Openconnect, RekeySetting::Gateway)).await;
    let connected = s.connect_and_wait().await.connected.unwrap();
    assert_eq!(connected.engine, Some(TunnelEngine::Openconnect));
    assert_eq!(connected.advised_engine, native);
    s.disconnect_and_wait().await;

    let mut auto = engine(EngineSetting::Default, RekeySetting::Default);
    auto.set_gateway_mode(GatewayModeSetting::Auto);
    s.save(auto).await;
    let connected = s.connect_and_wait().await.connected.unwrap();
    assert_eq!(connected.skipped[0].unsupported.as_deref(), reason);
    s.disconnect_and_wait().await;

    s.save(engine(EngineSetting::Default, RekeySetting::Lifetime)).await;
    s.core.connect(NAME);
    let unsupported = |r: &DisconnectReason| matches!(r, DisconnectReason::Failed { failure } if failure.unsupported.as_deref() == reason);
    s.ended("an unsupported gateway", unsupported).await;
    s.notice(
      "an unsupported gateway",
      |n| matches!(n, Notice::Ended(ended) if unsupported(ended)),
    )
    .await;
    s.finish().await;
  });
}

fn proxied(method: AuthMethod, url: &str, username: &str, password: &str) -> Identity {
  let mut identity = identity(method);
  identity.proxy = Secret::new(url);
  identity.proxy_username = Secret::new(username);
  identity.proxy_password = Secret::new(password);
  identity
}

/// The mock checks `target.proxy` of every probe and connect.
#[test]
fn a_proxy_goes_with_the_probe_the_connect_and_the_sign_in() {
  isolated(
    "a_proxy_goes_with_the_probe_the_connect_and_the_sign_in",
    Some("success.jsonl"),
    || async {
      let gateway = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
      let address = gateway.local_addr().unwrap().to_string();
      let mut s = Session::start("proxy.jsonl", &[("GW1", address.clone())]).await;
      let http = proxied(
        AuthMethod::Password,
        " http://proxy.example.com:3128 ",
        PROXY_USER,
        PROXY_PASSWORD,
      );
      s.save(http).await;
      s.core.connect(NAME);
      let picker = s
        .until("the gateways", |c| {
          matches!(c.challenge, Some(Challenge::Gateway { .. }))
        })
        .await;
      let Some(Challenge::Gateway { gateways, .. }) = picker.challenge else {
        unreachable!()
      };
      assert!(gateways.iter().all(|row| row.latency == Latency::Unreachable));
      let pinged = tokio::time::timeout(Duration::from_millis(300), gateway.accept()).await;
      assert!(pinged.is_err(), "a ping went past the proxy");
      let report = s.core.diagnostics().await.unwrap();
      assert!(
        report.contains("features proxy, gate ok") && report.contains("\nProxy: http\n"),
        "{report}"
      );
      harness::assert_clean("the diagnostics", &report);
      s.answer(ChallengeAnswer::Gateway {
        prompt_id: 1,
        address,
        always: false,
      });
      s.connected().await;
      s.disconnect_and_wait().await;

      s.save(proxied(AuthMethod::Saml, "socks5://[::1]:1080", "", "")).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
      let wanted = json!({"url": "socks5://[::1]:1080", "username": null, "password": null});
      assert_eq!(request(sso_starts().last().unwrap())["proxy"], wanted);

      s.save(identity(AuthMethod::Password)).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;
      let seen = s.seen();
      assert!(seen.iter().all(|c| c.proxy_refused.is_none()));
      s.finish().await;
    },
  );
}

/// The feature list of the backend from now on. Over a pipe the app reads it once, so there the backend comes
/// back with it.
fn features(list: &[&str]) -> String {
  let property = json!({"property": "Features", "value": list}).to_string();
  if cfg!(windows) {
    property + "\n" + &json!({"restart": 0, "afterMs": 500}).to_string()
  } else {
    property
  }
}

/// `member`, called with a request that has these fields.
fn expect_request(member: &str, request: Value) -> String {
  json!({"expect": format!("GPService2.{member}"), "args": {"request": request}}).to_string()
}

/// Waits until the app knows the backend that offers these features.
#[cfg(windows)]
async fn offered(s: &Session, features: &[&str]) {
  let mut app = s.core.app();
  let known = app.wait_for(|a| a.system.backend.as_ref().is_some_and(|b| b.features == features));
  let known = tokio::time::timeout(WAIT, known).await.is_ok_and(|found| found.is_ok());
  assert!(known, "{:?}", s.core.app().borrow().system.backend);
}

/// A saved sign-in skips the probe, so its connect is the first call that could go past the proxy.
#[test]
fn a_saved_sign_in_never_connects_past_the_proxy() {
  isolated("a_saved_sign_in_never_connects_past_the_proxy", None, || async {
    let address = "http://proxy.example.com:3128";
    let target =
      json!({"server": PORTAL, "proxy": {"url": address, "username": PROXY_USER, "password": PROXY_PASSWORD}});
    let scenario = [
      json!({"property": "Features", "value": ["proxy"]}).to_string(),
      expect_request("Probe", json!({"target": target})),
      password_prompt(),
      expect_request("ConnectAuth", json!({"target": target, "rememberSignIn": true})),
      reply(json!(1), 0),
      emit(1, connected_state(session_info(), "issued")),
      expect("TakeIssuedSignIn"),
      reply(
        json!({"server": PORTAL, "username": "alice", "hostId": "host-id-0001",
          "lastGateway": {"name": "EU-West", "address": "gw1.example.com"}, "userAuthCookie": "cookie-ABCDEF"}),
        0,
      ),
      user_disconnect(1),
      expect_request(
        "ConnectAuth",
        json!({"target": target, "credential": {"kind": "savedSignIn", "signIn": {"hostId": "host-id-0001"}}}),
      ),
      reply(json!(2), 0),
      emit(2, connected_state(session_info(), "saved")),
      user_disconnect(2),
      features(&["tunnelEngine"]),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    let mut remember = proxied(AuthMethod::Password, address, PROXY_USER, PROXY_PASSWORD);
    remember.remember_sign_in = true;
    s.save(remember).await;
    s.connect_and_wait().await;
    s.stored_until("a saved sign-in", |i| i.saved_sign_in.is_some()).await;
    s.disconnect_and_wait().await;

    let reused = s.connect_and_wait().await;
    assert_eq!(reused.connected.unwrap().sign_in, SignInUse::Saved);
    s.disconnect_and_wait().await;

    let replaced = s.mock().wait_for(WAIT, |r| r.event == Event::Finished).await;
    assert!(replaced.is_some(), "the backend kept the feature");
    #[cfg(windows)]
    offered(&s, &["tunnelEngine"]).await;
    s.core.connect(NAME);
    let refusal = ProxyRefusal::Backend;
    s.until("a refused proxy", |c| {
      c.phase == Phase::Idle && c.proxy_refused == Some(refusal)
    })
    .await;
    s.notice("a refused proxy", |n| *n == Notice::ProxyRefused(refusal))
      .await;
    assert!(s.stored().await.saved_sign_in.is_some());
    assert_eq!((s.calls("Probe").len(), s.calls("ConnectAuth").len()), (1, 2));
    s.finish().await;
  });
}

/// The gateway asks for a sign-in of its own, which is a launch apart from the portal's.
#[test]
fn a_gateway_sign_in_goes_through_the_proxy() {
  isolated(
    "a_gateway_sign_in_goes_through_the_proxy",
    Some("success.jsonl"),
    || async {
      let address = "http://proxy.example.com:3128";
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
          json!({"kind": "saml", "samlRequest": "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL",
            "samlMethod": "REDIRECT", "supportsBrowser": false}),
          0,
        ),
        expect("Answer"),
        emit(1, connected_state(session_info(), "interactive")),
        user_disconnect(1),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      s.save(proxied(AuthMethod::Password, address, PROXY_USER, PROXY_PASSWORD))
        .await;
      s.connect_and_wait().await;
      let starts = sso_starts();
      assert_eq!(starts.len(), 1);
      let launch = request(&starts[0]);
      assert_eq!(launch["gateway"], true);
      let wanted = json!({"url": address, "username": PROXY_USER, "password": PROXY_PASSWORD});
      assert_eq!(launch["proxy"], wanted);
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

/// Waits for the end of an attempt whose proxy was refused, and checks that it notifies as such.
async fn proxy_refused(s: &mut Session, refusal: ProxyRefusal, count: usize) {
  let ended = s
    .until("a refused proxy", |c| {
      c.phase == Phase::Idle && c.proxy_refused == Some(refusal)
    })
    .await;
  assert!(ended.ended.as_ref().is_some_and(failed(FailureKind::Internal)));
  assert_eq!((ended.kind(), ended.has_proxy), (3, true));
  let notices = s.notices_until(count, |n| matches!(n, Notice::ProxyRefused(_))).await;
  assert_eq!(notices.len(), count, "{notices:?}");
  assert_eq!(notices.last(), Some(&Notice::ProxyRefused(refusal)));
}

/// Without the feature nothing is sent, and no PIN is asked for; the same for a proxy that cannot be
/// used. Every call the scenario does not expect fails the test.
#[test]
fn an_identity_with_a_proxy_never_connects_past_it() {
  isolated("an_identity_with_a_proxy_never_connects_past_it", None, || async {
    let scenario = [
      json!({"property": "Features", "value": ["tunnelEngine"]}).to_string(),
      password_connect(1, 0),
      emit(1, connected_state(session_info(), "interactive")),
      user_disconnect(1),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    let address = "http://proxy.example.com:3128";
    let mut count = 0;
    for method in [AuthMethod::Password, AuthMethod::Saml, AuthMethod::SmartCard] {
      let identity = proxied(method, address, PROXY_USER, PROXY_PASSWORD);
      s.save(identity.clone()).await;
      s.core.connect(NAME);
      count += 1;
      proxy_refused(&mut s, ProxyRefusal::Backend, count).await;
      let outcome = s.core.probe(ProbeForm { draft: identity }).await.unwrap();
      assert_eq!(outcome, ProbeOutcome::ProxyRefused(ProxyRefusal::Backend));
    }
    let report = s.core.diagnostics().await.unwrap();
    assert!(
      report.contains("\nLast failure: proxy not supported by the backend\n"),
      "{report}"
    );
    let in_address = format!("http://{PROXY_USER}:{PROXY_PASSWORD}@proxy.example.com:3128");
    for (url, username, error) in [
      ("proxy.example.com:3128", "", ProxyError::Address),
      (in_address.as_str(), "", ProxyError::LoginInAddress),
      (address, "", ProxyError::NoUsername),
      (address, "a:b", ProxyError::Login(ProxyKind::Http)),
    ] {
      let refusal = ProxyRefusal::Stored(error);
      let password = if error == ProxyError::Address {
        ""
      } else {
        PROXY_PASSWORD
      };
      let identity = proxied(AuthMethod::Password, url, username, password);
      s.save(identity.clone()).await;
      s.core.connect(NAME);
      count += 1;
      proxy_refused(&mut s, refusal, count).await;
      let outcome = s.core.probe(ProbeForm { draft: identity }).await.unwrap();
      assert_eq!(outcome, ProbeOutcome::ProxyRefused(refusal));
    }
    assert!(s.calls("Probe").is_empty() && s.calls("ConnectAuth").is_empty());
    assert!(s.seen().iter().all(|c| c.challenge.is_none()));

    s.save(identity(AuthMethod::Password)).await;
    let connected = s.connect_and_wait().await;
    assert_eq!((connected.has_proxy, connected.proxy_refused), (false, None));
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// A backend without the feature `tunnelEngine` offers no engine to choose, so a stored openconnect stops
/// nothing here: the backend decides what it does with the proxy.
#[test]
fn a_backend_without_an_engine_choice_takes_a_stored_openconnect_with_a_proxy() {
  isolated(
    "a_backend_without_an_engine_choice_takes_a_stored_openconnect_with_a_proxy",
    None,
    || async {
      let address = "http://proxy.example.com:3128";
      let target = json!({"server": PORTAL, "proxy": {"url": address}});
      let scenario = [
        json!({"property": "Features", "value": ["proxy"]}).to_string(),
        expect_request("Probe", json!({"target": target})),
        password_prompt(),
        expect_request("Probe", json!({"target": target})),
        password_prompt(),
        expect_request(
          "ConnectAuth",
          json!({"target": target, "tunnel": {"engine": if cfg!(windows) { None } else { Some("openconnect") }}}),
        ),
        reply(json!(1), 0),
        emit(1, connected_state(session_info(), "interactive")),
        user_disconnect(1),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let mut stored = proxied(AuthMethod::Password, address, PROXY_USER, PROXY_PASSWORD);
      stored.tunnel_engine = EngineSetting::Openconnect.as_str().into();
      s.save(stored.clone()).await;
      let outcome = s.core.probe(ProbeForm { draft: stored }).await.unwrap();
      assert!(matches!(outcome, ProbeOutcome::Password { .. }), "{outcome:?}");
      let connected = s.connect_and_wait().await;
      assert_eq!((connected.has_proxy, connected.proxy_refused), (true, None));
      s.disconnect_and_wait().await;
      s.finish().await;
    },
  );
}

/// Nothing is sent and no PIN is asked for. The backend's own lack goes first: a backend without the
/// feature offers no engine to choose. An identity that leaves the engine to the backend connects. On Windows
/// a stored openconnect does just that.
#[cfg(unix)]
#[test]
fn an_identity_with_a_proxy_never_connects_on_openconnect() {
  isolated(
    "an_identity_with_a_proxy_never_connects_on_openconnect",
    None,
    || async {
      let address = "http://proxy.example.com:3128";
      let target = json!({"server": PORTAL, "proxy": {"url": address}});
      let scenario = [
        json!({"property": "Features", "value": ["tunnelEngine", "proxy"]}).to_string(),
        expect_request("Probe", json!({"target": target})),
        password_prompt(),
        expect_request("ConnectAuth", json!({"target": target, "tunnel": {"engine": null}})),
        reply(json!(1), 0),
        emit(1, connected_state(session_info(), "interactive")),
        user_disconnect(1),
        json!({"property": "Features", "value": []}).to_string(),
      ];
      let mut s = Session::start_text(&scenario.join("\n")).await;
      let on = |engine: EngineSetting, method: AuthMethod| {
        let mut identity = proxied(method, address, PROXY_USER, PROXY_PASSWORD);
        identity.tunnel_engine = engine.as_str().into();
        identity
      };
      let mut count = 0;
      for method in [AuthMethod::Password, AuthMethod::Saml, AuthMethod::SmartCard] {
        let identity = on(EngineSetting::Openconnect, method);
        s.save(identity.clone()).await;
        s.core.connect(NAME);
        count += 1;
        proxy_refused(&mut s, ProxyRefusal::Engine, count).await;
        let outcome = s.core.probe(ProbeForm { draft: identity }).await.unwrap();
        assert_eq!(outcome, ProbeOutcome::ProxyRefused(ProxyRefusal::Engine));
      }
      assert!(s.calls("Probe").is_empty() && s.calls("ConnectAuth").is_empty());
      assert!(s.seen().iter().all(|c| c.challenge.is_none()));
      let report = s.core.diagnostics().await.unwrap();
      assert!(
        report.contains("\nLast failure: proxy not supported by openconnect\n"),
        "{report}"
      );

      s.save(on(EngineSetting::Default, AuthMethod::Password)).await;
      s.connect_and_wait().await;
      s.disconnect_and_wait().await;

      let replaced = s.mock().wait_for(WAIT, |r| r.event == Event::Finished).await;
      assert!(replaced.is_some(), "the backend kept its features");
      let identity = on(EngineSetting::Openconnect, AuthMethod::Password);
      s.save(identity.clone()).await;
      s.core.connect(NAME);
      s.until("a backend without the feature", |c| {
        c.phase == Phase::Idle && c.proxy_refused == Some(ProxyRefusal::Backend)
      })
      .await;
      let outcome = s.core.probe(ProbeForm { draft: identity }).await.unwrap();
      assert_eq!(outcome, ProbeOutcome::ProxyRefused(ProxyRefusal::Backend));
      s.finish().await;
    },
  );
}

/// The backend is replaced by one without the feature while the helper runs: neither the connect nor the
/// next probe goes out.
fn refused_after_the_sign_in(name: &str, sso: &str) {
  let mut script = std::fs::read_to_string(harness::scenario_path(&format!("sso/{sso}"))).unwrap();
  if cfg!(windows) {
    // Long enough for a backend that comes back.
    script = script.replace(r#""sleepMs":100"#, r#""sleepMs":2000"#);
  }
  let setup = Setup {
    sso_script: Some(&script),
    ..Setup::default()
  };
  isolated_with(name, setup, || async {
    let scenario = [
      json!({"property": "Features", "value": ["proxy"]}).to_string(),
      expect("Probe"),
      saml_prompt("saml-request-SENTINEL"),
      features(&[]),
    ];
    let mut s = Session::start_text(&scenario.join("\n")).await;
    let address = "http://proxy.example.com:3128";
    s.save(proxied(AuthMethod::Saml, address, PROXY_USER, PROXY_PASSWORD))
      .await;
    s.core.connect(NAME);
    proxy_refused(&mut s, ProxyRefusal::Backend, 1).await;
    assert_eq!(sso_starts().len(), 1);
    assert_eq!((s.calls("Probe").len(), s.calls("ConnectAuth").len()), (1, 0));
    s.finish().await;
  });
}

#[test]
fn a_backend_that_lost_the_proxy_gets_no_connect() {
  refused_after_the_sign_in("a_backend_that_lost_the_proxy_gets_no_connect", "success.jsonl");
}

#[test]
fn a_backend_that_lost_the_proxy_gets_no_second_probe() {
  refused_after_the_sign_in(
    "a_backend_that_lost_the_proxy_gets_no_second_probe",
    "retry-then-success.jsonl",
  );
}

#[test]
fn s22_gateway_ip_family() {
  isolated("s22_gateway_ip_family", None, || async {
    let mut s = Session::start("22-gateway-ip-family.jsonl", &[]).await;
    for family in [IpPreference::Auto, IpPreference::Ipv4, IpPreference::Ipv6] {
      let mut chosen = identity(AuthMethod::Password);
      chosen.set_gateway_ip(family);
      s.save(chosen).await;
      let connected = s.connect_and_wait().await;
      let session = connected.connected.unwrap().session.clone().unwrap();
      assert_eq!(session.extension, Extension::None);
      s.disconnect_and_wait().await;
    }
    s.finish().await;
  });
}
