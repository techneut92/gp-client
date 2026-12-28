//! The sign-in helper cases of design 7.7: the real binary on a headless desktop of its own, against a local test
//! server. Never the network, the user's display or the user's session bus.
#![cfg(any(target_os = "linux", windows))]

mod support;

#[cfg(target_os = "linux")]
use std::io::{BufRead, BufReader};
#[cfg(target_os = "linux")]
use std::net::TcpStream;
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener};
#[cfg(target_os = "linux")]
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::process::Command;
use std::process::Stdio;
use std::time::{Duration, Instant};

use gp_protocol::{CertificateReason, Failure, FailureKind, ProxyOptions, SamlMethod, Secret};
use gp_sso::contract::{
  CompletionSource, MAX_REQUEST_LEN, RetryReason, SameSite, SessionCookie, SsoRequest, SsoResult,
};

#[cfg(target_os = "linux")]
use support::desktop::WmRequest;
use support::desktop::{ANY, Backend, Desktop, Key, backends};
use support::helper::{Ended, Helper, LONG, request};
#[cfg(target_os = "linux")]
use support::network::{NameServer, in_own_network};
use support::process::command;
#[cfg(target_os = "linux")]
use support::process::{command_line, gone, kill, web_processes};
use support::proxy::{Kind, Policy, Proxy};
use support::server::{Pki, Request, Response, Server};
use support::{base64, gui};

const LOCAL: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 1);
const OTHER: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const STATUS_OK: &str = "<saml-auth-status>1</saml-auth-status><saml-username>tester</saml-username>\
                         <prelogin-cookie>cookie-ABCDEF</prelogin-cookie>";
/// Time for GTK to draw a window it just mapped, before input goes to it.
const SETTLED: Duration = Duration::from_millis(700);
/// Focuses the page's first link or button, so Return activates it as a user would.
const FOCUS_FIRST: &str = "<script>document.querySelector('a, button').focus()</script>";
/// Cookie attributes of an identity provider session that outlives the browser, and of one that does not.
const LASTING: &str = "Max-Age=3600; Path=/; HttpOnly";
const SESSION_ONLY: &str = "Path=/; HttpOnly";
/// The helper's bound on the server's first answer to each load of the request.
const FIRST_LOAD_BOUND: Duration = Duration::from_secs(30);

fn callback() -> String {
  let document = format!("<html>{STATUS_OK}</html>");
  format!("globalprotectcallback:{}", base64(&document))
}

fn page(body: &str) -> Response {
  Response::html(format!(
    "<!doctype html><html><head><title>IdP</title></head><body>{body}</body></html>"
  ))
}

/// A page a user would sign in on, which moves on to `/done` after `ms`.
fn interactive(ms: u64) -> Response {
  page(&format!(
    "<p>Sign in</p><script>setTimeout(() => location.href = '/done', {ms})</script>"
  ))
}

/// A server that completes silently for a request carrying cookie `name=value`, and otherwise sets that cookie with
/// `attributes` on an interactive page.
fn cookie_gated(
  name: &'static str,
  value: &'static str,
  attributes: &'static str,
) -> impl Fn(&Request) -> Response + Send + Sync {
  move |req| match req.route() {
    "/saml" if req.cookie(name) == Some(value) => Response::redirect(callback()),
    "/saml" => interactive(2500).header("set-cookie", format!("{name}={value}; {attributes}")),
    "/done" => Response::redirect(callback()),
    _ => Response::not_found(),
  }
}

/// Whether `data` keeps a cookie with this name on disk.
#[cfg(target_os = "linux")]
fn keeps(data: &Path, cookie: &str) -> bool {
  let jar = std::fs::read_to_string(data.join("cookies")).unwrap_or_default();
  jar.lines().any(|line| line.contains(&format!("\t{cookie}\t")))
}

#[cfg(windows)]
fn keeps(data: &Path, cookie: &str) -> bool {
  let path = data.join("EBWebView/Default/Network/Cookies");
  let store = std::cell::OnceCell::new();
  // WebView2 lets nobody read the file until its last process ended.
  wait_for("the cookie file", LONG, || match std::fs::read(&path) {
    Ok(read) => store.set(read).is_ok(),
    Err(err) => err.kind() == std::io::ErrorKind::NotFound,
  });
  let store = store.into_inner().unwrap_or_default();
  store.windows(cookie.len()).any(|name| name == cookie.as_bytes())
}

fn success(ended: &Ended, source: CompletionSource) -> Vec<String> {
  match ended.result() {
    SsoResult::Success { data, origins, .. } => {
      assert_eq!(data.username, "tester");
      assert_eq!(data.prelogin_cookie.as_ref().map(Secret::expose), Some("cookie-ABCDEF"));
      assert_eq!(data.source, source, "{}", ended.stderr);
      origins
    }
    other => panic!("not a success: {other:?}\n{}", ended.stderr),
  }
}

fn session_cookies(ended: &Ended) -> Vec<SessionCookie> {
  match ended.result() {
    SsoResult::Success { session_cookies, .. } => session_cookies,
    other => panic!("not a success: {other:?}\n{}", ended.stderr),
  }
}

fn failure(ended: &Ended) -> Failure {
  match ended.result() {
    SsoResult::Failed { failure } => failure,
    other => panic!("not a failure: {other:?}\n{}", ended.stderr),
  }
}

/// The address once the load that failed with `status` has finished, as the helper last noted it. WebView2 says why a load
/// failed around its end, so there the status is what comes last.
fn address_after_failure(helper: &Helper, status: &str) -> String {
  wait_for("the failed load to finish", LONG, || {
    helper
      .stderr()
      .split_once(status)
      .is_some_and(|(_, after)| cfg!(windows) || after.contains("] finished "))
  });
  helper
    .stderr()
    .lines()
    .rev()
    .find_map(|line| {
      line
        .split_once("the address shows ")
        .map(|(_, address)| address.to_owned())
    })
    .unwrap_or_default()
}

/// One silent run against `server`'s `/saml`; returns what it ended with and whether a window was mapped.
fn run(desktop: &Desktop, server: &Server, data: &Path) -> (Ended, bool) {
  let mut helper = Helper::start(desktop, &request(SamlMethod::Redirect, server.url("/saml"), data));
  let ended = helper.wait(LONG);
  let mapped = helper.mapped(desktop);
  (ended, mapped)
}

#[cfg(target_os = "linux")]
#[test]
fn version_names_the_toolkits() {
  let mut helper = Helper::bare(&["--version"], b"");
  let ended = helper.wait(LONG);
  assert_eq!(ended.code, Some(0));
  let line = ended.stdout.trim();
  let rest = line
    .strip_prefix(&format!("gp-client-sso {} (GTK 4.", gp_sso::APP_VERSION))
    .unwrap();
  assert!(rest.contains(", WebKitGTK 2.") && rest.ends_with(')'), "{line}");
}

#[test]
fn bad_requests_fail_as_internal() {
  let good = serde_json::to_value(request(
    SamlMethod::Redirect,
    "https://idp.example.com/sso",
    Path::new("/tmp/x"),
  ))
  .unwrap();
  let mut wrong_version = good.clone();
  wrong_version["v"] = 2.into();
  let mut unknown = good.clone();
  unknown["strings"]["extra"] = "x".into();
  let mut oversize = good.clone();
  oversize["server"] = "x".repeat(MAX_REQUEST_LEN).into();
  let cases: [(&[&str], Vec<u8>); 5] = [
    (&[], format!("{wrong_version}\n").into_bytes()),
    (&[], format!("{unknown}\n").into_bytes()),
    (&[], format!("{oversize}\n").into_bytes()),
    (&[], Vec::new()),
    (&["--probe"], format!("{good}\n").into_bytes()),
  ];
  for (args, input) in cases {
    let mut helper = Helper::bare(args, &input);
    helper.close_stdin();
    let ended = helper.wait(LONG);
    let failure = failure(&ended);
    assert_eq!(failure.kind, FailureKind::Internal);
    assert_eq!(failure.server, None);
  }
}

/// A page that posts `field` to `action` as soon as it loads, as the POST binding and an IdP's response do.
fn auto_post(action: &str, field: &str) -> String {
  format!(
    "<html><body><form method=\"post\" action=\"{action}\"><input type=\"hidden\" name=\"{field}\" \
     value=\"cmVxdWVzdA==\"></form><script>document.forms[0].submit()</script></body></html>"
  )
}

#[test]
fn post_binding_posts_its_form_and_reports_every_origin() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let next = Server::http(OTHER, |req| match req.route() {
      "/continue" => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let onward = next.url("/continue");
    let server = Server::http(LOCAL, move |req| match (req.method.as_str(), req.route()) {
      ("POST", "/acs") => Response::redirect(onward.clone()),
      _ => Response::not_found(),
    });
    let form = auto_post(&server.url("/acs"), "SAMLRequest");
    let mut helper = Helper::start(&desktop, &request(SamlMethod::Post, form, &desktop.dir("data")));
    let ended = helper.wait(LONG);
    assert_eq!(
      success(&ended, CompletionSource::Callback),
      [server.origin(), next.origin()],
      "{}",
      ended.stderr
    );
    assert!(server.served("/acs") && next.served("/continue"));
    assert!(!helper.mapped(&desktop), "{backend:?}\n{}", ended.stderr);
  }
}

