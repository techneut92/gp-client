//! Headless captures of the windows for the golden tests (design 7.5). Every case in
//! `tests/golden/cases/*.toml` is drawn by the app's own modules on GPUI's headless platform, with the
//! real text system and the wgpu renderer, into `target/capture/<window>/<case>.png`. The overflow pass
//! then draws every case in `nl` and `fy` and records the text a clip hides. `tests/golden.rs` runs this
//! binary, compares the captures and writes the report.
//!
//! A case file holds `[[case]]` tables:
//!
//! ```toml
//! [[case]]
//! name = "idle"               # unique per window: target/capture/<window>/<name>.png
//! window = "main"             # main (460x822), editor (690x740), settings (640x720) or gallery
//! page = "rest"               # gallery only: a `widgets::gallery::GalleryPage` by name; default "rest"
//! conn = "idle"               # a ConnSnapshot of `fixtures::conn`; default "idle"
//! app = "unlocked"            # an AppSnapshot of `fixtures::app`; default "unlocked"
//! ui = "default"              # a UiState of `fixtures::ui`; default "default"
//! locale = "en"               # the capture's language; default "en", shown as "System default"
//! stage = ["open:identity"]   # what a user does after the first frame, in order; default none
//! phase_ms = 650              # simulated time before the capture, for animations; default 0
//! reference = "main-idle"     # a case of reshoot.toml; without it tests/golden/v2/<file>/<name>.png
//! pending_review = true       # no reference and no golden yet: the capture waits for the owner's review
//!
//! [case.thresholds]           # overrides the compare thresholds; a value left out keeps its default:
//!                             # `REFERENCE_LIMITS` or, without a reference, `GOLDEN_LIMITS` of golden.rs
//! channel = 16                # a pixel fails when a channel differs by more than this (of 255)
//! pixels_percent = 0.5        # the case fails above this share of failing pixels
//! mean = 2.0                  # or above this mean difference (of 255)
//! reason = "why"
//!
//! [[case.mask]]               # left out of the compare: a rectangle or the four corner squares
//! rect = [x, y, width, height]
//! reason = "why"
//! [[case.mask]]
//! corners = 14
//! reason = "1.6.1 rounds its window corners"
//!
//! [[case.clip]]               # the overflow pass accepts text cut at this rectangle's edges
//! rect = [x, y, width, height]
//! reason = "the pane scrolls"
//! ```
//!
//! Rectangles are logical pixels from the window's top left. A fixture that does not exist yet is added
//! to the `fixtures` module below, next to the others.
//!
//! A stage step is `click:<mark>` (a left click on the centre of the element marked so with
//! `widgets::Mark`, such as `button-unlock` or `link-forgot`), `open:<dropdown id>` (a click on that
//! dropdown's trigger), `scroll:<mark>` (the wheel over the element marked so, down to its end),
//! `type:<text>` (typed into the focused field) or `key:<keys>` (keystrokes as GPUI parses them, such as
//! `enter` or `shift-tab`, separated by spaces). The window is drawn before every
//! step, and the pointer leaves the window after the last, as in the 1.6.1 reshoot. No core serves the
//! capture, so a step that calls core fails; a state that needs core's answer is a `ui` fixture.
//!
//! The `en` cases show the language picker on "System default", as the 1.6.1 reshoot did, so the
//! system language must be English: `tests/golden.rs` runs the binary with `LANGUAGE=en`. The gallery window is the widget gallery at
//! `widgets::gallery::SIZE`, written to `target/capture/widgets/<name>.png`. It reads no store: `conn`,
//! `app` and `ui` do not apply to it, `locale` does.

#![allow(
  dead_code,
  unfulfilled_lint_expectations,
  reason = "the capture compiles the whole app and uses a part of it; the app binary checks the rest"
)]

