//! What only the window of Windows does, or does in another way than the one of Linux.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::Command;

use super::support::process::{browser_processes, gone, kill};
use super::*;

/// The version of WebView2, as the installer and the diagnostics of the app read it.
#[test]
fn version_names_webview2() {
  let ended = Helper::bare(&["--version"], b"").wait(LONG);
  assert_eq!(ended.code, Some(0));
  let line = ended.stdout.trim();
  let version = line
    .strip_prefix(&format!("gp-client-sso {} (WebView2 ", env!("CARGO_PKG_VERSION")))
    .and_then(|rest| rest.strip_suffix(')'))
    .unwrap();
  assert_eq!(version.split('.').count(), 4, "{line}");
}

/// The handler of Okta is that of the real app here, so this only runs where there is none.
#[test]
fn new_windows_open_in_place_and_okta_is_only_called_when_it_is_there() {
  if super::support::desktop::has_handler("com-okta-authenticator") {
    eprintln!("skipped: this computer has the app of Okta");
    return;
  }
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |req| match req.route() {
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
  wait_for("the popup page to finish", LONG, || {
    let finished = format!("finished {}", server.origin());
    helper.stderr().matches(&finished).count() >= 2
  });
  std::thread::sleep(SETTLED);
  desktop.press(&[Key::Return]);
  helper.expect_note("Okta FastPass could not be started", LONG);
  assert!(helper.running(), "{}", helper.stderr());
  assert_eq!(helper.toplevels(&desktop), 1, "a second window was created");
}

/// Who works in another program goes on typing there, whatever the page of a hidden sign-in does.
#[test]
fn a_hidden_window_leaves_the_keyboard_alone() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |req| match req.route() {
    "/saml" => page(
      "<input autofocus><script>document.querySelector('input').focus(); window.focus();\
       setTimeout(() => location.href = '/done', 800)</script>",
    ),
    "/done" => Response::redirect(callback()),
    _ => Response::not_found(),
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  while helper.running() {
    assert!(!desktop.in_front(), "{}", helper.stderr());
    std::thread::sleep(Duration::from_millis(5));
  }
  let ended = helper.wait(LONG);
  success(&ended, CompletionSource::Callback);
  assert!(!helper.mapped(&desktop), "{}", ended.stderr);
}

/// A page can fill its own place, and never the screen: the address stays in view.
#[test]
fn a_page_in_full_screen_leaves_the_address_in_view() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |req| match req.route() {
    "/saml" => page(&format!(
      "<button onclick=\"document.documentElement.requestFullscreen().finally(() => fetch('/tried'))\">\
       Continue</button>{FOCUS_FIRST}"
    )),
    _ => page(""),
  });
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_mapped(&desktop, LONG);
  std::thread::sleep(SETTLED);
  desktop.press(&[Key::Return]);
  wait_for("the page to try full screen", LONG, || server.served("/tried"));
  std::thread::sleep(SETTLED);
  assert!(!desktop.full_screen(), "{}", helper.stderr());
}

const PARENT: &str = "GP_SSO_TEST_PARENT";

/// No test: the process that `a_killed_parent_ends_the_helper` kills, which holds the stdin of a helper.
#[test]
fn a_parent() {
  let Ok(line) = std::env::var(PARENT) else {
    return;
  };
  let mut helper = support::process::spawn(&mut command(None), None);
  writeln!(helper.stdin.as_mut().unwrap(), "{line}").unwrap();
  eprintln!("helper {}", helper.id());
  while helper.try_wait().unwrap().is_none() {
    std::thread::sleep(Duration::from_millis(10));
  }
}

#[test]
fn a_killed_parent_ends_the_helper() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| interactive(600_000));
  let request = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
  let mut command = Command::new(std::env::current_exe().unwrap());
  command
    .args(["--exact", "windows::a_parent", "--nocapture"])
    .env(PARENT, serde_json::to_string(&request).unwrap());
  let mut parent = support::process::spawn(&mut command, Some(&desktop));
  let pid: u32 = BufReader::new(parent.stderr.take().unwrap())
    .lines()
    .map_while(Result::ok)
    .find_map(|line| line.strip_prefix("helper ")?.parse().ok())
    .unwrap();
  wait_for("the sign-in page", LONG, || server.served("/saml"));
  let browsers = browser_processes(pid);
  assert!(!gone(pid) && !browsers.is_empty());
  kill(parent.id());
  let killed = Instant::now();
  wait_for("the helper to end", Duration::from_secs(1), || gone(pid));
  wait_for("WebView2 to end", LONG, || browsers.iter().all(|pid| gone(*pid)));
  eprintln!("WebView2 ended {:?} after its parent", killed.elapsed());
}

