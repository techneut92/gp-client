//! The identity editor (A3; design 1.18, ui-manager): the header with the identity's avatar and title,
//! the Details, Authentication and Connection tabs on the rail, and the footer with the log line,
//! Delete or Clear, and Save.
//!
//! The draft and everything else the window shows live in the store's `EditorState`, so a re-created
//! window shows the same form. Core is asked when an opening loads and on the user's actions, and its
//! replies land in the store, keyed by the opening they belong to. The view keeps the inputs and
//! dropdowns in step with the store and animates what the user reveals.

mod actions;
pub(crate) mod form;
mod panes;
pub(crate) mod session;
#[cfg(all(test, feature = "capture"))]
mod tests;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gp_client_core::Zeroizing;
use gp_client_core::identity::{AuthMethod, EngineSetting, GatewayModeSetting, Identity, NumericField, RekeySetting};
use gp_client_core::protocol::{IpPreference, TunnelEngine};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::{
  AnyView, App, AppContext as _, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render,
  ScrollHandle, Styled, Subscription, Task, Window, div, point,
};

pub(crate) use session::Session;
use session::{Hint, Tab};

use crate::i18n;
use crate::store::{self, DISCARD_WINDOW, EditorState, Store};
use crate::theme::motion::T_IDN_SLIDE;
use crate::theme::px;
use crate::widgets::dropdown::{Choice, DropdownEvent, DropdownState};
use crate::widgets::field::FieldState;

pub(crate) fn view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
  Some(cx.new(|cx| Editor::new(window, cx)).into())
}

/// The text inputs, each bound to one value of the draft or the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Text {
  Name,
  Portal,
  Username,
  Password,
  Pin,
  CertFile,
  KeyFile,
  KeyPassword,
  OsVersion,
  UserAgent,
  ClientVersion,
  Mtu,
  Reconnect,
  Dpd,
  RekeyMinutes,
  Proxy,
  ProxyUsername,
  ProxyPassword,
  VpncScript,
  LocalHostname,
  DnsEntry,
}

impl Text {
  const ALL: [Text; 21] = [
    Text::Name,
    Text::Portal,
    Text::Username,
    Text::Password,
    Text::Pin,
    Text::CertFile,
    Text::KeyFile,
    Text::KeyPassword,
    Text::OsVersion,
    Text::UserAgent,
    Text::ClientVersion,
    Text::Mtu,
    Text::Reconnect,
    Text::Dpd,
    Text::RekeyMinutes,
    Text::Proxy,
    Text::ProxyUsername,
    Text::ProxyPassword,
    Text::VpncScript,
    Text::LocalHostname,
    Text::DnsEntry,
  ];

  fn numeric(self) -> Option<NumericField> {
    match self {
      Text::Mtu => Some(NumericField::Mtu),
      Text::Reconnect => Some(NumericField::ReconnectTimeout),
      Text::Dpd => Some(NumericField::ForceDpd),
      Text::RekeyMinutes => Some(NumericField::RekeyMinutes),
      _ => None,
    }
  }

  fn masked(self) -> bool {
    matches!(
      self,
      Text::Password | Text::Pin | Text::KeyPassword | Text::ProxyPassword
    )
  }

