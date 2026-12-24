//! "Copy diagnostics" (design 1.17): plain English lines in a fixed order. Nothing that names a person,
//! an identity, a secret, a tunnel address or a portal path beyond the host goes in.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use super::{APP_VERSION, FlatpakInstall, FlatpakOrigin, RunningAs, SystemInfo};
use crate::protocol::{DisconnectReason, Failure, TunnelEngine, TunnelRekey, TunnelTransport};
use crate::session::ProxyRefusal;
use crate::session::snapshot::{AppSnapshot, ConnSnapshot, IdentitySummary, Phase};

const UNKNOWN: &str = "unknown";
const HELPER_WAIT: Duration = Duration::from_secs(5);

/// What the sign-in helper's `--version` names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Toolkit {
  pub webkit: Option<String>,
  pub gtk: Option<String>,
  pub webview2: Option<String>,
}

pub(crate) struct Facts<'a> {
  pub app: &'a AppSnapshot,
  pub conn: &'a ConnSnapshot,
  /// `None` on Windows, which has none of it.
  pub desktop: Option<Desktop<'a>>,
  pub toolkit: Toolkit,
}

/// The parts of a Linux desktop that the app and its sign-in window depend on.
pub(crate) struct Desktop<'a> {
  /// `XDG_SESSION_TYPE`.
  pub session_type: Option<&'a str>,
  /// `XDG_CURRENT_DESKTOP`.
  pub name: &'a str,
}

pub(crate) fn render(facts: &Facts<'_>) -> String {
  let (app, conn) = (facts.app, facts.conn);
  let system = &app.system;
  let (desktop, toolkit) = (facts.desktop.as_ref(), &facts.toolkit);
  let or_unknown = |value: Option<&str>| value.filter(|v| !v.is_empty()).unwrap_or(UNKNOWN).to_owned();
  let helper = system
    .sso_helper_exit
    .map_or_else(|| "none".into(), |code| code.to_string());
  let lines = [
    Some(format!("GP Client {APP_VERSION} ({})", running(system))),
    Some(format!("OS: {}", or_unknown(system.os_name.as_deref()))),
    desktop.map(|desktop| {
      format!(
        "Session: {}, {}",
        or_unknown(desktop.session_type),
        or_unknown(Some(desktop.name))
      )
    }),
    Some(format!("Backend: {}", backend(system))),
    Some(format!("State: {}", state(conn))),
    Some(format!(
      "Tunnel options: {}",
      identity(app, conn).map_or_else(|| UNKNOWN.into(), tunnel_options)
    )),
    Some(format!("Proxy: {}", identity(app, conn).map_or(UNKNOWN, proxy))),
    Some(format!(
      "Last failure: {}",
      last_failure(conn).unwrap_or_else(|| "none".into())
    )),
    Some(match desktop {
      Some(_) => format!(
        "SSO graphics: {}; helper last exit: {helper}",
        app.config.sso_graphics.as_str()
      ),
      None => format!("SSO helper last exit: {helper}"),
    }),
    Some(match desktop {
      Some(_) => format!(
        "WebKitGTK: {}; GTK: {}",
        or_unknown(toolkit.webkit.as_deref()),
        or_unknown(toolkit.gtk.as_deref())
      ),
      None => format!("WebView2: {}", or_unknown(toolkit.webview2.as_deref())),
    }),
  ];
  lines.into_iter().flatten().map(|line| line + "\n").collect()
}

fn running(system: &SystemInfo) -> String {
  match &system.running_as {
    None => "detecting".into(),
    Some(RunningAs::Flatpak(FlatpakInstall { origin, runtime, .. })) => {
      let source = match origin {
        FlatpakOrigin::Flathub => "Flatpak from Flathub",
        FlatpakOrigin::Bundle => "Flatpak",
        FlatpakOrigin::Unknown => "Flatpak of unknown origin",
      };
      runtime
        .as_ref()
        .map_or_else(|| source.to_owned(), |runtime| format!("{source}, {runtime}"))
    }
    Some(RunningAs::Package { .. }) => system.install_kind.map_or_else(
      || "native package".into(),
      |kind| format!("native package, {}", kind.as_str()),
    ),
    Some(RunningAs::Source) => "source build".into(),
    Some(RunningAs::Other) => "unknown install".into(),
    #[cfg(windows)]
    Some(RunningAs::Installer) => "installer".into(),
  }
}

