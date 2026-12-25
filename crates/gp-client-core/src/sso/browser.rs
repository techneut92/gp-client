//! Browser sign-in (design 2.8): the loopback page that hands the SAML request to the browser, and the callback
//! parse shared with the paste field.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gp_sso::ParseError;
use gp_sso::contract::SsoResult;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::protocol::SamlMethod;

/// The wait for the browser, and the loopback page's lifetime.
pub(crate) const WAIT: Duration = Duration::from_secs(10 * 60);
const HEAD_MAX: usize = 8 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// What the loopback page serves (upstream-auth 3.19).
#[derive(Clone)]
pub(crate) enum Page {
  Redirect(String),
  Post(String),
}

impl Page {
  pub(crate) fn new(method: SamlMethod, saml_request: String) -> Self {
    match method {
      SamlMethod::Redirect => Self::Redirect(saml_request),
      SamlMethod::Post => Self::Post(saml_request),
    }
  }

  fn response(&self) -> Vec<u8> {
    match self {
      Self::Redirect(url) => http(
        302,
        "Found",
        &[("Location", url), ("Content-Type", "text/plain")],
        b"redirect",
      ),
      Self::Post(html) => {
        let body = format!("{html}\n<script>document.forms.length && document.forms[0].submit();</script>\n");
        http(
          200,
          "OK",
          &[("Content-Type", "text/html; charset=utf-8")],
          body.as_bytes(),
        )
      }
    }
  }
}

fn http(code: u16, reason: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
  let mut head = format!("HTTP/1.1 {code} {reason}\r\n");
  for (name, value) in headers {
    head.push_str(&format!("{name}: {value}\r\n"));
  }
  head.push_str(&format!(
    "Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
    body.len()
  ));
  let mut response = head.into_bytes();
  response.extend_from_slice(body);
  response
}

/// The loopback server: `127.0.0.1:0`, a uuid path, one GET (R22). Dropping it stops it.
pub(crate) struct Loopback {
  pub url: String,
  _stop: DropGuard,
}

impl Loopback {
  pub(crate) async fn start(page: Page, lifetime: Duration) -> std::io::Result<Self> {
    if let Page::Redirect(url) = &page
      && url.chars().any(char::is_control)
    {
      return Err(std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the SAML redirect has a control character",
      ));
    }
    let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
    let path = format!("/{}", uuid::Uuid::new_v4());
    let url = format!("http://{}{path}", listener.local_addr()?);
    let stop = CancellationToken::new();
    tokio::spawn(serve(listener, path, page, stop.clone(), lifetime));
    Ok(Self {
      url,
      _stop: stop.drop_guard(),
    })
  }
}

async fn serve(listener: TcpListener, path: String, page: Page, stop: CancellationToken, lifetime: Duration) {
  let served = CancellationToken::new();
  let taken = Arc::new(AtomicBool::new(false));
  let page = Arc::new(page);
  let path = Arc::new(path);
  let deadline = tokio::time::sleep(lifetime);
  tokio::pin!(deadline);
  loop {
    tokio::select! {
      () = stop.cancelled() => break,
      () = served.cancelled() => break,
      () = &mut deadline => break,
      accepted = listener.accept() => match accepted {
        Ok((stream, _)) => {
          tokio::spawn(answer(stream, Arc::clone(&path), Arc::clone(&page), Arc::clone(&taken), served.clone()));
        }
        Err(e) => tracing::debug!("loopback accept failed: {e}"),
      },
    }
  }
}

async fn answer(
  mut stream: TcpStream,
  path: Arc<String>,
  page: Arc<Page>,
  taken: Arc<AtomicBool>,
  served: CancellationToken,
) {
  let Ok(Some((method, target))) = tokio::time::timeout(READ_TIMEOUT, request_line(&mut stream)).await else {
    return;
  };
  let forbidden = || http(403, "Forbidden", &[("Content-Type", "text/plain")], b"forbidden");
  let response = if target != *path {
    forbidden()
  } else if method == "HEAD" {
    http(200, "OK", &[], b"")
  } else if method == "GET" && !taken.swap(true, Ordering::SeqCst) {
    served.cancel();
    page.response()
  } else {
    forbidden()
  };
  let _ = stream.write_all(&response).await;
  let _ = stream.shutdown().await;
}

/// The method and target of a request head of at most 8 KiB.
async fn request_line(stream: &mut TcpStream) -> Option<(String, String)> {
  let mut head = Vec::with_capacity(1024);
  let mut chunk = [0u8; 1024];
  while !head.windows(4).any(|w| w == b"\r\n\r\n") {
    let read = stream.read(&mut chunk).await.ok()?;
    if read == 0 || head.len() + read > HEAD_MAX {
      return None;
    }
    head.extend_from_slice(&chunk[..read]);
  }
  let line = head.split(|&b| b == b'\r').next()?;
  let line = std::str::from_utf8(line).ok()?;
  let mut parts = line.split(' ');
  Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
}