#[test]
fn completion_in_response_headers() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |_| {
      page("<p>Signed in</p>")
        .header("saml-auth-status", "1")
        .header("saml-username", "tester")
        .header("prelogin-cookie", "cookie-ABCDEF")
    });
    let (ended, mapped) = run(&desktop, &server, &desktop.dir("data"));
    success(&ended, CompletionSource::Headers);
    assert!(!mapped, "{backend:?}\n{}", ended.stderr);
  }
}

#[test]
fn completion_in_an_html_comment() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |_| page(&format!("<p>Done</p><!-- {STATUS_OK} -->")));
    let (ended, mapped) = run(&desktop, &server, &desktop.dir("data"));
    success(&ended, CompletionSource::Body);
    assert!(!mapped, "{backend:?}\n{}", ended.stderr);
  }
}

#[test]
fn interactive_page_shows_the_window_once_settled() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |req| match req.route() {
      "/saml" => interactive(4000),
      "/done" => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let mut helper = Helper::start(
      &desktop,
      &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
    );
    let mapped = helper.expect_mapped(&desktop, LONG);
    let ended = helper.wait(LONG);
    success(&ended, CompletionSource::Callback);
    assert!(helper.saw("showing the window: the page settled"), "{}", ended.stderr);
    assert!(mapped >= Duration::from_secs(1), "{backend:?}: mapped after {mapped:?}");
    assert!(
      ended.elapsed >= Duration::from_secs(4) && mapped < ended.elapsed,
      "{backend:?}"
    );
  }
}

fn rejected_then(backend: Backend, keys: &[Key]) -> (Ended, Server) {
  let desktop = Desktop::with_keyboard(backend);
  let server = Server::http(LOCAL, |_| page("<saml-auth-status>-1</saml-auth-status>"));
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_note("status Rejected(\"-1\")", LONG);
  helper.expect_mapped(&desktop, LONG);
  std::thread::sleep(SETTLED);
  desktop.press(keys);
  (helper.wait(LONG), server)
}

#[test]
fn rejected_status_then_cancel() {
  let _gui = gui();
  for backend in backends() {
    let (ended, server) = rejected_then(backend, &[Key::Tab, Key::Return]);
    assert_eq!(
      ended.result(),
      SsoResult::Rejected {
        status: "-1".into(),
        origins: vec![server.origin()]
      },
      "{backend:?}"
    );
  }
}

#[test]
fn rejected_status_then_try_again() {
  let _gui = gui();
  for backend in backends() {
    let (ended, server) = rejected_then(backend, &[Key::Return]);
    assert_eq!(
      ended.result(),
      SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins: vec![server.origin()]
      },
      "{backend:?}"
    );
  }
}

#[test]
fn temporarily_unavailable_retries_on_the_first_attempt() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |_| page("<h1>Temporarily Unavailable</h1>"));
    let (ended, mapped) = run(&desktop, &server, &desktop.dir("data"));
    assert_eq!(
      ended.result(),
      SsoResult::Retry {
        reason: RetryReason::TemporarilyUnavailable,
        origins: vec![server.origin()]
      }
    );
    assert!(
      (Duration::from_secs(1)..Duration::from_secs(8)).contains(&ended.elapsed),
      "{:?}",
      ended.elapsed
    );
    assert!(!mapped, "{backend:?}\n{}", ended.stderr);
  }
}

#[test]
fn load_failure_retries_on_the_first_attempt() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let closed = std::net::TcpListener::bind((LOCAL, 0)).unwrap().local_addr().unwrap();
    let mut helper = Helper::start(
      &desktop,
      &request(
        SamlMethod::Redirect,
        format!("http://{closed}/saml"),
        &desktop.dir("data"),
      ),
    );
    let ended = helper.wait(LONG);
    assert!(
      matches!(
        ended.result(),
        SsoResult::Retry {
          reason: RetryReason::LoadFailed,
          ..
        }
      ),
      "{}",
      ended.stderr
    );
    assert!(!helper.mapped(&desktop), "{backend:?}\n{}", ended.stderr);
  }
}

/// Try again there reports no origins, unlike Try again on a rejected sign-in: the identity provider rejected nothing,
/// so GP Client keeps its session (design 2.3).
#[test]
fn temporarily_unavailable_on_a_relaunch_offers_try_again_and_cancel() {
  let _gui = gui();
  for backend in backends() {
    for keys in [&[Key::Return][..], &[Key::Tab, Key::Return][..]] {
      let desktop = Desktop::with_keyboard(backend);
      let server = Server::http(LOCAL, |_| page("<h1>Temporarily Unavailable</h1>"));
      let mut relaunch = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
      relaunch.attempt = 2;
      let mut helper = Helper::start(&desktop, &relaunch);
      helper.expect_note("status Starting, row shown", LONG);
      helper.expect_mapped(&desktop, LONG);
      helper.expect_note("status Failed, row shown", LONG);
      std::thread::sleep(SETTLED);
      desktop.press(keys);
      let ended = helper.wait(LONG);
      if keys.len() == 1 {
        assert_eq!(
          ended.result(),
          SsoResult::Retry {
            reason: RetryReason::UserRequested,
            origins: vec![]
          },
          "{backend:?}"
        );
      } else {
        let failure = failure(&ended);
        assert_eq!(failure.kind, FailureKind::SignInLoadFailed, "{backend:?}");
        assert_eq!(failure.server, Some(server.authority()), "{backend:?}");
      }
    }
  }
}

#[test]
fn ignored_tls_errors_complete_with_the_bypass_notice() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let pki = Pki::new();
    let server = Server::https(LOCAL, pki.server(true), |_| Response::redirect(callback()));
    let mut bypass = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
    bypass.ignore_tls_errors = true;
    let mut helper = Helper::start(&desktop, &bypass);
    let ended = helper.wait(LONG);
    success(&ended, CompletionSource::Callback);
    assert!(helper.saw("status Idle, row shown"), "{}", ended.stderr);
  }
}

#[cfg(target_os = "linux")]
fn register_okta_handler(desktop: &Desktop) -> std::path::PathBuf {
  let marker = desktop.dir("okta").join("launched");
  let script = desktop.dir("bin").join("okta-handler");
  std::fs::write(&script, format!("#!/bin/sh\necho launched > '{}'\n", marker.display())).unwrap();
  std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
  let applications = desktop.data_home().join("applications");
  std::fs::create_dir_all(&applications).unwrap();
  std::fs::write(
    applications.join("gp-test-okta.desktop"),
    format!(
      "[Desktop Entry]\nType=Application\nName=Okta test handler\nExec={} %u\n\
       MimeType=x-scheme-handler/com-okta-authenticator;\nNoDisplay=true\n",
      script.display()
    ),
  )
  .unwrap();
  std::fs::write(
    desktop.config_dir().join("mimeapps.list"),
    "[Default Applications]\nx-scheme-handler/com-okta-authenticator=gp-test-okta.desktop\n",
  )
  .unwrap();
  marker
}

fn wait_for(what: &str, timeout: Duration, done: impl Fn() -> bool) {
  let deadline = Instant::now() + timeout;
  while !done() {
    assert!(Instant::now() < deadline, "timed out waiting for {what}");
    std::thread::sleep(Duration::from_millis(50));
  }
}

#[cfg(target_os = "linux")]
#[test]
fn new_windows_open_in_place_and_okta_is_handed_off() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::with_keyboard(backend);
    let marker = register_okta_handler(&desktop);
    let server = Server::http(LOCAL, move |req| match req.route() {
      "/saml" => page(&format!(
        "<button onclick=\"window.open('/popup')\">Continue</button>{FOCUS_FIRST}"
      )),
      "/popup" => page(&format!(
        "<a href=\"com-okta-authenticator:/verify?challenge=1\">Open Okta Verify</a>{FOCUS_FIRST}"
      )),
      _ => Response::not_found(),
    });
    let mut helper = Helper::start(
      &desktop,
      &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
    );
    helper.expect_mapped(&desktop, LONG);
    std::thread::sleep(SETTLED);
    desktop.press(&[Key::Return]);
    helper.expect_note("opens in this one", LONG);
    wait_for("the popup page", LONG, || server.served("/popup"));
    wait_for("the popup page to finish", LONG, || {
      helper
        .stderr()
        .matches(&format!("finished {}", server.origin()))
        .count()
        >= 2
    });
    std::thread::sleep(SETTLED);
    desktop.press(&[Key::Return]);
    helper.expect_note("handing the sign-in to Okta FastPass", LONG);
    wait_for("the Okta handler", LONG, || marker.exists());
    std::thread::sleep(Duration::from_millis(500));
    assert!(helper.running(), "{backend:?}\n{}", helper.stderr());
    assert_eq!(
      helper.toplevels(&desktop),
      1,
      "{backend:?}: a second window was created"
    );
    helper.close_stdin();
    let ended = helper.wait(LONG);
    assert_eq!(ended.code, Some(1));
    assert!(ended.stdout.is_empty());
  }
}