/// What the environment asks of WebView2 is not done: here a debugger that any program could use.
#[test]
fn a_crash_of_the_page_is_reported_and_the_environment_weakens_nothing() {
  let _gui = gui();
  let [port, _] = free_ports();
  let debugger = format!("--remote-debugging-port={port} --no-sandbox");
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| interactive(600_000));
  let mut helper = Helper::start_with(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
    &[("webview2_additional_browser_arguments", &debugger)],
  );
  helper.expect_note(&format!("finished {}", server.origin()), LONG);
  assert!(helper.saw("_BROWSER_ARGUMENTS is ignored") || helper.saw("_browser_arguments is ignored"));
  assert!(
    TcpStream::connect((LOCAL, port)).is_err(),
    "a debugger listens on port {port}"
  );
  for pid in browser_processes(helper.pid()) {
    // The first one takes the others with it.
    if !gone(pid) {
      kill(pid);
      break;
    }
  }
  let ended = helper.wait(LONG);
  assert_eq!(failure(&ended).kind, FailureKind::SignInCrashed);
}

/// The app waits for the end of both streams, so no process that outlives the helper holds one.
#[test]
fn the_streams_end_with_the_helper() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| Response::redirect(callback()));
  let mut command = command(Some(&desktop));
  let mut child = support::process::spawn(&mut command, Some(&desktop));
  let request = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data"));
  let mut stdin = child.stdin.take().unwrap();
  writeln!(stdin, "{}", serde_json::to_string(&request).unwrap()).unwrap();
  let mut stdout = String::new();
  let mut stderr = String::new();
  let mut errors = child.stderr.take().unwrap();
  let errors = std::thread::spawn(move || {
    errors.read_to_string(&mut stderr).unwrap();
    (stderr, Instant::now())
  });
  let mut output = child.stdout.take().unwrap();
  let output = std::thread::spawn(move || {
    output.read_to_string(&mut stdout).unwrap();
    Instant::now()
  });
  wait_for("the helper to end", LONG, || gone(child.id()));
  let ended = Instant::now();
  let (stderr, errors) = errors.join().unwrap();
  let late = errors.max(output.join().unwrap()).saturating_duration_since(ended);
  assert!(late < Duration::from_millis(200), "{late:?} after the end\n{stderr}");
}

#[test]
fn downloads_are_refused_in_the_folder_of_the_user() {
  let _gui = gui();
  let folder = Path::new(&std::env::var_os("USERPROFILE").unwrap()).join("Downloads");
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |req| match req.route() {
    "/saml" => page(
      "<script>const link = document.createElement('a');\
       link.href = URL.createObjectURL(new Blob(['blob'], {type: 'text/plain'}));\
       link.download = 'gp-test-probe-blob.txt'; document.body.append(link); link.click();\
       setTimeout(() => location.href = '/attach', 300);\
       setTimeout(() => location.href = '/done', 1500);</script>",
    ),
    "/attach" => Response::html("attachment")
      .header("content-type", "text/plain")
      .header(
        "content-disposition",
        "attachment; filename=\"gp-test-probe-attach.txt\"",
      ),
    "/done" => Response::redirect(callback()),
    _ => Response::not_found(),
  });
  let (ended, _) = run(&desktop, &server, &desktop.dir("data"));
  success(&ended, CompletionSource::Callback);
  assert!(server.served("/attach"));
  // The second one can stop earlier: a page needs a permission to start several.
  assert!(ended.stderr.contains("a download was refused"), "{}", ended.stderr);
  let probes = std::fs::read_dir(folder)
    .into_iter()
    .flatten()
    .filter(|entry| {
      entry
        .as_ref()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .contains("gp-test-probe")
    })
    .count();
  assert_eq!(probes, 0);
}