#[path = "../app.rs"]
mod app;
#[path = "../views/editor/fixtures.rs"]
mod editor_fixtures;
#[path = "../i18n.rs"]
mod i18n;
#[path = "../platform/mod.rs"]
mod platform;
#[path = "../store.rs"]
mod store;
#[cfg(test)]
#[path = "../test_bus.rs"]
mod test_bus;
#[path = "../theme/mod.rs"]
mod theme;
#[cfg_attr(not(windows), path = "../tray.rs")]
#[cfg_attr(windows, path = "../platform/windows/tray.rs")]
mod tray;
#[path = "../views/mod.rs"]
mod views;
#[path = "../widgets/mod.rs"]
mod widgets;
#[path = "../windows.rs"]
mod windows;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use futures::FutureExt as _;
use gpui_kit::{
  AnyWindowHandle, AppContext as _, HeadlessAppContext, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
  MouseUpEvent, Pixels, PlatformHeadlessRenderer, PlatformInput, PlatformTextSystem, Render, ScrollDelta, ScrollEvent,
  Size, Styled as _, px, size,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use crate::widgets::gallery::{self, Gallery, GalleryPage};
use crate::windows::Surface;

const LOCALE: &str = "en";
/// The languages of the overflow pass (theme-i18n 7.5).
const OVERFLOW_LOCALES: [&str; 2] = ["nl", "fy"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Window {
  Main,
  Editor,
  Settings,
  Gallery,
}

impl Window {
  fn surface(self) -> Option<Surface> {
    match self {
      Window::Main => Some(Surface::Main),
      Window::Editor => Some(Surface::Editor),
      Window::Settings => Some(Surface::Settings),
      Window::Gallery => None,
    }
  }

  fn size(self) -> Size<Pixels> {
    match self.surface() {
      Some(surface) => surface.size(),
      None => size(px(gallery::SIZE.width), px(gallery::SIZE.height)),
    }
  }

  fn dir(self) -> &'static str {
    match self {
      Window::Main => "main",
      Window::Editor => "editor",
      Window::Settings => "settings",
      Window::Gallery => "widgets",
    }
  }
}

fn default_conn() -> String {
  "idle".into()
}

fn default_app() -> String {
  "unlocked".into()
}

fn default_ui() -> String {
  "default".into()
}

fn default_locale() -> String {
  LOCALE.into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Thresholds {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  channel: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pixels_percent: Option<f64>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  mean: Option<f64>,
  reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Mask {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  rect: Option<[f32; 4]>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  corners: Option<f32>,
  reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Allow {
  rect: [f32; 4],
  reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
  name: String,
  window: Window,
  #[serde(default = "default_conn")]
  conn: String,
  #[serde(default = "default_app")]
  app: String,
  #[serde(default = "default_ui")]
  ui: String,
  #[serde(default = "default_locale")]
  locale: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  page: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  stage: Vec<String>,
  #[serde(default)]
  phase_ms: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  reference: Option<String>,
  #[serde(default)]
  pending_review: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  thresholds: Option<Thresholds>,
  #[serde(default)]
  mask: Vec<Mask>,
  #[serde(default)]
  clip: Vec<Allow>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaseFile {
  #[serde(default)]
  case: Vec<Case>,
}

/// One case file's cases, named by the file's stem (`main`, `editor`, ...).
struct Loaded {
  file: String,
  case: Case,
}

/// One step of a case's `stage`.
enum Step<'a> {
  Click(String),
  Scroll(String),
  Type(&'a str),
  Keys(Vec<gpui_kit::Keystroke>),
}

impl<'a> Step<'a> {
  fn parse(step: &'a str) -> Result<Self> {
    let (verb, arg) = step
      .split_once(':')
      .with_context(|| format!("the stage step {step:?} is not verb:argument"))?;
    ensure!(!arg.is_empty(), "the stage step {step:?} has no argument");
    Ok(match verb {
      "click" => Step::Click(arg.to_owned()),
      "open" => Step::Click(format!("dropdown-{arg}")),
      "scroll" => Step::Scroll(arg.to_owned()),
      "type" => Step::Type(arg),
      "key" => Step::Keys(
        arg
          .split(' ')
          .map(|key| {
            gpui_kit::Keystroke::parse_with_os(key, gpui_kit::OperatingSystem::Linux)
              .ok()
              .with_context(|| format!("{step:?}: no key {key:?}"))
          })
          .collect::<Result<_>>()?,
      ),
      _ => bail!("the stage step {step:?} is not click, open, scroll, type or key"),
    })
  }
}

impl Case {
  fn page(&self) -> Result<GalleryPage> {
    match &self.page {
      None => Ok(GalleryPage::Rest),
      Some(name) => GalleryPage::from_name(name).with_context(|| format!("{}: no gallery page {name:?}", self.name)),
    }
  }
}

fn check(case: &Case) -> Result<()> {
  ensure!(!case.name.is_empty(), "a case has no name");
  ensure!(
    case
      .name
      .chars()
      .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
    "{}: a name is lowercase ASCII, digits and '-'",
    case.name
  );
  ensure!(
    i18n::Locale::from_code(&case.locale).is_some(),
    "{}: no catalog for the locale {:?}",
    case.name,
    case.locale
  );
  ensure!(
    !(case.pending_review && case.reference.is_some()),
    "{}: a case with a 1.6.1 reference is never pending review",
    case.name
  );
  ensure!(
    case.page.is_none() || case.window == Window::Gallery,
    "{}: only a gallery case names a page",
    case.name
  );
  case.page()?;
  for step in &case.stage {
    Step::parse(step).with_context(|| case.name.clone())?;
  }
  if let Some(t) = &case.thresholds {
    ensure!(
      !t.reason.trim().is_empty(),
      "{}: the thresholds need a reason",
      case.name
    );
  }
  for mask in &case.mask {
    ensure!(
      mask.rect.is_some() != mask.corners.is_some(),
      "{}: a mask is either a rect or corners",
      case.name
    );
    ensure!(
      !mask.reason.trim().is_empty(),
      "{}: every mask needs a reason",
      case.name
    );
  }
  for allow in &case.clip {
    ensure!(
      !allow.reason.trim().is_empty(),
      "{}: every clip needs a reason",
      case.name
    );
  }
  Ok(())
}

fn load(dir: &Path) -> Result<Vec<Loaded>> {
  let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
    .with_context(|| format!("reading {}", dir.display()))?
    .map(|entry| entry.map(|e| e.path()))
    .collect::<std::io::Result<_>>()?;
  files.retain(|p| p.extension().is_some_and(|e| e == "toml"));
  files.sort();
  let mut cases = Vec::new();
  let mut seen = HashSet::new();
  for path in files {
    let file = path
      .file_stem()
      .and_then(|s| s.to_str())
      .context("a case file name is UTF-8")?
      .to_owned();
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let parsed: CaseFile = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    for case in parsed.case {
      check(&case).with_context(|| path.display().to_string())?;
      ensure!(
        seen.insert((case.window, case.name.clone())),
        "{}: the case {} is named twice for the {} window",
        path.display(),
        case.name,
        case.window.dir()
      );
      cases.push(Loaded {
        file: file.clone(),
        case,
      });
    }
  }
  Ok(cases)
}

/// Named snapshots for the cases. Each view unit adds what its cases name.
mod fixtures {
  use std::sync::Arc;

  use anyhow::{Context as _, Result, bail};
  use gp_client_core::CertInfo;
  use gp_client_core::config::ConfigError;
  use gp_client_core::identity::AuthMethod;
  use gp_client_core::protocol::{
    ConnectedInfo, DisconnectReason, Extension, Failure, FailureKind, Gateway, SessionInfo, SessionWarning, SignInUse,
    SkipReason, SkippedGateway, TunnelAddress, TunnelConfiguration, TunnelEngine, TunnelStatistics, TunnelTransport,
    features,
  };
  use gp_client_core::session::ProxyRefusal;
  use gp_client_core::session::snapshot::{
    AppSnapshot, Challenge, ConnSnapshot, GatewayRow, GatewaySignInPrompt, HandlerStatus, IdentitySummary, Latency,
    Phase, SmartCardRef, Step,
  };
  use gp_client_core::system::{
    BackendGate, BackendInfo, FlatpakInstall, FlatpakOrigin, FlatpakScope, InstallKind, InstallOutcome, Release,
    RunningAs, SelfUpdateOutcome, UpdateCheckError,
  };
  use gp_client_core::vault::VaultError;
  use gp_sso::proxy::ProxyError;
  use gpui_kit::{point, px};

  use crate::store::{MainRoute, SettingsTab, UiState, UpdateRun, UpdateStep};

  /// The time every capture is drawn at, in Unix seconds: 2026-12-01 00:00 UTC.
  pub(crate) const NOW: u64 = 1_796_083_200;
  /// The app version every capture shows.
  pub(crate) const VERSION: &str = "2.0.0";
  /// The release the update cases offer. Core compares it with the app's own version, not with
  /// [`VERSION`], so it is one no release reaches.
  const UPDATE: &str = "99.0.0";
  /// How long the connected fixtures have been up: `Connected · 00:12:34`.
  const UP_SECS: u64 = 754;

  fn identity(name: &str, auth_method: AuthMethod) -> IdentitySummary {
    IdentitySummary {
      name: name.into(),
      portal: "vpn.example.com".into(),
      auth_method,
      as_gateway: false,
      username: "alice".into(),
      cert_file_name: None,
      smart_card: None,
      vpnc_script_rejected: false,
      tunnel_engine: None,
      tunnel_rekey: None,
      proxy: Ok(None),
    }
  }

  /// The identities of the 1.6.1 fixture vault, in its order (reshoot.toml).
  fn reshoot() -> Vec<IdentitySummary> {
    let card = |name: &str, cert_id: &str| IdentitySummary {
      smart_card: Some(SmartCardRef {
        module_path: "/usr/lib64/opensc-pkcs11.so".into(),
        cert_id: cert_id.into(),
        cert_manufacturer: "piv_II".into(),
      }),
      ..identity(name, AuthMethod::SmartCard)
    };
    vec![
      identity("Auto detect", AuthMethod::Auto),
      card("Card stored", "03"),
      card("Card ask PIN", "03"),
      card("Card ask cert", ""),
      card("Card ask both", ""),
      IdentitySummary {
        cert_file_name: Some("client.p12".into()),
        ..identity("Cert file", AuthMethod::CertFile)
      },
      identity("SAML browser", AuthMethod::Saml),
      identity("Password", AuthMethod::Password),
    ]
  }

  fn cert(id: &str, slot: &str, expiry: &str) -> CertInfo {
    CertInfo {
      manufacturer: "piv_II".into(),
      id: id.into(),
      label: format!("Certificate for {slot}"),
      subject: "CN=Alice Example,O=Example".into(),
      token: "Alice Example".into(),
      model: "YubiKey".into(),
      slot: slot.into(),
      expiry: expiry.into(),
    }
  }

  fn gateway(name: &str, address: &str) -> Gateway {
    Gateway {
      name: name.into(),
      address: address.into(),
    }
  }

  fn connected_info() -> ConnectedInfo {
    ConnectedInfo {
      portal: "vpn.example.com".into(),
      gateway: gateway("EU-West", "gw1.example.com"),
      gateways: vec![
        gateway("EU-West", "gw1.example.com"),
        gateway("US-East", "gw2.example.com"),
        gateway("AP-South", "gw3.example.com"),
      ],
      established_at: (NOW - UP_SECS) * 1000,
      session: Some(SessionInfo {
        expires_at: Some(NOW + 8 * 3600),
        lifetime_warning: Some(SessionWarning {
          prior_secs: 600,
          message: String::new(),
        }),
        inactivity_warning: None,
        admin_logout_message: None,
        can_extend: false,
        extension: Extension::None,
      }),
      tunnel: TunnelConfiguration {
        interface: "tun0".into(),
        ipv4: Some(TunnelAddress {
          address: "10.8.0.12".into(),
          prefix_length: 32,
        }),
        ipv6: None,
        gateway_ip: "192.0.2.10".into(),
        dns: vec!["10.0.0.53".into()],
        search_domains: vec!["corp.example.com".into()],
        split_dns: Vec::new(),
        included_routes: vec!["10.0.0.0/8".into()],
        excluded_routes: Vec::new(),
        mtu: 1400,
        truncated: false,
      },
      transport: TunnelTransport::Esp,
      skipped: Vec::new(),
      sign_in: SignInUse::Interactive,
      engine: None,
      advised_engine: None,
    }
  }

  fn release(version: &str) -> Release {
    Release {
      version: version.into(),
      url: format!("https://github.com/techneut92/gp-client/releases/tag/v{version}"),
    }
  }

  /// Settings as the re-shoot saw them, on a 2.0 host: a bundle Flatpak on the GNOME 50 runtime, the
  /// backend 1.7.0 running, both up to date.
  fn settings(app: &mut AppSnapshot) {
    app.identities = reshoot();
    app.config.selected_identity = Some("Auto detect".into());
    app.system.backend = Some(BackendInfo {
      version: "1.7.0 (abcdef123)".into(),
      protocol: (5, 6),
      features: Vec::new(),
    });
    app.system.install_kind = Some(InstallKind::RpmOstree);
    app.system.os_name = Some("Fedora Linux 44 (Workstation Edition)".into());
    app.system.running_as = Some(RunningAs::Flatpak(FlatpakInstall {
      origin: FlatpakOrigin::Bundle,
      scope: Some(FlatpakScope::User),
      branch: Some("stable".into()),
      runtime: Some("GNOME Platform 50".into()),
    }));
    app.updates.app = Some(Ok(release(VERSION)));
    app.updates.backend = Some(Ok(release("1.7.0")));
    app.updates.backend_known = Some(release("1.7.0"));
  }

  pub(crate) fn conn(name: &str) -> Result<ConnSnapshot> {
    let work = Some("Work".to_owned());
    Ok(match name {
      "idle" => ConnSnapshot::default(),
      "connecting" => ConnSnapshot {
        seq: 1,
        identity: work,
        phase: Phase::Authenticating,
        step: Some(Step::SigningIn),
        ..ConnSnapshot::default()
      },
      "connected" => ConnSnapshot {
        seq: 1,
        identity: work,
        phase: Phase::Connected,
        connected: Some(Arc::new(connected_info())),
        ..ConnSnapshot::default()
      },
      "failed" => ConnSnapshot {
        seq: 1,
        identity: work,
        ended: Some(DisconnectReason::Failed {
          failure: Failure {
            kind: FailureKind::Network,
            detail: String::new(),
            server: Some("vpn.example.com".into()),
            unsupported: None,
          },
        }),
        ..ConnSnapshot::default()
      },
      _ => return main_conn(name),
    })
  }

  /// The main window's states (ui-main 6.3, 1.18), for the identity "Auto detect" of the reshoot
  /// vault.
  fn main_conn(name: &str) -> Result<ConnSnapshot> {
    let auto = Some("Auto detect".to_owned());
    let busy = |challenge: Challenge| ConnSnapshot {
      seq: 2,
      identity: auto.clone(),
      phase: Phase::Authenticating,
      challenge: Some(challenge),
      ..ConnSnapshot::default()
    };
    let up = |phase: Phase, info: ConnectedInfo| ConnSnapshot {
      seq: 2,
      identity: auto.clone(),
      phase,
      connected: Some(Arc::new(info)),
      ..ConnSnapshot::default()
    };
    let ended = |reason: DisconnectReason| ConnSnapshot {
      seq: 2,
      identity: auto.clone(),
      ended: Some(reason),
      ..ConnSnapshot::default()
    };
    let rows = |latencies: [Latency; 3]| {
      connected_info()
        .gateways
        .into_iter()
        .zip(latencies)
        .map(|(gateway, latency)| GatewayRow { gateway, latency })
        .collect::<Vec<_>>()
    };
    Ok(match name {
      "auth-failed" => ended(DisconnectReason::Failed {
        failure: Failure {
          kind: FailureKind::GatewayRejected,
          detail: "sending ConnectAuth to gpservice: org.freedesktop.DBus.Error.Failed: gateway login failed: invalid \
                   username or password"
            .into(),
          server: Some("gw1.example.com".into()),
          unsupported: None,
        },
      }),
      "unsupported" | "unsupported-proxy" => ConnSnapshot {
        has_proxy: name == "unsupported-proxy",
        ..ended(DisconnectReason::Failed {
          failure: Failure {
            kind: FailureKind::TunnelFailed,
            detail: "The native tunnel engine cannot serve this gateway: client key: no signature scheme the gateway \
                     accepts. To connect, choose the openconnect engine (engine = openconnect in \
                     /etc/gpservice/tunnel.conf)"
              .into(),
            server: Some("gw1.example.com".into()),
            unsupported: Some("client key: no signature scheme the gateway accepts".into()),
          },
        })
      },
      "proxy-backend" | "proxy-engine" | "proxy-stored" => {
        let refusal = match name {
          "proxy-backend" => ProxyRefusal::Backend,
          "proxy-engine" => ProxyRefusal::Engine,
          _ => ProxyRefusal::Stored(ProxyError::Address),
        };
        ConnSnapshot {
          has_proxy: true,
          proxy_refused: Some(refusal),
          ..ended(DisconnectReason::Failed {
            failure: Failure {
              kind: FailureKind::Internal,
              detail: refusal.to_string(),
              server: None,
              unsupported: None,
            },
          })
        }
      }
      "dropped" => ended(DisconnectReason::Dropped {
        retries: 4,
        failure: Some(Failure {
          kind: FailureKind::Network,
          detail: "gw1.example.com: connection timed out".into(),
          server: Some("gw1.example.com".into()),
          unsupported: None,
        }),
      }),
      "session-ended" => ended(DisconnectReason::SessionEnded {
        message: Some("Your session was ended by the administrator.".into()),
      }),
      "card-removed" => ended(DisconnectReason::SmartCardRemoved),
      "trying-gateway" => ConnSnapshot {
        seq: 2,
        identity: auto.clone(),
        phase: Phase::Connecting,
        step: Some(Step::TryingGateway {
          name: "US-East".into(),
          index: 2,
          total: 3,
        }),
        ..ConnSnapshot::default()
      },
      "disconnecting" => ConnSnapshot {
        phase: Phase::Disconnecting { cancelling: false },
        ..up(Phase::Connected, connected_info())
      },
      "reconnecting" => up(
        Phase::Reconnecting {
          retry: 2,
          gives_up_at: (NOW + 600) * 1000,
        },
        connected_info(),
      ),
      "extend" => {
        let mut info = connected_info();
        if let Some(session) = info.session.as_mut() {
          session.expires_at = Some(NOW + 9 * 60);
          session.can_extend = true;
        }
        up(Phase::Connected, info)
      }
      "engine-advice" => {
        let mut info = connected_info();
        info.engine = Some(TunnelEngine::Openconnect);
        info.advised_engine = Some(TunnelEngine::Native);
        up(Phase::Connected, info)
      }
      "engine" | "engine-both" => {
        let mut info = connected_info();
        info.gateway = gateway("AP-South", "gw3.example.com");
        info.engine = Some(TunnelEngine::Native);
        if name == "engine-both" {
          info.engine = Some(TunnelEngine::Openconnect);
          info.advised_engine = Some(TunnelEngine::Native);
        }
        info.skipped = vec![
          SkippedGateway {
            gateway: gateway("EU-West", "gw1.example.com"),
            reason: SkipReason::TunnelFailed,
            unsupported: Some("client key: no signature scheme the gateway accepts".into()),
          },
          SkippedGateway {
            gateway: gateway("US-East", "gw2.example.com"),
            reason: SkipReason::Unreachable,
            unsupported: None,
          },
        ];
        up(Phase::Connected, info)
      }
      "details" => {
        let mut info = connected_info();
        info.tunnel.ipv6 = Some(TunnelAddress {
          address: "fd00:10:8::12".into(),
          prefix_length: 64,
        });
        info.tunnel.dns.push("10.0.0.54".into());
        info.tunnel.split_dns = vec!["corp.example.com".into(), "lab.example.com".into()];
        info.tunnel.included_routes = (0..11).map(|i| format!("10.{i}.0.0/16")).collect();
        info.tunnel.excluded_routes = vec!["10.0.99.0/24".into()];
        info.skipped = vec![SkippedGateway {
          gateway: gateway("US-East", "gw2.example.com"),
          reason: SkipReason::Unreachable,
          unsupported: None,
        }];
        ConnSnapshot {
          statistics: Some(TunnelStatistics {
            rx_bytes: 52_428_800,
            tx_bytes: 3_250_585,
            rx_packets: 41_000,
            tx_packets: 23_000,
            age_ms: 1200,
          }),
          ..up(Phase::Connected, info)
        }
      }
      "pin" => busy(Challenge::Pin {
        card: "piv_II".into(),
        module: "/usr/lib64/opensc-pkcs11.so".into(),
        certs: Vec::new(),
        preselect: None,
      }),
      "pin-certs" => busy(Challenge::Pin {
        card: "piv_II".into(),
        module: "/usr/lib64/opensc-pkcs11.so".into(),
        certs: vec![
          cert("01", "PIV Authentication", "2027-06-30"),
          cert("03", "Key Management", "2027-06-30"),
        ],
        preselect: None,
      }),
      "mfa" => busy(Challenge::Mfa {
        prompt_id: 1,
        message: "Enter the code from your authenticator app".into(),
      }),
      "gateway" => busy(Challenge::Gateway {
        prompt_id: 1,
        preferred: "gw1.example.com".into(),
        gateways: rows([Latency::Millis(18), Latency::Pending, Latency::Unreachable]),
      }),
      "gateway-password" => busy(Challenge::GatewaySignIn {
        prompt_id: 1,
        gateway: gateway("EU-West", "gw1.example.com"),
        prompt: GatewaySignInPrompt::Password {
          username_label: "Username".into(),
          password_label: "Password".into(),
          rejected: true,
        },
      }),
      "gateway-saml" => busy(Challenge::GatewaySignIn {
        prompt_id: 1,
        gateway: gateway("EU-West", "gw1.example.com"),
        prompt: GatewaySignInPrompt::Saml,
      }),
      "browser" => busy(Challenge::BrowserWait {
        paste_error: false,
        handler: HandlerStatus::Registered,
      }),
      "browser-problem" => busy(Challenge::BrowserWait {
        paste_error: true,
        handler: HandlerStatus::Override {
          file: "/home/alice/.config/mimeapps.list".into(),
          line: 4,
        },
      }),
      _ => bail!("no ConnSnapshot fixture {name:?}"),
    })
  }

  pub(crate) fn app(name: &str) -> Result<AppSnapshot> {
    let mut app = AppSnapshot {
      keyring_available: true,
      tray_online: true,
      identities: vec![
        identity("Work", AuthMethod::Saml),
        identity("Lab", AuthMethod::Password),
      ],
      ..AppSnapshot::default()
    };
    app.system.gate = Some(BackendGate::Ok);
    app.vault.exists = true;
    app.vault.unlocked = true;
    app.config.selected_identity = Some("Work".into());
    match name {
      "unlocked" => {}
      "empty" => {
        app.identities.clear();
        app.config.selected_identity = None;
      }
      "boot" => app = AppSnapshot::default(),
      "setup" => {
        app.vault.exists = false;
        app.vault.unlocked = false;
        app.identities.clear();
      }
      "locked" => {
        app.vault.unlocked = false;
        app.identities.clear();
      }
      "backend-missing" => app.system.gate = Some(BackendGate::Missing),
      "settings" => settings(&mut app),
      "settings-deleted" => {
        settings(&mut app);
        app.identities.remove(0);
      }
      "settings-renamed" => {
        settings(&mut app);
        let mut renamed = app.identities.remove(0);
        renamed.name = "Auto detect EU".into();
        app.identities.push(renamed);
      }
      "settings-locked" => {
        settings(&mut app);
        app.vault.unlocked = false;
        app.identities.clear();
      }
      "settings-empty" => {
        settings(&mut app);
        app.identities.clear();
      }
      "settings-no-keyring" => {
        settings(&mut app);
        app.keyring_available = false;
      }
      "settings-config-unreadable" => {
        settings(&mut app);
        app.config_unreadable = true;
      }
      "settings-update" => {
        settings(&mut app);
        app.updates.app = Some(Ok(release(UPDATE)));
        app.updates.backend = Some(Ok(release("1.7.1")));
        app.updates.backend_known = Some(release("1.7.1"));
      }
      "settings-flathub" => {
        settings(&mut app);
        app.updates.app = Some(Ok(release(UPDATE)));
        if let Some(RunningAs::Flatpak(install)) = &mut app.system.running_as {
          install.origin = FlatpakOrigin::Flathub;
        }
      }
      "settings-check-failed" => {
        settings(&mut app);
        app.updates.app = Some(Err(UpdateCheckError::Unreachable));
        app.updates.backend = Some(Err(UpdateCheckError::Unreachable));
      }
      "settings-checking" => {
        settings(&mut app);
        app.updates.checking = true;
      }
      "settings-backend-missing" => {
        settings(&mut app);
        app.system.gate = Some(BackendGate::Missing);
        app.system.backend = None;
      }
      "settings-native" => {
        settings(&mut app);
        app.system.running_as = Some(RunningAs::Package { from_repository: true });
        app.system.install_kind = Some(InstallKind::Dnf);
      }
      "settings-native-update" => {
        settings(&mut app);
        app.system.running_as = Some(RunningAs::Package { from_repository: false });
        app.system.install_kind = Some(InstallKind::Dnf);
        app.updates.app = Some(Ok(release(UPDATE)));
      }
      "settings-no-installer" => {
        settings(&mut app);
        app.system.running_as = Some(RunningAs::Source);
        app.system.install_kind = None;
        app.system.os_name = Some("NixOS 26.05 (Xantusia)".into());
        app.updates.backend = Some(Ok(release("1.7.1")));
        app.updates.backend_known = Some(release("1.7.1"));
      }
      _ => return main_app(name),
    }
    Ok(app)
  }

  /// The 1.6.1 fixture vault unlocked, as the reshoot shot it: no keyring, no tray.
  fn main_app(name: &str) -> Result<AppSnapshot> {
    let mut app = AppSnapshot {
      identities: reshoot(),
      ..AppSnapshot::default()
    };
    app.system.gate = Some(BackendGate::Ok);
    app.system.install_kind = Some(InstallKind::Dnf);
    app.system.running_as = Some(RunningAs::Package { from_repository: true });
    app.vault.exists = true;
    app.vault.unlocked = true;
    app.config.selected_identity = Some("Auto detect".into());
    match name {
      "reshoot" => {}
      "reshoot-card" => app.config.selected_identity = Some("Card stored".into()),
      "vpnc-rejected" => app.identities[0].vpnc_script_rejected = true,
      "update" => {
        app.updates.app = Some(Ok(release(UPDATE)));
        app.updates.backend = Some(Ok(release("1.7.2")));
        app.system.backend = Some(BackendInfo {
          version: "1.7.0".into(),
          protocol: (6, 6),
          features: Vec::new(),
        });
      }
      "tunnel-engine" | "proxy" => {
        let mut listed = vec![features::TUNNEL_ENGINE.to_owned()];
        if name == "proxy" {
          listed.push(features::PROXY.to_owned());
        }
        app.system.backend = Some(BackendInfo {
          version: "1.8.0".into(),
          protocol: (5, 6),
          features: listed,
        });
      }
      "setup-no-keyring" => {
        app.identities.clear();
        app.vault.exists = false;
        app.vault.unlocked = false;
        app.config.selected_identity = None;
      }
      "unreadable" => {
        app.identities.clear();
        app.vault.unlocked = false;
        app.vault.unreadable = true;
      }
      "import" => {
        app.identities.clear();
        app.vault.exists = false;
        app.vault.unlocked = false;
        app.import.available = true;
      }
      "backend-too-old" => app.system.gate = Some(BackendGate::TooOld),
      "backend-too-new" => {
        app.system.gate = Some(BackendGate::TooNew);
        app.system.backend = Some(BackendInfo {
          version: "1.9.0".into(),
          protocol: (7, 7),
          features: Vec::new(),
        });
      }
      _ => bail!("no AppSnapshot fixture {name:?}"),
    }
    // The install commands name the machine's architecture; the goldens show x86_64.
    for step in app
      .system
      .install_options
      .iter_mut()
      .flat_map(|option| &mut option.steps)
    {
      step.command = step.command.replace(std::env::consts::ARCH, "x86_64");
    }
    Ok(app)
  }

  fn settings_tab(tab: SettingsTab) -> UiState {
    UiState {
      settings_tab: tab,
      ..UiState::default()
    }
  }

  /// About during or after "Update all" of backend 1.7.1 and GP Client [`UPDATE`] (fixture `settings-update`).
  fn settings_run(change: impl FnOnce(&mut UpdateRun)) -> UiState {
    let mut run = UpdateRun::start(true, true, "1.7.1".into(), UPDATE.into());
    change(&mut run);
    settings_ran(run)
  }

  fn settings_ran(run: UpdateRun) -> UiState {
    UiState {
      settings_update: run,
      ..settings_tab(SettingsTab::About)
    }
  }

  pub(crate) fn ui(name: &str) -> Result<UiState> {
    Ok(match name {
      "default" => UiState::default(),
      "details" => UiState {
        main_route: MainRoute::Details,
        ..UiState::default()
      },
      "extended" => UiState {
        extension_result: Some(true),
        ..UiState::default()
      },
      // The unlock with 111111 that core refused: the reply is the store's, so a capture seeds it.
      "wrong-pin" => {
        let mut ui = UiState::default();
        ui.typed.lock_pin.push_str("111111");
        ui.vault.error = Some(VaultError::WrongPin);
        ui
      }
      "settings-identities" => settings_tab(SettingsTab::Identities),
      "settings-general" => settings_tab(SettingsTab::General),
      "settings-support" => settings_tab(SettingsTab::Support),
      "settings-about" => settings_tab(SettingsTab::About),
      "settings-identities-end" => {
        let mut ui = settings_tab(SettingsTab::Identities);
        ui.settings_scroll
          .insert(SettingsTab::Identities, point(px(0.), px(-100_000.)));
        ui
      }
      "settings-about-end" => {
        let mut ui = settings_tab(SettingsTab::About);
        ui.settings_scroll
          .insert(SettingsTab::About, point(px(0.), px(-100_000.)));
        ui
      }
      "settings-update-backend-running" => settings_run(|run| run.backend = UpdateStep::Running(12)),
      "settings-update-app-running" => settings_run(|run| {
        run.backend_finished(InstallOutcome::RestartPending);
        run.app = UpdateStep::Running(5);
      }),
      "settings-update-restart" => settings_run(|run| {
        run.backend_finished(InstallOutcome::RestartPending);
        run.app_finished(SelfUpdateOutcome::Installed);
      }),
      "settings-update-reboot" => settings_run(|run| {
        run.backend_finished(InstallOutcome::Installed { reboot: true });
        run.app_finished(SelfUpdateOutcome::Installed);
      }),
      "settings-update-backend-failed" => settings_run(|run| {
        run.backend_finished(InstallOutcome::Failed {
          detail: "Could not depsolve transaction: globalprotect-openconnect-dw-1.7.1 requires openconnect".into(),
        });
      }),
      "settings-update-app-failed" => settings_run(|run| {
        run.backend_finished(InstallOutcome::Installed { reboot: false });
        run.app_finished(SelfUpdateOutcome::ChecksumMismatch);
      }),
      "settings-update-opened" => {
        let mut run = UpdateRun::start(false, true, String::new(), UPDATE.into());
        run.app_finished(SelfUpdateOutcome::OpenedReleasePage);
        settings_ran(run)
      }
      "settings-general-save-error" => UiState {
        settings_save_error: Some(ConfigError::Autostart {
          detail: "Permission denied (os error 13)".into(),
        }),
        ..settings_tab(SettingsTab::General)
      },
      "settings-general-saved" => UiState {
        settings_saved: true,
        ..settings_tab(SettingsTab::General)
      },
      _ => crate::editor_fixtures::ui(name).with_context(|| format!("no UiState fixture {name:?}"))?,
    })
  }
}

/// Clipped text the overflow pass found, as `golden.rs` reads it.
mod overflow {
  use std::borrow::Cow;
  use std::cell::RefCell;
  use std::collections::{BTreeMap, HashMap};
  use std::rc::Rc;
  use std::sync::{Arc, Mutex, PoisonError};

  use anyhow::Result;
  use gpui_kit::{
    AtlasKey, AtlasTextureId, AtlasTile, Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla,
    LineLayout, MissingGlyphSink, Pixels, PlatformAtlas, PlatformHeadlessRenderer, PlatformTextSystem,
    RenderGlyphParams, SUBPIXEL_VARIANTS_X, ScaledPixels, Scene, Size, TextRenderingMode, TileId, point, size,
  };
  use image::RgbaImage;
  use serde::Serialize;

  /// How far a glyph's raster box reaches: far enough that every glyph GPUI paints reaches its content
  /// mask, so a glyph a mask hides stays in the scene instead of being dropped.
  const REACH: i32 = 1 << 16;
  /// A glyph may cross its mask by this much (device pixels) before it counts as cut: raster boxes are
  /// whole pixels and layout rounds.
  const TOLERANCE: f32 = 1.0;

  #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
  #[serde(rename_all = "lowercase")]
  pub(crate) enum Side {
    Left,
    Top,
    Right,
    Bottom,
  }

  /// A run of glyphs on one baseline that one mask cuts or hides, in logical pixels.
  #[derive(Debug, Clone, Serialize)]
  pub(crate) struct Clip {
    pub locale: String,
    pub text: String,
    pub rect: [f32; 4],
    pub mask: [f32; 4],
    pub sides: Vec<Side>,
  }

  /// The real text system, with each glyph's raster box widened to [`REACH`] and its font's bounding box
  /// widened alike, so GPUI culls no glyph by its mask. Layout is untouched: shaping, advances and
  /// metrics other than the bounding box come from the real system.
  pub(crate) struct Text {
    inner: Arc<dyn PlatformTextSystem>,
    ink: Mutex<HashMap<RenderGlyphParams, Bounds<DevicePixels>>>,
    chars: Mutex<HashMap<(FontId, GlyphId), char>>,
  }

  impl Text {
    pub(crate) fn new(inner: Arc<dyn PlatformTextSystem>) -> Self {
      Self {
        inner,
        ink: Mutex::default(),
        chars: Mutex::default(),
      }
    }
  }

  impl PlatformTextSystem for Text {
    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
      self.inner.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
      self.inner.set_missing_glyph_sink(sink);
    }

    fn all_font_names(&self) -> Vec<String> {
      self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
      self.inner.font_id(descriptor)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
      self.inner.prewarm_fonts(font_ids);
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
      let mut metrics = self.inner.font_metrics(font_id);
      let reach = metrics.units_per_em as f32 * REACH as f32;
      metrics.bounding_box = Bounds {
        origin: point(-reach, -reach),
        size: size(2.0 * reach, 2.0 * reach),
      };
      metrics
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
      self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
      self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
      self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
      let ink = self.inner.glyph_raster_bounds(params)?;
      self
        .ink
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(params.clone(), ink);
      Ok(Bounds {
        origin: point(DevicePixels(-REACH), DevicePixels(-REACH)),
        size: size(DevicePixels(2 * REACH), DevicePixels(2 * REACH)),
      })
    }

    fn rasterize_glyph(
      &self,
      _params: &RenderGlyphParams,
      raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
      Ok((raster_bounds.size, Vec::new()))
    }

    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
      let layout = self.inner.layout_line(text, font_size, runs);
      let mut chars = self.chars.lock().unwrap_or_else(PoisonError::into_inner);
      for run in &layout.runs {
        for glyph in &run.glyphs {
          if let Some(ch) = text.get(glyph.index..).and_then(|rest| rest.chars().next()) {
            chars.entry((run.font_id, glyph.id)).or_insert(ch);
          }
        }
      }
      layout
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
      self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
      self.inner.glyph_dilation_for_color(color)
    }
  }

  /// Tiles without pixels: only their size and key matter here.
  #[derive(Default)]
  pub(crate) struct Atlas(Mutex<Tiles>);

  #[derive(Default)]
  struct Tiles {
    by_key: HashMap<AtlasKey, AtlasTile>,
    keys: HashMap<u32, AtlasKey>,
    next: u32,
  }

  impl PlatformAtlas for Atlas {
    fn get_or_insert_with<'a>(
      &self,
      key: AtlasKey,
      build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(tile) = tiles.by_key.get(&key) {
        return Ok(Some(*tile));
      }
      let Some((size, _)) = build()? else {
        return Ok(None);
      };
      tiles.next += 1;
      let tile = AtlasTile {
        texture_id: AtlasTextureId {
          index: 0,
          kind: key.texture_kind(),
        },
        tile_id: TileId(tiles.next),
        padding: 0,
        bounds: Bounds {
          origin: point(DevicePixels(0), DevicePixels(0)),
          size,
        },
      };
      let id = tiles.next;
      tiles.keys.insert(id, key.clone());
      tiles.by_key.insert(key, tile);
      Ok(Some(tile))
    }

    fn remove(&self, key: &AtlasKey) {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      if let Some(tile) = tiles.by_key.remove(key) {
        tiles.keys.remove(&tile.tile_id.0);
      }
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
      let mut tiles = self.0.lock().unwrap_or_else(PoisonError::into_inner);
      let Tiles { by_key, keys, .. } = &mut *tiles;
      by_key.retain(|key, tile| {
        let gone = predicate(key);
        if gone {
          keys.remove(&tile.tile_id.0);
        }
        !gone
      });
    }

    fn texture_bytes(&self, _: AtlasTextureId) -> usize {
      0
    }
  }

  /// Draws nothing: on a capture it records the clipped text of the scene instead.
  pub(crate) struct Renderer {
    pub atlas: Arc<Atlas>,
    pub text: Arc<Text>,
    pub found: Rc<RefCell<Vec<Clip>>>,
    pub locale: String,
  }

  /// One painted glyph: its extent on its line, in device pixels, and the mask sides it crosses.
  struct Placed {
    left: f32,
    right: f32,
    sides: Vec<Side>,
    ch: char,
  }

  /// The glyphs of one line inside one mask.
  struct Run {
    mask: [f32; 4],
    baseline: f32,
    height: f32,
    scale: f32,
    glyphs: Vec<Placed>,
  }

  impl Renderer {
    fn glyphs(&self, scene: &Scene) -> Vec<(RenderGlyphParams, Bounds<f32>, Bounds<f32>)> {
      let tiles = self.atlas.0.lock().unwrap_or_else(PoisonError::into_inner);
      let plain = |b: Bounds<ScaledPixels>| Bounds {
        origin: point(b.origin.x.0, b.origin.y.0),
        size: size(b.size.width.0, b.size.height.0),
      };
      let monochrome = scene
        .monochrome_sprites
        .iter()
        .map(|s| (s.tile.tile_id, s.bounds, s.content_mask.bounds));
      let subpixel = scene
        .subpixel_sprites
        .iter()
        .map(|s| (s.tile.tile_id, s.bounds, s.content_mask.bounds));
      monochrome
        .chain(subpixel)
        .filter_map(|(tile, bounds, mask)| match tiles.keys.get(&tile.0) {
          Some(AtlasKey::Glyph(params)) => Some((params.clone(), plain(bounds), plain(mask))),
          _ => None,
        })
        .collect()
    }

    /// Where the glyph of `params` sits and which sides of `mask` its ink or its advance crosses.
    fn place(&self, params: &RenderGlyphParams, sprite: Bounds<f32>, mask: Bounds<f32>) -> Option<Placed> {
      let ink = *self
        .text
        .ink
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(params)?;
      let metrics = self.text.inner.font_metrics(params.font_id);
      let scale = f32::from(params.font_size) * params.scale_factor / metrics.units_per_em as f32;
      let advance = self.text.inner.advance(params.font_id, params.glyph_id).ok()?.width * scale;
      let (origin_x, origin_y) = (sprite.origin.x + REACH as f32, sprite.origin.y + REACH as f32);
      let x = origin_x + f32::from(params.subpixel_variant.x) / f32::from(SUBPIXEL_VARIANTS_X);
      let (mut left, mut right) = (x, x + advance);
      let mut sides = Vec::new();
      if ink.size.width.0 > 0 && ink.size.height.0 > 0 {
        let ink_left = origin_x + ink.origin.x.0 as f32;
        let ink_top = origin_y + ink.origin.y.0 as f32;
        if ink_top < mask.origin.y - TOLERANCE {
          sides.push(Side::Top);
        }
        if ink_top + ink.size.height.0 as f32 > mask.origin.y + mask.size.height + TOLERANCE {
          sides.push(Side::Bottom);
        }
        left = left.min(ink_left);
        right = right.max(ink_left + ink.size.width.0 as f32);
      }
      if left < mask.origin.x - TOLERANCE {
        sides.push(Side::Left);
      }
      if right > mask.origin.x + mask.size.width + TOLERANCE {
        sides.push(Side::Right);
      }
      let ch = self
        .text
        .chars
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&(params.font_id, params.glyph_id))
        .copied()
        .unwrap_or('?');
      Some(Placed { left, right, sides, ch })
    }

    fn clips(&self, scene: &Scene) -> Vec<Clip> {
      let mut runs: BTreeMap<([i32; 4], i32), Run> = BTreeMap::new();
      for (params, sprite, mask) in self.glyphs(scene) {
        let Some(placed) = self.place(&params, sprite, mask) else {
          continue;
        };
        let baseline = sprite.origin.y + REACH as f32;
        let mask = [mask.origin.x, mask.origin.y, mask.size.width, mask.size.height];
        let key = (mask.map(quarter), quarter(baseline));
        runs
          .entry(key)
          .or_insert_with(|| Run {
            mask,
            baseline,
            height: f32::from(params.font_size) * params.scale_factor,
            scale: params.scale_factor,
            glyphs: Vec::new(),
          })
          .glyphs
          .push(placed);
      }
      runs.into_values().filter_map(|run| self.clip(run)).collect()
    }

    /// The run as a [`Clip`] in logical pixels when a mask cuts any of its glyphs.
    fn clip(&self, mut run: Run) -> Option<Clip> {
      let cut: Vec<&Placed> = run.glyphs.iter().filter(|g| !g.sides.is_empty()).collect();
      let left = cut.iter().map(|g| g.left).reduce(f32::min)?;
      let right = cut.iter().map(|g| g.right).reduce(f32::max)?;
      let mut sides: Vec<Side> = cut.iter().flat_map(|g| g.sides.iter().copied()).collect();
      sides.sort();
      sides.dedup();
      run.glyphs.sort_by(|a, b| a.left.total_cmp(&b.left));
      let text: String = run.glyphs.iter().map(|g| g.ch).collect();
      let logical = |v: f32| (v / run.scale * 4.0).round() / 4.0;
      let top = run.baseline - run.height;
      Some(Clip {
        locale: self.locale.clone(),
        text: text.trim().to_owned(),
        rect: [left, top, right - left, run.height * 1.25].map(logical),
        mask: run.mask.map(logical),
        sides,
      })
    }
  }

  fn quarter(v: f32) -> i32 {
    (v * 4.0).round() as i32
  }

  impl PlatformHeadlessRenderer for Renderer {
    fn render_scene_to_image(&mut self, scene: &Scene, _size: Size<DevicePixels>) -> Result<RgbaImage> {
      *self.found.borrow_mut() = self.clips(scene);
      Ok(RgbaImage::new(1, 1))
    }

    fn render_scene(&mut self, _scene: &Scene, _size: Size<DevicePixels>) -> Result<()> {
      Ok(())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
      self.atlas.clone()
    }
  }
}

use overflow::Clip;

/// Keeps core's side of the store's channels open while a case is drawn.
struct Feeds {
  _conn: watch::Sender<gp_client_core::session::snapshot::ConnSnapshot>,
  _app: watch::Sender<gp_client_core::session::snapshot::AppSnapshot>,
  _events: broadcast::Sender<gp_client_core::session::snapshot::CoreEvent>,
}

/// Sets up the app as `app::run` does, with the case's snapshots in the store and no core, and opens
/// the case's window at scale 1.
fn open(cx: &mut HeadlessAppContext, case: &Case, locale: &str) -> Result<(AnyWindowHandle, Option<Feeds>)> {
  cx.update(app::init);
  let Some(surface) = case.window.surface() else {
    return open_gallery(cx, case, locale).map(|window| (window, None));
  };
  let conn = fixtures::conn(&case.conn)?;
  let mut app = fixtures::app(&case.app)?;
  if locale == LOCALE {
    ensure!(
      i18n::system_locale() == i18n::Locale::En,
      "the {LOCALE} captures show the system language, which is not English: run with LANGUAGE={LOCALE}"
    );
  } else {
    app.config.locale = Some(locale.to_owned());
  }
  let ui = fixtures::ui(&case.ui)?;
  let (conn_tx, conn_rx) = watch::channel(conn);
  let (app_tx, app_rx) = watch::channel(app);
  let (events_tx, events_rx) = broadcast::channel(16);
  let store = cx.update(|cx| store::start(conn_rx, app_rx, events_rx, None, cx));
  store.update(cx, |store, cx| {
    store.ui = ui;
    cx.notify();
  });
  cx.update(|cx| windows::show(surface, cx));
  cx.run_until_parked();
  let window = cx
    .update(|cx| cx.windows())
    .into_iter()
    .next()
    .context("the window did not open")?;
  cx.simulate_window_scale_factor_change(window, 1.0);
  settle(cx, case, window)?;
  Ok((
    window,
    Some(Feeds {
      _conn: conn_tx,
      _app: app_tx,
      _events: events_tx,
    }),
  ))
}

/// Opens the widget gallery at rest, then stages the case's page on a fresh gallery at scale 1, so a
/// menu the page opens is placed on the frame the capture draws. The fresh gallery gets the `Root`
/// that `gpui_kit::open_window` puts around every view, which also moves the focus on Tab.
fn open_gallery(cx: &mut HeadlessAppContext, case: &Case, locale: &str) -> Result<AnyWindowHandle> {
  let page = case.page()?;
  i18n::apply(Some(locale));
  let opening = cx.update(|cx| Gallery::open(cx, GalleryPage::Rest));
  cx.run_until_parked();
  let (window, _) = opening.now_or_never().context("the gallery window did not open")??;
  cx.simulate_window_scale_factor_change(window, 1.0);
  cx.run_until_parked();
  cx.update_window(window, |_, window, cx| {
    let gallery = cx.new(|cx| Gallery::new(page, window, cx));
    window.replace_root(cx, |window, cx| gpui_kit::base::Root::new(gallery, window, cx));
  })?;
  settle(cx, case, window)?;
  Ok(window)
}

/// Plays the case's stage on what the first frame drew: every step draws the window first, so a click
/// finds the elements the step before left on screen.
fn stage(cx: &mut HeadlessAppContext, case: &Case, window: AnyWindowHandle) -> Result<()> {
  let mouse = |position: gpui_kit::Point<Pixels>, input: u8| match input {
    0 => PlatformInput::MouseMove(MouseMoveEvent {
      position,
      pressed_button: None,
      modifiers: Modifiers::none(),
    }),
    1 => PlatformInput::MouseDown(MouseDownEvent {
      button: MouseButton::Left,
      position,
      modifiers: Modifiers::none(),
      click_count: 1,
      first_mouse: false,
    }),
    _ => PlatformInput::MouseUp(MouseUpEvent {
      button: MouseButton::Left,
      position,
      modifiers: Modifiers::none(),
      click_count: 1,
    }),
  };
  let center = |step: &str, mark: &str| -> Result<gpui_kit::Point<Pixels>> {
    let bounds = widgets::marks::MARKS
      .with_borrow(|marks| marks.get(mark).copied())
      .with_context(|| format!("{}: {step:?} finds nothing marked {mark:?}", case.name))?;
    Ok(bounds.center())
  };
  for step in &case.stage {
    let parsed = Step::parse(step)?;
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| -> Result<()> {
      widgets::marks::MARKS.with_borrow_mut(HashMap::clear);
      window.draw(cx).clear(cx);
      match parsed {
        Step::Click(mark) => {
          let at = center(step, &mark)?;
          for input in 0..3 {
            window.dispatch_event(mouse(at, input), cx);
          }
        }
        Step::Scroll(mark) => {
          let at = center(step, &mark)?;
          window.dispatch_event(mouse(at, 0), cx);
          let wheel = PlatformInput::Scroll(ScrollEvent {
            position: at,
            delta: ScrollDelta::Pixels(gpui_kit::point(px(0.), px(-100_000.))),
            ..ScrollEvent::default()
          });
          window.dispatch_event(wheel, cx);
        }
        Step::Type(text) => {
          for c in text.chars() {
            let key = if c == ' ' { "space".to_owned() } else { c.to_string() };
            let keystroke = gpui_kit::Keystroke::parse_with_os(&key, gpui_kit::OperatingSystem::Linux)
              .ok()
              .with_context(|| format!("{step:?}: no key {key:?}"))?;
            window.dispatch_keystroke(keystroke, cx);
          }
        }
        Step::Keys(keys) => {
          for keystroke in keys {
            window.dispatch_keystroke(keystroke, cx);
          }
        }
      }
      Ok(())
    })??;
  }
  if !case.stage.is_empty() {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
      window.dispatch_event(mouse(gpui_kit::point(px(-1.), px(-1.)), 0), cx);
    })?;
  }
  Ok(())
}