  /// What the store holds for the input; a secret is borrowed, never copied.
  fn stored(self, editor: &EditorState) -> Cow<'_, str> {
    if self == Text::DnsEntry {
      return Cow::Borrowed(&editor.session.dns_entry);
    }
    let Some(d) = editor.draft.as_ref() else {
      return Cow::Borrowed("");
    };
    Cow::Borrowed(match self {
      Text::Name => &d.name,
      Text::Portal => &d.portal,
      Text::Username => &d.username,
      Text::Password => d.password.expose(),
      Text::Pin => d.pin.expose(),
      Text::CertFile => &d.cert_file,
      Text::KeyFile => &d.key_file,
      Text::KeyPassword => d.key_password.expose(),
      Text::OsVersion => &d.os_version,
      Text::UserAgent => &d.user_agent,
      Text::ClientVersion => &d.client_version,
      Text::Mtu => return Cow::Owned(d.mtu.to_string()),
      Text::Reconnect => return Cow::Owned(d.reconnect_timeout.to_string()),
      Text::Dpd => return Cow::Owned(d.force_dpd.to_string()),
      Text::RekeyMinutes => return Cow::Owned(d.rekey_minutes.to_string()),
      Text::Proxy => d.proxy.expose(),
      Text::ProxyUsername => d.proxy_username.expose(),
      Text::ProxyPassword => d.proxy_password.expose(),
      Text::VpncScript => &d.vpnc_script,
      Text::LocalHostname => &d.local_hostname,
      Text::DnsEntry => "",
    })
  }

  /// The user typed `value`; a secret moves into its `Secret`.
  fn write(self, editor: &mut EditorState, value: String) {
    editor.dirty = true;
    if self == Text::DnsEntry {
      editor.session.dns_entry = value;
      editor.session.dns_rejected.clear();
      return;
    }
    let Some(d) = editor.draft.as_mut() else {
      return;
    };
    match self {
      Text::Name => {
        d.name = value;
        editor.session.duplicate_name = false;
      }
      Text::Portal => d.portal = value,
      Text::Username => d.username = value,
      Text::Password => d.password = value.into(),
      Text::Pin => d.pin = value.into(),
      Text::CertFile => d.cert_file = value,
      Text::KeyFile => d.key_file = value,
      Text::KeyPassword => d.key_password = value.into(),
      Text::OsVersion => d.os_version = value,
      Text::UserAgent => d.user_agent = value,
      Text::ClientVersion => d.client_version = value,
      Text::Mtu => d.mtu = form::number(&value),
      Text::Reconnect => d.reconnect_timeout = form::number(&value),
      Text::Dpd => d.force_dpd = form::number(&value),
      Text::RekeyMinutes => d.rekey_minutes = form::number(&value),
      Text::Proxy => d.proxy = value.into(),
      Text::ProxyUsername => d.proxy_username = value.into(),
      Text::ProxyPassword => d.proxy_password = value.into(),
      Text::VpncScript => d.vpnc_script = value,
      Text::LocalHostname => d.local_hostname = value,
      Text::DnsEntry => {}
    }
  }

  /// Whether `input` shows what the store holds, read in place: a number shows its value with any
  /// leading zeros.
  fn shows(self, input: &InputState, editor: &EditorState) -> bool {
    let stored = self.stored(editor);
    match self.numeric() {
      Some(_) => form::number(&input.text().to_string()) == form::number(&stored),
      None => *input.text() == *stored,
    }
  }
}

/// The input's text in a string of its exact length, so no growth leaves a copy behind; the caller
/// moves it into the store.
fn typed(input: &InputState) -> String {
  let text = input.text();
  let mut value = String::with_capacity(text.len());
  for chunk in text.chunks() {
    value.push_str(chunk);
  }
  value
}

/// The dropdowns, each bound to one value of the draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Pick {
  Method,
  Module,
  Cert,
  Sso,
  GatewayMode,
  GatewayIp,
  Engine,
  Rekey,
  Os,
}

const METHODS: [AuthMethod; 5] = [
  AuthMethod::Auto,
  AuthMethod::SmartCard,
  AuthMethod::CertFile,
  AuthMethod::Saml,
  AuthMethod::Password,
];

const GATEWAY_IPS: [(IpPreference, &str); 3] = [
  (IpPreference::Auto, "auto"),
  (IpPreference::Ipv4, "ipv4"),
  (IpPreference::Ipv6, "ipv6"),
];

impl Pick {
  const ALL: [Pick; 9] = [
    Pick::Method,
    Pick::Module,
    Pick::Cert,
    Pick::Sso,
    Pick::GatewayMode,
    Pick::GatewayIp,
    Pick::Engine,
    Pick::Rekey,
    Pick::Os,
  ];

