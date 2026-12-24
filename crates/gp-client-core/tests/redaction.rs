//! R3: no secret in a snapshot, a notice, the log, the process output or `Debug` output. Scenario 19 runs
//! with every secret set to a canary. The harness captures every `tracing` event at TRACE in each session
//! test and fails it on a canary in the log, where core also traces each snapshot and notice it sends, or
//! in the test process's stdout and stderr, so the other session tests cover their flows too: a pasted
//! callback (s02), a PIN typed at the prompt (s04), a key file and its password (s05a), a gateway password
//! (s09b) and a saved sign-in with its rejection (s10).

#[path = "session_harness.rs"]
mod harness;

use gp_client_core::Zeroizing;
use gp_client_core::identity::{AuthMethod, Identity, StoredGateway, StoredSignIn};
use gp_client_core::protocol::{
  AuthCredential, ClientCertificate, ConnectAuthRequest, ProbeRequest, PromptAnswer, SavedSignIn, Secret, SecretBytes,
};
use gp_client_core::session::snapshot::Challenge;
use gp_client_core::session::{ChallengeAnswer, ProxyRefusal};
use gp_sso::contract::{SsoData, SsoRequest, SsoResult};
use harness::{NAME, PROXY_PASSWORD, PROXY_USER, Session, assert_clean, identity, isolated, signal_bodies};
use serde_json::json;

fn secret_identity() -> Identity {
  let mut identity = identity(AuthMethod::SmartCard);
  identity.pin = Secret::new("S3cr3t-PIN-4711");
  identity.key_password = Secret::new("hunter2-pw");
  identity.proxy = Secret::new(format!("http://{PROXY_USER}:{PROXY_PASSWORD}@proxy.example.com:3128"));
  identity.proxy_username = Secret::new(PROXY_USER);
  identity.proxy_password = Secret::new(PROXY_PASSWORD);
  identity.saved_sign_in = Some(StoredSignIn {
    server: "vpn.example.com".into(),
    username: "alice".into(),
    host_id: "host-id-0001".into(),
    last_gateway: StoredGateway {
      name: "EU-West".into(),
      address: "gw1.example.com".into(),
    },
    user_auth_cookie: Secret::new("cookie-ABCDEF"),
    prelogon_user_auth_cookie: Some(Secret::new("cookie-PRELOGON")),
    saved_at: 1,
  });
  identity
}

