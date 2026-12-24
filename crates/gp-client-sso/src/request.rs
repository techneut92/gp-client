use std::io::{BufRead, Read};

use gp_protocol::SamlMethod;
use gp_sso::contract::{CONTRACT_VERSION, MAX_REQUEST_LEN, SsoRequest};

use crate::uri;

/// Reads and checks the one request line. The error is an English detail without request content.
pub fn read<R: BufRead>(input: &mut R) -> Result<SsoRequest, String> {
  let mut line = Vec::new();
  let limit = u64::try_from(MAX_REQUEST_LEN + 1).unwrap_or(u64::MAX);
  Read::take(&mut *input, limit)
    .read_until(b'\n', &mut line)
    .map_err(|err| format!("stdin could not be read: {err}"))?;
  if line.pop() != Some(b'\n') {
    return Err(if line.len() >= MAX_REQUEST_LEN {
      format!("the request is over {MAX_REQUEST_LEN} bytes")
    } else {
      "stdin ended before a request line".to_owned()
    });
  }
  let request: SsoRequest = serde_json::from_slice(&line).map_err(|err| {
    let field = err.to_string();
    match field
      .strip_prefix("unknown field `")
      .and_then(|rest| rest.split_once('`'))
    {
      Some((name, _)) => format!(
        "the request has the unknown field {:?}",
        name.chars().take(64).collect::<String>()
      ),
      None => format!(
        "the request does not match the contract ({:?} error at column {})",
        err.classify(),
        err.column()
      ),
    }
  })?;
  check(&request)?;
  Ok(request)
}

fn check(request: &SsoRequest) -> Result<(), String> {
  if request.v != CONTRACT_VERSION {
    return Err(format!("contract version {}, expected {CONTRACT_VERSION}", request.v));
  }
  if request.attempt == 0 {
    return Err("attempt 0, expected 1 or more".to_owned());
  }
  match request.saml_method {
    SamlMethod::Redirect if !uri::is_web(&request.saml_request) => {
      return Err("a REDIRECT request that is not an http(s) URL".to_owned());
    }
    SamlMethod::Post if request.saml_request.trim().is_empty() => {
      return Err("a POST request without a page".to_owned());
    }
    _ => {}
  }
  if let Some(proxy) = &request.proxy {
    gp_sso::proxy::check(proxy).map_err(|err| err.to_string())?;
  }
  for (name, dir) in [("dataDir", &request.data_dir), ("cacheDir", &request.cache_dir)] {
    if !dir.is_absolute() || dir.to_str().is_none() {
      return Err(format!("{name} is not an absolute UTF-8 path"));
    }
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use serde_json::{Value, json};

  use super::*;

  fn request() -> Value {
    json!({
      "v": 1,
      "server": "https://vpn.example.com",
      "gateway": false,
      "samlMethod": "REDIRECT",
      "samlRequest": "https://idp.example.com/sso?SAMLRequest=abc",
      "userAgent": { "prefix": "PAN GlobalProtect", "projectedDefault": null },
      "ignoreTlsErrors": false,
      "forgetOrigins": [],
      "attempt": 1,
      "dataDir": "/home/user/.local/share/io.github.techneut92.GPClient",
      "cacheDir": "/home/user/.local/share/io.github.techneut92.GPClient",
      "caFiles": [],
      "lang": "en",
      "strings": {
        "windowTitle": "Sign in", "addressLoading": "Loading sign-in page", "statusLoading": "Loading sign-in",
        "statusRestarting": "Restarting sign-in", "statusFailed": "f", "statusRejected": "r",
        "statusTlsHandshake": "h", "statusTlsIdentity": "i", "statusCertBypassed": "b",
        "tlsReasonExpired": "e", "tlsReasonNotYetValid": "n", "tlsReasonUntrusted": "u",
        "tlsReasonHostname": "m", "tlsReasonInvalid": "v", "tlsReasonHandshake": "s",
        "tryAgain": "Try again", "cancel": "Cancel"
      }
    })
  }

  fn read_line(text: &str) -> Result<SsoRequest, String> {
    read(&mut text.as_bytes())
  }

  fn with(change: impl FnOnce(&mut Value)) -> String {
    let mut value = request();
    change(&mut value);
    format!("{value}\n")
  }

  #[test]
  fn a_valid_line_is_read_and_the_rest_stays() {
    let text = format!("{}\nmore", request());
    let mut input = text.as_bytes();
    let parsed = read(&mut input).unwrap();
    assert_eq!(parsed.attempt, 1);
    assert_eq!(input, b"more");
  }

  #[test]
  fn refusals() {
    let cases = [
      (String::new(), "stdin ended"),
      (request().to_string(), "stdin ended"),
      (with(|v| v["v"] = json!(2)), "contract version 2"),
      (with(|v| v["extra"] = json!(true)), "unknown field \"extra\""),
      (with(|v| v["attempt"] = json!(0)), "attempt 0"),
      (with(|v| v["samlRequest"] = json!("data:text/html,x")), "REDIRECT"),
      (with(|v| v["samlRequest"] = json!("javascript:alert(1)")), "REDIRECT"),
      (
        with(|v| {
          v["samlMethod"] = json!("POST");
          v["samlRequest"] = json!(" ");
        }),
        "POST",
      ),
      (with(|v| v["dataDir"] = json!("relative")), "dataDir"),
      (with(|v| v["attempt"] = json!("S3cr3t-PIN-4711")), "does not match"),
      ("{not json\n".to_owned(), "does not match"),
      (
        with(|v| v["proxy"] = json!({ "url": "http://user:S3cr3t@127.0.0.1:3128" })),
        "holds a user name or password",
      ),
      (
        with(|v| v["proxy"] = json!({ "url": "https://S3cr3t.example.com:3128" })),
        "the proxy is not",
      ),
      (
        with(|v| v["proxy"] = json!({ "url": "http://127.0.0.1:3128", "password": "S3cr3t" })),
        "no user name",
      ),
    ];
    for (text, expected) in cases {
      let err = read_line(&text).unwrap_err();
      assert!(err.contains(expected), "{err:?} lacks {expected:?}");
      assert!(!err.contains("S3cr3t"), "{err:?}");
    }
  }

  #[test]
  fn oversize_lines_are_refused() {
    let padded = with(|v| v["server"] = json!("x".repeat(MAX_REQUEST_LEN)));
    assert!(read_line(&padded).unwrap_err().contains("over"));
    let unterminated = "x".repeat(MAX_REQUEST_LEN + 10);
    assert!(read_line(&unterminated).unwrap_err().contains("over"));
  }

  #[test]
  fn post_pages_and_http_redirects_are_accepted() {
    let post = with(|v| {
      v["samlMethod"] = json!("POST");
      v["samlRequest"] = json!("<html><form method=post action=https://idp.example.com/sso></form></html>");
    });
    assert_eq!(read_line(&post).unwrap().saml_method, SamlMethod::Post);
    let http = with(|v| v["samlRequest"] = json!("http://127.0.0.1:8080/saml"));
    assert!(read_line(&http).is_ok());
  }
}