fn backend(system: &SystemInfo) -> String {
  let Some(gate) = system.gate else {
    return "not checked".into();
  };
  let mut parts = Vec::new();
  if let Some(backend) = &system.backend {
    parts.push(backend.version.clone());
    parts.push(format!("protocol {}-{}", backend.protocol.0, backend.protocol.1));
    if !backend.features.is_empty() {
      parts.push(format!("features {}", backend.features.join(" ")));
    }
  }
  parts.push(format!("gate {}", gate.as_str()));
  parts.join(", ")
}

fn state(conn: &ConnSnapshot) -> String {
  let phase = match conn.phase {
    Phase::Idle => "idle",
    Phase::Preparing => "preparing",
    Phase::Authenticating => "authenticating",
    Phase::Connecting => "connecting",
    Phase::Connected => "connected",
    Phase::Reconnecting { .. } => "reconnecting",
    Phase::Disconnecting { .. } => "disconnecting",
  };
  let retries = match (&conn.phase, &conn.ended) {
    (Phase::Reconnecting { retry, .. }, _) => *retry,
    (_, Some(DisconnectReason::Dropped { retries, .. })) => *retries,
    _ => 0,
  };
  let mut parts = vec![phase.to_owned()];
  if let Some(connected) = conn.connected.as_deref() {
    parts.extend(connected.engine.map(|running| format!("engine {}", engine(running))));
    let transport = match connected.transport {
      TunnelTransport::Negotiating => "negotiating",
      TunnelTransport::Esp => "esp",
      TunnelTransport::Tls => "tls",
    };
    parts.push(format!("transport {transport}"));
  }
  parts.push(format!("retries {retries}"));
  parts.join(", ")
}

/// The identity of the current or last attempt; it is not named.
fn identity<'a>(app: &'a AppSnapshot, conn: &ConnSnapshot) -> Option<&'a IdentitySummary> {
  let name = conn.identity.as_ref()?;
  app.identities.iter().find(|identity| identity.name == *name)
}

/// Whether there is a proxy, and its kind.
fn proxy(identity: &IdentitySummary) -> &'static str {
  match identity.proxy {
    Ok(None) => "none",
    Ok(Some(kind)) => kind.as_str(),
    Err(_) => "not valid",
  }
}

/// What the identity asks for.
fn tunnel_options(identity: &IdentitySummary) -> String {
  let rekey = match identity.tunnel_rekey {
    None => "default".into(),
    Some(TunnelRekey::Gateway) => "gateway".into(),
    Some(TunnelRekey::Lifetime) => "lifetime".into(),
    Some(TunnelRekey::Off) => "off".into(),
    Some(TunnelRekey::Seconds(seconds)) => format!("every {seconds} s"),
  };
  format!(
    "engine {}, rekey {rekey}",
    identity.tunnel_engine.map_or("default", engine)
  )
}

fn engine(engine: TunnelEngine) -> &'static str {
  match engine {
    TunnelEngine::Openconnect => "openconnect",
    TunnelEngine::Native => "native",
  }
}

/// The failure code with its certificate reason or rejected field, and the host; never its detail.
fn last_failure(conn: &ConnSnapshot) -> Option<String> {
  match conn.proxy_refused {
    Some(ProxyRefusal::Backend) => return Some("proxy not supported by the backend".into()),
    Some(ProxyRefusal::Engine) => return Some("proxy not supported by openconnect".into()),
    Some(ProxyRefusal::SignInWindow | ProxyRefusal::SignInWindowOnly) => {
      return Some("proxy login not supported by the sign-in window".into());
    }
    Some(ProxyRefusal::Stored(_)) => return Some("proxy not valid".into()),
    None => {}
  }
  let failure: &Failure = match conn.ended.as_ref()? {
    DisconnectReason::Failed { failure } => failure,
    DisconnectReason::Dropped {
      failure: Some(failure), ..
    } => failure,
    _ => return None,
  };
  let kind = serde_json::to_value(&failure.kind).ok()?;
  let code = kind.get("code")?.as_str()?;
  let qualifier = ["reason", "field"]
    .iter()
    .find_map(|key| kind.get(*key)?.as_str())
    .map(|value| format!("({value})"))
    .unwrap_or_default();
  let at = failure
    .server
    .as_deref()
    .map(host)
    .filter(|host| !host.is_empty())
    .map(|host| format!(" at {host}"))
    .unwrap_or_default();
  Some(format!("{code}{qualifier}{at}"))
}

