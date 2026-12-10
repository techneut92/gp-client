//! The tray (design 1.13): a StatusNotifierItem served by ksni on a thread of its own. The store hands
//! it a [`Model`] whenever what the tray shows changes; the menu calls core and sends [`UiCmd`]s to the
//! app (1.4). Whether a StatusNotifierWatcher holds the item decides what closing the main window does
//! (R27).

use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use gp_client_core::config::TrayIcon;
use gp_client_core::session::snapshot::{AppSnapshot, ConnSnapshot};
use gp_client_core::{CoreHandle, paths};
use gpui_kit::App;
use image::ImageFormat;
use ksni::blocking::TrayMethods as _;
use ksni::menu::{MenuItem, StandardItem, SubMenu};
use ksni::{Icon, OfflineReason, ToolTip, Tray};

use crate::app::{self, UiCmd};
use crate::{i18n, store};

/// One frame of the busy animation (rust-core 5.5).
const FRAME: Duration = Duration::from_millis(80);
/// After the animation the static icon is sent again [`FLIPS`] times, this far apart, each with a new
/// hash: some hosts drop the last icon of a burst (platform-packaging 2.4).
const FLIP: Duration = Duration::from_millis(160);
const FLIPS: u8 = 3;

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
  kind: u8,
  concept: TrayIcon,
  title: &'static str,
  status: &'static str,
  status_line: String,
  open: &'static str,
  connect_with: &'static str,
  /// The identities "Connect with" offers, or the one disabled line that says why it offers none (G13).
  identities: Result<Vec<String>, &'static str>,
  disconnect: &'static str,
  quit: &'static str,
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

  fn active(&self) -> bool {
    active(self.kind)
  }

  /// Connecting, disconnecting or reconnecting: the icon animates.
  fn busy(&self) -> bool {
    matches!(self.kind, 1 | 4)
  }
}

/// A connection exists or is being set up or torn down, as 1.6.1's `is_active()`.
fn active(kind: u8) -> bool {
  matches!(kind, 1 | 2 | 4)
}

/// The art of one icon concept, as pixmaps.
struct Art {
  disconnected: Vec<Icon>,
  connected: Vec<Icon>,
  frames: Vec<Icon>,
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
    LazyLock::new(|| Art {
      disconnected: icons(&[png!($concept, "disconnected-32"), png!($concept, "disconnected-64")]),
      connected: icons(&[png!($concept, "connected-32"), png!($concept, "connected-64")]),
      frames: icons(&[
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
      ]),
    })
  };
}

static SHIELD: LazyLock<Art> = art!("shield");
static RING: LazyLock<Art> = art!("ring");

fn art(concept: TrayIcon) -> &'static Art {
  match concept {
    TrayIcon::Shield => &SHIELD,
    TrayIcon::Ring => &RING,
  }
}

fn icons(pngs: &[&[u8]]) -> Vec<Icon> {
  pngs.iter().map(|png| icon(png)).collect()
}

/// A PNG as the ARGB32 pixmap, in network byte order, that the StatusNotifierItem spec asks for.
fn icon(png: &[u8]) -> Icon {
  let image = image::load_from_memory_with_format(png, ImageFormat::Png)
    .expect("the tray art is PNG")
    .into_rgba8();
  let (width, height) = image.dimensions();
  let mut data = image.into_raw();
  for pixel in data.as_chunks_mut::<4>().0 {
    pixel.rotate_right(1);
  }
  Icon {
    width: width as i32,
    height: height as i32,
    data,
  }
}

/// The icon of `model`: the frame `frame` of the busy animation, its first frame when `animate` is
/// off, or the static set of the state, in reverse order on odd frames so that a repaint after the
/// animation carries a new hash.
fn pixmap(model: &Model, frame: usize, animate: bool) -> Vec<Icon> {
  let art = art(model.concept);
  if model.busy() {
    let index = if animate { frame % art.frames.len() } else { 0 };
    return vec![art.frames[index].clone()];
  }
  let mut set = if model.kind == 2 {
    art.connected.clone()
  } else {
    art.disconnected.clone()
  };
  if frame % 2 == 1 {
    set.reverse();
  }
  set
}

/// A menu label shown as written: an underscore would otherwise mark the next letter as the access key.
fn label(text: &str) -> String {
  text.replace('_', "__")
}

/// Whether a watcher holds the item, told to core in the order it changes (R27).
struct Presence {
  online: Mutex<bool>,
  core: Arc<dyn TrayCore>,
}

impl Presence {
  fn set(&self, online: bool) {
    let mut current = self.online.lock().unwrap_or_else(PoisonError::into_inner);
    *current = online;
    self.core.set_tray_online(online);
  }

  /// After the first registration, which went to [`Tray::watcher_offline`] if no watcher was there.
  fn report(&self) {
    let current = self.online.lock().unwrap_or_else(PoisonError::into_inner);
    self.core.set_tray_online(*current);
  }
}

struct Item {
  model: Model,
  frame: usize,
  core: Arc<dyn TrayCore>,
  ui: UnboundedSender<UiCmd>,
  presence: Arc<Presence>,
}

impl Item {
  fn send(&self, command: UiCmd) {
    if self.ui.unbounded_send(command).is_err() {
      tracing::warn!("the app is gone; tray command dropped");
    }
  }

