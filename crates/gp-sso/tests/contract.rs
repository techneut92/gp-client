use std::path::PathBuf;

use gp_protocol::{CertificateReason, Failure, FailureKind, ProxyOptions, SamlMethod, Secret};
use gp_sso::contract::{
  CONTRACT_VERSION, CompletionSource, RetryReason, SameSite, SessionCookie, SsoData, SsoRequest, SsoResult, SsoStrings,
  UserAgent,
};
use serde_json::{Value, json};

const SAML_REQUEST: &str =
  "<form action=\"https://idp.example.com/sso\"><input name=\"SAMLRequest\" value=\"PD94\"></form>";

fn strings() -> SsoStrings {
  SsoStrings {
    window_title: "Sign in".into(),
    address_loading: "Loading".into(),
    status_loading: "Loading sign-in".into(),
    status_restarting: "Restarting".into(),
    status_failed: "Couldn't load sign-in.".into(),
    status_rejected: "Sign-in wasn't completed.".into(),
    status_tls_handshake: "Secure connection failed".into(),
    status_tls_identity: "Can't verify the server".into(),
    status_cert_bypassed: "Certificate checks are off".into(),
    tls_reason_expired: "expired".into(),
    tls_reason_not_yet_valid: "not yet valid".into(),
    tls_reason_untrusted: "untrusted".into(),
    tls_reason_hostname: "wrong host".into(),
    tls_reason_invalid: "invalid".into(),
    tls_reason_handshake: "handshake".into(),
    try_again: "Try again".into(),
    cancel: "Cancel".into(),
  }
}

fn request() -> SsoRequest {
  SsoRequest {
    v: CONTRACT_VERSION,
    server: "https://vpn.example.com".into(),
    gateway: false,
    saml_method: SamlMethod::Post,
    saml_request: SAML_REQUEST.into(),
    user_agent: UserAgent {
      prefix: "PAN GlobalProtect/6.3.3-650 (Microsoft Windows 11 Pro, 64-bit)".into(),
      projected_default: Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64)".into()),
    },
    ignore_tls_errors: false,
    forget_origins: vec!["https://idp.example.com".into()],
    attempt: 1,
    data_dir: PathBuf::from("/home/alice/.local/share/io.github.techneut92.GPClient"),
    cache_dir: PathBuf::from("/home/alice/.local/share/io.github.techneut92.GPClient"),
    ca_files: vec![PathBuf::from("/run/host/etc/pki/tls/certs/ca-bundle.crt")],
    lang: "nl".into(),
    strings: strings(),
    session_cookies: vec![session_cookie()],
    proxy: Some(ProxyOptions {
      url: "http://proxy.example.com:3128".into(),
      username: Some("proxy-user-SENTINEL".into()),
      password: Some(Secret::new("proxy-pw-SENTINEL")),
    }),
  }
}

fn session_cookie() -> SessionCookie {
  SessionCookie {
    name: "idp_session".into(),
    value: Secret::new("session-SENTINEL"),
    domain: ".idp.example.com".into(),
    path: "/".into(),
    secure: true,
    http_only: true,
    same_site: SameSite::None,
  }
}

fn data() -> SsoData {
  SsoData {
    username: "alice@example.com".into(),
    prelogin_cookie: Some(Secret::new("cookie-ABCDEF")),
    portal_userauthcookie: None,
    token: None,
    source: CompletionSource::Headers,
  }
}

fn failed() -> SsoResult {
  SsoResult::Failed {
    failure: Failure {
      kind: FailureKind::ServerCertificate {
        reason: CertificateReason::Expired,
      },
      detail: "certificate expired".into(),
      server: Some("idp.example.com".into()),
      unsupported: None,
    },
  }
}

#[test]
fn exit_code_for_every_result() {
  let origins = vec!["https://idp.example.com".to_owned()];
  let table = [
    (
      SsoResult::Success {
        data: data(),
        origins: origins.clone(),
        session_cookies: vec![],
      },
      0,
    ),
    (SsoResult::Cancelled, 1),
    (
      SsoResult::Rejected {
        status: "-1".into(),
        origins: origins.clone(),
      },
      2,
    ),
    (failed(), 3),
    (
      SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins,
      },
      4,
    ),
  ];
  for (result, code) in table {
    assert_eq!(result.exit_code(), code, "{result:?}");
  }
}

#[test]
fn result_wire_shapes_round_trip() {
  let table = [
    (
      SsoResult::Success {
        data: data(),
        origins: vec!["https://idp.example.com".into()],
        session_cookies: vec![session_cookie()],
      },
      json!({
        "result": "success",
        "data": {
          "username": "alice@example.com",
          "preloginCookie": "cookie-ABCDEF",
          "portalUserauthcookie": null,
          "token": null,
          "source": "headers",
        },
        "origins": ["https://idp.example.com"],
        "sessionCookies": [{
          "name": "idp_session",
          "value": "session-SENTINEL",
          "domain": ".idp.example.com",
          "path": "/",
          "secure": true,
          "httpOnly": true,
          "sameSite": "none",
        }],
      }),
    ),
    (SsoResult::Cancelled, json!({ "result": "cancelled" })),
    (
      SsoResult::Rejected {
        status: "-1".into(),
        origins: vec![],
      },
      json!({ "result": "rejected", "status": "-1", "origins": [] }),
    ),
    (
      failed(),
      json!({
        "result": "failed",
        "failure": {
          "kind": { "code": "serverCertificate", "reason": "expired" },
          "detail": "certificate expired",
          "server": "idp.example.com",
          "unsupported": null,
        },
      }),
    ),
    (
      SsoResult::Retry {
        reason: RetryReason::TemporarilyUnavailable,
        origins: vec![],
      },
      json!({ "result": "retry", "reason": "temporarilyUnavailable", "origins": [] }),
    ),
  ];
  for (result, wire) in table {
    assert_eq!(serde_json::to_value(&result).unwrap(), wire);
    assert_eq!(serde_json::from_value::<SsoResult>(wire).unwrap(), result);
  }

  for (reason, name) in [
    (RetryReason::LoadFailed, "loadFailed"),
    (RetryReason::UserRequested, "userRequested"),
  ] {
    assert_eq!(serde_json::to_value(reason).unwrap(), name);
  }
  for (source, name) in [
    (CompletionSource::Callback, "callback"),
    (CompletionSource::Body, "body"),
  ] {
    assert_eq!(serde_json::to_value(source).unwrap(), name);
  }
}