#[test]
fn a_form_posted_to_a_new_window_is_posted_in_place() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::with_keyboard(backend);
    let server = Server::http(LOCAL, move |req| match (req.method.as_str(), req.route()) {
      (_, "/saml") => page(&format!(
        "<form method=\"post\" target=\"_blank\" action=\"/continue\"><input type=\"hidden\" name=\"state\" \
         value=\"s-1\"><button>Continue</button></form>{FOCUS_FIRST}"
      )),
      ("POST", "/continue") if req.body == "state=s-1" => Response::redirect(callback()),
      _ => page("<h1>Temporarily Unavailable</h1>"),
    });
    let mut helper = Helper::start(
      &desktop,
      &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
    );
    helper.expect_mapped(&desktop, LONG);
    std::thread::sleep(SETTLED);
    desktop.press(&[Key::Return]);
    let ended = helper.wait(LONG);
    success(&ended, CompletionSource::Callback);
    assert!(helper.saw("opens in this one"), "{}", ended.stderr);
    let posts: Vec<(String, String)> = server
      .requests()
      .into_iter()
      .filter(|req| req.route() == "/continue")
      .map(|req| (req.method, req.body))
      .collect();
    assert_eq!(posts, [("POST".to_owned(), "state=s-1".to_owned())], "{backend:?}");
    assert_eq!(
      helper.toplevels(&desktop),
      1,
      "{backend:?}: a second window was created"
    );
  }
}

/// A new window's request loads in place, and until its page commits the address keeps naming the page shown.
#[test]
fn a_new_window_names_its_server_only_once_its_page_commits() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::with_keyboard(backend);
    let stalled = Server::http(OTHER, |_| Response::held());
    let target = stalled.url("/common/oauth2/authorize?client_id=x");
    let server = Server::http(LOCAL, move |req| match req.route() {
      "/saml" => page(&format!(
        "<a target=\"_blank\" href=\"{target}\">Continue</a>{FOCUS_FIRST}"
      )),
      _ => Response::not_found(),
    });
    let mut helper = Helper::start(
      &desktop,
      &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
    );
    helper.expect_mapped(&desktop, LONG);
    helper.expect_note(&format!("the address shows {}", server.authority()), LONG);
    std::thread::sleep(SETTLED);
    desktop.press(&[Key::Return]);
    helper.expect_note("opens in this one", LONG);
    wait_for("the new window's request", LONG, || {
      stalled.served("/common/oauth2/authorize")
    });
    std::thread::sleep(SETTLED);
    assert!(
      !helper.saw(&format!("the address shows {}", stalled.authority())),
      "{backend:?}: the address names a server whose page is not shown\n{}",
      helper.stderr()
    );
    helper.close_stdin();
    assert_eq!(helper.wait(LONG).code, Some(1));
  }
}

#[cfg(target_os = "linux")]
#[test]
fn pages_cannot_go_fullscreen() {
  let _gui = gui();
  let desktop = Desktop::with_keyboard(Backend::X11);
  let server = Server::http(LOCAL, move |req| match req.route() {
    "/saml" => page(&format!(
      "<button onclick=\"try {{ document.documentElement.requestFullscreen().then(\
       () => location.href = '/entered', () => location.href = '/refused') }} catch (e) {{ \
       location.href = '/refused' }}\">Continue</button>{FOCUS_FIRST}"
    )),
    "/refused" => Response::redirect(callback()),
    _ => page("<p>Full screen</p>"),
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_mapped(&desktop, LONG);
  std::thread::sleep(SETTLED);
  desktop.press(&[Key::Return]);
  wait_for("the page to try full screen", LONG, || {
    server.served("/refused") || server.served("/entered") || !desktop.wm_requests(WmRequest::Fullscreen).is_empty()
  });
  assert!(
    desktop.wm_requests(WmRequest::Fullscreen).is_empty(),
    "the window went full screen, which hides its address\n{}",
    helper.stderr()
  );
  assert!(!server.served("/entered"), "the page went full screen");
  let ended = helper.wait(LONG);
  success(&ended, CompletionSource::Callback);
}

#[cfg(target_os = "linux")]
#[test]
fn killed_parent_ends_the_helper() {
  let _gui = gui();
  for backend in backends() {
    killed_parent_on(backend);
  }
}

#[cfg(target_os = "linux")]
fn killed_parent_on(backend: Backend) {
  let desktop = Desktop::new(backend);
  let server = Server::http(LOCAL, |_| interactive(600_000));
  let line = serde_json::to_string(&request(
    SamlMethod::Redirect,
    server.url("/saml"),
    &desktop.dir("data"),
  ))
  .unwrap();
  let mut parent = Command::new("bash");
  desktop.apply(&mut parent);
  parent
    .env("REQUEST", line)
    .args([
      "-c",
      r#"coproc SSO { exec "$@"; }; printf '%s\n' "$REQUEST" >&"${SSO[1]}"; echo "$SSO_PID"; wait"#,
      "bash",
    ])
    .args(command_line(Some(&desktop)))
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .process_group(0);
  let mut parent = parent.spawn().unwrap();
  let mut pid = String::new();
  BufReader::new(parent.stdout.take().unwrap())
    .read_line(&mut pid)
    .unwrap();
  let pid: u32 = pid.trim().parse().unwrap();
  wait_for("the sign-in page", LONG, || server.served("/saml"));
  std::thread::sleep(SETTLED);
  assert!(!gone(pid));
  kill(parent.id());
  let killed = Instant::now();
  let _ = parent.wait();
  while !gone(pid) && killed.elapsed() < Duration::from_secs(1) {
    std::thread::sleep(Duration::from_millis(10));
  }
  let ended = gone(pid);
  let _ = Command::new("kill")
    .args(["-KILL", "--", &format!("-{}", parent.id())])
    .stderr(Stdio::null())
    .status();
  assert!(ended, "{backend:?}: the helper outlived its parent by more than 1 s");
}

/// Two ports nothing listens on.
fn free_ports() -> [u16; 2] {
  let listeners = [(); 2].map(|()| TcpListener::bind((LOCAL, 0)).unwrap());
  listeners.map(|listener| listener.local_addr().unwrap().port())
}

#[cfg(target_os = "linux")]
#[test]
fn web_process_crash_is_reported_and_the_web_process_is_sandboxed() {
  let _gui = gui();
  for backend in backends() {
    let ports = free_ports();
    let inspectors = ports.map(|port| format!("{LOCAL}:{port}"));
    let weakening = [
      ("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1"),
      ("WEBKIT_INSPECTOR_SERVER", inspectors[0].as_str()),
      ("WEBKIT_INSPECTOR_HTTP_SERVER", inspectors[1].as_str()),
    ];
    for inherited in [&[][..], &weakening[..]] {
      let desktop = Desktop::new(backend);
      let server = Server::http(LOCAL, |_| interactive(600_000));
      let mut helper = Helper::start_with(
        &desktop,
        &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
        inherited,
      );
      helper.expect_note(&format!("finished {}", server.origin()), LONG);
      let case = format!("{backend:?} with {inherited:?}");
      let web = web_processes(helper.pid());
      assert!(!web.is_empty(), "{case}: no web process found");
      let own = std::fs::read_link(format!("/proc/{}/ns/pid", helper.pid())).unwrap();
      let stderr = |pid: u32| std::fs::read_link(format!("/proc/{pid}/fd/2")).unwrap();
      for &pid in &web {
        let namespace = std::fs::read_link(format!("/proc/{pid}/ns/pid")).unwrap();
        assert_ne!(
          namespace, own,
          "{case}: the web process {pid} runs outside the WebKit sandbox"
        );
        // GP Client's render recovery (design 2.5) reads the web process's GBM errors on the helper's stderr.
        assert_eq!(
          stderr(pid),
          stderr(helper.pid()),
          "{case}: the web process {pid} writes its errors elsewhere"
        );
        if let Ok(environ) = std::fs::read(format!("/proc/{pid}/environ")) {
          let environ = String::from_utf8_lossy(&environ);
          for (name, _) in weakening {
            assert!(!environ.contains(name), "{case}: {name}");
          }
        }
      }
      for (name, _) in weakening {
        assert_eq!(
          helper.saw(&format!("{name} is ignored")),
          !inherited.is_empty(),
          "{case}: {name}"
        );
      }
      for port in ports {
        assert!(
          TcpStream::connect((LOCAL, port)).is_err(),
          "{case}: a remote inspector listens on port {port}"
        );
      }
      for pid in web {
        kill(pid);
      }
      let ended = helper.wait(LONG);
      assert_eq!(failure(&ended).kind, FailureKind::SignInCrashed, "{case}");
    }
  }
}

/// Case 16 with a cookie that ends with the browser session: the cookie file does not keep it, so it reaches the next
/// run only through the result and the next request, as GP Client passes it on.
#[test]
fn session_only_cookies_reach_the_next_run_through_the_result() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let data = desktop.dir("data");
    let server = Server::http(LOCAL, cookie_gated("idp_session", "session-1", SESSION_ONLY));
    let signed_in = |cookies: Vec<SessionCookie>| {
      let mut request = request(SamlMethod::Redirect, server.url("/saml"), &data);
      request.session_cookies = cookies;
      let mut helper = Helper::start(&desktop, &request);
      let ended = helper.wait(LONG);
      success(&ended, CompletionSource::Callback);
      assert!(!ended.stderr.contains("session-1"), "{}", ended.stderr);
      (session_cookies(&ended), helper.mapped(&desktop), ended.stderr)
    };

    let (cookies, mapped, _) = signed_in(Vec::new());
    assert!(mapped, "{backend:?}: the first run signed in silently");
    assert_eq!(cookies.len(), 1, "{cookies:?}");
    let cookie = &cookies[0];
    assert_eq!(
      (cookie.name.as_str(), cookie.value.expose(), cookie.domain.clone()),
      ("idp_session", "session-1", LOCAL.to_string())
    );
    assert!(cookie.http_only && !cookie.secure, "{cookie:?}");
    assert!(!keeps(&data, "idp_session"));

    let (again, mapped, stderr) = signed_in(cookies.clone());
    assert!(!mapped, "{backend:?}: the session cookie was not used\n{stderr}");
    assert_eq!(again, cookies, "{backend:?}: the cookie is handed on unchanged");
    assert!(!keeps(&data, "idp_session"));

    let (_, mapped, _) = signed_in(Vec::new());
    assert!(mapped, "{backend:?}: a run without the cookie signed in silently");
  }
}