  fn connect_with(&self) -> MenuItem<Self> {
    let submenu = match &self.model.identities {
      Ok(names) => names
        .iter()
        .map(|name| {
          let identity = name.clone();
          StandardItem {
            label: label(name),
            activate: Box::new(move |item: &mut Self| item.core.connect(&identity)),
            ..StandardItem::default()
          }
          .into()
        })
        .collect(),
      Err(why) => vec![
        StandardItem {
          label: label(why),
          enabled: false,
          ..StandardItem::default()
        }
        .into(),
      ],
    };
    SubMenu {
      label: label(self.model.connect_with),
      enabled: !self.model.active(),
      submenu,
      ..SubMenu::default()
    }
    .into()
  }
}

impl Tray for Item {
  fn id(&self) -> String {
    "gp-client".into()
  }

  fn title(&self) -> String {
    self.model.title.into()
  }

  /// A left click opens the main window. A middle click does nothing, as in 1.6.1.
  fn activate(&mut self, _x: i32, _y: i32) {
    self.send(UiCmd::Reveal);
  }

  /// Empty, so hosts draw the pixmap.
  fn icon_name(&self) -> String {
    String::new()
  }

  fn icon_pixmap(&self) -> Vec<Icon> {
    pixmap(&self.model, self.frame, true)
  }

  fn tool_tip(&self) -> ToolTip {
    ToolTip {
      icon_name: String::new(),
      icon_pixmap: pixmap(&self.model, self.frame, false),
      title: self.model.title.into(),
      description: self.model.status.into(),
    }
  }

  fn menu(&self) -> Vec<MenuItem<Self>> {
    vec![
      StandardItem {
        label: label(self.model.open),
        activate: Box::new(|item: &mut Self| item.send(UiCmd::Reveal)),
        ..StandardItem::default()
      }
      .into(),
      MenuItem::Separator,
      StandardItem {
        label: label(&self.model.status_line),
        enabled: false,
        ..StandardItem::default()
      }
      .into(),
      self.connect_with(),
      StandardItem {
        label: label(self.model.disconnect),
        enabled: self.model.active(),
        activate: Box::new(|item: &mut Self| item.core.disconnect()),
        ..StandardItem::default()
      }
      .into(),
      MenuItem::Separator,
      StandardItem {
        label: label(self.model.quit),
        activate: Box::new(|item: &mut Self| item.send(UiCmd::Quit)),
        ..StandardItem::default()
      }
      .into(),
    ]
  }

  fn watcher_online(&self) {
    tracing::info!("the tray host is back");
    self.presence.set(true);
  }

  /// Keeps the item, which registers again when a watcher comes back.
  fn watcher_offline(&self, reason: OfflineReason) -> bool {
    match reason {
      OfflineReason::Error(e) => tracing::warn!("no tray host: {e}"),
      _ => tracing::info!("the tray host is gone"),
    }
    self.presence.set(false);
    true
  }
}

/// Starts the tray and keeps it in step with the store. Inside the Flatpak the item registers under the
/// connection's unique name, as the sandbox cannot own `org.kde.StatusNotifierItem-*` (rust-core 4.10).
pub(crate) fn start(core: CoreHandle, cx: &mut App) {
  let store = store::entity(cx);
  let first = {
    let store = store.read(cx);
    Model::new(&store.conn, &store.app)
  };
  let (models, received) = channel();
  let mut last = first.clone();
  cx.observe(&store, move |store, cx| {
    let store = store.read(cx);
    let model = Model::new(&store.conn, &store.app);
    if model != last {
      last = model.clone();
      let _ = models.send(model);
    }
  })
  .detach();
  if let Err(e) = spawn(Arc::new(core), app::commands(cx), paths::is_flatpak(), first, received) {
    tracing::error!("the tray thread did not start: {e}");
  }
}

/// Serves the item on a thread of its own until `models` closes.
fn spawn(
  core: Arc<dyn TrayCore>,
  ui: UnboundedSender<UiCmd>,
  flatpak: bool,
  first: Model,
  models: Receiver<Model>,
) -> std::io::Result<JoinHandle<()>> {
  let presence = Arc::new(Presence {
    online: Mutex::new(true),
    core: core.clone(),
  });
  let item = Item {
    model: first,
    frame: 0,
    core,
    ui,
    presence,
  };
  thread::Builder::new()
    .name("gp-tray".into())
    .spawn(move || serve(item, flatpak, models))
}

/// Registers the item, also when no watcher is there yet, then applies each model and runs the busy
/// animation: one frame per [`FRAME`] while busy, then [`FLIPS`] repaints [`FLIP`] apart.
fn serve(item: Item, flatpak: bool, models: Receiver<Model>) {
  let presence = item.presence.clone();
  let mut busy = item.model.busy();
  let tray = match item.disable_dbus_name(flatpak).assume_sni_available(true).spawn() {
    Ok(tray) => tray,
    Err(e) => {
      tracing::warn!("no tray ({e}); GNOME shows one with the AppIndicator extension");
      return;
    }
  };
  presence.report();
  let mut flips = 0;
  let mut next = Instant::now() + FRAME;
  loop {
    let received = if busy || flips > 0 {
      models.recv_timeout(next.saturating_duration_since(Instant::now()))
    } else {
      models.recv().map_err(|_| RecvTimeoutError::Disconnected)
    };
    let updated = match received {
      Ok(model) => {
        let was_busy = std::mem::replace(&mut busy, model.busy());
        if busy && !was_busy {
          next = Instant::now() + FRAME;
        } else if was_busy && !busy {
          flips = FLIPS;
          next = Instant::now() + FLIP;
        }
        tray.update(|item| item.model = model)
      }
      Err(RecvTimeoutError::Timeout) => {
        if busy {
          next = Instant::now() + FRAME;
        } else {
          flips -= 1;
          next = Instant::now() + FLIP;
        }
        tray.update(|item| item.frame = item.frame.wrapping_add(1))
      }
      Err(RecvTimeoutError::Disconnected) => break,
    };
    if updated.is_none() {
      break;
    }
  }
}