  fn choices(self, editor: &EditorState) -> Vec<Choice> {
    let draft = editor.draft.as_ref();
    match self {
      Pick::Method => METHODS
        .into_iter()
        .map(|method| {
          let (label, sub) = match method {
            AuthMethod::Auto => (i18n::manager_auth_auto(), i18n::manager_auth_auto_sub()),
            AuthMethod::SmartCard => (i18n::manager_auth_smartcard(), i18n::manager_auth_smartcard_sub()),
            AuthMethod::CertFile => (i18n::manager_auth_certfile(), i18n::manager_auth_certfile_sub()),
            AuthMethod::Saml => (i18n::manager_auth_saml(), i18n::manager_auth_saml_sub()),
            AuthMethod::Password => (i18n::manager_auth_password(), i18n::manager_auth_password_sub()),
          };
          Choice::new(method.code().to_string(), label).sub(sub)
        })
        .collect(),
      Pick::Module => editor
        .session
        .modules
        .iter()
        .map(|path| {
          let name = path.rsplit('/').next().unwrap_or(path).to_owned();
          Choice::new(path.clone(), name).sub(path.clone())
        })
        .collect(),
      Pick::Cert => {
        let Some(certs) = editor.session.certs.as_ref() else {
          return Vec::new();
        };
        let mut choices: Vec<Choice> = certs
          .iter()
          .map(|cert| Choice::new(cert.uri(), form::cert_label(cert)).sub(form::cert_sub(cert)))
          .collect();
        if let Some((draft, uri)) = draft.and_then(|d| Some((d, d.cert_uri()?)))
          && !choices.iter().any(|c| c.value.as_ref() == uri)
        {
          let missing = Choice::new(uri, i18n::manager_cert_not_present());
          choices.push(if cfg!(windows) {
            missing
          } else {
            missing.sub(form::missing_cert_sub(draft))
          });
        }
        choices
      }
      Pick::Sso => vec![
        Choice::new(form::WEBVIEW, i18n::settings_sso_webview()).sub(i18n::settings_sso_webview_sub()),
        Choice::new(form::BROWSER, i18n::settings_sso_browser()).sub(i18n::settings_sso_browser_sub()),
      ],
      Pick::GatewayMode => {
        let mut choices = vec![
          Choice::new(GatewayModeSetting::Ask.as_str(), i18n::settings_gateway_ask()),
          Choice::new(GatewayModeSetting::Auto.as_str(), i18n::settings_gateway_auto()),
        ];
        if let Some(fixed) = draft.and_then(|d| d.gateway_fixed.as_ref()) {
          let name = if fixed.name.is_empty() {
            &fixed.address
          } else {
            &fixed.name
          };
          choices.push(
            Choice::new(GatewayModeSetting::Fixed.as_str(), i18n::settings_gateway_fixed(name))
              .sub(fixed.address.clone()),
          );
        }
        choices
      }
      Pick::GatewayIp => GATEWAY_IPS
        .into_iter()
        .map(|(preference, value)| {
          let label = match preference {
            IpPreference::Auto => i18n::settings_gateway_ip_auto(),
            IpPreference::Ipv4 => i18n::settings_gateway_ip_v4(),
            IpPreference::Ipv6 => i18n::settings_gateway_ip_v6(),
          };
          Choice::new(value, label)
        })
        .collect(),
      Pick::Engine => EngineSetting::ALL
        .into_iter()
        .map(|engine| {
          let label = match engine {
            EngineSetting::Default => i18n::settings_engine_default(),
            EngineSetting::Native => i18n::engine(TunnelEngine::Native),
            EngineSetting::Openconnect => i18n::engine(TunnelEngine::Openconnect),
          };
          Choice::new(engine.as_str(), label)
        })
        .collect(),
      Pick::Rekey => RekeySetting::ALL
        .into_iter()
        .map(|policy| {
          let label = match policy {
            RekeySetting::Default => i18n::settings_engine_default(),
            RekeySetting::Gateway => i18n::settings_rekey_gateway(),
            RekeySetting::Lifetime => i18n::settings_rekey_lifetime(),
            RekeySetting::Minutes => i18n::settings_rekey_minutes(),
            RekeySetting::Off => i18n::settings_rekey_off(),
          };
          Choice::new(policy.as_str(), label)
        })
        .collect(),
      Pick::Os => form::OSES.into_iter().map(|os| Choice::new(os, os)).collect(),
    }
  }