/// Plays the case's stage, runs its phase and draws the window once more for the capture.
fn settle(cx: &mut HeadlessAppContext, case: &Case, window: AnyWindowHandle) -> Result<()> {
  stage(cx, case, window)?;
  cx.run_until_parked();
  if case.phase_ms > 0 {
    cx.advance_clock(Duration::from_millis(case.phase_ms));
    cx.run_until_parked();
  }
  cx.update_window(window, |_, window, _| window.refresh())?;
  cx.run_until_parked();
  Ok(())
}

fn renderer() -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> {
  match gpui_kit::platform::current_headless_renderer() {
    Ok(Some(renderer)) => Ok(Some(renderer)),
    Ok(None) => bail!("no headless renderer on this platform"),
    Err(e) => Err(e.context("no wgpu adapter: a Vulkan or GL driver is needed, such as Mesa lavapipe")),
  }
}

fn capture(text: &Arc<dyn PlatformTextSystem>, case: &Case, png: &Path) -> Result<()> {
  let mut cx = HeadlessAppContext::with_platform(text.clone(), Arc::new(app::Assets), renderer);
  let (window, _feeds) = open(&mut cx, case, &case.locale)?;
  let image = cx.capture_screenshot(window)?;
  let want = case.window.size();
  let want = (f32::from(want.width) as u32, f32::from(want.height) as u32);
  ensure!(
    image.dimensions() == want,
    "the capture is {:?}, the window {want:?}",
    image.dimensions()
  );
  if let Some(dir) = png.parent() {
    std::fs::create_dir_all(dir)?;
  }
  image.save(png).with_context(|| format!("writing {}", png.display()))
}