#[cfg(test)]
mod tests {
  use gp_client_core::identity::AuthMethod;
  use gp_client_core::protocol::{DisconnectReason, Failure, FailureKind};
  use gp_client_core::session::snapshot::{IdentitySummary, Phase};

  use super::*;
  use crate::i18n::{Locale, with_locale};

  pub(super) fn identity(name: &str) -> IdentitySummary {
    IdentitySummary {
      name: name.into(),
      portal: "vpn.example.com".into(),
      auth_method: AuthMethod::Saml,
      as_gateway: false,
      username: String::new(),
      cert_file_name: None,
      smart_card: None,
      vpnc_script_rejected: false,
    }
  }

  /// An unlocked vault with `names`.
  pub(super) fn unlocked(names: &[&str]) -> AppSnapshot {
    let mut app = AppSnapshot::default();
    app.vault.exists = true;
    app.vault.unlocked = true;
    app.identities = names.iter().map(|name| identity(name)).collect();
    app
  }

  pub(super) fn phase(phase: Phase) -> ConnSnapshot {
    ConnSnapshot {
      phase,
      ..ConnSnapshot::default()
    }
  }

  pub(super) fn ended(reason: DisconnectReason) -> ConnSnapshot {
    ConnSnapshot {
      ended: Some(reason),
      ..ConnSnapshot::default()
    }
  }

  pub(super) fn failure() -> Failure {
    Failure {
      kind: FailureKind::Network,
      detail: "connection refused".into(),
      server: None,
    }
  }

  pub(super) fn english(conn: &ConnSnapshot, app: &AppSnapshot) -> Model {
    with_locale(Locale::En, || Model::new(conn, app))
  }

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

  /// The art keeps its colours: disconnected grey, connecting amber, connected green
  /// (platform-packaging 2.3), as alpha, red, green, blue.
  #[test]
  fn each_state_shows_its_art_with_argb_pixels() {
    let has = |icons: &[Icon], argb: [u8; 4]| icons.iter().all(|i| i.data.as_chunks::<4>().0.contains(&argb));
    let sizes = |icons: &[Icon]| icons.iter().map(|i| (i.width, i.height)).collect::<Vec<_>>();
    let mut ring = unlocked(&[]);
    ring.config.tray_icon = "ring".into();
    for app in [unlocked(&[]), ring] {
      let idle = english(&ConnSnapshot::default(), &app);
      let error = english(&ended(DisconnectReason::Failed { failure: failure() }), &app);
      let connected = english(&phase(Phase::Connected), &app);
      let connecting = english(&phase(Phase::Connecting), &app);
      for model in [&idle, &error] {
        let icons = pixmap(model, 0, true);
        assert_eq!(sizes(&icons), [(32, 32), (64, 64)]);
        assert!(has(&icons, [0xff, 0x6b, 0x72, 0x86]), "{:?}", model.concept);
      }
      let icons = pixmap(&connected, 0, true);
      assert_eq!(sizes(&icons), [(32, 32), (64, 64)]);
      assert!(has(&icons, [0xff, 0x34, 0xd3, 0x99]), "{:?}", connected.concept);
      let frames: Vec<Vec<Icon>> = (0..12).map(|frame| pixmap(&connecting, frame, true)).collect();
      for icons in &frames {
        assert_eq!(sizes(icons), [(64, 64)]);
        assert!(has(icons, [0xff, 0xfb, 0xbf, 0x24]), "{:?}", connecting.concept);
      }
      assert!(frames.windows(2).all(|pair| pair[0][0].data != pair[1][0].data));
      assert_eq!(pixmap(&connecting, 12, true)[0].data, frames[0][0].data);
      assert_eq!(pixmap(&connecting, 5, false)[0].data, frames[0][0].data);
    }
    let shield = english(&ConnSnapshot::default(), &unlocked(&[]));
    let ring = Model {
      concept: TrayIcon::Ring,
      ..shield.clone()
    };
    assert_ne!(pixmap(&shield, 0, true)[1].data, pixmap(&ring, 0, true)[1].data);
  }

  /// ksni repaints only when the pixmaps' hash changes; the repaints after the animation flip the order.
  #[test]
  fn a_static_icon_reverses_its_sizes_on_odd_frames() {
    let model = english(&phase(Phase::Connected), &unlocked(&[]));
    let order = |frame| pixmap(&model, frame, true).iter().map(|i| i.width).collect::<Vec<_>>();
    assert_eq!(order(0), [32, 64]);
    assert_eq!(order(1), [64, 32]);
    assert_eq!(order(2), [32, 64]);
    assert_eq!(
      pixmap(&model, 1, false).iter().map(|i| i.width).collect::<Vec<_>>(),
      [64, 32]
    );
  }