/// The page waits for its dialog and goes on with the answer.
#[test]
fn a_page_gets_the_answer_to_its_dialog() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |req| match req.route() {
    "/saml" => page("<script>location.href = confirm('Stay signed in?') ? '/yes' : '/no'</script>"),
    "/yes" => Response::redirect(callback()),
    _ => page(""),
  });
  let _keyboard = support::desktop::keyboard();
  let mut helper = Helper::start(
    &desktop,
    &request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("data")),
  );
  helper.expect_note("showing the window: the page shows a dialog", LONG);
  wait_for("the dialog", LONG, || desktop.dialog().is_some());
  assert_eq!(desktop.dialog(), Some(server.authority()));
  desktop.accept_dialog();
  success(&helper.wait(LONG), CompletionSource::Callback);
}

/// WebView2 has no login for such a proxy, so nothing loads, with or without it, and no window opens.
#[test]
fn a_login_for_a_socks5_proxy_is_refused() {
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| Response::redirect(callback()));
  let proxy = Proxy::start(Kind::Socks5, Policy::Open, &server.authority());
  let mut helper = Helper::start(
    &desktop,
    &through(&proxy, Some(PROXY_LOGIN), BY_NAME, &desktop.dir("data")),
  );
  let failure = failure(&helper.wait(LONG));
  assert_eq!(failure.kind, FailureKind::SignInLoadFailed);
  assert_eq!(failure.detail, "WebView2 cannot log in to a SOCKS5 proxy");
  assert_login_kept(&helper);
  assert!(!helper.mapped(&desktop) && proxy.seen().targets.is_empty());
}

/// WebRTC would send packets of its own to an address that the page names. The run without a proxy shows that it does.
#[test]
fn no_packet_of_a_page_goes_past_the_proxy() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let socket = UdpSocket::bind((LOCAL, 0)).unwrap();
  socket.set_read_timeout(Some(Duration::from_millis(100))).unwrap();
  let port = socket.local_addr().unwrap().port();
  let server = Server::http(LOCAL, move |req| match req.route() {
    "/saml" => page(&format!(
      "<script>const peer = new RTCPeerConnection({{ iceServers: [{{ urls: 'stun:{LOCAL}:{port}' }}] }});\
       peer.createDataChannel('x'); peer.createOffer().then((offer) => peer.setLocalDescription(offer));\
       setTimeout(() => location.href = '/done', 2000)</script>"
    )),
    "/done" => Response::redirect(callback()),
    _ => Response::not_found(),
  });
  let packets = |request: &SsoRequest| {
    success(&Helper::start(&desktop, request).wait(LONG), CompletionSource::Callback);
    let mut count = 0;
    while socket.recv(&mut [0; 2048]).is_ok() {
      count += 1;
    }
    count
  };
  let direct = request(SamlMethod::Redirect, server.url("/saml"), &desktop.dir("direct"));
  assert!(packets(&direct) > 0, "the page made WebView2 send nothing");
  for kind in [Kind::Http, Kind::Socks5] {
    let proxy = Proxy::start(kind, Policy::Open, &server.authority());
    let sent = packets(&through(&proxy, None, BY_NAME, &desktop.dir("proxy")));
    assert_eq!(sent, 0, "{kind:?}");
  }
}

/// The files of WebView2 in `data` that hold `text`. It writes some of them only at its end, which a dropped `Helper` cuts
/// off.
fn holders(data: &Path, text: &str) -> Vec<PathBuf> {
  let folder = data.join("EBWebView");
  wait_for("WebView2 to end", LONG, || !folder.join("lockfile").exists());
  let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
  let mut found = Vec::new();
  let mut folders = vec![folder];
  while let Some(folder) = folders.pop() {
    for entry in std::fs::read_dir(folder).unwrap() {
      let path = entry.unwrap().path();
      if path.is_dir() {
        folders.push(path);
        continue;
      }
      let held = std::fs::read(&path).unwrap();
      if [text.as_bytes(), &wide]
        .iter()
        .any(|text| held.windows(text.len()).any(|part| part == *text))
      {
        found.push(path);
      }
    }
  }
  found
}

