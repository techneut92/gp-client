//! Desktop notifications (design 1.14) through `org.freedesktop.Notifications` on the session bus. The app
//! hands each [`Notice`] it gets from core with its localized text; this task shows it under the app's
//! icon, lets the extension result replace the expiry warning, and turns the warning's `extend` action
//! into [`CoreHandle::extend_session`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use futures::StreamExt;
use tokio::sync::mpsc;
use zbus::Variant;

use crate::session::Notice;
use crate::{APP_ID, CoreHandle};

const APP_NAME: &str = "GP Client";
const EXTEND: &str = "extend";

#[zbus::proxy(
  interface = "org.freedesktop.Notifications",
  default_service = "org.freedesktop.Notifications",
  default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
  #[allow(clippy::too_many_arguments, reason = "the method's D-Bus signature")]
  fn notify(
    &self,
    app_name: &str,
    replaces_id: u32,
    app_icon: &str,
    summary: &str,
    body: &str,
    actions: &[&str],
    hints: &HashMap<&str, &Variant<'_>>,
    expire_timeout: i32,
  ) -> zbus::Result<u32>;

  fn get_capabilities(&self) -> zbus::Result<Vec<String>>;

  #[zbus(signal)]
  fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;

  #[zbus(signal)]
  fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

/// The localized text of a notice.
#[derive(Debug, Clone, Default)]
pub struct Text {
  pub summary: String,
  pub body: String,
  /// The label of the expiry warning's Extend button; `None` shows none.
  pub extend: Option<String>,
}

/// The notification task; cheap to clone.
#[derive(Clone)]
pub struct Notifier {
  shows: mpsc::UnboundedSender<(Notice, Text)>,
}

impl Notifier {
  /// Starts the task on core's runtime; without a session bus or notification server it logs once and
  /// drops what it is handed.
  pub fn start(core: &CoreHandle) -> Self {
    let (shows, rx) = mpsc::unbounded_channel();
    core.runtime().spawn(run(core.clone(), rx));
    Self { shows }
  }

  pub fn show(&self, notice: &Notice, text: Text) {
    let _ = self.shows.send((notice.clone(), text));
  }
}

async fn next<S: futures::Stream + Unpin>(stream: &mut Option<S>) -> Option<S::Item> {
  match stream {
    Some(stream) => stream.next().await,
    None => std::future::pending().await,
  }
}

async fn run(core: CoreHandle, mut shows: mpsc::UnboundedReceiver<(Notice, Text)>) {
  let proxy = match connect().await {
    Ok(proxy) => Some(proxy),
    Err(e) => {
      tracing::warn!("desktop notifications unavailable: {e}");
      None
    }
  };
  let (mut actions, mut closed) = match &proxy {
    Some(proxy) => (
      proxy.receive_action_invoked().await.ok(),
      proxy.receive_notification_closed().await.ok(),
    ),
    None => (None, None),
  };
  let mut expiring: Option<u32> = None;
  let mut updates: HashSet<String> = HashSet::new();
  loop {
    tokio::select! {
      shown = shows.recv() => {
        let Some((notice, text)) = shown else { break };
        let Some(proxy) = &proxy else { continue };
        if let Notice::UpdateAvailable { version } = &notice
          && !updates.insert(version.clone())
        {
          continue;
        }
        let replaces = match notice {
          Notice::SessionExtended | Notice::SessionExtendFailed(_) => expiring.take().unwrap_or(0),
          _ => 0,
        };
        let extend = match (&notice, &text.extend) {
          (Notice::SessionExpiring { can_extend: true, .. }, Some(label)) => Some(label.as_str()),
          _ => None,
        };
        match show(proxy, replaces, &text, extend).await {
          Ok(id) if matches!(notice, Notice::SessionExpiring { .. }) => expiring = Some(id),
          Ok(_) => {}
          Err(e) => tracing::warn!("notification not shown: {e}"),
        }
      }
      Some(action) = next(&mut actions) => {
        if let Ok(args) = action.args()
          && Some(args.id) == expiring
          && args.action_key == EXTEND
        {
          core.extend_session();
        }
      }
      Some(signal) = next(&mut closed) => {
        if let Ok(args) = signal.args()
          && Some(args.id) == expiring
        {
          expiring = None;
        }
      }
    }
  }
}

async fn connect() -> zbus::Result<NotificationsProxy<'static>> {
  let conn = zbus::Connection::session().await?;
  NotificationsProxy::new(&conn).await
}

/// The body as a server shows it literally: one that reads markup would take a text from a gateway or the
/// backend for it.
async fn plain<'a>(proxy: &NotificationsProxy<'_>, body: &'a str) -> Cow<'a, str> {
  let markup = match proxy.get_capabilities().await {
    Ok(capabilities) => capabilities.iter().any(|capability| capability == "body-markup"),
    Err(_) => true,
  };
  if markup {
    body
      .replace('&', "&amp;")
      .replace('<', "&lt;")
      .replace('>', "&gt;")
      .into()
  } else {
    body.into()
  }
}

async fn show(proxy: &NotificationsProxy<'_>, replaces: u32, text: &Text, extend: Option<&str>) -> zbus::Result<u32> {
  let desktop_entry = Variant::from(APP_ID);
  let urgency = Variant::from(1u8);
  let hints = HashMap::from([("desktop-entry", &desktop_entry), ("urgency", &urgency)]);
  let body = plain(proxy, &text.body).await;
  let actions: Vec<&str> = extend.map(|label| vec![EXTEND, label]).unwrap_or_default();
  proxy
    .notify(APP_NAME, replaces, APP_ID, &text.summary, &body, &actions, &hints, -1)
    .await
}