  #[test]
  fn labels_keep_their_underscores() {
    assert_eq!(label("lab_vpn_2"), "lab__vpn__2");
    assert_eq!(label("Work"), "Work");
  }

  /// The item on a private bus with a fake StatusNotifierWatcher and a fake host. Each test runs again in
  /// a child process whose session bus is a `dbus-daemon` of its own, so nothing reaches the desktop.
  mod bus {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::{BufRead as _, BufReader};
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc::Sender;

    use futures::StreamExt as _;
    use futures::channel::mpsc::{UnboundedReceiver, unbounded};
    use zbus::message::Type;
    use zbus::proxy::CacheProperties;
    use zbus::{Connection, MatchRule, MessageStream, OwnedObjectPath, OwnedVariant, Proxy, Variant};

    use super::*;

    /// Set in the child, to the private bus's address.
    const BUS_VAR: &str = "GP_CLIENT_TRAY_TEST_BUS";
    pub(crate) const WAIT: Duration = Duration::from_secs(10);
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";

    const CONFIG: &str = r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=@DIR@</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#;

    /// A `dbus-daemon` with no service directories, so nothing on it starts by activation.
    struct PrivateBus {
      child: Child,
      address: String,
      dir: PathBuf,
    }

    impl PrivateBus {
      fn start() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
          "gp-client-tray-{}-{}",
          std::process::id(),
          NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        let config = dir.join("bus.conf");
        std::fs::write(&config, CONFIG.replace("@DIR@", &dir.display().to_string())).expect("the bus configuration");
        let mut child = Command::new("dbus-daemon")
          .arg(format!("--config-file={}", config.display()))
          .args(["--nofork", "--print-address=1"])
          .stdin(Stdio::null())
          .stdout(Stdio::piped())
          .spawn()
          .unwrap_or_else(|e| panic!("the tray tests need dbus-daemon on PATH (the dbus-daemon package): {e}"));
        let stdout = child.stdout.take().expect("piped");
        let mut bus = Self {
          child,
          address: String::new(),
          dir,
        };
        let (sender, address) = channel();
        thread::spawn(move || {
          let mut line = String::new();
          let _ = BufReader::new(stdout).read_line(&mut line);
          let _ = sender.send(line);
        });
        bus.address = address
          .recv_timeout(WAIT)
          .expect("dbus-daemon prints its address")
          .trim()
          .to_owned();
        assert!(!bus.address.is_empty(), "dbus-daemon printed no address");
        bus
      }
    }

