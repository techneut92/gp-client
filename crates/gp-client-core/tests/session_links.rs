//! The sign-in in the default browser on Windows, from the page on loopback to the link that Windows starts a program
//! for: with a scheme of each test's own in the registry of the user, a local page in place of the identity provider,
//! and this test in place of the browser and of the program that a link starts.
#![cfg(windows)]

#[path = "session_harness.rs"]
mod harness;

use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use gp_client_core::identity::{AUTH_VIEW_BROWSER, AuthMethod};
use gp_client_core::session::ChallengeAnswer;
use gp_client_core::session::snapshot::{Challenge, ConnSnapshot, CoreEvent, HandlerStatus};
use gp_client_core::single_instance::{self, Instance};
use harness::{
  NAME, Session, WAIT, connected_state, dir, emit, expect, http, identity, isolated, pipe_name, reply, session_info,
  stopped, user_disconnect,
};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use windows_registry::CURRENT_USER;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

const SIGN_IN: &str = "un=alice&prelogin-cookie=cookie-ABCDEF";
/// What the links that a program is started for turned into, a line each.
const ANSWERS: &str = "answers";

/// No test: what a link starts, which does what `gp-client` does first.
#[test]
fn started_by_a_link() {
  let Some((scheme, data)) = std::env::args().find_map(|argument| {
    let (scheme, data) = argument.split_once(':')?;
    let ours = std::env::var("GP_CORE_TEST_PIPE").is_ok_and(|name| name == scheme);
    ours.then(|| (scheme.to_owned(), data.to_owned()))
  }) else {
    return;
  };
  let answer = match single_instance::acquire_as(
    &format!("{scheme}.start"),
    ["gp-client.exe".to_owned(), format!("globalprotectcallback:{data}")],
  ) {
    Instance::Forwarded { accepted: true } => "taken",
    Instance::Forwarded { accepted: false } => "refused",
    Instance::Primary(_) | Instance::Unguarded => "an app of its own",
  };
  let mut file = std::fs::OpenOptions::new()
    .create(true)
    .append(true)
    .open(dir().join(ANSWERS))
    .unwrap();
  writeln!(file, "{answer}").unwrap();
}

/// The next answer of a program that a link started.
struct Answers(usize);

impl Answers {
  async fn next(&mut self) -> String {
    let deadline = Instant::now() + WAIT;
    self.0 += 1;
    loop {
      let answers = std::fs::read_to_string(dir().join(ANSWERS)).unwrap_or_default();
      if let Some(answer) = answers.lines().nth(self.0 - 1) {
        return answer.to_owned();
      }
      assert!(Instant::now() < deadline, "the link started nothing");
      tokio::time::sleep(Duration::from_millis(20)).await;
    }
  }
}

fn link(data: &str) -> String {
  format!("{}:{data}", pipe_name())
}

fn registration() -> String {
  format!(r"Software\Classes\{}", pipe_name())
}

fn registered() -> bool {
  CURRENT_USER.open(registration()).is_ok()
}

/// Gives a link to Windows as Chromium does, in quotation marks.
#[expect(unsafe_code, reason = "ShellExecuteW")]
async fn open(link: String) {
  let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() };
  let opened = tokio::task::spawn_blocking(move || {
    let (verb, link) = (wide("open"), wide(&format!("\"{link}\"")));
    // SAFETY: both texts end in a zero and outlive the call; the others may be null.
    unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), link.as_ptr(), null(), null(), SW_HIDE) as usize }
  })
  .await
  .unwrap();
  assert!(opened > 32, "Windows did not open the link: {opened}");
}

/// Follows the pages from `url` as a browser does, up to the address that is no page.
async fn browse(url: &str) -> String {
  let mut url = url.to_owned();
  while url.starts_with("http://") {
    let page = http(&url, "GET").await.unwrap();
    url = page
      .lines()
      .find_map(|line| line.strip_prefix("Location: "))
      .unwrap_or_else(|| panic!("no redirect: {page}"))
      .to_owned();
  }
  url
}