/// A callback or pasted link as a sign-in result; `None` for anything that is not sign-in data, which
/// keeps the wait going (design 2.8 step 5).
pub(crate) fn outcome(url: &str) -> Option<SsoResult> {
  match gp_sso::parse_callback(url.trim()) {
    Ok(data) => Some(SsoResult::Success {
      data,
      origins: Vec::new(),
      session_cookies: Vec::new(),
    }),
    Err(ParseError::Rejected(status)) => Some(SsoResult::Rejected {
      status,
      origins: Vec::new(),
    }),
    Err(e) => {
      tracing::info!("sign-in link refused: {e}");
      None
    }
  }
}

#[cfg(test)]
mod tests {
  use std::time::Instant;

  use super::*;

  async fn fetch(url: &str, method: &str, path_override: Option<&str>) -> std::io::Result<String> {
    let rest = url.strip_prefix("http://").unwrap();
    let (addr, path) = rest.split_once('/').unwrap();
    let path = path_override.map_or_else(|| format!("/{path}"), str::to_owned);
    let mut stream = TcpStream::connect(addr).await?;
    stream
      .write_all(format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
      .await?;
    let mut response = String::new();
    stream.read_to_string(&mut response).await?;
    Ok(response)
  }

  const REDIRECT: &str = "https://idp.example.com/sso?SAMLRequest=saml-request-SENTINEL";

  #[tokio::test]
  async fn binds_loopback_with_a_uuid_path() {
    let server = Loopback::start(Page::Redirect(REDIRECT.into()), WAIT).await.unwrap();
    let rest = server.url.strip_prefix("http://127.0.0.1:").unwrap();
    let (port, path) = rest.split_once('/').unwrap();
    assert!(port.parse::<u16>().unwrap() > 0);
    assert!(
      uuid::Uuid::parse_str(path).is_ok_and(|id| id.get_version_num() == 4),
      "{path}"
    );
  }

  #[tokio::test]
  async fn wrong_path_is_forbidden() {
    let server = Loopback::start(Page::Redirect(REDIRECT.into()), WAIT).await.unwrap();
    let response = fetch(&server.url, "GET", Some("/guess")).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 403"), "{response}");
    assert!(!response.contains("SENTINEL"));
    let response = fetch(&server.url, "GET", None).await.unwrap();
    assert!(
      response.starts_with("HTTP/1.1 302"),
      "a wrong path consumed the page: {response}"
    );
  }

  #[tokio::test]
  async fn head_does_not_consume() {
    let server = Loopback::start(Page::Redirect(REDIRECT.into()), WAIT).await.unwrap();
    for _ in 0..2 {
      let response = fetch(&server.url, "HEAD", None).await.unwrap();
      assert!(response.starts_with("HTTP/1.1 200"), "{response}");
      assert!(!response.contains("SENTINEL"));
    }
    let response = fetch(&server.url, "GET", None).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 302"), "{response}");
    assert!(response.contains(&format!("Location: {REDIRECT}\r\n")), "{response}");
  }

  #[tokio::test]
  async fn post_binding_serves_the_form() {
    let form = r#"<html><body><form method="post" action="https://idp.example.com/sso"><input type="hidden" name="SAMLRequest" value="saml-request-SENTINEL"></form></body></html>"#;
    let server = Loopback::start(Page::Post(form.into()), WAIT).await.unwrap();
    let response = fetch(&server.url, "GET", None).await.unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("Content-Type: text/html"), "{response}");
    assert!(response.contains(form) && response.contains("submit()"), "{response}");
  }

  #[tokio::test]
  async fn one_get_then_it_stops() {
    let server = Loopback::start(Page::Redirect(REDIRECT.into()), WAIT).await.unwrap();
    assert!(
      fetch(&server.url, "GET", None)
        .await
        .unwrap()
        .starts_with("HTTP/1.1 302")
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
      match fetch(&server.url, "GET", None).await {
        Err(_) => break,
        Ok(response) => assert!(response.starts_with("HTTP/1.1 403"), "served twice: {response}"),
      }
      assert!(Instant::now() < deadline, "the server kept listening after its GET");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }

  #[tokio::test]
  async fn stops_on_drop_and_after_its_lifetime() {
    let server = Loopback::start(Page::Redirect(REDIRECT.into()), WAIT).await.unwrap();
    let url = server.url.clone();
    drop(server);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(fetch(&url, "GET", None).await.is_err(), "cancel did not stop it");

    let short = Loopback::start(Page::Redirect(REDIRECT.into()), Duration::from_millis(100))
      .await
      .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
      fetch(&short.url, "GET", None).await.is_err(),
      "the lifetime did not stop it"
    );
  }

  #[tokio::test]
  async fn a_redirect_with_a_line_break_is_refused() {
    let page = Page::Redirect("https://idp.example.com/\r\nSet-Cookie: x=1".into());
    assert!(Loopback::start(page, WAIT).await.is_err());
  }

  #[test]
  fn callbacks() {
    let ok = outcome("globalprotectcallback:un=alice&prelogin-cookie=cookie-ABCDEF");
    assert!(matches!(ok, Some(SsoResult::Success { .. })));
    assert!(outcome("https://example.com/").is_none());
    assert!(outcome("globalprotectcallback:").is_none());
  }
}
