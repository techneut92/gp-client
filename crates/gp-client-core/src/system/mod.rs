//! Backend gate, updates, install, restart and diagnostics (design 1.16, 1.17).

use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};

use crate::runtime::CoreState;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemInfo {
  /// `None` until the backend has been checked.
  pub gate: Option<BackendGate>,
  pub install_kind: Option<InstallKind>,
  pub install_options: Vec<InstallOption>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendGate {
  Ok,
  Missing,
  TooOld,
  TooNew,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstallKind {
  RpmOstree,
  Dnf,
  Apt,
  Pacman,
  Zypper,
  Apk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOption {
  pub kind: InstallKind,
  pub steps: Vec<InstallStep>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallStep {
  pub action: StepAction,
  pub command: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepAction {
  Download,
  Layer,
  InstallIt,
  InstallPackage,
  InstallFromRelease,
  Reboot,
  RestartService,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
  /// `reboot`: rpm-ostree.
  Installed { reboot: bool },
  /// Installed; a running gpservice still has an attempt or a tunnel.
  RestartPending,
  /// pkexec dismissed or authentication failed.
  Cancelled,
  /// The `SHA256SUMS` check failed; nothing was installed.
  ChecksumMismatch,
  /// The last stderr line, at most 160 characters.
  Failed { detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfUpdateOutcome {
  Installed,
  OpenedReleasePage,
  ChecksumMismatch,
  Failed { detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UpdateCheckError {
  Unreachable,
  NotFound,
  Server,
  BadResponse,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateState {
  pub checking: bool,
  pub app_latest: Option<String>,
  pub backend_latest: Option<String>,
  pub error: Option<UpdateCheckError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RestartKind {
  App,
  Reboot,
}

#[allow(dead_code, reason = "read by the system task")]
pub(crate) enum SystemCommand {
  CheckUpdates {
    force: bool,
  },
  InstallBackend {
    kind: InstallKind,
    reply: oneshot::Sender<InstallOutcome>,
  },
  UpdateApp {
    reply: oneshot::Sender<SelfUpdateOutcome>,
  },
  Restart(RestartKind),
  Diagnostics {
    reply: oneshot::Sender<String>,
  },
}

/// The system task; runs for the life of the process.
pub(crate) async fn handle(core: Arc<CoreState>, commands: mpsc::UnboundedReceiver<SystemCommand>) {
  let _ = (core, commands);
  todo!("backend gate, updates, install, restart and diagnostics (design 1.16, 1.17)")
}
