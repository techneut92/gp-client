//! The real sign-in helper on Windows: what the GUI relies on before there is a window.
#![cfg(windows)]

use std::io::Write;
use std::process::{Command, Output, Stdio};

use gp_protocol::FailureKind;
use gp_sso::contract::SsoResult;
use serde_json::{Value, json};

/// Runs the helper with `arguments` and `input` on a stdin that stays open, unless `input` has no line.
fn helper(arguments: &[&str], input: &str) -> Output {
  let mut child = Command::new(env!("CARGO_BIN_EXE_gp-client-sso"))
    .args(arguments)
    .env("webview2_additional_browser_arguments", "--no-sandbox")
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  let mut stdin = child.stdin.take().unwrap();
  // A helper that refuses its arguments reads nothing.
  let _ = stdin.write_all(input.as_bytes());
  let open = input.ends_with('\n').then_some(stdin);
  let output = child.wait_with_output().unwrap();
  drop(open);
  output
}

fn request(change: impl FnOnce(&mut Value)) -> String {
  let strings = [
    "windowTitle",
    "addressLoading",
    "statusLoading",
    "statusRestarting",
    "statusFailed",
    "statusRejected",
    "statusTlsHandshake",
    "statusTlsIdentity",
    "statusCertBypassed",
    "tlsReasonExpired",
    "tlsReasonNotYetValid",
    "tlsReasonUntrusted",
    "tlsReasonHostname",
    "tlsReasonInvalid",
    "tlsReasonHandshake",
    "tryAgain",
    "cancel",
  ];
  let strings: Value = strings.into_iter().map(|name| (name.to_owned(), json!("x"))).collect();
  let mut request = json!({
    "v": 1,
    "server": "https://vpn.example.com",
    "gateway": false,
    "samlMethod": "REDIRECT",
    "samlRequest": "https://idp.example.com/sso?SAMLRequest=S3cr3t",
    "userAgent": { "prefix": "PAN GlobalProtect", "projectedDefault": null },
    "ignoreTlsErrors": false,
    "forgetOrigins": [],
    "attempt": 1,
    "dataDir": std::env::temp_dir(),
    "cacheDir": std::env::temp_dir(),
    "caFiles": [],
    "lang": "en",
    "strings": strings
  });
  change(&mut request);
  format!("{request}\n")
}

#[test]
fn version_names_the_program() {
  let output = helper(&["--version"], "");
  let version = String::from_utf8(output.stdout).unwrap();
  let expected = concat!("gp-client-sso ", env!("CARGO_PKG_VERSION"), " (");
  assert!(version.starts_with(expected), "{version}");
  assert_eq!(output.status.code(), Some(0));
}

/// One result line, the exit code that belongs to it, and nothing of the request in either stream.
#[test]
fn what_it_cannot_do_fails_as_internal() {
  let cases = [
    (&["--unknown"][..], String::new(), "unexpected arguments"),
    (&[], String::new(), "stdin ended"),
    (&[], request(|r| r["v"] = json!(2)), "contract version 2"),
    (&[], request(|r| r["extra"] = json!(1)), "unknown field"),
    (&[], request(|r| r["dataDir"] = json!("/home/user")), "dataDir"),
    (&[], request(|_| {}), "not there yet"),
    (
      &[],
      request(|r| r["proxy"] = json!({ "url": "http://127.0.0.1:9", "username": "u", "password": "S3cr3t" })),
      "not there yet",
    ),
  ];
  for (arguments, input, expected) in cases {
    let output = helper(arguments, &input);
    let (stdout, stderr) = (
      String::from_utf8(output.stdout).unwrap(),
      String::from_utf8(output.stderr).unwrap(),
    );
    let result: SsoResult = serde_json::from_str(stdout.strip_suffix('\n').unwrap()).unwrap();
    let SsoResult::Failed { failure } = &result else {
      panic!("{expected}: {stdout}");
    };
    assert_eq!(failure.kind, FailureKind::Internal, "{expected}");
    assert!(failure.detail.contains(expected), "{expected}: {}", failure.detail);
    assert_eq!(output.status.code(), Some(result.exit_code()), "{expected}");
    assert!(!stdout.contains("S3cr3t") && !stderr.contains("S3cr3t"), "{expected}");
    let started = expected == "not there yet";
    let ignored = stderr.contains("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS is ignored")
      || stderr.contains("webview2_additional_browser_arguments is ignored");
    assert_eq!(ignored, started, "{stderr}");
  }
}