#[test]
fn forget_origins_removes_only_the_listed_site() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let data = desktop.dir("data");
    let forgotten = Server::http(LOCAL, cookie_gated("idp_session", "session-1", LASTING));
    let kept = Server::http(OTHER, cookie_gated("idp_session", "session-2", LASTING));
    for server in [&forgotten, &kept] {
      let (ended, mapped) = run(&desktop, server, &data);
      success(&ended, CompletionSource::Callback);
      assert!(mapped, "{backend:?}");
    }
    let mut forget = request(SamlMethod::Redirect, forgotten.url("/saml"), &data);
    forget.forget_origins = vec![forgotten.origin()];
    let mut helper = Helper::start(&desktop, &forget);
    let ended = helper.wait(LONG);
    success(&ended, CompletionSource::Callback);
    assert!(helper.saw("forgot the website data of 127.0.0.1"), "{}", ended.stderr);
    assert!(
      helper.mapped(&desktop),
      "{backend:?}: the forgotten site signed in silently"
    );
    let (ended, mapped) = run(&desktop, &kept, &data);
    success(&ended, CompletionSource::Callback);
    assert!(!mapped, "{backend:?}: the other site's sign-in was forgotten too");
  }
}

#[cfg(target_os = "linux")]
#[test]
fn reads_a_cookie_jar_written_by_1_6_1() {
  let _gui = gui();
  let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cookies-1.6.1");
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let (data, cache) = (desktop.dir("data"), desktop.dir("cache"));
    std::fs::copy(&fixture, data.join("cookies")).unwrap();
    for (path, mode) in [(&data, 0o755), (&cache, 0o755), (&data.join("cookies"), 0o644)] {
      std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }
    let server = Server::http(LOCAL, cookie_gated("gp_idp_session", "cookie-ABCDEF", LASTING));
    let mut upgrade = request(SamlMethod::Redirect, server.url("/saml"), &data);
    upgrade.cache_dir.clone_from(&cache);
    let mut helper = Helper::start(&desktop, &upgrade);
    let ended = helper.wait(LONG);
    let mapped = helper.mapped(&desktop);
    success(&ended, CompletionSource::Callback);
    for dir in [&data, &cache] {
      let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
      assert_eq!(mode, 0o700, "{backend:?}: {} is {mode:o}", dir.display());
    }
    assert!(!mapped, "{backend:?}: the 1.6.1 cookie was not used\n{}", ended.stderr);
    let sent = server
      .requests()
      .into_iter()
      .find(|req| req.route() == "/saml")
      .unwrap();
    assert_eq!(sent.cookie("gp_idp_session"), Some("cookie-ABCDEF"));
    let jar = std::fs::read_to_string(data.join("cookies")).unwrap();
    assert!(jar.contains("\tother_idp\tcookie-OTHER1\t"), "{jar}");
  }
}

#[test]
fn ca_bundle_fallback_posts_again_to_a_second_host() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let pki = Pki::new();
    let portal = Server::https(OTHER, pki.server(false), |req| {
      match (req.method.as_str(), req.route()) {
        ("POST", "/acs") if req.body.contains("SAMLResponse=") => Response::redirect(callback()),
        _ => page("<h1>Temporarily Unavailable</h1>"),
      }
    });
    let acs = portal.url("/acs");
    let idp = Server::https(LOCAL, pki.server(false), move |req| match req.route() {
      "/saml" => Response::html(auto_post(&acs, "SAMLResponse")),
      _ => Response::not_found(),
    });
    let mut fallback = request(SamlMethod::Redirect, idp.url("/saml"), &desktop.dir("data"));
    fallback.ca_files = vec![pki.write_ca(&desktop.dir("ca"))];
    let mut helper = Helper::start(&desktop, &fallback);
    let ended = helper.wait(LONG);
    assert_eq!(
      success(&ended, CompletionSource::Callback),
      [idp.origin(), portal.origin()]
    );
    assert_eq!(
      ended.stderr.matches("trusted by a CA bundle").count(),
      2,
      "{}",
      ended.stderr
    );
    let methods: Vec<String> = portal.requests().into_iter().map(|req| req.method).collect();
    assert_eq!(methods, ["POST"], "{backend:?}: the portal saw {methods:?}");
  }
}

/// Headers that announce a sign-in without a usable cookie, and the data in the page only once it has loaded.
#[test]
fn page_data_counts_when_the_headers_hold_none() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |req| match req.route() {
      "/saml" => page(&format!(
        "<img src=\"/slow.png\"><script>addEventListener('load', () => \
         document.body.insertAdjacentHTML('beforeend', atob('{}')))</script>",
        base64(STATUS_OK)
      ))
      .header("saml-auth-status", "1")
      .header("saml-username", "tester")
      .header("prelogin-cookie", "short"),
      "/slow.png" => Response::not_found().after(Duration::from_millis(800)),
      _ => Response::not_found(),
    });
    let (ended, mapped) = run(&desktop, &server, &desktop.dir("data"));
    success(&ended, CompletionSource::Body);
    assert!(!mapped, "{backend:?}\n{}", ended.stderr);
  }
}

#[test]
fn a_post_relaunch_restarts_until_the_identity_provider_page_commits() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |req| match (req.method.as_str(), req.route()) {
      ("POST", "/sso") => interactive(1500),
      (_, "/done") => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let mut relaunch = request(
      SamlMethod::Post,
      auto_post(&server.url("/sso"), "SAMLRequest"),
      &desktop.dir("data"),
    );
    relaunch.attempt = 2;
    let mut helper = Helper::start(&desktop, &relaunch);
    let ended = helper.wait(LONG);
    success(&ended, CompletionSource::Callback);
    let committed = ended.stderr.find(&format!("committed {}", server.origin()));
    let idle = ended.stderr.find("status Idle, row hidden");
    assert!(
      committed.is_some() && idle > committed,
      "{backend:?}: Restarting did not last until the page committed\n{}",
      ended.stderr
    );
  }
}

/// A relaunch whose posted form has no answer within the bound fails, and the load stops: an answer that comes later
/// never loads behind the Failed row, moves the address or reaches the next server.
#[test]
fn a_stalled_post_on_a_relaunch_fails_after_the_bound_and_stops() {
  let _gui = gui();
  let desktop = Desktop::with_keyboard(ANY);
  let next = Server::http(LOCAL, |_| Response::redirect(callback()));
  let onward = next.url("/acs");
  let late = FIRST_LOAD_BOUND + Duration::from_secs(2);
  let stalled = Server::http(OTHER, move |_| Response::redirect(onward.clone()).after(late));
  let mut relaunch = request(
    SamlMethod::Post,
    auto_post(&stalled.url("/sso"), "SAMLRequest"),
    &desktop.dir("data"),
  );
  relaunch.attempt = 2;
  let mut helper = Helper::start(&desktop, &relaunch);
  helper.expect_note("status Starting, row shown", LONG);
  wait_for("the posted form", LONG, || stalled.served("/sso"));
  helper.expect_note("status Failed, row shown", LONG);
  assert!(
    !helper.saw("status Idle"),
    "Restarting ended before the post was answered\n{}",
    helper.stderr()
  );
  helper.expect_note("the load that did not answer is stopped", LONG);
  helper.expect_mapped(&desktop, LONG);
  std::thread::sleep(Duration::from_secs(4));
  assert!(
    !next.served("/acs") && !helper.saw(&format!("the address shows {}", next.authority())),
    "the late answer loaded behind the Failed row\n{}",
    helper.stderr()
  );
  desktop.press(&[Key::Tab, Key::Return]);
  let ended = helper.wait(LONG);
  assert!(ended.elapsed >= FIRST_LOAD_BOUND, "{:?}", ended.elapsed);
  let failure = failure(&ended);
  assert_eq!(failure.kind, FailureKind::SignInLoadFailed);
  assert_eq!(failure.server, Some(stalled.authority()), "{}", ended.stderr);
  assert!(!next.served("/acs"), "{}", ended.stderr);
}