fn probe_with(
  text: &Arc<dyn PlatformTextSystem>,
  locale: &str,
  draw: impl FnOnce(&mut HeadlessAppContext) -> Result<AnyWindowHandle>,
) -> Result<Vec<Clip>> {
  let probe = Arc::new(overflow::Text::new(text.clone()));
  let found = Rc::new(RefCell::new(Vec::new()));
  let factory = {
    let (probe, found, locale) = (probe.clone(), found.clone(), locale.to_owned());
    move || -> Result<Option<Box<dyn PlatformHeadlessRenderer>>> {
      Ok(Some(Box::new(overflow::Renderer {
        atlas: Arc::default(),
        text: probe.clone(),
        found: found.clone(),
        locale: locale.clone(),
      })))
    }
  };
  let mut cx = HeadlessAppContext::with_platform(probe, Arc::new(app::Assets), factory);
  let window = draw(&mut cx)?;
  cx.capture_screenshot(window)?;
  Ok(found.take())
}

fn probe(text: &Arc<dyn PlatformTextSystem>, case: &Case, locale: &str) -> Result<Vec<Clip>> {
  let mut feeds = None;
  let clips = probe_with(text, locale, |cx| {
    let (window, kept) = open(cx, case, locale)?;
    feeds = kept;
    Ok(window)
  })?;
  drop(feeds);
  Ok(clips)
}

