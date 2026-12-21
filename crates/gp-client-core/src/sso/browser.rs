//! Browser sign-in (design 2.8): just-in-time handler registration, the loopback page that hands the SAML
//! request to the browser, and the callback parse shared with the paste field.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gp_sso::ParseError;
use gp_sso::contract::SsoResult;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::{CancellationToken, DropGuard};

use crate::APP_ID;
use crate::protocol::SamlMethod;
use crate::session::snapshot::HandlerStatus;

pub(crate) const SCHEME_MIME: &str = "x-scheme-handler/globalprotectcallback";
/// The wait for the browser, and the loopback page's lifetime.
pub(crate) const WAIT: Duration = Duration::from_secs(10 * 60);
const HEAD_MAX: usize = 8 * 1024;
const READ_TIMEOUT: Duration = Duration::from_secs(5);

fn desktop_id() -> String {
  format!("{APP_ID}.desktop")
}

/// Where the registration runs: on the host in the Flatpak.
pub(crate) struct HandlerEnv<'a> {
  pub flatpak: bool,
  pub current_desktop: &'a str,
  /// The host's `~/.config`, where `<desktop>-mimeapps.list` overrides live.
  pub config_dir: Option<&'a Path>,
}

async fn tool(env: &HandlerEnv<'_>, program: &str, args: &[&str]) -> std::io::Result<std::process::Output> {
  let mut command = if env.flatpak {
    let mut command = tokio::process::Command::new("flatpak-spawn");
    command.arg("--host").arg(program);
    command
  } else {
    tokio::process::Command::new(program)
  };
  command
    .args(args)
    .stdin(std::process::Stdio::null())
    .kill_on_drop(true)
    .output()
    .await
}

async fn query(env: &HandlerEnv<'_>) -> std::io::Result<String> {
  let output = tool(env, "xdg-mime", &["query", "default", SCHEME_MIME]).await?;
  Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Makes GP Client the `globalprotectcallback:` handler (upstream-auth 3.21); never edits a file.
pub(crate) async fn register(env: &HandlerEnv<'_>) -> HandlerStatus {
  if env.current_desktop.to_ascii_lowercase().contains("lxqt")
    && !tool(env, "qtxdg-mat", &["defapp", "--help"])
      .await
      .is_ok_and(|output| output.status.success())
  {
    return HandlerStatus::LxqtToolMissing;
  }
  let ours = desktop_id();
  match query(env).await {
    Ok(current) if current == ours => return HandlerStatus::Registered,
    Ok(_) => {}
    Err(e) => {
      tracing::warn!("xdg-mime not run, so the sign-in link handler is unchecked: {e}");
      return HandlerStatus::Registered;
    }
  }
  match tool(env, "xdg-mime", &["default", &ours, SCHEME_MIME]).await {
    Ok(output) if !output.status.success() => tracing::warn!("xdg-mime default failed: {}", output.status),
    Err(e) => tracing::warn!("xdg-mime default not run: {e}"),
    Ok(_) => {}
  }
  match query(env).await {
    Ok(current) if current == ours => HandlerStatus::Registered,
    _ => {
      let (file, line) = env
        .config_dir
        .and_then(|dir| find_override(dir, env.current_desktop, &ours))
        .unwrap_or_else(|| {
          (
            env.config_dir.unwrap_or(Path::new("~/.config")).join("mimeapps.list"),
            0,
          )
        });
      HandlerStatus::Override { file, line }
    }
  }
}

/// The first `[Default Applications]` entry for the scheme that names another handler, in the
/// desktop-specific lists first, then `mimeapps.list`; the line is 1-based.
fn find_override(dir: &Path, current_desktop: &str, ours: &str) -> Option<(PathBuf, u32)> {
  let mut files: Vec<PathBuf> = current_desktop
    .split(':')
    .filter(|d| !d.is_empty())
    .map(|d| dir.join(format!("{}-mimeapps.list", d.to_ascii_lowercase())))
    .collect();
  files.push(dir.join("mimeapps.list"));
  files.into_iter().find_map(|file| {
    let text = std::fs::read_to_string(&file).ok()?;
    let mut defaults = false;
    for (index, line) in text.lines().enumerate() {
      let line = line.trim();
      if line.starts_with('[') {
        defaults = line == "[Default Applications]";
      } else if defaults
        && let Some(value) = line
          .strip_prefix(SCHEME_MIME)
          .and_then(|r| r.trim_start().strip_prefix('='))
        && value.split(';').next().map(str::trim) != Some(ours)
      {
        return Some((file.clone(), u32::try_from(index + 1).unwrap_or(u32::MAX)));
      }
    }
    None
  })
}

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

  #[test]
  fn overrides_are_found_not_edited() {
    let dir = tempfile::tempdir().unwrap();
    let list = "[Added Associations]\nx-scheme-handler/globalprotectcallback=io.github.techneut92.GPClient.desktop;\n\
                [Default Applications]\ntext/html=firefox.desktop\nx-scheme-handler/globalprotectcallback=gpclient.desktop;\n";
    std::fs::write(dir.path().join("cosmic-mimeapps.list"), list).unwrap();
    let found = find_override(dir.path(), "COSMIC", "io.github.techneut92.GPClient.desktop");
    assert_eq!(found, Some((dir.path().join("cosmic-mimeapps.list"), 5)));
    assert_eq!(
      std::fs::read_to_string(dir.path().join("cosmic-mimeapps.list")).unwrap(),
      list
    );
    assert_eq!(
      find_override(dir.path(), "GNOME", "io.github.techneut92.GPClient.desktop"),
      None
    );
  }
}