/// Design 2.5 bounds only a relaunch: a first attempt waits for a server that answers after the bound, with the window
/// shown at the reveal cap meanwhile, and signs in.
#[test]
fn a_first_attempt_waits_for_a_slow_server() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let slow = FIRST_LOAD_BOUND + Duration::from_secs(3);
  let server = Server::http(LOCAL, move |req| match req.route() {
    "/saml" => Response::redirect(callback()).after(slow),
    _ => Response::not_found(),
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_note("showing the window: the reveal cap passed", LONG);
  let ended = helper.wait(LONG);
  assert_eq!(success(&ended, CompletionSource::Callback), [server.origin()]);
  assert!(ended.elapsed >= slow, "{:?}", ended.elapsed);
  for status in ["status Retrying", "status Failed"] {
    assert!(!helper.saw(status), "{status}\n{}", ended.stderr);
  }
}

/// An HTTP sign-in prompt or a script dialog waits for the user, so the window shows at once instead of at the cap.
#[test]
fn credential_prompts_and_page_dialogs_show_the_window_at_once() {
  let _gui = gui();
  for backend in backends() {
    for (route, why) in [
      ("/basic", "the page asks for credentials"),
      ("/alert", "the page shows a dialog"),
    ] {
      let desktop = Desktop::new(backend);
      let server = Server::http(LOCAL, |req| match req.route() {
        "/basic" => page("<p>Sign in</p>")
          .status(401)
          .header("www-authenticate", "Basic realm=\"IdP\""),
        "/alert" => page("<script>alert('Your session has expired')</script>"),
        _ => Response::not_found(),
      });
      let mut helper = Helper::start(
        &desktop,
        &request(SamlMethod::Redirect, server.url(route), &desktop.dir("data")),
      );
      let mapped = helper.expect_mapped(&desktop, LONG);
      helper.expect_note(&format!("showing the window: {why}"), Duration::from_secs(5));
      assert!(
        mapped < Duration::from_secs(5),
        "{backend:?} {route}: mapped after {mapped:?}"
      );
      helper.close_stdin();
      assert_eq!(helper.wait(LONG).code, Some(1), "{backend:?} {route}");
    }
  }
}

/// A page that asks for credentials has answered, so the bound of a relaunch never ends a sign-in under the prompt; a
/// first attempt has no bound at all.
#[test]
fn a_credentials_prompt_outlasts_the_first_load_bound() {
  let _gui = gui();
  for backend in backends() {
    let server = Server::http(LOCAL, |_| {
      page("<p>Sign in</p>")
        .status(401)
        .header("www-authenticate", "Basic realm=\"IdP\"")
    });
    let mut runs = [1, 2].map(|attempt| {
      let desktop = Desktop::new(backend);
      let mut prompted = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
      prompted.attempt = attempt;
      (attempt, Helper::start(&desktop, &prompted), desktop)
    });
    let started = Instant::now();
    for (_, helper, desktop) in &mut runs {
      helper.expect_note("the server asks for credentials", LONG);
      helper.expect_mapped(desktop, LONG);
    }
    std::thread::sleep((started + FIRST_LOAD_BOUND + Duration::from_secs(3)).saturating_duration_since(Instant::now()));
    for (attempt, helper, _) in &mut runs {
      let case = format!("{backend:?}, attempt {attempt}");
      assert!(
        helper.running(),
        "{case}: the sign-in ended under the prompt\n{}",
        helper.stderr()
      );
      for status in ["status Retrying", "status Failed"] {
        assert!(!helper.saw(status), "{case}: {status}\n{}", helper.stderr());
      }
      assert!(
        *attempt == 1 || helper.saw("status Idle, row hidden"),
        "{case}: Restarting outlasted the prompt\n{}",
        helper.stderr()
      );
      helper.close_stdin();
      let ended = helper.wait(LONG);
      assert_eq!(ended.code, Some(1), "{case}");
      assert!(ended.stdout.is_empty(), "{case}: {}", ended.stdout);
    }
  }
}

/// On a relaunch, Try again after a failed handshake loads the request again under the same bound, so a server that
/// then accepts the connection and never answers fails as an unanswered first load does, instead of a spinner without
/// buttons. Try again on that failure reports no origins: nothing rejected the sign-in.
#[test]
fn try_again_after_a_failed_handshake_on_a_relaunch_is_bounded() {
  let _gui = gui();
  let desktop = Desktop::with_keyboard(ANY);
  let pki = Pki::new();
  let server = Server::https(LOCAL, pki.server(false), |_| Response::held());
  server.fail_handshakes(true);
  let mut flaky = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
  flaky.ignore_tls_errors = true;
  flaky.attempt = 2;
  let mut helper = Helper::start(&desktop, &flaky);
  helper.expect_note("status Tls(Handshake), row shown", LONG);
  helper.expect_mapped(&desktop, LONG);
  assert_eq!(
    address_after_failure(&helper, "status Tls(Handshake)"),
    server.authority(),
    "{}",
    helper.stderr()
  );
  server.fail_handshakes(false);
  std::thread::sleep(SETTLED);
  // Before the key goes out: the reload and its bound start once it arrives.
  let pressed = Instant::now();
  desktop.press(&[Key::Return]);
  helper.expect_note("status Loading, row shown", LONG);
  helper.expect_note("status Failed, row shown", LONG);
  let took = pressed.elapsed();
  assert!(server.served("/saml"), "the reload never reached the server");
  std::thread::sleep(SETTLED);
  desktop.press(&[Key::Return]);
  let ended = helper.wait(LONG);
  assert_eq!(
    ended.result(),
    SsoResult::Retry {
      reason: RetryReason::UserRequested,
      origins: vec![]
    },
    "{}",
    ended.stderr
  );
  assert!(
    took >= FIRST_LOAD_BOUND,
    "failed {took:?} after Try again\n{}",
    ended.stderr
  );
}

/// A sign-in that ignores certificate errors takes any answer for any host, so it keeps nothing: a cookie it got and a
/// page it may have cached never reach a later sign-in that checks certificates, which fails on the certificate.
#[test]
fn a_sign_in_that_ignores_certificate_errors_keeps_nothing() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let data = desktop.dir("data");
  let pki = Pki::new();
  let server = Server::https(LOCAL, pki.server(false), |_| {
    page(&format!("<p>Signed in</p><!-- {STATUS_OK} -->"))
      .header("cache-control", "public, max-age=31536000")
      .header("set-cookie", format!("idp_session=bypassed; {LASTING}"))
      .header("set-cookie", format!("idp_run=bypassed; {SESSION_ONLY}"))
  });
  let mut bypass = request(SamlMethod::Redirect, server.url("/saml"), &data);
  bypass.ignore_tls_errors = true;
  bypass.session_cookies = vec![SessionCookie {
    name: "from_a_checked_sign_in".into(),
    value: "session-1".into(),
    domain: LOCAL.to_string(),
    path: "/".into(),
    secure: false,
    http_only: true,
    same_site: SameSite::Lax,
  }];
  let mut helper = Helper::start(&desktop, &bypass);
  let ended = helper.wait(LONG);
  success(&ended, CompletionSource::Body);
  assert_eq!(session_cookies(&ended), [], "the result carries session cookies");
  assert!(
    server
      .requests()
      .iter()
      .all(|req| req.cookie("from_a_checked_sign_in").is_none())
  );
  assert!(
    !keeps(&data, "idp_session"),
    "the sign-in kept a cookie\n{}",
    ended.stderr
  );
  #[cfg(target_os = "linux")]
  assert_eq!(
    std::fs::read_dir(&data).unwrap().count(),
    0,
    "the sign-in kept something"
  );
  let mut strict = Helper::start(&desktop, &request(SamlMethod::Redirect, server.url("/saml"), &data));
  strict.expect_note("status Tls(Certificate(Untrusted)), row shown", LONG);
  strict.close_stdin();
  let ended = strict.wait(LONG);
  assert!(ended.stdout.is_empty(), "{}\n{}", ended.stdout, ended.stderr);
}