/// What one case produced, as `golden.rs` reads it from `manifest.json`.
#[derive(Serialize)]
struct Entry<'a> {
  file: &'a str,
  #[serde(flatten)]
  case: &'a Case,
  png: String,
  error: Option<String>,
  overflow: Vec<Clip>,
}

#[derive(Serialize)]
struct Manifest<'a> {
  cases: Vec<Entry<'a>>,
}

/// A label wider than its box, a label that fits, and a paragraph taller than its box: the pass must
/// find the first and the last and nothing else.
struct Sample;

impl Render for Sample {
  fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
    use gpui_kit::{ParentElement as _, div, px};
    let label = |top: f32, width: f32| {
      div()
        .absolute()
        .left(px(20.))
        .top(px(top))
        .w(px(width))
        .h(px(24.))
        .overflow_hidden()
        .whitespace_nowrap()
        .child("Verbinding wordt verbroken")
    };
    theme::text_root(div())
      .size_full()
      .relative()
      .child(label(20., 90.))
      .child(label(60., 400.))
      .child(
        div()
          .absolute()
          .left(px(20.))
          .top(px(100.))
          .w(px(120.))
          .h(px(28.))
          .overflow_hidden()
          .child("Opnij kontrolearje en dan wer ferbine mei de tsjinner"),
      )
  }
}

