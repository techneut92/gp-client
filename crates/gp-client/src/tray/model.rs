//! What the tray shows and what it asks of core, on every system.

use gp_client_core::CoreHandle;
use gp_client_core::config::TrayIcon;
use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot};

use crate::i18n;

/// What the tray asks of core (1.4).
pub(crate) trait TrayCore: Send + Sync + 'static {
  fn connect(&self, identity: &str);
  fn disconnect(&self);
  /// A StatusNotifierWatcher took the item or let it go (R27).
  fn set_tray_online(&self, online: bool);
}

impl TrayCore for CoreHandle {
  fn connect(&self, identity: &str) {
    CoreHandle::connect(self, identity);
  }

  fn disconnect(&self) {
    CoreHandle::disconnect(self);
  }

  fn set_tray_online(&self, online: bool) {
    CoreHandle::set_tray_online(self, online);
  }
}

/// Everything the tray shows, in the current language; the icon and the menu follow from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Model {
  /// `ConnSnapshot::kind()`.
  pub(super) kind: u8,
  pub(super) concept: TrayIcon,
  pub(super) title: &'static str,
  pub(super) status: &'static str,
  pub(super) status_line: String,
  pub(super) open: &'static str,
  pub(super) connect_with: &'static str,
  /// The identities "Connect with" offers, or the one disabled line that says why it offers none (G13).
  pub(super) identities: Result<Vec<String>, &'static str>,
  pub(super) disconnect: &'static str,
  pub(super) quit: &'static str,
}

impl Model {
  pub(crate) fn new(conn: &ConnSnapshot, app: &AppSnapshot) -> Self {
    let kind = conn.kind();
    let status = i18n::status(conn);
    let identities = if active(kind) {
      Err(i18n::tray_already_connected())
    } else if app.vault.exists && !app.vault.unlocked {
      Err(i18n::tray_unlock_to_list())
    } else if app.identities.is_empty() {
      Err(i18n::tray_no_identities())
    } else {
      Ok(app.identities.iter().map(|identity| identity.name.clone()).collect())
    };
    Self {
      kind,
      concept: app.config.tray_icon(),
      title: i18n::app_name(),
      status,
      status_line: i18n::tray_status(status),
      open: i18n::tray_open(),
      connect_with: i18n::tray_connect_with(),
      identities,
      disconnect: i18n::main_disconnect(),
      quit: i18n::tray_quit(),
    }
  }

  pub(super) fn active(&self) -> bool {
    active(self.kind)
  }

  /// Connecting, disconnecting or reconnecting: the icon animates.
  pub(super) fn busy(&self) -> bool {
    matches!(self.kind, 1 | 4)
  }
}

/// A connection exists or is being set up or torn down, as 1.6.1's `is_active()`.
fn active(kind: u8) -> bool {
  matches!(kind, 1 | 2 | 4)
}

/// The art of one icon concept, as PNG files of 32 and 64 pixels; the frames of the animation have 64.
pub(super) struct ArtFiles {
  pub disconnected: [&'static [u8]; 2],
  pub connected: [&'static [u8]; 2],
  pub frames: [&'static [u8]; 12],
}
macro_rules! png {
  ($concept:literal, $name:literal) => {
    include_bytes!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../assets/tray/",
      $concept,
      "/color/",
      $name,
      ".png"
    ))
    .as_slice()
  };
}

macro_rules! art {
  ($concept:literal) => {
    ArtFiles {
      disconnected: [png!($concept, "disconnected-32"), png!($concept, "disconnected-64")],
      connected: [png!($concept, "connected-32"), png!($concept, "connected-64")],
      frames: [
        png!($concept, "connecting-anim/00-64"),
        png!($concept, "connecting-anim/01-64"),
        png!($concept, "connecting-anim/02-64"),
        png!($concept, "connecting-anim/03-64"),
        png!($concept, "connecting-anim/04-64"),
        png!($concept, "connecting-anim/05-64"),
        png!($concept, "connecting-anim/06-64"),
        png!($concept, "connecting-anim/07-64"),
        png!($concept, "connecting-anim/08-64"),
        png!($concept, "connecting-anim/09-64"),
        png!($concept, "connecting-anim/10-64"),
        png!($concept, "connecting-anim/11-64"),
      ],
    }
  };
}

static SHIELD: ArtFiles = art!("shield");
static RING: ArtFiles = art!("ring");

pub(super) fn art_files(concept: TrayIcon) -> &'static ArtFiles {
  match concept {
    TrayIcon::Shield => &SHIELD,
    TrayIcon::Ring => &RING,
  }
}
#[cfg(test)]
pub(super) mod fixtures {
  use gp_client_core::identity::AuthMethod;
  use gp_client_core::protocol::{DisconnectReason, Failure, FailureKind};
  use gp_client_core::session::snapshot::{IdentitySummary, Phase};

  use super::*;
  use crate::i18n::{Locale, with_locale};

  fn identity(name: &str) -> IdentitySummary {
    IdentitySummary {
      name: name.into(),
      portal: "vpn.example.com".into(),
      auth_method: AuthMethod::Saml,
      as_gateway: false,
      username: String::new(),
      cert_file_name: None,
      smart_card: None,
      vpnc_script_rejected: false,
      tunnel_engine: None,
      tunnel_rekey: None,
      proxy: Ok(None),
    }
  }