/// The page of an identity provider that has signed the user in: it sends the browser on to `link`.
async fn identity_provider(link: String) -> String {
  let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
  let url = format!("http://{}/sso", listener.local_addr().unwrap());
  tokio::spawn(async move {
    while let Ok((mut stream, _)) = listener.accept().await {
      let _ = stream.read(&mut [0; 1024]).await;
      let page = format!("HTTP/1.1 302 Found\r\nLocation: {link}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
      let _ = stream.write_all(page.as_bytes()).await;
    }
  });
  url
}

/// `Probe`, answered with a sign-in at `page`.
fn prompt(page: &str) -> String {
  let prompt = json!({"kind": "saml", "samlMethod": "REDIRECT", "supportsBrowser": true, "samlRequest": page});
  [expect("Probe"), reply(json!({"kind": "prompt", "prompt": prompt}), 0)].join("\n")
}

/// The connect and the disconnect of a sign-in that worked.
fn connected() -> String {
  [
    expect("ConnectAuth"),
    reply(json!(1), 0),
    emit(1, connected_state(session_info(), "interactive")),
    user_disconnect(1),
  ]
  .join("\n")
}

/// A session with an identity that signs in with the browser, and the first GP Client that its links go to.
async fn session(scenario: &[String]) -> Session {
  let s = Session::start_text(&scenario.join("\n")).await;
  let mut browser = identity(AuthMethod::Saml);
  browser.auth_view = AUTH_VIEW_BROWSER.into();
  s.save(browser).await;
  let start = tokio::task::spawn_blocking(|| {
    single_instance::acquire_as(&format!("{}.start", pipe_name()), ["gp-client.exe".to_owned()])
  });
  let Instance::Primary(listener) = start.await.unwrap() else {
    panic!("the name of the test was taken");
  };
  single_instance::serve(listener, &s.core, || {});
  s
}

fn handler(c: &ConnSnapshot) -> Option<HandlerStatus> {
  match &c.challenge {
    Some(Challenge::BrowserWait { handler, .. }) => Some(handler.clone()),
    _ => None,
  }
}

/// Connects up to the wait for the browser; the page it opened and what the window shows of the links.
async fn wait_for_the_browser(s: &mut Session) -> (String, HandlerStatus) {
  s.core.connect(NAME);
  let url = s.open_url().await;
  let waiting = s.until("the browser wait", |c| handler(c).is_some()).await;
  (url, handler(&waiting).unwrap())
}

#[test]
fn a_link_of_the_browser_reaches_the_sign_in_that_waits() {
  isolated("a_link_of_the_browser_reaches_the_sign_in_that_waits", None, || async {
    let page = identity_provider(link(SIGN_IN)).await;
    let mut s = session(&[prompt(&page), connected()]).await;
    assert!(!registered());
    let (url, handler) = wait_for_the_browser(&mut s).await;
    assert_eq!(handler, HandlerStatus::Registered);
    let end = browse(&url).await;
    assert_eq!(end, link(SIGN_IN));
    open(end).await;
    assert_eq!(Answers(0).next().await, "taken");
    s.connected().await;
    assert!(!registered(), "the links stayed registered after the sign-in");
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// A link without an attempt that waits, of an attempt that was cancelled, without sign-in data, much too long, and one
/// that would add arguments: none ends the wait of the second attempt, and none becomes an app of its own.
#[test]
fn only_a_link_with_a_sign_in_ends_the_wait() {
  isolated("only_a_link_with_a_sign_in_ends_the_wait", None, || async {
    let page = identity_provider(link(SIGN_IN)).await;
    let mut s = session(&[prompt(&page), prompt(&page), connected()]).await;
    let mut answers = Answers(0);
    // Windows would ask the user for a program while the links are not registered.
    let start = |link: String| {
      let started = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "started_by_a_link", "--nocapture", &link])
        .status();
      assert!(started.unwrap().success());
    };
    start(link(SIGN_IN));
    assert_eq!(answers.next().await, "refused", "nobody signs in");

    let (first, _) = wait_for_the_browser(&mut s).await;
    assert!(registered());
    s.core.disconnect();
    s.ended_by_user().await;
    stopped(&first).await;
    assert!(!registered(), "the links stayed registered after a cancel");
    start(link(SIGN_IN));
    assert_eq!(answers.next().await, "refused", "the attempt was cancelled");

    let (second, _) = wait_for_the_browser(&mut s).await;
    assert_ne!(first, second);
    for data in [
      "no-sign-in-data".to_owned(),
      format!("un=alice&prelogin-cookie={}", "x".repeat(20_000)),
      "x\" show \"y".to_owned(),
    ] {
      open(link(&data)).await;
      assert_eq!(answers.next().await, "refused", "{} bytes", data.len());
      loop {
        if let CoreEvent::CallbackRejected = tokio::time::timeout(WAIT, s.events.recv()).await.unwrap().unwrap() {
          break;
        }
      }
      assert!(handler(&s.conn.borrow()).is_some(), "the wait ended");
    }
    open(browse(&second).await).await;
    assert_eq!(answers.next().await, "taken");
    s.connected().await;
    start(link(SIGN_IN));
    assert_eq!(answers.next().await, "refused", "the sign-in was over");
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}

/// Such as the official client. The user pastes the link.
#[test]
fn links_of_another_program_stay_with_it() {
  isolated("links_of_another_program_stay_with_it", None, || async {
    let other: PathBuf = std::env::current_exe().unwrap();
    let command = format!("\"{}\" --list", other.display());
    let key = |path: &str| {
      let mut options = CURRENT_USER.options();
      options.read().write().create().volatile();
      options.open(format!(r"{}{path}", registration())).unwrap()
    };
    key("").set_string("URL Protocol", "").unwrap();
    key(r"\shell").set_string("", "open").unwrap();
    key(r"\shell\open\command").set_string("", &command).unwrap();

    let page = identity_provider(link(SIGN_IN)).await;
    let mut s = session(&[prompt(&page), connected()]).await;
    let (_, handler) = wait_for_the_browser(&mut s).await;
    assert_eq!(handler, HandlerStatus::OtherProgram);
    s.answer(ChallengeAnswer::PastedCallback(format!(
      "globalprotectcallback:{SIGN_IN}"
    )));
    s.connected().await;
    let left = CURRENT_USER.open(format!(r"{}\shell\open\command", registration()));
    assert_eq!(left.unwrap().get_string("").unwrap(), command);
    s.disconnect_and_wait().await;
    s.finish().await;
  });
}