  fn selected(self, draft: &Identity) -> Option<String> {
    Some(match self {
      Pick::Method => draft.auth_method().code().to_string(),
      Pick::Module => draft.module_path.clone(),
      Pick::Cert => draft.cert_uri()?,
      Pick::Sso => draft.auth_view.clone(),
      Pick::GatewayMode => draft.gateway_mode().as_str().to_owned(),
      Pick::GatewayIp => {
        let preference = draft.gateway_ip();
        GATEWAY_IPS.into_iter().find(|(p, _)| *p == preference)?.1.to_owned()
      }
      Pick::Engine => draft.tunnel_engine().as_str().to_owned(),
      Pick::Rekey => draft.rekey_policy().as_str().to_owned(),
      Pick::Os => draft.os.clone(),
    })
  }
}

/// The switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Toggle {
  AsGateway,
  StoreCert,
  StorePin,
  Remember,
  DisableIpv6,
  NoDtls,
  Hip,
  AutoExtend,
  NoXmlpost,
  IgnoreTls,
}

impl Toggle {
  fn get(self, d: &Identity) -> bool {
    match self {
      Toggle::AsGateway => d.as_gateway,
      Toggle::StoreCert => form::store_cert(d),
      Toggle::StorePin => form::store_pin(d),
      Toggle::Remember => d.remember_sign_in,
      Toggle::DisableIpv6 => d.disable_ipv6,
      Toggle::NoDtls => d.no_dtls,
      Toggle::Hip => d.hip,
      Toggle::AutoExtend => d.auto_extend_session,
      Toggle::NoXmlpost => d.no_xmlpost,
      Toggle::IgnoreTls => d.ignore_tls_errors,
    }
  }

  fn set(self, d: &mut Identity, on: bool) {
    match self {
      Toggle::AsGateway => d.as_gateway = on,
      Toggle::StoreCert => d.ask_cert = !on,
      Toggle::StorePin => d.ask_pin = !on,
      Toggle::Remember => d.remember_sign_in = on,
      Toggle::DisableIpv6 => d.disable_ipv6 = on,
      Toggle::NoDtls => d.no_dtls = on,
      Toggle::Hip => d.hip = on,
      Toggle::AutoExtend => d.auto_extend_session = on,
      Toggle::NoXmlpost => d.no_xmlpost = on,
      Toggle::IgnoreTls => d.ignore_tls_errors = on,
    }
  }

  /// The row a switch turned on reveals (ui-manager 7.3).
  fn reveals(self) -> Option<Reveal> {
    match self {
      Toggle::StoreCert => Some(Reveal::Certificate),
      Toggle::StorePin => Some(Reveal::Pin),
      _ => None,
    }
  }
}

/// The smart-card rows that slide in when the user reveals them (ui-manager 13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Reveal {
  Certificate,
  StorePin,
  Pin,
}

impl Reveal {
  const ALL: [Reveal; 3] = [Reveal::Certificate, Reveal::StorePin, Reveal::Pin];

  /// Its selector is `editor-reveal-<name>`.
  fn name(self) -> &'static str {
    match self {
      Reveal::Certificate => "certificate",
      Reveal::StorePin => "store-pin",
      Reveal::Pin => "pin",
    }
  }
}

const SCROLL_FRAME: Duration = Duration::from_millis(16);

pub(crate) struct Editor {
  store: Entity<Store>,
  texts: HashMap<Text, Entity<FieldState>>,
  /// What each unmasked input last held: the input also reports a change after Enter that edits
  /// nothing. Masked inputs are compared with the draft in place, so no secret is copied here.
  seen: HashMap<Text, String>,
  picks: HashMap<Pick, Entity<DropdownState>>,
  scroll: ScrollHandle,
  /// The offset of a re-created window while its first draws settle the content's height.
  restore: Option<Point<Pixels>>,
  /// The tab the content was last drawn for: another tab starts at its top.
  drawn_tab: Tab,
  /// Rows the user revealed in this window, which slide in, and where each row was drawn.
  animate: HashSet<Reveal>,
  rows: HashMap<Reveal, Rc<Cell<Bounds<Pixels>>>>,
  scrolling: Option<Task<()>>,
  /// Redraws when the unsaved-changes line of M17 runs out.
  unsaved: Option<(Instant, Task<()>)>,
  _subscriptions: Vec<Subscription>,
}

