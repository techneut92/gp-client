//! The one store (design 1.5): the snapshots core publishes and the edges it sends. Nothing else carries
//! state to the UI.

use std::path::PathBuf;
use std::sync::Arc;

use gp_sso::proxy::{ProxyError, ProxyKind};

use super::{Notice, ProxyRefusal};
use crate::config::Config;
use crate::identity::AuthMethod;
use crate::pkcs11::CertInfo;
use crate::protocol::{self, DisconnectReason};
use crate::system::{SystemInfo, UpdateState};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnSnapshot {
  /// Bumps on every GUI connect command.
  pub seq: u64,
  /// The identity of the current or last attempt (Q8).
  pub identity: Option<String>,
  pub phase: Phase,
  /// The source of the footer progress line.
  pub step: Option<Step>,
  pub challenge: Option<Challenge>,
  pub connected: Option<Arc<protocol::ConnectedInfo>>,
  /// The tunnel counters while the details are open and the tunnel is connected (`set_details_open`),
  /// sampled every 2 s; `None` otherwise.
  pub statistics: Option<protocol::TunnelStatistics>,
  /// How the last attempt ended; cleared by the next connect.
  pub ended: Option<DisconnectReason>,
  /// Set beside `ended` when the last attempt ended because of its proxy.
  pub proxy_refused: Option<ProxyRefusal>,
}

impl ConnSnapshot {
  /// The 1.6.1 UI kind: 0 idle, 1 busy, 2 connected, 3 failed or dropped, 4 reconnecting.
  pub fn kind(&self) -> u8 {
    match self.phase {
      Phase::Idle => match self.ended {
        Some(DisconnectReason::Failed { .. } | DisconnectReason::Dropped { .. }) => 3,
        _ => 0,
      },
      Phase::Preparing | Phase::Authenticating | Phase::Connecting | Phase::Disconnecting { .. } => 1,
      Phase::Connected => 2,
      Phase::Reconnecting { .. } => 4,
    }
  }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
  #[default]
  Idle,
  /// GUI side: PIN prompt, probe, SSO helper or browser.
  Preparing,
  /// Backend: prelogin, portal config, gateway login.
  Authenticating,
  /// Backend: tunnel bring-up.
  Connecting,
  Connected,
  Reconnecting {
    retry: u32,
    gives_up_at: u64,
  },
  Disconnecting {
    cancelling: bool,
  },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
  ContactingService,
  CheckingPortal,
  SigningIn,
  GettingGateways,
  SigningInToGateway,
  TryingGateway { name: String, index: u32, total: u32 },
  BringingUpTunnel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Challenge {
  Pin {
    card: String,
    module: String,
    certs: Vec<CertInfo>,
    /// Nothing is chosen without one. One that is not in the list stands for the first of the list.
    preselect: Option<String>,
    /// The certificate of the identity is not in the list, and that is why this is asked. Only on Windows.
    missing: bool,
  },
  Mfa {
    prompt_id: u64,
    message: String,
  },
  Gateway {
    prompt_id: u64,
    preferred: String,
    gateways: Vec<GatewayRow>,
  },
  GatewaySignIn {
    prompt_id: u64,
    gateway: protocol::Gateway,
    prompt: GatewaySignInPrompt,
  },
  BrowserWait {
    paste_error: bool,
    handler: HandlerStatus,
  },
  /// The tunnel can remove or stop these. Only on Windows.
  OtherAdapters {
    adapters: Vec<OtherAdapter>,
  },
}

/// A network adapter of another program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherAdapter {
  /// Its device instance ID.
  pub id: String,
  pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayRow {
  pub gateway: protocol::Gateway,
  pub latency: Latency,
}

/// Shown as in 1.6.1: an ellipsis, `{ms} ms`, a dash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Latency {
  Pending,
  Millis(u32),
  Unreachable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewaySignInPrompt {
  Saml,
  Password {
    username_label: String,
    password_label: String,
    rejected: bool,
  },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerStatus {
  Registered,
  Override {
    file: PathBuf,
    line: u32,
  },
  LxqtToolMissing,
  /// Another program has the links, and keeps them: only on Windows.
  OtherProgram,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppSnapshot {
  pub vault: VaultStatus,
  pub identities: Vec<IdentitySummary>,
  pub config: Config,
  /// `config.json` did not parse; core runs on defaults and writes nothing until a setting changes.
  pub config_unreadable: bool,
  pub keyring_available: bool,
  pub tray_online: bool,
  pub import: ImportState,
  pub system: SystemInfo,
  pub updates: UpdateState,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VaultStatus {
  pub exists: bool,
  pub unlocked: bool,
  /// Decrypted but did not decode: every write is refused, only a reset helps.
  pub unreadable: bool,
  /// The remembered PIN is being tried at start.
  pub unlocking: bool,
}

/// The gpgui import screen, read once at start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportState {
  /// No data of our own and a predecessor with data; false after an import or "start fresh".
  pub available: bool,
  pub predecessor_installed: bool,
}

/// What the tray, the Settings list and the main-window chips read. No secret field exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentitySummary {
  pub name: String,
  pub portal: String,
  pub auth_method: AuthMethod,
  pub as_gateway: bool,
  pub username: String,
  /// The basename only.
  pub cert_file_name: Option<String>,
  pub smart_card: Option<SmartCardRef>,
  pub vpnc_script_rejected: bool,
  /// The rekey policy of [`crate::identity::Identity::tunnel_options`], for diagnostics.
  pub tunnel_rekey: Option<protocol::TunnelRekey>,
  /// The kind of proxy, for diagnostics.
  pub proxy: Result<Option<ProxyKind>, ProxyError>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmartCardRef {
  pub module_path: String,
  pub cert_id: String,
  pub cert_manufacturer: String,
}

/// Edges that are not state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreEvent {
  Notify(Notice),
  OpenUrl(String),
  CallbackRejected,
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::protocol::{Failure, FailureKind};

  #[test]
  fn kinds_match_1_6_1() {
    let failure = Failure {
      kind: FailureKind::TlsHandshake,
      detail: String::new(),
      server: None,
      unsupported: None,
    };
    let idle = |ended| ConnSnapshot {
      ended,
      ..ConnSnapshot::default()
    };
    let phase = |phase| ConnSnapshot {
      phase,
      ..ConnSnapshot::default()
    };
    let cases = [
      (idle(None), 0),
      (idle(Some(DisconnectReason::User)), 0),
      (idle(Some(DisconnectReason::SmartCardRemoved)), 0),
      (idle(Some(DisconnectReason::SessionEnded { message: None })), 0),
      (
        idle(Some(DisconnectReason::Failed {
          failure: failure.clone(),
        })),
        3,
      ),
      (
        idle(Some(DisconnectReason::Dropped {
          retries: 2,
          failure: Some(failure),
        })),
        3,
      ),
      (phase(Phase::Preparing), 1),
      (phase(Phase::Authenticating), 1),
      (phase(Phase::Connecting), 1),
      (phase(Phase::Disconnecting { cancelling: true }), 1),
      (phase(Phase::Connected), 2),
      (
        phase(Phase::Reconnecting {
          retry: 1,
          gives_up_at: 0,
        }),
        4,
      ),
    ];
    for (snapshot, kind) in cases {
      assert_eq!(snapshot.kind(), kind, "{snapshot:?}");
    }
  }
}