/// A sign-in that keeps nothing still forgets in the shared data dir, where earlier sign-ins left their data.
#[test]
fn a_sign_in_that_keeps_nothing_still_forgets() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let data = desktop.dir("data");
  let server = Server::http(LOCAL, cookie_gated("idp_session", "session-1", LASTING));
  let (ended, _) = run(&desktop, &server, &data);
  success(&ended, CompletionSource::Callback);
  assert!(keeps(&data, "idp_session"));
  let mut forget = request(SamlMethod::Redirect, server.url("/saml"), &data);
  forget.ignore_tls_errors = true;
  forget.forget_origins = vec![server.origin()];
  let mut helper = Helper::start(&desktop, &forget);
  let ended = helper.wait(LONG);
  success(&ended, CompletionSource::Callback);
  assert!(helper.saw("forgot the website data of 127.0.0.1"), "{}", ended.stderr);
  assert!(!keeps(&data, "idp_session"));
}

/// A page behind a decision starts nothing: a script that navigates on is refused, so the address keeps naming the
/// server that rejected the sign-in and the next server is never asked.
#[test]
fn a_rejected_page_cannot_navigate_on() {
  let _gui = gui();
  let desktop = Desktop::with_keyboard(ANY);
  let next = Server::http(OTHER, |_| page("<p>Elsewhere</p>"));
  let onward = next.url("/next");
  let server = Server::http(LOCAL, move |_| {
    page(&format!(
      "<saml-auth-status>-1</saml-auth-status><script>setTimeout(() => location.href = '{onward}', 1500)</script>"
    ))
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_note("status Rejected(\"-1\")", LONG);
  helper.expect_note("after the sign-in stopped was refused", LONG);
  assert!(!next.served("/next"), "{}", helper.stderr());
  helper.expect_mapped(&desktop, LONG);
  std::thread::sleep(SETTLED);
  desktop.press(&[Key::Tab, Key::Return]);
  let ended = helper.wait(LONG);
  assert_eq!(
    ended.result(),
    SsoResult::Rejected {
      status: "-1".into(),
      origins: vec![server.origin()]
    }
  );
  assert!(
    !next.served("/next")
      && !ended
        .stderr
        .contains(&format!("the address shows {}", next.authority()))
  );
}

#[cfg(target_os = "linux")]
#[test]
fn downloads_are_refused() {
  let _gui = gui();
  const NAMES: [&str; 2] = ["probe-blob.txt", "probe-attach.txt"];
  for backend in backends() {
    let desktop = Desktop::new(backend);
    std::fs::write(
      desktop.config_dir().join("user-dirs.dirs"),
      "XDG_DOWNLOAD_DIR=\"$HOME/Downloads\"\n",
    )
    .unwrap();
    let dirs = [desktop.home(), desktop.dir("Downloads")];
    for dir in &dirs {
      for name in NAMES {
        std::fs::write(dir.join(name), "kept").unwrap();
      }
    }
    let server = Server::http(LOCAL, |req| match req.route() {
      "/saml" => page(
        "<script>const link = document.createElement('a');\
         link.href = URL.createObjectURL(new Blob(['blob'], {type: 'text/plain'}));\
         link.download = 'probe-blob.txt'; document.body.append(link); link.click();\
         setTimeout(() => location.href = '/attach', 300);\
         setTimeout(() => location.href = '/done', 1500);</script>",
      ),
      "/attach" => Response::html("attachment")
        .header("content-type", "text/plain")
        .header("content-disposition", "attachment; filename=\"probe-attach.txt\""),
      "/done" => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let (ended, _) = run(&desktop, &server, &desktop.dir("data"));
    success(&ended, CompletionSource::Callback);
    assert!(server.served("/attach"));
    assert_eq!(
      ended.stderr.matches("a download was refused").count(),
      2,
      "{backend:?}\n{}",
      ended.stderr
    );
    for dir in &dirs {
      let mut probes: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
        .filter(|name| name.contains("probe"))
        .collect();
      probes.sort();
      assert_eq!(probes, ["probe-attach.txt", "probe-blob.txt"], "{}", dir.display());
      for name in NAMES {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), "kept", "{name}");
      }
    }
  }
}

#[test]
fn links_to_other_apps_are_ignored() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::new(backend);
    let server = Server::http(LOCAL, |req| match req.route() {
      "/saml" => page(
        "<script>const go = (to, ms) => setTimeout(() => location.href = to, ms);\
         go('mailto:help@example.com', 200); go('tel:+31000000000', 500); go('msauth://probe', 800);\
         go('/done', 1500);</script>",
      ),
      "/done" => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let (ended, _) = run(&desktop, &server, &desktop.dir("data"));
    success(&ended, CompletionSource::Callback);
    assert_eq!(
      ended.stderr.matches(" was refused").count(),
      3,
      "{backend:?}\n{}",
      ended.stderr
    );
  }
}

/// A certificate problem on a later server: the address names that server, not the page the sign-in came from.
#[test]
fn a_later_server_with_an_expired_certificate_is_named_in_the_address() {
  let _gui = gui();
  for backend in backends() {
    let desktop = Desktop::with_keyboard(backend);
    let pki = Pki::new();
    let expired = Server::https(OTHER, pki.server(true), |_| Response::redirect(callback()));
    let next = expired.url("/acs");
    let idp = Server::http(LOCAL, move |req| match req.route() {
      "/saml" => page(&format!(
        "<p>Signing in</p><script>setTimeout(() => location.href = '{next}', 300)</script>"
      )),
      _ => Response::not_found(),
    });
    let mut helper = Helper::start(
      &desktop,
      &request(SamlMethod::Redirect, idp.url("/saml"), &desktop.dir("data")),
    );
    helper.expect_note("status Tls(Certificate(Expired)), row shown", LONG);
    helper.expect_mapped(&desktop, LONG);
    assert!(helper.saw(&format!("the address shows {}", idp.authority())));
    assert_eq!(
      address_after_failure(&helper, "status Tls(Certificate(Expired))"),
      expired.authority(),
      "{backend:?}\n{}",
      helper.stderr()
    );
    std::thread::sleep(SETTLED);
    desktop.press(&[Key::Return]);
    let ended = helper.wait(LONG);
    let failure = failure(&ended);
    assert_eq!(
      failure.kind,
      FailureKind::ServerCertificate {
        reason: CertificateReason::Expired
      },
      "{backend:?}"
    );
    assert_eq!(failure.server, Some(expired.authority()), "{backend:?}");
  }
}

#[cfg(target_os = "linux")]
#[test]
fn a_shown_window_is_not_raised_again() {
  let _gui = gui();
  let mut desktop = Desktop::new(Backend::X11);
  desktop.advertise_activation();
  let server = Server::http(LOCAL, |req| match req.route() {
    "/saml" => page("<p>Username</p><script>setTimeout(() => location.href = '/password', 2500)</script>"),
    "/password" => page("<p>Password</p><script>setTimeout(() => location.href = '/done', 9000)</script>"),
    "/done" => Response::redirect(callback()),
    _ => Response::not_found(),
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_mapped(&desktop, LONG);
  let ended = helper.wait(LONG);
  success(&ended, CompletionSource::Callback);
  assert!(server.served("/password") && ended.elapsed > Duration::from_secs(11));
  assert_eq!(
    desktop.wm_requests(WmRequest::Activate).len(),
    1,
    "GTK activates a window once as it shows it; any more raised the shown window again\n{}",
    ended.stderr
  );
}

#[test]
fn a_closed_stderr_never_costs_the_result() {
  let mut wrong = serde_json::to_value(request(
    SamlMethod::Redirect,
    "https://idp.example.com/sso",
    Path::new("/tmp/x"),
  ))
  .unwrap();
  wrong["v"] = 2.into();
  let mut child = command(None)
    .env_clear()
    .env("PATH", std::env::var_os("PATH").unwrap_or_default())
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .unwrap();
  drop(child.stderr.take());
  let mut stdin = child.stdin.take().unwrap();
  std::io::Write::write_all(&mut stdin, format!("{wrong}\n").as_bytes()).unwrap();
  drop(stdin);
  let output = child.wait_with_output().unwrap();
  let ended = Ended {
    code: output.status.code(),
    stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
    elapsed: Duration::ZERO,
    exited: Instant::now(),
    stderr: String::new(),
  };
  assert_eq!(failure(&ended).kind, FailureKind::Internal, "{:?}", output.status);
}

#[cfg(target_os = "linux")]
#[test]
fn test_desktops_leave_no_display_behind() {
  // Another desktop would take the number that this one leaves.
  let _gui = gui();
  let desktop = Desktop::new(Backend::X11);
  let number = desktop.display().trim_start_matches(':').to_owned();
  drop(desktop);
  for file in [format!("/tmp/.X{number}-lock"), format!("/tmp/.X11-unix/X{number}")] {
    assert!(!Path::new(&file).exists(), "{file} was left behind");
  }
}

/// A relay for the names a test uses, which no resolver knows: a load past the proxy reaches nothing.
const BY_NAME: &str = "http://idp.example.com/saml";
const PROXY_LOGIN: (&str, &str) = ("jdoe@proxy", "S3cr3t:/%41 ?#");

fn through(proxy: &Proxy, login: Option<(&str, &str)>, saml_request: impl Into<String>, data: &Path) -> SsoRequest {
  let mut request = request(SamlMethod::Redirect, saml_request, data);
  request.proxy = Some(proxy.options(login));
  request
}

/// The login is in no argument, environment variable or line of the helper and the processes it starts.
fn assert_login_kept(helper: &Helper) {
  assert!(!helper.saw("S3cr3t") && !helper.saw("@proxy"), "{}", helper.stderr());
  #[cfg(target_os = "linux")]
  for pid in web_processes(helper.pid()).into_iter().chain([helper.pid()]) {
    for file in ["cmdline", "environ"] {
      let held = std::fs::read(format!("/proc/{pid}/{file}")).unwrap_or_default();
      assert!(!String::from_utf8_lossy(&held).contains("S3cr3t"), "{pid} {file}");
    }
  }
}

/// Whether the window can log in to such a proxy. WebView2 cannot for SOCKS5, which `windows` checks.
fn logs_in(kind: Kind) -> bool {
  cfg!(target_os = "linux") || kind == Kind::Http
}

#[test]
fn every_load_goes_through_the_proxy() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  for kind in [Kind::Http, Kind::Socks5] {
    for login in [None, Some(PROXY_LOGIN)] {
      if login.is_some() && !logs_in(kind) {
        continue;
      }
      let case = format!("{kind:?} {login:?}");
      let server = Server::http(LOCAL, |req| match (req.header("host"), req.route()) {
        (Some("idp.example.com"), "/saml") => page(
          "<img src=\"http://static.example.com/logo.png\"><script>addEventListener('load', () => \
           fetch('http://api.example.com/', { mode: 'no-cors', credentials: 'omit' }).finally(() => \
           setTimeout(() => location.href = '/done', 1500)))</script>",
        ),
        (Some("idp.example.com"), "/done") => Response::redirect(callback()),
        _ => Response::not_found(),
      });
      let policy = login.map_or(Policy::Open, |(username, password)| Policy::Login(username, password));
      let proxy = Proxy::start(kind, policy, &server.authority());
      let mut helper = Helper::start(&desktop, &through(&proxy, login, BY_NAME, &desktop.dir("data")));
      wait_for("the page", LONG, || server.served("/logo.png"));
      assert_login_kept(&helper);
      let ended = helper.wait(LONG);
      success(&ended, CompletionSource::Callback);
      assert_login_kept(&helper);
      let seen = proxy.seen();
      for name in ["idp.example.com", "static.example.com", "api.example.com"] {
        assert!(
          seen.targets.iter().any(|target| target.starts_with(name)),
          "{case}: {name} is not in {:?}",
          seen.targets
        );
      }
      let sent = login.map(|(username, password)| format!("{username}:{password}"));
      assert!(
        seen.logins.iter().all(|seen| Some(seen) == sent.as_ref()) && seen.logins.is_empty() == sent.is_none(),
        "{case}: {:?}",
        seen.logins
      );
      assert!(
        server
          .requests()
          .iter()
          .all(|req| req.header("proxy-authorization").is_none())
      );
    }
  }
}

/// The run without a proxy shows that the page makes WebKit look up names.
#[cfg(target_os = "linux")]
#[test]
fn no_name_of_a_page_is_looked_up_past_the_proxy() {
  let _gui = gui();
  in_own_network("no_name_of_a_page_is_looked_up_past_the_proxy", || {
    let names = NameServer::start();
    let desktop = Desktop::new(Backend::X11);
    let server = Server::http(LOCAL, |req| match req.route() {
      "/saml" => page(
        "<script>let count = 0; const more = () => { if (count === 15) { location.href = '/done'; return; } \
         const link = document.createElement('link'); link.rel = 'dns-prefetch'; \
         link.href = `//name${count++}.example.com`; document.head.append(link); setTimeout(more, 100); }; \
         more()</script>",
      ),
      "/done" => Response::redirect(callback()),
      _ => Response::not_found(),
    });
    let run = |request: &SsoRequest| {
      let before = names.asked().len();
      let ended = Helper::start(&desktop, request).wait(LONG);
      success(&ended, CompletionSource::Callback);
      let mut asked = names.asked().split_off(before);
      asked.retain(|name| name.ends_with(".example.com"));
      asked
    };
    let direct = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
    assert!(!run(&direct).is_empty(), "the page made WebKit look up no name");
    for kind in [Kind::Http, Kind::Socks5] {
      let proxy = Proxy::start(kind, Policy::Open, &server.authority());
      let asked = run(&through(&proxy, None, BY_NAME, &desktop.dir("data")));
      assert!(asked.is_empty(), "{kind:?}: {asked:?}");
    }
  });
}

#[test]
fn an_https_page_loads_through_the_proxy() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let pki = Pki::new();
  let (username, password) = PROXY_LOGIN;
  for kind in [Kind::Http, Kind::Socks5].into_iter().filter(|kind| logs_in(*kind)) {
    let server = Server::https(LOCAL, pki.server(false), |_| Response::redirect(callback()));
    let proxy = Proxy::start(kind, Policy::Login(username, password), &server.authority());
    let mut trusted = through(&proxy, Some(PROXY_LOGIN), server.url("/saml"), &desktop.dir("data"));
    trusted.ca_files = vec![pki.write_ca(&desktop.dir("ca"))];
    let ended = Helper::start(&desktop, &trusted).wait(LONG);
    success(&ended, CompletionSource::Callback);
    assert!(proxy.seen().targets.contains(&server.authority()), "{kind:?}");
  }
}

#[test]
fn a_proxy_that_stops_the_load_is_a_page_that_does_not_load() {
  let _gui = gui();
  let desktop = Desktop::with_keyboard(ANY);
  let pki = Pki::new();
  let server = Server::https(LOCAL, pki.server(false), |_| Response::redirect(callback()));
  let wants = Policy::Login(PROXY_LOGIN.0, PROXY_LOGIN.1);
  let wrong = Some((PROXY_LOGIN.0, "S3cr3t-wrong"));
  // The app answers once. WebView2 can give that answer on a second connection that it opens ahead.
  let http = if cfg!(windows) { 2 } else { 1 };
  let cases = [
    (Kind::Http, wants, wrong, http),
    // GLib logs in on each connection, and WebKit opens one ahead of the load.
    (Kind::Socks5, wants, wrong, 2),
    (Kind::Http, wants, None, 0),
    (Kind::Socks5, wants, None, 0),
    (Kind::Http, Policy::Answer("403 Forbidden"), None, 0),
    (Kind::Http, Policy::Answer("502 Bad Gateway"), None, 0),
    (
      Kind::Http,
      Policy::Answer(
        "407 Proxy Authentication Required\r\nProxy-Authenticate: Other realm=\"proxy\"\r\nContent-Type: text/html",
      ),
      Some(PROXY_LOGIN),
      0,
    ),
  ];
  for (kind, policy, login, sent) in cases {
    if login.is_some() && !logs_in(kind) {
      continue;
    }
    for scheme in ["https", "http"] {
      // An answer of the proxy to a plain http load is a page like any other, unless it asks for a login.
      if scheme == "http" && matches!(policy, Policy::Answer(answer) if !answer.starts_with("407")) {
        continue;
      }
      let case = format!("{kind:?} {policy:?} {login:?} {scheme}");
      let proxy = Proxy::start(kind, policy, &server.authority());
      let url = format!("{scheme}://{}/saml", server.authority());
      let mut stopped = through(&proxy, login, url, &desktop.dir("data"));
      let mut helper = Helper::start(&desktop, &stopped);
      let ended = helper.wait(LONG);
      assert!(
        matches!(
          ended.result(),
          SsoResult::Retry {
            reason: RetryReason::LoadFailed,
            ..
          }
        ),
        "{case}\n{}",
        ended.stderr
      );
      assert!(!helper.mapped(&desktop), "{case}: a window was shown\n{}", ended.stderr);
      assert_login_kept(&helper);
      let logins = proxy.seen().logins.len();
      assert!(logins <= sent && (logins > 0) == (sent > 0), "{case}: {logins}");

      stopped.attempt = 2;
      let mut helper = Helper::start(&desktop, &stopped);
      helper.expect_note("status Failed, row shown", LONG);
      std::thread::sleep(SETTLED);
      assert!(
        !helper.saw("the server asks for credentials"),
        "{case}: a prompt was shown"
      );
      desktop.press(&[Key::Tab, Key::Return]);
      let ended = helper.wait(LONG);
      let failure = failure(&ended);
      assert_eq!(failure.kind, FailureKind::SignInLoadFailed, "{case}");
      assert_eq!(failure.server, Some(server.authority()), "{case}\n{}", ended.stderr);
      let after = proxy.seen().logins.len();
      assert!(after <= logins + sent, "{case}: {logins}, then {after}");
      assert!(proxy.seen().targets.is_empty(), "{case}");
    }
  }
  assert!(server.requests().is_empty());
}

#[test]
fn a_proxy_that_cannot_be_reached_or_used_loads_nothing() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| Response::redirect(callback()));
  let [closed, _] = free_ports();
  let run = |url: String| {
    let mut request = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
    request.proxy = Some(ProxyOptions {
      url,
      username: None,
      password: None,
    });
    Helper::start(&desktop, &request).wait(LONG)
  };
  for scheme in ["http", "socks5"] {
    let ended = run(format!("{scheme}://{LOCAL}:{closed}"));
    assert!(
      matches!(
        ended.result(),
        SsoResult::Retry {
          reason: RetryReason::LoadFailed,
          ..
        }
      ),
      "{scheme}\n{}",
      ended.stderr
    );
    let ended = run(format!("{scheme}://256.256.256.256:{closed}"));
    assert_eq!(failure(&ended).kind, FailureKind::SignInLoadFailed, "{scheme}");
  }
  assert!(server.requests().is_empty());
}