    impl Drop for PrivateBus {
      fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
      }
    }

    /// Runs the test `name` of `module` again in a child process on a private bus and returns false
    /// once it passed there; returns true in that child, which runs the test's body.
    pub(super) fn isolated(module: &str, name: &str) -> bool {
      if let Some(bus) = std::env::var_os(BUS_VAR) {
        assert_eq!(
          std::env::var_os("DBUS_SESSION_BUS_ADDRESS"),
          Some(bus),
          "the tray tests run on their private bus only"
        );
        return true;
      }
      let path = module.split_once("::").map_or(module, |(_, path)| path);
      let test = format!("{path}::{name}");
      let bus = PrivateBus::start();
      let log = bus.dir.join("child.log");
      let out = File::create(&log).expect("the child's log");
      let mut child = Command::new(std::env::current_exe().expect("the test binary"))
        .args([test.as_str(), "--exact", "--nocapture", "--test-threads=1"])
        .env(BUS_VAR, &bus.address)
        .env("DBUS_SESSION_BUS_ADDRESS", &bus.address)
        .env("DBUS_SYSTEM_BUS_ADDRESS", &bus.address)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .stdin(Stdio::null())
        .stdout(out.try_clone().expect("the child's log"))
        .stderr(out)
        .spawn()
        .expect("the test binary starts");
      let deadline = Instant::now() + Duration::from_secs(120);
      let status = loop {
        if let Some(status) = child.try_wait().expect("the child runs") {
          break status;
        }
        if Instant::now() > deadline {
          let _ = child.kill();
          let _ = child.wait();
          panic!(
            "{test} did not end within 2 minutes:\n{}",
            std::fs::read_to_string(&log).unwrap_or_default()
          );
        }
        thread::sleep(Duration::from_millis(20));
      };
      let output = std::fs::read_to_string(&log).unwrap_or_default();
      assert!(
        status.success() && output.contains("1 passed"),
        "{test} failed in its child:\n{output}"
      );
      false
    }

    fn address() -> String {
      std::env::var(BUS_VAR).expect("a bus test runs in its child")
    }

    fn connect(
      build: impl FnOnce(zbus::connection::Builder<'static>) -> zbus::connection::Builder<'static>,
    ) -> Connection {
      let builder = zbus::connection::Builder::address(address().as_str());
      zbus::block_on(build(builder).build()).expect("on the private bus")
    }

    /// Polls `check` until it holds, for at most [`WAIT`].
    pub(super) fn until(what: &str, mut check: impl FnMut() -> bool) {
      let deadline = Instant::now() + WAIT;
      while !check() {
        assert!(Instant::now() < deadline, "{what} within {WAIT:?}");
        thread::sleep(Duration::from_millis(10));
      }
    }

    struct WatcherService(Sender<String>);

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl WatcherService {
      fn register_status_notifier_item(&self, service: String) {
        let _ = self.0.send(service);
      }

      fn register_status_notifier_host(&self, _service: String) {}

      #[zbus(property)]
      fn registered_status_notifier_items(&self) -> Vec<String> {
        Vec::new()
      }

      #[zbus(property)]
      fn is_status_notifier_host_registered(&self) -> bool {
        true
      }

      #[zbus(property)]
      fn protocol_version(&self) -> i32 {
        0
      }
    }

    /// A StatusNotifierWatcher for as long as it lives.
    pub(super) struct Watcher {
      connection: Option<Connection>,
      registered: Receiver<String>,
    }

    impl Watcher {
      pub(super) fn start() -> Self {
        let (sender, registered) = channel();
        let connection = connect(|builder| {
          builder
            .serve_at("/StatusNotifierWatcher", WatcherService(sender))
            .name(WATCHER)
        });
        Self {
          connection: Some(connection),
          registered,
        }
      }

      /// The bus name of the next item that registers.
      pub(super) fn registered(&self) -> String {
        self.registered.recv_timeout(WAIT).expect("an item registers")
      }
    }

    impl Drop for Watcher {
      fn drop(&mut self) {
        if let Some(connection) = self.connection.take() {
          zbus::block_on(async {
            let _ = connection.release_name(WATCHER).await;
            let _ = connection.close().await;
          });
        }
      }
    }

    pub(super) type Pixmap = (i32, i32, Vec<u8>);

    pub(super) fn pixmaps(icons: Vec<Icon>) -> Vec<Pixmap> {
      icons.into_iter().map(|i| (i.width, i.height, i.data)).collect()
    }

    struct Entry {
      id: i32,
      line: String,
      children: Vec<Entry>,
    }

    fn plain<'a>(value: &'a Variant<'a>) -> &'a Variant<'a> {
      match value {
        Variant::Variant(inner) => plain(inner),
        value => value,
      }
    }

    /// A menu item `(ia{sv}av)`; its line is `-` for a separator and ends in ` [off]` when disabled.
    fn entry(value: &Variant<'_>) -> Entry {
      let Variant::Structure(item) = plain(value) else {
        panic!("a menu item is a structure: {value:?}");
      };
      let [Variant::I32(id), Variant::Dict(properties), Variant::Array(children)] = item.fields() else {
        panic!("a menu item is (ia{{sv}}av): {item:?}");
      };
      let mut text = HashMap::new();
      let mut enabled = true;
      for (key, value) in properties.iter() {
        let (Variant::Str(key), value) = (plain(key), plain(value)) else {
          continue;
        };
        match value {
          Variant::Str(value) => {
            text.insert(key.to_string(), value.to_string());
          }
          Variant::Bool(value) if key.as_str() == "enabled" => enabled = *value,
          _ => {}
        }
      }
      let line = if text.get("type").map(String::as_str) == Some("separator") {
        "-".to_owned()
      } else {
        let label = text.remove("label").unwrap_or_default();
        if enabled { label } else { format!("{label} [off]") }
      };
      Entry {
        id: *id,
        line,
        children: children.iter().map(entry).collect(),
      }
    }

    fn find(entries: &[Entry], line: &str) -> Option<i32> {
      entries.iter().find_map(|e| {
        if e.line == line {
          Some(e.id)
        } else {
          find(&e.children, line)
        }
      })
    }

    fn lines(entries: &[Entry], indent: &str, out: &mut Vec<String>) {
      for e in entries {
        out.push(format!("{indent}{}", e.line));
        lines(&e.children, &format!("{indent}  "), out);
      }
    }

    /// What a tray host does with an item: read it, click it, open its menu.
    pub(super) struct Host {
      connection: Connection,
      item: String,
    }

    impl Host {
      pub(super) fn new(item: String) -> Self {
        Self {
          connection: connect(|builder| builder),
          item,
        }
      }

      fn proxy(&self, path: &str, interface: &str) -> Proxy<'_> {
        let proxy = zbus::proxy::Builder::new(&self.connection)
          .destination(self.item.as_str())
          .path(path.to_owned())
          .interface(interface.to_owned())
          .cache_properties(CacheProperties::No)
          .build();
        zbus::block_on(proxy).expect("a proxy")
      }

      fn item(&self) -> Proxy<'_> {
        self.proxy("/StatusNotifierItem", "org.kde.StatusNotifierItem")
      }

      fn menu(&self) -> Proxy<'_> {
        let path: OwnedObjectPath = self.property("Menu");
        self.proxy(path.as_str(), "com.canonical.dbusmenu")
      }

      pub(super) fn property<T>(&self, name: &str) -> T
      where
        T: serde::de::DeserializeOwned + zbus::Type,
      {
        zbus::block_on(self.item().get_property(name)).unwrap_or_else(|e| panic!("the item's {name}: {e}"))
      }

      /// `(icon name, pixmaps, title, description)`.
      pub(super) fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        self.property("ToolTip")
      }

      pub(super) fn icon(&self) -> Vec<Pixmap> {
        self.property("IconPixmap")
      }

      /// A left click.
      pub(super) fn activate(&self) {
        zbus::block_on(self.item().call_method("Activate", &(0i32, 0i32))).expect("Activate");
      }

      /// A middle click.
      pub(super) fn secondary_activate(&self) {
        zbus::block_on(self.item().call_method("SecondaryActivate", &(0i32, 0i32))).expect("SecondaryActivate");
      }

      fn layout(&self) -> Vec<Entry> {
        type Node = (i32, HashMap<String, OwnedVariant>, Vec<OwnedVariant>);
        let menu = self.menu();
        let (_, (_, _, children)): (u32, Node) =
          zbus::block_on(menu.call("GetLayout", &(0i32, -1i32, Vec::<String>::new()))).expect("GetLayout");
        children.iter().map(|child| entry(child)).collect()
      }

      /// The menu as lines, two spaces of indent per submenu level.
      pub(super) fn menu_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        lines(&self.layout(), "", &mut out);
        out
      }

      /// Clicks the item whose line, without its indent, is `line`.
      pub(super) fn click(&self, line: &str) {
        let id = find(&self.layout(), line).unwrap_or_else(|| panic!("no menu item {line:?}"));
        let menu = self.menu();
        zbus::block_on(menu.call_method("Event", &(id, "clicked", Variant::I32(0), 0u32)))
          .unwrap_or_else(|e| panic!("clicking {line:?}: {e}"));
      }

      /// The time of every `NewIcon` the item sends from now on.
      pub(super) fn new_icons(&self) -> Receiver<Instant> {
        let rule = MatchRule::builder()
          .msg_type(Type::Signal)
          .interface("org.kde.StatusNotifierItem")
          .member("NewIcon")
          .build()
          .expect("a match rule");
        let mut signals =
          zbus::block_on(MessageStream::for_match_rule(rule, &self.connection, None)).expect("a NewIcon subscription");
        let (sender, received) = channel();
        thread::spawn(move || {
          zbus::block_on(async move {
            while let Some(signal) = signals.next().await {
              if signal.is_err() || sender.send(Instant::now()).is_err() {
                break;
              }
            }
          })
        });
        received
      }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) enum Call {
      Connect(String),
      Disconnect,
      Online(bool),
    }

    /// Core as the tray sees it, recording each call.
    #[derive(Default)]
    pub(super) struct Recorder(Mutex<Vec<Call>>);

    impl Recorder {
      fn push(&self, call: Call) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(call);
      }

      pub(super) fn take(&self) -> Vec<Call> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
      }

      /// What the tray last told core about the watcher.
      pub(super) fn online(&self) -> Option<bool> {
        self
          .0
          .lock()
          .unwrap_or_else(PoisonError::into_inner)
          .iter()
          .rev()
          .find_map(|call| match call {
            Call::Online(online) => Some(*online),
            _ => None,
          })
      }
    }

    impl TrayCore for Recorder {
      fn connect(&self, identity: &str) {
        self.push(Call::Connect(identity.into()));
      }

      fn disconnect(&self) {
        self.push(Call::Disconnect);
      }

      fn set_tray_online(&self, online: bool) {
        self.push(Call::Online(online));
      }
    }

    /// A tray served as [`start`] serves it: `models` stands in for the store, `ui` for the app.
    pub(super) struct Served {
      pub(super) models: Sender<Model>,
      pub(super) ui: UnboundedReceiver<UiCmd>,
    }

    pub(super) fn serve_tray(core: Arc<dyn TrayCore>, flatpak: bool, first: Model) -> Served {
      let (models, received) = channel();
      let (sender, ui) = unbounded();
      spawn(core, sender, flatpak, first, received).expect("the tray thread starts");
      Served { models, ui }
    }

    fn count(signals: &Receiver<Instant>) -> usize {
      signals.try_iter().count()
    }

    #[test]
    fn the_item_shows_each_state_and_its_menu_drives_the_app_and_core() {
      if !isolated(
        module_path!(),
        "the_item_shows_each_state_and_its_menu_drives_the_app_and_core",
      ) {
        return;
      }
      let watcher = Watcher::start();
      let core = Arc::new(Recorder::default());
      let vault = unlocked(&["Work", "lab_2"]);
      let idle = english(&ConnSnapshot::default(), &vault);
      let mut tray = serve_tray(core.clone(), false, idle.clone());
      let item = watcher.registered();
      let own = format!("org.kde.StatusNotifierItem-{}-", std::process::id());
      assert!(item.starts_with(&own), "{item}");
      until("the tray reported online", || core.online() == Some(true));
      assert_eq!(core.take(), [Call::Online(true)]);
      let host = Host::new(item);

      assert_eq!(host.property::<String>("Id"), "gp-client");
      assert_eq!(host.property::<String>("Title"), "GP Client");
      assert_eq!(host.property::<String>("IconName"), "");
      assert_eq!(host.property::<String>("Status"), "Active");
      assert_eq!(host.property::<String>("Category"), "ApplicationStatus");
      assert_eq!(host.icon(), pixmaps(pixmap(&idle, 0, true)));
      assert_eq!(
        host.tool_tip(),
        (
          String::new(),
          pixmaps(pixmap(&idle, 0, false)),
          "GP Client".into(),
          "Disconnected".into()
        )
      );
      assert_eq!(
        host.menu_lines(),
        [
          "Open GP Client",
          "-",
          "Status: Disconnected [off]",
          "Connect with",
          "  Work",
          "  lab__2",
          "Disconnect [off]",
          "-",
          "Quit",
        ]
      );

      host.click("Open GP Client");
      assert_eq!(tray.ui.try_recv().ok(), Some(UiCmd::Reveal));
      host.activate();
      assert_eq!(tray.ui.try_recv().ok(), Some(UiCmd::Reveal));
      host.secondary_activate();
      assert!(tray.ui.try_recv().is_err());
      host.click("lab__2");
      host.click("Work");
      assert_eq!(
        core.take(),
        [Call::Connect("lab_2".into()), Call::Connect("Work".into())]
      );
      host.click("Quit");
      assert_eq!(tray.ui.try_recv().ok(), Some(UiCmd::Quit));
      assert!(core.take().is_empty() && tray.ui.try_recv().is_err());

      let connected = english(&phase(Phase::Connected), &vault);
      tray.models.send(connected.clone()).expect("the tray runs");
      until("the connected tooltip", || host.tool_tip().3 == "Connected");
      assert_eq!(host.icon(), pixmaps(pixmap(&connected, 0, true)));
      assert_eq!(
        host.menu_lines(),
        [
          "Open GP Client",
          "-",
          "Status: Connected [off]",
          "Connect with [off]",
          "  Already connected [off]",
          "Disconnect",
          "-",
          "Quit",
        ]
      );
      host.click("Disconnect");
      assert_eq!(core.take(), [Call::Disconnect]);

      let mut locked = AppSnapshot::default();
      locked.vault.exists = true;
      let failed = ended(DisconnectReason::Failed { failure: failure() });
      tray.models.send(english(&failed, &locked)).expect("the tray runs");
      until("the error tooltip", || host.tool_tip().3 == "Error");
      assert_eq!(
        host.menu_lines()[2..5],
        [
          "Status: Error [off]",
          "Connect with",
          "  Unlock the app to list identities [off]"
        ]
      );

      let mut ring = unlocked(&[]);
      ring.config.tray_icon = "ring".into();
      let dutch = with_locale(Locale::Nl, || Model::new(&ConnSnapshot::default(), &ring));
      tray.models.send(dutch.clone()).expect("the tray runs");
      until("the Dutch tooltip", || host.tool_tip().3 == "Niet verbonden");
      assert_eq!(host.icon(), pixmaps(pixmap(&dutch, 0, true)));
      assert_ne!(host.icon(), pixmaps(pixmap(&idle, 0, true)));
      let menu = host.menu_lines();
      assert_eq!(
        menu[4],
        format!("  {} [off]", with_locale(Locale::Nl, i18n::tray_no_identities))
      );
      assert_eq!(menu[5], format!("{} [off]", dutch.disconnect));
      assert_eq!(menu[2], format!("{} [off]", dutch.status_line));
      assert!(core.take().is_empty());
    }

    /// The sandbox cannot own `org.kde.StatusNotifierItem-*` (rust-core 4.10).
    #[test]
    fn in_the_flatpak_the_item_registers_under_its_unique_name() {
      if !isolated(
        module_path!(),
        "in_the_flatpak_the_item_registers_under_its_unique_name",
      ) {
        return;
      }
      let watcher = Watcher::start();
      let core = Arc::new(Recorder::default());
      let _tray = serve_tray(core.clone(), true, english(&ConnSnapshot::default(), &unlocked(&[])));
      let item = watcher.registered();
      assert!(item.starts_with(':'), "{item}");
      until("the tray reported online", || core.online() == Some(true));
      assert_eq!(Host::new(item).property::<String>("Id"), "gp-client");
    }

    /// R27: a tray started before its host comes up, and a host that goes and comes back.
    #[test]
    fn core_hears_whether_a_watcher_holds_the_item() {
      if !isolated(module_path!(), "core_hears_whether_a_watcher_holds_the_item") {
        return;
      }
      let core = Arc::new(Recorder::default());
      let _tray = serve_tray(core.clone(), false, english(&ConnSnapshot::default(), &unlocked(&[])));
      until("the tray reported offline", || core.online() == Some(false));
      assert!(core.take().iter().all(|call| *call == Call::Online(false)));

      let watcher = Watcher::start();
      let item = watcher.registered();
      until("the tray reported online", || core.online() == Some(true));
      drop(watcher);
      until("the tray reported offline", || core.online() == Some(false));
      let watcher = Watcher::start();
      assert_eq!(watcher.registered(), item);
      until("the tray reported online again", || core.online() == Some(true));
      assert_eq!(
        core.take(),
        [Call::Online(true), Call::Online(false), Call::Online(true)]
      );
      assert_eq!(Host::new(item).property::<String>("Id"), "gp-client");
    }

    /// 80 ms frames while busy, then the static icon three more times (rust-core 5.5); nothing while idle.
    #[test]
    fn the_icon_animates_only_while_busy_and_repaints_three_times_after() {
      if !isolated(
        module_path!(),
        "the_icon_animates_only_while_busy_and_repaints_three_times_after",
      ) {
        return;
      }
      let watcher = Watcher::start();
      let vault = unlocked(&["Work"]);
      let tray = serve_tray(
        Arc::new(Recorder::default()),
        false,
        english(&ConnSnapshot::default(), &vault),
      );
      let host = Host::new(watcher.registered());
      let icons = host.new_icons();
      thread::sleep(Duration::from_millis(400));
      assert_eq!(count(&icons), 0, "no repaint while idle");

      tray
        .models
        .send(english(&phase(Phase::Connecting), &vault))
        .expect("the tray runs");
      thread::sleep(Duration::from_secs(1));
      let frames = count(&icons);
      assert!((6..=14).contains(&frames), "{frames} frames in a second");
      let sizes = |icons: Vec<Pixmap>| icons.iter().map(|(w, h, _)| (*w, *h)).collect::<Vec<_>>();
      assert_eq!(sizes(host.icon()), [(64, 64)]);

      let connected = english(&phase(Phase::Connected), &vault);
      tray.models.send(connected.clone()).expect("the tray runs");
      thread::sleep(Duration::from_secs(1));
      let repaints = count(&icons);
      assert!((4..=5).contains(&repaints), "{repaints} repaints after the animation");
      thread::sleep(Duration::from_millis(500));
      assert_eq!(count(&icons), 0, "the repaints stop");
      let mut shown = host.icon();
      shown.sort_by_key(|(w, _, _)| *w);
      assert_eq!(shown, pixmaps(pixmap(&connected, 0, true)));
    }
  }

  /// R27 end to end: the watcher, through the tray, decides what closing the main window and a hidden
  /// start do.
  #[cfg(feature = "capture")]
  mod headless {
    use gpui_kit::{TestAppContext, VisualTestContext};
    use tokio::sync::watch;

    use super::bus::{self, Host, Watcher, isolated, serve_tray};
    use super::*;
    use crate::store::headless::{english, start};
    use crate::windows::{self, Surface};

    /// Core's side of `set_tray_online`: the app snapshot's flag, published when it changes.
    struct StoreCore(watch::Sender<AppSnapshot>);

    impl TrayCore for StoreCore {
      fn connect(&self, _identity: &str) {}

      fn disconnect(&self) {}

      fn set_tray_online(&self, online: bool) {
        self
          .0
          .send_if_modified(|app| std::mem::replace(&mut app.tray_online, online) != online);
      }
    }

    /// Runs the app's tasks until `check` holds; the tray's threads wake them in real time.
    fn settle(cx: &mut TestAppContext, what: &str, mut check: impl FnMut(&mut TestAppContext) -> bool) {
      let deadline = Instant::now() + bus::WAIT;
      loop {
        cx.run_until_parked();
        if check(cx) {
          return;
        }
        assert!(Instant::now() < deadline, "{what} within {:?}", bus::WAIT);
        thread::sleep(Duration::from_millis(10));
      }
    }

    #[gpui_kit::test]
    fn the_watcher_decides_between_close_to_tray_and_an_open_window(cx: &mut TestAppContext) {
      if !isolated(
        module_path!(),
        "the_watcher_decides_between_close_to_tray_and_an_open_window",
      ) {
        return;
      }
      cx.executor().allow_parking();
      let mut core = start(english(), cx);
      let online = |cx: &mut TestAppContext| cx.update(|cx| core.store.read(cx).app.tray_online);
      let main_open = |cx: &mut TestAppContext| cx.update(|cx| windows::is_open(Surface::Main, cx));
      let first = cx.update(|cx| {
        let store = core.store.read(cx);
        Model::new(&store.conn, &store.app)
      });
      let watcher = Watcher::start();
      let mut tray = serve_tray(Arc::new(StoreCore(core.app.clone())), false, first);
      let host = Host::new(watcher.registered());
      settle(cx, "the tray online", |cx| online(cx));

      cx.update(windows::start_hidden);
      cx.executor().advance_clock(Duration::from_secs(3));
      cx.run_until_parked();
      assert!(
        !main_open(cx),
        "a hidden start stays hidden while the tray shows GP Client"
      );

      drop(watcher);
      settle(cx, "the tray offline", |cx| !online(cx));
      cx.update(windows::start_hidden);
      cx.executor().advance_clock(Duration::from_secs(3));
      cx.run_until_parked();
      assert!(main_open(cx), "without a tray the window opens");

      let watcher = Watcher::start();
      watcher.registered();
      settle(cx, "the tray online again", |cx| online(cx));
      let close = |cx: &mut TestAppContext| {
        let [window] = cx.windows()[..] else {
          panic!("only the main window is open");
        };
        let closes = VisualTestContext::from_window(window, cx).simulate_close();
        cx.run_until_parked();
        (window, closes)
      };
      let (window, closes) = close(cx);
      assert!(closes, "the window goes, which hides it");
      assert_eq!(core.sent.try_next(), None, "and GP Client keeps running");
      // What the platform does once the window may close.
      window
        .update(cx, |_, window, _| window.remove_window())
        .expect("the main window is open");
      cx.run_until_parked();
      host.activate();
      assert_eq!(tray.ui.try_recv().ok(), Some(UiCmd::Reveal));
      cx.update(windows::reveal);
      cx.run_until_parked();
      assert!(
        main_open(cx) && cx.windows() != [window],
        "the tray's left click opens the window again"
      );

      drop(watcher);
      settle(cx, "the tray offline again", |cx| !online(cx));
      assert!(close(cx).1);
      assert_eq!(core.sent.try_next(), Some("quit"), "without a tray closing quits");
      assert_eq!(core.sent.try_next(), None);
    }
  }
}