impl Editor {
  fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let store = store::entity(cx);
    if !store.read(cx).ui.editor.session.loaded() {
      actions::load(&store, cx);
    }
    let (tab, scroll_at) = {
      let session = &store.read(cx).ui.editor.session;
      (session.tab, session.scroll)
    };

    let mut subscriptions = vec![cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx))];
    let mut texts = HashMap::new();
    for text in Text::ALL {
      let field = cx.new(|cx| {
        FieldState::new(window, cx, |input| {
          let input = input.masked(text.masked());
          match text.numeric() {
            Some(_) => input.validate(|value, _| form::digits(value)),
            None => input,
          }
        })
      });
      let input = field.read(cx).input().clone();
      subscriptions.push(
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, _, cx| {
          this.on_input(text, input, event, cx);
        }),
      );
      texts.insert(text, field);
    }
    let mut picks = HashMap::new();
    for pick in Pick::ALL {
      let dropdown = cx.new(|cx| DropdownState::new(Vec::new(), None, cx));
      subscriptions.push(cx.subscribe_in(&dropdown, window, move |this, _, event, window, cx| {
        let DropdownEvent::Changed(value) = event;
        this.pick(pick, value, window, cx);
      }));
      picks.insert(pick, dropdown);
    }
    let mut editor = Self {
      store,
      texts,
      seen: HashMap::new(),
      picks,
      scroll: ScrollHandle::new(),
      restore: scroll_at,
      drawn_tab: tab,
      animate: HashSet::new(),
      rows: Reveal::ALL.into_iter().map(|r| (r, Rc::default())).collect(),
      scrolling: None,
      unsaved: None,
      _subscriptions: subscriptions,
    };
    editor.fill(true, window, cx);
    editor
  }

  fn field(&self, text: Text) -> &Entity<FieldState> {
    &self.texts[&text]
  }

  fn dropdown(&self, pick: Pick) -> &Entity<DropdownState> {
    &self.picks[&pick]
  }

  /// Puts what the store holds into the inputs and dropdowns: after a load, Clear, a detection, a
  /// chosen file, a locale switch or another opening.
  fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !self.store.read(cx).ui.editor.session.loaded() {
      actions::load(&self.store, cx);
    }
    self.fill(false, window, cx);
    cx.notify();
  }

  /// Sets every input, or each that does not show the store's value; a secret passes through a
  /// zeroized copy.
  fn fill(&mut self, every: bool, window: &mut Window, cx: &mut Context<Self>) {
    let editor = &self.store.read(cx).ui.editor;
    let changed: Vec<(Text, Zeroizing<String>)> = Text::ALL
      .into_iter()
      .filter(|text| every || !text.shows(self.texts[text].read(cx).input().read(cx), editor))
      .map(|text| (text, Zeroizing::new(text.stored(editor).into_owned())))
      .collect();
    let menus: Vec<(Pick, Vec<Choice>, Option<String>)> = Pick::ALL
      .into_iter()
      .map(|p| (p, p.choices(editor), editor.draft.as_ref().and_then(|d| p.selected(d))))
      .collect();
    let pending = editor.pending.as_ref().map(|(_, at)| *at);
    for (text, value) in changed {
      if !text.masked() {
        self.seen.insert(text, value.as_str().to_owned());
      }
      let input = self.texts[&text].read(cx).input().clone();
      input.update(cx, |input, cx| input.set_value(value.as_str(), window, cx));
    }
    for (pick, choices, selected) in menus {
      self.picks[&pick].update(cx, |dropdown, cx| {
        dropdown.set_choices(choices, cx);
        dropdown.select(selected.as_deref(), cx);
      });
    }
    self.watch_unsaved(pending, cx);
  }

  /// The unsaved-changes line shows for [`DISCARD_WINDOW`] after the request it answers.
  fn watch_unsaved(&mut self, pending: Option<Instant>, cx: &mut Context<Self>) {
    let Some(at) = pending else {
      self.unsaved = None;
      return;
    };
    if self.unsaved.as_ref().is_some_and(|(watched, _)| *watched == at) {
      return;
    }
    let left = (at + DISCARD_WINDOW).saturating_duration_since(Instant::now());
    let task = cx.spawn(async move |this, cx| {
      cx.background_executor().timer(left).await;
      let _ = this.update(cx, |_, cx| cx.notify());
    });
    self.unsaved = Some((at, task));
  }

  fn on_input(&mut self, text: Text, input: &Entity<InputState>, event: &InputEvent, cx: &mut Context<Self>) {
    match event {
      InputEvent::Change => {
        let state = input.read(cx);
        let editor = &self.store.read(cx).ui.editor;
        if editor.draft.is_none() || text.shows(state, editor) {
          return;
        }
        if !text.masked() {
          let value = state.text().to_string();
          if self.seen.get(&text) == Some(&value) {
            return;
          }
          self.seen.insert(text, value);
        }
        let value = typed(state);
        self.store.update(cx, |store, cx| {
          text.write(&mut store.ui.editor, value);
          cx.notify();
        });
      }
      InputEvent::PressEnter { .. } | InputEvent::Blur if text == Text::DnsEntry => actions::add_dns(&self.store, cx),
      _ => {}
    }
  }

  fn update_draft(&self, cx: &mut Context<Self>, f: impl FnOnce(&mut EditorState)) {
    self.store.update(cx, |store, cx| {
      if store.ui.editor.draft.is_some() {
        f(&mut store.ui.editor);
        store.ui.editor.dirty = true;
        cx.notify();
      }
    });
  }

  fn pick(&mut self, pick: Pick, value: &str, window: &mut Window, cx: &mut Context<Self>) {
    let editor = &self.store.read(cx).ui.editor;
    if editor.draft.as_ref().and_then(|d| pick.selected(d)).as_deref() == Some(value) {
      return;
    }
    let value = value.to_owned();
    match pick {
      Pick::Method => {
        let method = AuthMethod::from_code(value.parse().unwrap_or(-1));
        self.update_draft(cx, |editor| {
          if let Some(d) = editor.draft.as_mut() {
            d.set_auth_method(method);
          }
          let session = &mut editor.session;
          if method == AuthMethod::Auto {
            if session.hint == Hint::None {
              session.hint = Hint::Detect;
            }
          } else {
            session.hint = Hint::None;
          }
        });
        if method == AuthMethod::SmartCard {
          actions::ensure_scan(&self.store, cx);
        }
      }
      Pick::Module => {
        self.update_draft(cx, |editor| {
          if let Some(d) = editor.draft.as_mut() {
            d.module_path = value;
            d.cert_id.clear();
            d.cert_manufacturer.clear();
          }
        });
        actions::scan(&self.store, cx);
      }
      Pick::Cert => {
        let mut first = false;
        self.update_draft(cx, |editor| {
          let cert = editor
            .session
            .certs
            .iter()
            .flatten()
            .find(|c| c.uri() == value)
            .cloned();
          if let (Some(d), Some(cert)) = (editor.draft.as_mut(), cert) {
            first = d.cert_id.is_empty();
            form::choose_cert(d, &cert);
          }
        });
        if first {
          self.reveal(Reveal::StorePin, window, cx);
        }
      }
      Pick::Sso => self.update_draft(cx, |editor| {
        if let Some(d) = editor.draft.as_mut() {
          d.auth_view = value;
        }
      }),
      Pick::GatewayMode => self.update_draft(cx, |editor| {
        if let Some(d) = editor.draft.as_mut() {
          d.set_gateway_mode(match value.as_str() {
            "auto" => GatewayModeSetting::Auto,
            "fixed" => GatewayModeSetting::Fixed,
            _ => GatewayModeSetting::Ask,
          });
        }
      }),
      Pick::GatewayIp => self.update_draft(cx, |editor| {
        let preference = GATEWAY_IPS
          .into_iter()
          .find(|(_, v)| *v == value)
          .map_or(IpPreference::Auto, |(p, _)| p);
        if let Some(d) = editor.draft.as_mut() {
          d.set_gateway_ip(preference);
        }
      }),
      Pick::Engine => self.update_draft(cx, |editor| {
        if let Some(d) = editor.draft.as_mut() {
          d.tunnel_engine = value;
        }
      }),
      Pick::Rekey => self.update_draft(cx, |editor| {
        if let Some(d) = editor.draft.as_mut() {
          d.rekey_policy = value;
        }
      }),
      Pick::Os => self.update_draft(cx, |editor| {
        if let Some(d) = editor.draft.as_mut() {
          d.os = value;
        }
      }),
    }
  }

  fn toggle(&mut self, toggle: Toggle, on: bool, window: &mut Window, cx: &mut Context<Self>) {
    self.update_draft(cx, |editor| {
      if let Some(d) = editor.draft.as_mut() {
        toggle.set(d, on);
      }
    });
    if on && let Some(reveal) = toggle.reveals() {
      self.reveal(reveal, window, cx);
    }
  }

  fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
    self.store.update(cx, |store, cx| {
      store.ui.editor.session.tab = tab;
      store.ui.editor.session.scroll = None;
      cx.notify();
    });
  }

  /// Slides `reveal` in and scrolls it into view (M18: the row, not the bottom of the content).
  fn reveal(&mut self, reveal: Reveal, window: &mut Window, cx: &mut Context<Self>) {
    self.restore = None;
    self.animate.insert(reveal);
    let row = self.rows[&reveal].clone();
    let handle = self.scroll.clone();
    let start = handle.offset().y;
    let frames = (T_IDN_SLIDE.as_millis() / SCROLL_FRAME.as_millis()).max(1) as u32;
    self.scrolling = Some(cx.spawn_in(window, async move |this, cx| {
      for frame in 1..=frames {
        cx.background_executor().timer(SCROLL_FRAME).await;
        let t = frame as f32 / frames as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        let (now, view, bottom) = (handle.offset(), handle.bounds(), row.get().bottom());
        let target = if bottom > view.bottom() {
          now.y - (bottom - view.bottom())
        } else {
          now.y
        };
        let y = (start + (target - start) * eased).clamp(-handle.max_offset().y, px(0.));
        handle.set_offset(point(now.x, y));
        if this.update(cx, |_, cx| cx.notify()).is_err() {
          return;
        }
      }
      let _ = this.update(cx, |this, cx| {
        this.animate.remove(&reveal);
        cx.notify();
      });
    }));
    cx.notify();
  }

  /// A tab starts at its top. A re-created window's offset is applied at each draw until the user
  /// moves the content, as the first draws can still change its height (the scrollbar gutter
  /// appears) and clamp it to the end; after that the store keeps the offset for the next window.
  fn follow_scroll(&mut self, cx: &mut Context<Self>) {
    let (tab, kept) = {
      let session = &self.store.read(cx).ui.editor.session;
      (session.tab, session.scroll)
    };
    if tab != self.drawn_tab {
      self.drawn_tab = tab;
      self.restore = None;
      self.scroll.set_offset(point(px(0.), px(0.)));
    }
    let now = self.scroll.offset();
    if let Some(target) = self.restore {
      let end = -self.scroll.max_offset().y;
      if now == target || (target.y < end && now.y == end) {
        self.scroll.set_offset(target);
        return;
      }
      self.restore = None;
    }
    if kept != Some(now) {
      self
        .store
        .update(cx, |store, _| store.ui.editor.session.scroll = Some(now));
    }
  }
}

impl Render for Editor {
  fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    self.follow_scroll(cx);
    let store = self.store.read(cx);
    let frame = panes::Frame::of(
      &store.ui.editor,
      form::takes_engine(&store.app),
      form::takes_proxy(&store.app),
    );
    div()
      .size_full()
      .flex()
      .flex_col()
      .child(self.header(&frame))
      .child(
        div()
          .flex_1()
          .min_h_0()
          .flex()
          .child(self.rail(&frame, cx))
          .child(self.content(&frame, cx)),
      )
      .child(self.footer(&frame, cx))
  }
}