fn self_test(text: &Arc<dyn PlatformTextSystem>) -> Result<Vec<Clip>> {
  let clips = probe_with(text, LOCALE, |cx| {
    cx.update(app::init);
    let window = cx.open_window(size(gpui_kit::px(460.), gpui_kit::px(200.)), |_, cx| cx.new(|_| Sample))?;
    let window: AnyWindowHandle = window.into();
    cx.simulate_window_scale_factor_change(window, 1.0);
    cx.run_until_parked();
    Ok(window)
  })?;
  let at = |top: f32| clips.iter().filter(|c| c.mask[1] == top).collect::<Vec<_>>();
  let narrow = at(20.);
  ensure!(
    narrow.len() == 1 && narrow[0].sides == [overflow::Side::Right],
    "the narrow label: {narrow:?}"
  );
  ensure!(
    narrow[0].text.starts_with("Verbinding") && narrow[0].text != "Verbinding wordt verbroken",
    "the narrow label's clipped text: {:?}",
    narrow[0].text
  );
  ensure!(at(60.).is_empty(), "the wide label: {:?}", at(60.));
  let paragraph = at(100.);
  ensure!(
    paragraph.iter().any(|c| c.sides.contains(&overflow::Side::Bottom)),
    "the paragraph: {paragraph:?}"
  );
  ensure!(
    clips.len() == narrow.len() + paragraph.len(),
    "unexpected clips: {clips:?}"
  );
  Ok(clips)
}