/// Only the proxy gets the login of the proxy: a server behind it that asks for credentials asks the user.
#[test]
fn a_server_behind_the_proxy_never_gets_its_login() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| {
    page("<p>Sign in</p>")
      .status(401)
      .header("www-authenticate", "Basic realm=\"proxy\"")
  });
  let (username, password) = PROXY_LOGIN;
  let proxy = Proxy::start(Kind::Http, Policy::Login(username, password), &server.authority());
  let mut helper = Helper::start(
    &desktop,
    &through(&proxy, Some(PROXY_LOGIN), BY_NAME, &desktop.dir("data")),
  );
  helper.expect_note("the server asks for credentials", LONG);
  helper.expect_mapped(&desktop, LONG);
  assert!(
    server
      .requests()
      .iter()
      .all(|req| req.header("authorization").is_none())
  );
  helper.close_stdin();
  assert_eq!(helper.wait(LONG).code, Some(1));
}

/// WebKit names no host for a proxy with an IPv6 address, and the login still reaches it.
#[test]
fn a_proxy_on_ipv6_gets_its_login() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| Response::redirect(callback()));
  let (username, password) = PROXY_LOGIN;
  for kind in [Kind::Http, Kind::Socks5].into_iter().filter(|kind| logs_in(*kind)) {
    let wants = Policy::Login(username, password);
    let Ok(proxy) = Proxy::bind(Ipv6Addr::LOCALHOST.into(), kind, wants, &server.authority()) else {
      eprintln!("skipped: this machine has no IPv6 loopback");
      return;
    };
    let ended = Helper::start(
      &desktop,
      &through(&proxy, Some(PROXY_LOGIN), BY_NAME, &desktop.dir("data")),
    )
    .wait(LONG);
    success(&ended, CompletionSource::Callback);
  }
}