/// The addresses of a sign-in hold its request, and codes of the identity provider.
#[test]
fn a_forgotten_sign_in_leaves_no_address() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let data = desktop.dir("data");
  let server = Server::http(LOCAL, |req| match req.path.as_str() {
    "/saml?SAMLRequest=marker-of-the-first" => {
      page("<script>location.href = '/next?code=marker-of-the-first'</script>")
    }
    "/next?code=marker-of-the-first" => page("<script>setTimeout(() => location.href = '/done', 500)</script>"),
    _ => Response::redirect(callback()),
  });
  let first = request(
    SamlMethod::Redirect,
    server.url("/saml?SAMLRequest=marker-of-the-first"),
    &data,
  );
  let mut helper = Helper::start(&desktop, &first);
  success(&helper.wait(LONG), CompletionSource::Callback);
  let held = holders(&data, "marker-of-the-first");
  assert!(held.iter().any(|file| file.ends_with("History")), "{held:?}");
  let mut forget = request(SamlMethod::Redirect, server.url("/again"), &data);
  forget.forget_origins = vec![server.origin()];
  let mut helper = Helper::start(&desktop, &forget);
  success(&helper.wait(LONG), CompletionSource::Callback);
  assert_eq!(holders(&data, "marker-of-the-first"), Vec::<PathBuf>::new());
}

/// An identity provider can keep its session at a host that only ever shows in a frame of its page.
#[test]
fn a_forgotten_sign_in_takes_the_cookies_of_its_frames_with_it() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let data = desktop.dir("data");
  let server = Server::http(LOCAL, |req| {
    let port = req.header("host").unwrap().split_once(':').unwrap().1;
    match req.route() {
      "/saml" => page(&format!(
        "<iframe src=\"http://login.idp.localhost:{port}/frame\"></iframe>\
         <script>setTimeout(() => location.href = '/done', 1500)</script>"
      )),
      "/frame" => page("").header("set-cookie", format!("idp_session=1; {LASTING}")),
      "/done" => Response::redirect(callback()),
      _ => Response::not_found(),
    }
  });
  let url = server.url("/saml").replace("127.0.0.1", "www.idp.localhost");
  let run = |forget: Vec<String>| {
    let mut request = request(SamlMethod::Redirect, url.clone(), &data);
    request.forget_origins = forget;
    let origins = success(
      &Helper::start(&desktop, &request).wait(LONG),
      CompletionSource::Callback,
    );
    let frames: Vec<bool> = server
      .requests()
      .iter()
      .filter(|request| request.route() == "/frame")
      .map(|request| request.cookie("idp_session").is_some())
      .collect();
    (origins, frames)
  };
  let (origins, frames) = run(Vec::new());
  assert_eq!(frames, [false]);
  let (_, frames) = run(Vec::new());
  assert_eq!(frames, [false, true], "the frame did not keep its session");
  let (_, frames) = run(origins);
  assert_eq!(frames, [false, true, false]);
}

/// WebView2 would answer these with the account of Windows, before it asks anybody. Only a proxy asks for them here: when a
/// server does and WebView2 knows them, Windows opens a dialog of its own on the screen of who runs this.
#[test]
fn a_proxy_never_gets_the_account_of_windows() {
  let _gui = gui();
  let desktop = Desktop::new(ANY);
  let server = Server::http(LOCAL, |_| Response::redirect(callback()));
  let ntlm = "407 Proxy Authentication Required\r\nProxy-Authenticate: NTLM";
  let negotiate = "407 Proxy Authentication Required\r\nProxy-Authenticate: Negotiate";
  let all = "407 Proxy Authentication Required\r\nProxy-Authenticate: Negotiate\r\nProxy-Authenticate: NTLM\r\n\
             Proxy-Authenticate: Basic realm=\"proxy\"";
  let own = format!("{}:{}", PROXY_LOGIN.0, PROXY_LOGIN.1);
  for (answer, url, login, private, sent) in [
    (ntlm, BY_NAME, None, false, vec![]),
    (negotiate, "https://idp.example.com/saml", None, true, vec![]),
    (negotiate, BY_NAME, Some(PROXY_LOGIN), false, vec![]),
    (ntlm, "https://idp.example.com/saml", Some(PROXY_LOGIN), true, vec![]),
    (all, BY_NAME, Some(PROXY_LOGIN), false, vec![own]),
  ] {
    let proxy = Proxy::start(Kind::Http, Policy::Answer(answer), &server.authority());
    let mut request = through(&proxy, login, url, &desktop.dir("data"));
    request.ignore_tls_errors = private;
    let ended = Helper::start(&desktop, &request).wait(LONG);
    assert!(matches!(ended.result(), SsoResult::Retry { .. }), "{}", ended.stderr);
    assert_eq!(proxy.seen().logins, sent, "{answer} {url}\n{}", ended.stderr);
  }
}