#[test]
fn request_round_trips_in_camel_case() {
  let request = request();
  let line = serde_json::to_string(&request).unwrap();
  assert!(!line.contains('\n'));

  let wire: Value = serde_json::from_str(&line).unwrap();
  let mut keys: Vec<&str> = wire.as_object().unwrap().keys().map(String::as_str).collect();
  keys.sort_unstable();
  let mut expected = vec![
    "v",
    "server",
    "gateway",
    "samlMethod",
    "samlRequest",
    "userAgent",
    "ignoreTlsErrors",
    "forgetOrigins",
    "attempt",
    "dataDir",
    "cacheDir",
    "caFiles",
    "lang",
    "strings",
    "sessionCookies",
    "proxy",
  ];
  expected.sort_unstable();
  assert_eq!(keys, expected);
  assert_eq!(wire["samlMethod"], "POST");
  assert_eq!(
    wire["userAgent"]["projectedDefault"],
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64)"
  );
  assert_eq!(wire["strings"]["tlsReasonNotYetValid"], "not yet valid");
  assert_eq!(wire["strings"]["statusCertBypassed"], "Certificate checks are off");
  let proxy = json!({
    "url": "http://proxy.example.com:3128", "username": "proxy-user-SENTINEL", "password": "proxy-pw-SENTINEL"
  });
  assert_eq!(wire["proxy"], proxy);

  assert_eq!(serde_json::from_str::<SsoRequest>(&line).unwrap(), request);
}

#[test]
fn request_denies_unknown_fields_at_every_level() {
  let wire = serde_json::to_value(request()).unwrap();
  for path in [&[][..], &["userAgent"][..], &["strings"][..]] {
    let mut extended = wire.clone();
    let mut object = &mut extended;
    for key in path {
      object = &mut object[*key];
    }
    object
      .as_object_mut()
      .unwrap()
      .insert("allowCertificateException".into(), json!(true));
    let error = serde_json::from_value::<SsoRequest>(extended).unwrap_err();
    assert!(error.to_string().contains("unknown field"), "{path:?}: {error}");
  }
}

/// A GUI or helper that knows no session cookies still understands the other.
#[test]
fn session_cookies_may_be_left_out() {
  let mut wire = serde_json::to_value(request()).unwrap();
  wire.as_object_mut().unwrap().remove("sessionCookies");
  let request = serde_json::from_value::<SsoRequest>(wire).unwrap();
  assert!(request.session_cookies.is_empty());
  let line = serde_json::to_string(&request).unwrap();
  assert!(!line.contains("sessionCookies"), "{line}");
}

/// Without a proxy the request is what a helper from before it understands; with one, that helper refuses the field.
#[test]
fn a_proxy_is_sent_only_when_there_is_one() {
  let mut request = request();
  request.proxy = None;
  let line = serde_json::to_string(&request).unwrap();
  assert!(!line.contains("proxy"), "{line}");
  assert_eq!(serde_json::from_str::<SsoRequest>(&line).unwrap(), request);
}

#[test]
fn request_without_a_projected_default() {
  let mut wire = serde_json::to_value(request()).unwrap();
  wire["userAgent"].as_object_mut().unwrap().remove("projectedDefault");
  wire["samlMethod"] = json!("REDIRECT");
  let request = serde_json::from_value::<SsoRequest>(wire).unwrap();
  assert_eq!(request.user_agent.projected_default, None);
  assert_eq!(request.saml_method, SamlMethod::Redirect);
}

#[test]
fn debug_hides_the_saml_request_and_sign_in_data() {
  let debug = format!("{:?}", request());
  assert!(
    !debug.contains("SENTINEL") && debug.contains("session_cookies: 1, proxy: true"),
    "{debug}"
  );
  assert!(!debug.contains("proxy.example.com"), "{debug}");
  assert!(!debug.contains("SAMLRequest") && debug.contains(&format!("saml_request_len: {}", SAML_REQUEST.len())));

  const VALUES: [&str; 4] = [
    "alice@example.com",
    "prelogin-1234",
    "portal-123456789",
    "token-1234567890123",
  ];
  let data = SsoData {
    username: VALUES[0].into(),
    prelogin_cookie: Some(Secret::new(VALUES[1])),
    portal_userauthcookie: Some(Secret::new(VALUES[2])),
    token: Some(Secret::new(VALUES[3])),
    source: CompletionSource::Body,
  };
  let expected = "SsoData { username_len: 17, prelogin_cookie: Some(Secret(13)), \
     portal_userauthcookie: Some(Secret(16)), token: Some(Secret(19)), source: Body }";
  assert_eq!(format!("{data:?}"), expected);

  let debug = format!(
    "{:?}",
    SsoResult::Success {
      data,
      origins: vec![],
      session_cookies: vec![session_cookie()],
    }
  );
  assert!(!debug.contains("SENTINEL"), "{debug}");
  assert!(debug.contains(expected), "{debug}");
  assert!(VALUES.iter().all(|value| !debug.contains(value)), "{debug}");
}