/// `host[:port]` of `server`, without a scheme, credentials, path, query or fragment.
fn host(server: &str) -> &str {
  let rest = server.split_once("://").map_or(server, |(_, rest)| rest);
  let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
  authority.rsplit('@').next().unwrap_or("")
}

/// Runs the helper's `--version` for at most 5 s.
pub(crate) async fn toolkit(helper: &Path) -> Toolkit {
  let run = tokio::process::Command::new(helper)
    .arg("--version")
    .stdin(Stdio::null())
    .stderr(Stdio::null())
    .kill_on_drop(true)
    .output();
  match tokio::time::timeout(HELPER_WAIT, run).await {
    Ok(Ok(output)) if output.status.success() => parse_toolkit(&String::from_utf8_lossy(&output.stdout)),
    Ok(Ok(output)) => {
      tracing::info!("helper --version ended with {}", output.status);
      Toolkit::default()
    }
    Ok(Err(e)) => {
      tracing::info!("helper --version not run: {e}");
      Toolkit::default()
    }
    Err(_) => {
      tracing::info!("helper --version did not answer");
      Toolkit::default()
    }
  }
}

/// The version after the words `WebKitGTK`, `GTK` and `WebView2`, with or without a colon.
fn parse_toolkit(text: &str) -> Toolkit {
  let words: Vec<&str> = text
    .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | ':' | '='))
    .filter(|word| !word.is_empty())
    .collect();
  let after = |name: &str| {
    words
      .windows(2)
      .find(|pair| pair[0].eq_ignore_ascii_case(name) && pair[1].starts_with(|c: char| c.is_ascii_digit()))
      .map(|pair| pair[1].to_owned())
  };
  Toolkit {
    webkit: after("WebKitGTK"),
    gtk: after("GTK"),
    webview2: after("WebView2"),
  }
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use gp_sso::proxy::ProxyError;

  use super::*;
  use crate::identity::{AuthMethod, Identity};
  use crate::protocol::{
    CertificateReason, ConnectedInfo, FailureKind, Gateway, Secret, SignInUse, TunnelAddress, TunnelConfiguration,
  };
  use crate::session::snapshot::Challenge;
  use crate::system::{BackendGate, BackendInfo, FlatpakScope, InstallKind};

  const CANARIES: [&str; 9] = [
    "Canary-Identity",
    "canary.user",
    "hunter2-pw",
    "cookie-ABCDEF",
    "S3cr3t-PIN-4711",
    "10.99.88.77",
    "fd00:99::77",
    "portal-canary-path",
    "SAMLResponse",
  ];

  fn connected() -> ConnectedInfo {
    ConnectedInfo {
      portal: "vpn.example.com/portal-canary-path".into(),
      gateway: Gateway {
        name: "Canary-Identity gateway".into(),
        address: "gw.example.com".into(),
      },
      gateways: Vec::new(),
      established_at: 0,
      session: None,
      tunnel: TunnelConfiguration {
        interface: "tun0".into(),
        ipv4: Some(TunnelAddress {
          address: "10.99.88.77".into(),
          prefix_length: 32,
        }),
        ipv6: Some(TunnelAddress {
          address: "fd00:99::77".into(),
          prefix_length: 128,
        }),
        gateway_ip: "198.51.100.7".into(),
        dns: vec!["10.99.88.1".into()],
        search_domains: Vec::new(),
        split_dns: Vec::new(),
        included_routes: vec!["10.99.0.0/16".into()],
        excluded_routes: Vec::new(),
        mtu: 1400,
        truncated: false,
      },
      transport: TunnelTransport::Esp,
      skipped: Vec::new(),
      sign_in: SignInUse::Saved,
      engine: None,
      advised_engine: None,
    }
  }

  fn failure(kind: FailureKind, server: &str) -> Failure {
    Failure {
      kind,
      detail: "hunter2-pw cookie-ABCDEF S3cr3t-PIN-4711 SAMLResponse=PHNhbWw".into(),
      server: Some(server.into()),
      unsupported: None,
    }
  }

  fn app() -> AppSnapshot {
    let mut app = AppSnapshot::default();
    app.identities.push(IdentitySummary {
      name: "Canary-Identity".into(),
      portal: "vpn.example.com/portal-canary-path".into(),
      auth_method: AuthMethod::Saml,
      as_gateway: false,
      username: "canary.user".into(),
      cert_file_name: None,
      smart_card: None,
      vpnc_script_rejected: false,
      tunnel_engine: None,
      tunnel_rekey: None,
      proxy: Ok(None),
    });
    app.system.running_as = Some(RunningAs::Flatpak(FlatpakInstall {
      origin: FlatpakOrigin::Bundle,
      scope: Some(FlatpakScope::User),
      branch: Some("master".into()),
      runtime: Some("GNOME Platform 51".into()),
    }));
    app.system.install_kind = Some(InstallKind::RpmOstree);
    app.system.os_name = Some("Fedora Linux 44 (Atomic)".into());
    app.system.gate = Some(BackendGate::Ok);
    app.system.backend = Some(BackendInfo {
      version: "1.7.0 (abcdef123)".into(),
      protocol: (5, 6),
      features: Vec::new(),
    });
    app.system.sso_helper_exit = Some(0);
    app
  }

  fn conn() -> ConnSnapshot {
    ConnSnapshot {
      identity: Some("Canary-Identity".into()),
      phase: Phase::Connected,
      challenge: Some(Challenge::Mfa {
        prompt_id: 1,
        message: "S3cr3t-PIN-4711".into(),
      }),
      connected: Some(Arc::new(connected())),
      ended: Some(DisconnectReason::Failed {
        failure: failure(
          FailureKind::TlsHandshake,
          "canary.user:hunter2-pw@vpn.example.com/portal-canary-path?SAMLResponse=1",
        ),
      }),
      ..ConnSnapshot::default()
    }
  }

  fn report(app: &AppSnapshot, conn: &ConnSnapshot) -> String {
    render(&Facts {
      app,
      conn,
      desktop: Some(Desktop {
        session_type: Some("wayland"),
        name: "COSMIC",
      }),
      toolkit: Toolkit {
        webkit: Some("2.54.1".into()),
        gtk: Some("4.24.1".into()),
        webview2: None,
      },
    })
  }

  #[test]
  fn the_report_has_the_fixed_lines_and_no_private_data() {
    let report = report(&app(), &conn());
    assert_eq!(
      report,
      format!(
        "GP Client {APP_VERSION} (Flatpak, GNOME Platform 51)\n\
         OS: Fedora Linux 44 (Atomic)\n\
         Session: wayland, COSMIC\n\
         Backend: 1.7.0 (abcdef123), protocol 5-6, gate ok\n\
         State: connected, transport esp, retries 0\n\
         Tunnel options: engine default, rekey default\n\
         Proxy: none\n\
         Last failure: tlsHandshake at vpn.example.com\n\
         SSO graphics: default; helper last exit: 0\n\
         WebKitGTK: 2.54.1; GTK: 4.24.1\n"
      )
    );
    for canary in CANARIES {
      assert!(!report.contains(canary), "{canary} leaked:\n{report}");
    }
  }

  #[test]
  fn a_system_without_that_desktop_gets_no_lines_about_it() {
    let (app, conn) = (app(), conn());
    let whole = report(&app, &conn);
    let report = render(&Facts {
      app: &app,
      conn: &conn,
      desktop: None,
      toolkit: parse_toolkit("gp-client-sso 2.0.0 (WebView2 159.0.4402.78)"),
    });
    for part in ["Session", "wayland", "SSO graphics", "WebKitGTK", "GTK"] {
      assert!(whole.contains(part) && !report.contains(part), "{part}:\n{report}");
    }
    assert!(
      report.ends_with("\nSSO helper last exit: 0\nWebView2: 159.0.4402.78\n"),
      "{report}"
    );
    assert_eq!(report.lines().count(), whole.lines().count() - 1);
  }

  #[test]
  fn the_engine_the_rekey_policy_and_the_features_are_named() {
    let (mut app, mut conn) = (app(), conn());
    let mut info = connected();
    info.engine = Some(TunnelEngine::Native);
    conn.connected = Some(Arc::new(info));
    conn.ended = Some(DisconnectReason::Failed {
      failure: Failure {
        unsupported: Some("S3cr3t-PIN-4711".into()),
        ..failure(FailureKind::TunnelFailed, "gw.example.com")
      },
    });
    app.system.backend.as_mut().unwrap().features = vec!["tunnelEngine".into(), "proxy".into()];
    let first = report(&app, &conn);
    assert!(
      first.contains("\nBackend: 1.7.0 (abcdef123), protocol 5-6, features tunnelEngine proxy, gate ok\n"),
      "{first}"
    );
    assert!(
      first.contains("\nState: connected, engine native, transport esp, retries 0\n"),
      "{first}"
    );
    assert!(
      first.contains("\nLast failure: tunnelFailed at gw.example.com\n"),
      "{first}"
    );
    for (engine, rekey, expected) in [
      (
        Some(TunnelEngine::Native),
        Some(TunnelRekey::Seconds(5400)),
        "native, rekey every 5400 s",
      ),
      (
        Some(TunnelEngine::Openconnect),
        Some(TunnelRekey::Gateway),
        "openconnect, rekey gateway",
      ),
      (None, Some(TunnelRekey::Lifetime), "default, rekey lifetime"),
      (None, Some(TunnelRekey::Off), "default, rekey off"),
    ] {
      app.identities[0].tunnel_engine = engine;
      app.identities[0].tunnel_rekey = rekey;
      let report = report(&app, &conn);
      assert!(
        report.contains(&format!("\nTunnel options: engine {expected}\n")),
        "{report}"
      );
      for canary in CANARIES {
        assert!(!report.contains(canary), "{canary} leaked:\n{report}");
      }
    }
  }

  #[test]
  fn a_proxy_is_named_by_its_kind_alone() {
    let (mut app, mut conn) = (app(), conn());
    let mut stored = Identity {
      name: "Canary-Identity".into(),
      proxy_username: Secret::new("canary.proxy.user"),
      proxy_password: Secret::new("hunter2-pw"),
      ..Identity::default()
    };
    for (address, line) in [
      ("http://canary-proxy.example.com:3128", "http"),
      ("socks5://canary-proxy.example.com:1080", "socks5"),
      (
        "http://canary.proxy.user:hunter2-pw@canary-proxy.example.com:3128",
        "not valid",
      ),
    ] {
      stored.proxy = Secret::new(address);
      app.identities = vec![stored.summary(None)];
      for (refused, failure) in [
        (None, "tlsHandshake at vpn.example.com"),
        (Some(ProxyRefusal::Backend), "proxy not supported by the backend"),
        (Some(ProxyRefusal::Engine), "proxy not supported by openconnect"),
        (
          Some(ProxyRefusal::SignInWindow),
          "proxy login not supported by the sign-in window",
        ),
        (
          Some(ProxyRefusal::Stored(ProxyError::LoginInAddress)),
          "proxy not valid",
        ),
      ] {
        conn.proxy_refused = refused;
        let report = report(&app, &conn);
        assert!(report.contains(&format!("\nProxy: {line}\n")), "{report}");
        assert!(report.contains(&format!("\nLast failure: {failure}\n")), "{report}");
        assert!(!report.contains("canary"), "{report}");
        for canary in CANARIES {
          assert!(!report.contains(canary), "{canary} leaked:\n{report}");
        }
      }
    }
  }

  #[test]
  fn unknown_and_failed_states_read_plainly() {
    let mut app = AppSnapshot::default();
    let conn = ConnSnapshot {
      phase: Phase::Reconnecting {
        retry: 2,
        gives_up_at: 0,
      },
      ended: Some(DisconnectReason::Dropped {
        retries: 9,
        failure: Some(failure(
          FailureKind::ServerCertificate {
            reason: CertificateReason::Expired,
          },
          "[2001:db8::1]:443",
        )),
      }),
      ..ConnSnapshot::default()
    };
    let lines = |app: &AppSnapshot, conn: &ConnSnapshot| {
      render(&Facts {
        app,
        conn,
        desktop: Some(Desktop {
          session_type: None,
          name: "",
        }),
        toolkit: Toolkit::default(),
      })
    };
    let report = lines(&app, &conn);
    assert!(report.starts_with(&format!(
      "GP Client {APP_VERSION} (detecting)\nOS: unknown\nSession: unknown, unknown\n"
    )));
    assert!(report.contains("\nBackend: not checked\n"), "{report}");
    assert!(
      report.contains("\nState: reconnecting, retries 2\nTunnel options: unknown\n"),
      "{report}"
    );
    assert!(
      report.contains("\nLast failure: serverCertificate(expired) at [2001:db8::1]:443\n"),
      "{report}"
    );
    assert!(
      report.contains("helper last exit: none\nWebKitGTK: unknown; GTK: unknown\n"),
      "{report}"
    );

    for (origin, source) in [
      (FlatpakOrigin::Flathub, "Flatpak from Flathub"),
      (FlatpakOrigin::Unknown, "Flatpak of unknown origin"),
    ] {
      app.system.running_as = Some(RunningAs::Flatpak(FlatpakInstall {
        origin,
        scope: None,
        branch: None,
        runtime: None,
      }));
      let report = lines(&app, &ConnSnapshot::default());
      assert!(
        report.starts_with(&format!("GP Client {APP_VERSION} ({source})\n")),
        "{report}"
      );
    }

    app.system.gate = Some(BackendGate::Missing);
    app.system.running_as = Some(RunningAs::Package { from_repository: true });
    app.system.install_kind = Some(InstallKind::Dnf);
    let idle = ConnSnapshot {
      ended: Some(DisconnectReason::Failed {
        failure: Failure {
          kind: FailureKind::RequestRejected {
            field: crate::protocol::RejectedField::VpncScript,
          },
          detail: String::new(),
          server: None,
          unsupported: None,
        },
      }),
      ..ConnSnapshot::default()
    };
    let report = lines(&app, &idle);
    assert!(
      report.starts_with(&format!("GP Client {APP_VERSION} (native package, dnf)\n")),
      "{report}"
    );
    assert!(report.contains("\nBackend: gate missing\n"), "{report}");
    assert!(report.contains("\nState: idle, retries 0\n"), "{report}");
    assert!(
      report.contains("\nLast failure: requestRejected(vpncScript)\n"),
      "{report}"
    );
    let user = ConnSnapshot {
      ended: Some(DisconnectReason::SessionEnded {
        message: Some("Canary-Identity was signed out".into()),
      }),
      ..ConnSnapshot::default()
    };
    assert!(lines(&app, &user).contains("\nLast failure: none\n"));
  }

  #[test]
  fn hosts_keep_only_the_authority() {
    for (server, expected) in [
      ("vpn.example.com", "vpn.example.com"),
      ("vpn.example.com:4443", "vpn.example.com:4443"),
      ("https://u:p@vpn.example.com/global-protect?x=1#y", "vpn.example.com"),
      ("u@[2001:db8::1]:443/path", "[2001:db8::1]:443"),
      ("", ""),
    ] {
      assert_eq!(host(server), expected, "{server}");
    }
  }

  #[test]
  fn toolkit_versions_come_from_the_helper_line() {
    let both = Toolkit {
      webkit: Some("2.54.1".into()),
      gtk: Some("4.24.1".into()),
      webview2: None,
    };
    for text in [
      "gp-client-sso 2.0.0 (GTK 4.24.1, WebKitGTK 2.54.1)\n",
      "gp-client-sso 2.0.0\nGTK: 4.24.1\nWebKitGTK: 2.54.1\n",
      "WebKitGTK=2.54.1 GTK=4.24.1",
    ] {
      assert_eq!(parse_toolkit(text), both, "{text}");
    }
    assert_eq!(parse_toolkit("gp-client-sso 2.0.0\n"), Toolkit::default());
    assert_eq!(
      parse_toolkit("gp-client-sso 2.0.0 (WebView2 not installed)\n"),
      Toolkit::default()
    );
    assert_eq!(
      parse_toolkit("GTK unknown WebKitGTK 2.54.1"),
      Toolkit {
        webkit: Some("2.54.1".into()),
        ..Toolkit::default()
      }
    );
  }

  #[cfg(unix)]
  #[tokio::test]
  async fn a_missing_or_failing_helper_reads_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(toolkit(&dir.path().join("absent")).await, Toolkit::default());
    let failing = dir.path().join("failing");
    std::fs::write(&failing, "#!/bin/sh\necho 'GTK 4.24.1'\nexit 1\n").unwrap();
    {
      use std::os::unix::fs::PermissionsExt;
      std::fs::set_permissions(&failing, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(toolkit(&failing).await, Toolkit::default());
  }
}