  /// An unlocked vault with `names`.
  pub fn unlocked(names: &[&str]) -> AppSnapshot {
    let mut app = AppSnapshot::default();
    app.vault.exists = true;
    app.vault.unlocked = true;
    app.identities = names.iter().map(|name| identity(name)).collect();
    app
  }

  pub fn phase(phase: Phase) -> ConnSnapshot {
    ConnSnapshot {
      phase,
      ..ConnSnapshot::default()
    }
  }

  pub fn ended(reason: DisconnectReason) -> ConnSnapshot {
    ConnSnapshot {
      ended: Some(reason),
      ..ConnSnapshot::default()
    }
  }

  pub fn failure() -> Failure {
    Failure {
      kind: FailureKind::Network,
      detail: "connection refused".into(),
      server: None,
      unsupported: None,
    }
  }

  pub fn english(conn: &ConnSnapshot, app: &AppSnapshot) -> Model {
    with_locale(Locale::En, || Model::new(conn, app))
  }
}

#[cfg(test)]
mod tests {
  use gp_client_core::protocol::DisconnectReason;
  use gp_client_core::session::snapshot::Phase;

  use super::fixtures::{ended, english, failure, phase, unlocked};
  use super::*;
  use crate::i18n::{Locale, with_locale};

  #[test]
  fn connect_with_lists_identities_only_while_idle_and_says_why_it_lists_none() {
    let idle = ConnSnapshot::default();
    let mut locked = AppSnapshot::default();
    locked.vault.exists = true;
    let mut unlocking = locked.clone();
    unlocking.vault.unlocking = true;
    let cases = [
      (
        idle.clone(),
        unlocked(&["Work", "Lab"]),
        Ok(vec!["Work".into(), "Lab".into()]),
      ),
      (idle.clone(), unlocked(&[]), Err("No identities yet")),
      (idle.clone(), AppSnapshot::default(), Err("No identities yet")),
      (idle.clone(), locked, Err("Unlock the app to list identities")),
      (idle, unlocking, Err("Unlock the app to list identities")),
      (
        ended(DisconnectReason::Failed { failure: failure() }),
        unlocked(&["Work"]),
        Ok(vec!["Work".into()]),
      ),
      (phase(Phase::Preparing), unlocked(&["Work"]), Err("Already connected")),
      (phase(Phase::Connected), unlocked(&["Work"]), Err("Already connected")),
      (
        phase(Phase::Reconnecting {
          retry: 1,
          gives_up_at: 9,
        }),
        unlocked(&["Work"]),
        Err("Already connected"),
      ),
      (
        phase(Phase::Disconnecting { cancelling: false }),
        unlocked(&["Work"]),
        Err("Already connected"),
      ),
    ];
    for (conn, app, identities) in cases {
      let model = english(&conn, &app);
      assert_eq!(model.identities, identities, "{conn:?} {:?}", app.vault);
      assert_eq!(model.active(), identities == Err("Already connected"), "{conn:?}");
    }
  }

  #[test]
  fn status_and_labels_are_the_catalog_texts_of_each_state() {
    let app = unlocked(&["Work"]);
    let (connecting, disconnecting, reconnecting) = with_locale(Locale::En, || {
      (
        i18n::status_connecting(),
        i18n::status_disconnecting(),
        i18n::status_reconnecting(),
      )
    });
    assert!(connecting.starts_with("Connecting") && reconnecting.starts_with("Reconnecting"));
    let cases = [
      (ConnSnapshot::default(), "Disconnected", false),
      (ended(DisconnectReason::User), "Disconnected", false),
      (ended(DisconnectReason::SmartCardRemoved), "Disconnected", false),
      (ended(DisconnectReason::Failed { failure: failure() }), "Error", false),
      (
        ended(DisconnectReason::Dropped {
          retries: 3,
          failure: None,
        }),
        "Error",
        false,
      ),
      (phase(Phase::Preparing), connecting, true),
      (phase(Phase::Authenticating), connecting, true),
      (phase(Phase::Connecting), connecting, true),
      (phase(Phase::Disconnecting { cancelling: true }), disconnecting, true),
      (phase(Phase::Connected), "Connected", false),
      (
        phase(Phase::Reconnecting {
          retry: 2,
          gives_up_at: 9,
        }),
        reconnecting,
        true,
      ),
    ];
    for (conn, status, busy) in cases {
      let model = english(&conn, &app);
      assert_eq!(model.status, status, "{conn:?}");
      assert_eq!(model.status_line, format!("Status: {status}"));
      assert_eq!(model.busy(), busy, "{conn:?}");
    }
    let model = english(&ConnSnapshot::default(), &app);
    assert_eq!(
      (
        model.title,
        model.open,
        model.connect_with,
        model.disconnect,
        model.quit
      ),
      ("GP Client", "Open GP Client", "Connect with", "Disconnect", "Quit")
    );
    let dutch = with_locale(Locale::Nl, || Model::new(&phase(Phase::Connected), &app));
    assert_eq!(dutch.status, "Verbonden");
    assert_eq!(dutch.disconnect, "Verbinding verbreken");
    assert!(dutch.status_line.ends_with("Verbonden"), "{}", dutch.status_line);
    let frisian = with_locale(Locale::Fy, || Model::new(&ConnSnapshot::default(), &app));
    assert_eq!(frisian.status, "Net ferbûn");
  }
}