/// Cases 1, 8, 10, 12 and 16, which the Flatpak job of design 7.7 runs against the sandboxed helper with
/// `cargo test -p gp-client-sso --test flows -- flatpak::`, with the app installed system-wide, as each test has a home
/// of its own, and `GP_CLIENT_SSO_COMMAND` set for each of the two cases of the spike:
///
/// - in the app sandbox: `flatpak run --system --filesystem=<TMPDIR> --command=/app/libexec/gp-client/gp-client-sso
///   io.github.techneut92.GPClient`;
/// - `sub`, in a sub-sandbox of the app, as WebKit starts its web process there: `flatpak run --system
///   --filesystem=<TMPDIR> --command=flatpak-spawn io.github.techneut92.GPClient --sandbox
///   --sandbox-flag=share-display --sandbox-flag=share-gpu --sandbox-flag=allow-dbus --sandbox-expose-path=<TMPDIR>
///   @env --env=XDG_RUNTIME_DIR=/run/user/<uid> --env=GTK_A11Y=none /app/libexec/gp-client/gp-client-sso`, where
///   `@env` passes the test desktop's display, bus and directories on, so the sub-sandbox runs on the test desktop and
///   never on the user's, but the sub-sandbox keeps its own runtime directory, where flatpak puts the host's trust
///   store. No `--clear-env`: with it the portal starts `flatpak run` without a display to share.
///
/// Desktops, data and CA files live under `TMPDIR`, so the sandbox sees them at the same paths, and the test bus starts
/// the machine's session services, so WebKit reaches the Flatpak portal, with the test desktop's display.
mod flatpak {
  use super::*;

  #[test]
  fn callback_redirect_completes_without_a_window() {
    let _gui = gui();
    for backend in backends() {
      let desktop = Desktop::new(backend);
      let server = Server::http(LOCAL, |req| match req.route() {
        "/saml" => Response::redirect(callback()),
        _ => Response::not_found(),
      });
      let (ended, mapped) = run(&desktop, &server, &desktop.dir("data"));
      assert_eq!(success(&ended, CompletionSource::Callback), [server.origin()]);
      assert!(!mapped, "{backend:?}: a window was mapped\n{}", ended.stderr);
    }
  }

  #[test]
  fn expired_certificate_shows_the_reason_and_fails() {
    let _gui = gui();
    for backend in backends() {
      let desktop = Desktop::with_keyboard(backend);
      let pki = Pki::new();
      let server = Server::https(LOCAL, pki.server(true), |_| Response::redirect(callback()));
      let mut helper = Helper::start(
        &desktop,
        &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
      );
      helper.expect_note("status Tls(Certificate(Expired)), row shown", LONG);
      helper.expect_mapped(&desktop, LONG);
      assert_eq!(
        address_after_failure(&helper, "status Tls(Certificate(Expired))"),
        server.authority(),
        "{backend:?}\n{}",
        helper.stderr()
      );
      std::thread::sleep(SETTLED);
      desktop.press(&[Key::Return]);
      let ended = helper.wait(LONG);
      let failure = failure(&ended);
      assert_eq!(
        failure.kind,
        FailureKind::ServerCertificate {
          reason: CertificateReason::Expired
        },
        "{backend:?}"
      );
      assert_eq!(failure.server, Some(server.authority()), "{backend:?}");
    }
  }

  #[test]
  fn listed_ca_bundle_trusts_an_unknown_ca_once() {
    let _gui = gui();
    for backend in backends() {
      let desktop = Desktop::new(backend);
      let pki = Pki::new();
      let server = Server::https(LOCAL, pki.server(false), |_| Response::redirect(callback()));
      let mut fallback = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
      fallback.ca_files = vec![
        desktop.dir("missing").join("absent.pem"),
        pki.write_ca(&desktop.dir("ca")),
      ];
      let mut helper = Helper::start(&desktop, &fallback);
      let ended = helper.wait(LONG);
      success(&ended, CompletionSource::Callback);
      assert_eq!(
        ended.stderr.matches("trusted by a CA bundle").count(),
        1,
        "{}",
        ended.stderr
      );
    }
  }

  #[test]
  fn closed_stdin_ends_the_helper_at_once() {
    let _gui = gui();
    for backend in backends() {
      let desktop = Desktop::new(backend);
      let server = Server::http(LOCAL, |_| Response::held());
      let mut helper = Helper::start(
        &desktop,
        &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
      );
      wait_for("the sign-in request", LONG, || server.served("/saml"));
      // The process that loads the page can reach the server before the helper hears that the load started.
      helper.expect_note("load started", LONG);
      assert!(
        !helper.saw("committed") && !helper.saw("finished"),
        "{backend:?}: the load is not in progress\n{}",
        helper.stderr()
      );
      let closed = Instant::now();
      helper.close_stdin();
      let ended = helper.wait(LONG);
      assert_eq!(ended.code, Some(1));
      assert!(ended.stdout.is_empty(), "{}", ended.stdout);
      let took = ended.exited.duration_since(closed);
      assert!(took <= Duration::from_millis(500), "{backend:?}: exit after {took:?}");
    }
  }

  #[test]
  fn cookies_persist_between_runs() {
    let _gui = gui();
    for backend in backends() {
      let desktop = Desktop::new(backend);
      let data = desktop.dir("data");
      let server = Server::http(LOCAL, cookie_gated("idp_session", "session-1", LASTING));
      let (first, first_mapped) = run(&desktop, &server, &data);
      success(&first, CompletionSource::Callback);
      assert!(first_mapped, "{backend:?}: the first run was not interactive");
      let (second, second_mapped) = run(&desktop, &server, &data);
      success(&second, CompletionSource::Callback);
      assert!(
        !second_mapped,
        "{backend:?}: the second run was not silent\n{}",
        second.stderr
      );
      assert!(keeps(&data, "idp_session"));
    }
  }
}

#[cfg(windows)]
#[path = "flows/windows.rs"]
mod windows;
