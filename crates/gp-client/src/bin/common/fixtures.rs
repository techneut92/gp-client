//! Named snapshots for the cases of `capture` and for `demo`. Each view unit adds what its cases name.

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
use gpui_kit::point;

use crate::store::{MainRoute, SettingsTab, UiState, UpdateRun, UpdateStep};
use crate::theme::px;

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

/// What only a card on Linux has.
fn on_linux(text: &str) -> String {
  if cfg!(windows) { String::new() } else { text.into() }
}

fn cert(id: &str, slot: &str, expiry: &str) -> CertInfo {
  if cfg!(windows) {
    return CertInfo {
      id: id.into(),
      name: "Alice Example".into(),
      issuer: "Example CA".into(),
      serial: format!("5f{id}"),
      expiry: expiry.into(),
      ..CertInfo::default()
    };
  }
  CertInfo {
    manufacturer: "piv_II".into(),
    id: id.into(),
    label: format!("Certificate for {slot}"),
    subject: "CN=Alice Example,O=Example".into(),
    token: "Alice Example".into(),
    model: "YubiKey".into(),
    slot: slot.into(),
    expiry: expiry.into(),
    ..CertInfo::default()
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
      card: on_linux("piv_II"),
      module: on_linux("/usr/lib64/opensc-pkcs11.so"),
      certs: Vec::new(),
      preselect: None,
      missing: false,
    }),
    "pin-certs" => busy(Challenge::Pin {
      card: on_linux("piv_II"),
      module: on_linux("/usr/lib64/opensc-pkcs11.so"),
      certs: vec![
        cert("01", "PIV Authentication", "2027-06-30"),
        cert("03", "Key Management", "2027-06-30"),
      ],
      preselect: None,
      missing: false,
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
    "backend-untrusted" => app.system.gate = Some(BackendGate::Untrusted),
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