struct Args {
  cases: PathBuf,
  out: PathBuf,
  only: Vec<String>,
  overflow: bool,
  self_test: bool,
}

fn default_out() -> Result<PathBuf> {
  let exe = std::env::current_exe()?;
  let target = exe
    .parent()
    .and_then(Path::parent)
    .context("the binary sits in target/<profile>")?;
  Ok(target.join("capture"))
}

fn args() -> Result<Args> {
  let mut args = Args {
    cases: PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/cases")),
    out: default_out()?,
    only: Vec::new(),
    overflow: true,
    self_test: false,
  };
  let mut it = std::env::args().skip(1);
  while let Some(arg) = it.next() {
    let mut value = || it.next().with_context(|| format!("{arg} needs a value"));
    match arg.as_str() {
      "--cases" => args.cases = value()?.into(),
      "--out" => args.out = value()?.into(),
      "--case" => args.only.push(value()?),
      "--no-overflow" => args.overflow = false,
      "--self-test" => args.self_test = true,
      _ => {
        bail!("usage: capture [--cases DIR] [--out DIR] [--case NAME]... [--no-overflow] | --self-test (unknown {arg})")
      }
    }
  }
  Ok(args)
}

fn run() -> Result<bool> {
  let args = args()?;
  views::pinned::NOW_MS.get_or_init(|| fixtures::NOW * 1000);
  views::pinned::VERSION.get_or_init(|| fixtures::VERSION);
  let text = gpui_kit::platform::current_platform(true).text_system();
  if args.self_test {
    for clip in self_test(&text)? {
      println!(
        "capture: found {:?} cut on {:?} by {:?}",
        clip.text, clip.sides, clip.mask
      );
    }
    return Ok(true);
  }
  let cases = load(&args.cases)?;
  std::fs::create_dir_all(&args.out)?;
  let mut entries = Vec::new();
  let mut ok = true;
  for Loaded { file, case } in &cases {
    if !args.only.is_empty() && !args.only.contains(&case.name) {
      continue;
    }
    let png = format!("{}/{}.png", case.window.dir(), case.name);
    let mut error = capture(&text, case, &args.out.join(&png)).err();
    let mut overflow = Vec::new();
    if args.overflow && error.is_none() {
      for locale in OVERFLOW_LOCALES {
        match probe(&text, case, locale) {
          Ok(clips) => overflow.extend(clips),
          Err(e) => {
            error = Some(e.context(format!("the {locale} overflow pass")));
            break;
          }
        }
      }
    }
    let error = error.map(|e| format!("{e:#}"));
    match &error {
      Some(e) => {
        ok = false;
        eprintln!("capture: {file}/{}: {e}", case.name);
      }
      None => println!("capture: {png}"),
    }
    entries.push(Entry {
      file,
      case,
      png,
      error,
      overflow,
    });
  }
  let manifest = serde_json::to_string_pretty(&Manifest { cases: entries })?;
  std::fs::write(args.out.join("manifest.json"), manifest)?;
  Ok(ok)
}

fn main() -> ExitCode {
  tracing_subscriber::fmt()
    .with_env_filter(tracing_subscriber::EnvFilter::new("warn"))
    .with_writer(std::io::stderr)
    .init();
  match run() {
    Ok(true) => ExitCode::SUCCESS,
    Ok(false) => ExitCode::FAILURE,
    Err(e) => {
      eprintln!("capture: {e:#}");
      ExitCode::from(2)
    }
  }
}