#[test]
fn debug_never_shows_a_secret() {
  let identity = secret_identity();
  assert_clean("Identity", &format!("{identity:?}"));
  assert_clean("IdentitySummary", &format!("{:?}", identity.summary(None)));
  let refused = identity.proxy_options().unwrap_err();
  assert_clean("ProxyError", &format!("{refused:?} {refused}"));
  let refused = ProxyRefusal::Stored(refused);
  assert_clean("ProxyRefusal", &format!("{refused:?} {refused}"));
  assert_clean("StoredSignIn", &format!("{:?}", identity.saved_sign_in));
  let saved: SavedSignIn = identity.saved_sign_in.as_ref().unwrap().to_wire();
  assert_clean("SavedSignIn", &format!("{saved:?}"));

  let target = json!({
    "server": "vpn.example.com", "asGateway": false,
    "clientCertificate": {"kind": "pkcs11", "uri": "pkcs11:manufacturer=piv_II;id=%01;type=cert", "pin": "S3cr3t-PIN-4711"},
    "ignoreTlsErrors": false,
    "profile": {"os": "linux", "osVersion": null, "userAgent": null, "clientVersion": null},
    "sso": "embedded",
    "proxy": {"url": "http://proxy.example.com:3128", "username": PROXY_USER, "password": PROXY_PASSWORD}
  });
  let tunnel = serde_json::to_value(identity.tunnel_options()).unwrap();
  let credentials = [
    json!({"kind": "password", "username": "alice", "password": "hunter2-pw"}),
    json!({"kind": "saml", "username": "alice", "preloginCookie": "cookie-ABCDEF", "portalUserauthcookie": "cookie-PRELOGON", "token": "cookie-ABCDEF"}),
    serde_json::to_value(AuthCredential::SavedSignIn { sign_in: saved.clone() }).unwrap(),
  ];
  for credential in credentials {
    let request: ConnectAuthRequest = serde_json::from_value(json!({
      "target": target, "credential": credential, "gateway": {"mode": "auto"}, "rememberSignIn": true, "tunnel": tunnel
    }))
    .unwrap();
    assert_clean("ConnectAuthRequest", &format!("{request:?}"));
  }
  let probe: ProbeRequest = serde_json::from_value(json!({"target": target})).unwrap();
  assert_clean("ProbeRequest", &format!("{probe:?}"));
  let file = ClientCertificate::File {
    certificate: SecretBytes::new(b"cookie-ABCDEF".to_vec()).unwrap(),
    key: Some(SecretBytes::new(b"cookie-PRELOGON".to_vec()).unwrap()),
    key_password: Some(Secret::new("hunter2-pw")),
  };
  assert_clean("ClientCertificate", &format!("{file:?}"));
  let answers = [
    PromptAnswer::Mfa {
      response: Secret::new("mfa-424242"),
    },
    PromptAnswer::Credential {
      credential: AuthCredential::Password {
        username: "alice".into(),
        password: Secret::new("hunter2-pw"),
      },
    },
  ];
  for answer in answers {
    assert_clean("PromptAnswer", &format!("{answer:?}"));
  }

  let data: SsoData = serde_json::from_value(json!({
    "username": "alice", "preloginCookie": "cookie-ABCDEF", "portalUserauthcookie": "cookie-PRELOGON", "source": "callback"
  }))
  .unwrap();
  assert_clean("SsoData", &format!("{data:?}"));
  let result = SsoResult::Success {
    data,
    origins: Vec::new(),
    session_cookies: vec![
      serde_json::from_value(json!({
        "name": "idp_session", "value": "cookie-ABCDEF", "domain": "idp.example.com", "path": "/", "secure": true,
        "httpOnly": true, "sameSite": "none"
      }))
      .unwrap(),
    ],
  };
  assert_clean("SsoResult", &format!("{result:?}"));
  let request: SsoRequest = serde_json::from_value(json!({
    "v": 1, "server": "https://vpn.example.com", "gateway": false, "samlMethod": "REDIRECT",
    "samlRequest": "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL",
    "userAgent": {"prefix": "PAN GlobalProtect", "projectedDefault": null}, "ignoreTlsErrors": false,
    "forgetOrigins": [], "attempt": 1, "dataDir": "/tmp", "cacheDir": "/tmp", "caFiles": [], "lang": "en",
    "strings": serde_json::to_value(harness::strings()).unwrap(),
    "proxy": {"url": "http://proxy.example.com:3128", "username": PROXY_USER, "password": PROXY_PASSWORD}
  }))
  .unwrap();
  assert_clean("SsoRequest", &format!("{request:?}"));
}

/// Scenario 19 and the log half of R3. The signal check guards only the fixture: scenario 19's
/// signals are the mock's, so it shows that the scenario keeps R2, not that a backend does.
#[test]
#[cfg_attr(
  windows,
  ignore = "the request has no kind for a certificate of Windows yet, see `session_card.rs`"
)]
fn s19_no_canary_in_signals_snapshots_or_logs() {
  isolated(
    "s19_no_canary_in_signals_snapshots_or_logs",
    Some("success.jsonl"),
    || async {
      let mut card = secret_identity();
      card.saved_sign_in = None;
      card.proxy = Secret::default();
      card.cert_manufacturer = "piv_II".into();
      card.cert_id = "01".into();
      card.remember_sign_in = true;
      let uri = card.cert_uri().unwrap();
      let mut s = Session::start("19-no-canary-in-signals.jsonl", &[("CERT_URI", uri)]).await;
      s.save(card).await;
      s.core.connect(NAME);
      s.until("the MFA prompt", |c| {
        matches!(c.challenge, Some(Challenge::Mfa { prompt_id: 1, .. }))
      })
      .await;
      s.answer(ChallengeAnswer::Mfa {
        prompt_id: 1,
        response: Zeroizing::new("mfa-424242".into()),
      });
      s.connected().await;
      s.stored_until("a saved sign-in", |i| i.saved_sign_in.is_some()).await;
      s.disconnect_and_wait().await;
      let records = s.mock().records();
      for body in signal_bodies(&records) {
        assert_clean("a signal body", &body);
      }
      for snapshot in s.seen() {
        assert_clean("a snapshot", &format!("{snapshot:?}"));
      }
      for notice in s.notices() {
        assert_clean("a notice", &format!("{notice:?}"));
      }
      s.finish().await;
      let log = harness::log();
      assert!(log.contains("attempt 1 started"), "the capture saw no core log");
      assert!(log.contains("snapshot ConnSnapshot"), "the capture saw no snapshot");
    },
  );
}
