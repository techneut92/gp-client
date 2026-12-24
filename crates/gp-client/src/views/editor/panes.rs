//! What the editor draws: the header, the rail, the three tabs (ui-manager 18.2) and the footer.

use gp_client_core::identity::{AuthMethod, EngineSetting, Identity, NumericField};
use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, Context, Div, ElementId, InteractiveElement, IntoElement, ParentElement,
  SharedString, StatefulInteractiveElement as _, Styled, WeakEntity, div, relative,
};

use super::session::{Log, Session, Tab};
use super::{Editor, Pick, Reveal, Text, Toggle, actions, form};
use crate::i18n;
use crate::store::{DISCARD_WINDOW, EditorState};
use crate::theme::motion::{T_IDN_SLIDE, idn_slide};
use crate::theme::tokens::*;
use crate::theme::{exact, gradient, px, text_px, usage};
use crate::widgets::button::{Button, Kind};
use crate::widgets::card;
use crate::widgets::confirm::ConfirmButton;
use crate::widgets::dropdown::Dropdown;
use crate::widgets::field::{Field, Look};
use crate::widgets::header::{Header, WindowButton, WindowKind};
use crate::widgets::icons::{self, Icon};
use crate::widgets::rail::{self, Entry, Rail};
use crate::widgets::scroll::ScrollArea;
use crate::widgets::switch::{RowLook, Switch, SwitchRow};
use crate::widgets::wrap;
use crate::windows::{self, Surface};

/// Where "Learn more" under the DNS domains leads (ui-manager 9.1).
const SCOPED_DNS_DOC: &str = "https://github.com/techneut92/gp-client/blob/main/docs/scoped-dns.md#google-chrome-disable-the-built-in-async-dns-resolver";
/// The VPNC script field's placeholder, a path rather than a message.
const VPNC_SCRIPT_PLACEHOLDER: &str = "/usr/libexec/openconnect/vpnc-script";
const PROXY_PLACEHOLDER: &str = "http://host:port";

/// One render's copy of the editor state.
pub(super) struct Frame {
  draft: Identity,
  session: Session,
  /// The backend takes an engine and a rekey policy.
  engine: bool,
  /// The backend takes a proxy, or the identity has one.
  proxy: bool,
  editing: bool,
  /// The line of M17 is up.
  pub(super) unsaved: bool,
}

impl Frame {
  pub(super) fn of(editor: &EditorState, engine: bool, proxy: bool) -> Self {
    let draft = editor.draft.clone().unwrap_or_else(|| Identity {
      name: editor.identity.clone().unwrap_or_default(),
      ..form::blank(None)
    });
    Self {
      proxy: proxy || editor.session.had_proxy || draft.has_proxy(),
      draft,
      session: editor.session.clone(),
      engine,
      editing: editor.identity.is_some(),
      unsaved: editor
        .pending
        .as_ref()
        .is_some_and(|(_, at)| at.elapsed() < DISCARD_WINDOW),
    }
  }

  pub(super) fn tab(&self) -> Tab {
    self.session.tab
  }

  fn method(&self) -> AuthMethod {
    self.draft.auth_method()
  }
}

fn label(text: impl Into<SharedString>) -> Div {
  card::label(text)
}

/// A label with the secret suffix `manager_stored_encrypted` (ui-manager 4.1).
fn secret_label(text: &str) -> Div {
  div()
    .debug_selector(|| "secret-label".into())
    .flex()
    .flex_wrap()
    .gap_x(px(3.))
    .mb(px(8.))
    .text_size(text_px(11.))
    .font_weight(W600)
    .text_color(usage::BODY_FAINT.text)
    .child(text.to_uppercase())
    .child(
      div()
        .debug_selector(|| "secret-note".into())
        .font_weight(W500)
        .text_color(usage::BODY_HINT.text)
        .child(i18n::manager_stored_encrypted()),
    )
}

/// `.cert-detail`: the hint line and the DNS hint, which wrap.
fn line() -> Div {
  div()
    .mt(px(9.))
    .pl(px(2.))
    .text_size(text_px(11.5))
    .text_color(usage::BODY_FAINT.text)
}

/// `.cert-detail` with parts side by side: the certificate's slot and expiry, the DNS warning.
fn detail() -> Div {
  line().flex().items_center().gap(px(8.))
}

fn error(text: impl Into<SharedString>) -> Div {
  div()
    .mt(px(7.))
    .pl(px(2.))
    .text_size(text_px(11.5))
    .text_color(usage::BODY_ERROR.text)
    .child(text.into())
}

/// A field with a button 8 px to its right.
fn with_button(field: impl IntoElement, button: impl IntoElement) -> Div {
  div()
    .flex()
    .gap(px(8.))
    .child(div().flex_1().min_w_0().child(field))
    .child(button)
}

fn grid(gap: f32, columns: Vec<Div>) -> Div {
  div()
    .flex()
    .gap(px(gap))
    .children(columns.into_iter().map(|column| column.flex_1().min_w_0()))
}

fn switch(this: &WeakEntity<Editor>, id: &'static str, toggle: Toggle, on: bool, label: &'static str) -> Switch {
  let this = this.clone();
  Switch::new(id, on, label).on_toggle(move |on, window, cx| {
    let _ = this.update(cx, |editor, cx| editor.toggle(toggle, on, window, cx));
  })
}

fn row(
  this: &WeakEntity<Editor>,
  id: &'static str,
  toggle: Toggle,
  draft: &Identity,
  title: &'static str,
) -> SwitchRow {
  SwitchRow::new(switch(this, id, toggle, toggle.get(draft), title), title)
}

/// The SSO note (ui-manager 7.6) with the text of 1.18.
fn sso_note() -> Div {
  div()
    .debug_selector(|| "editor-sso-note".into())
    .flex()
    .gap(px(12.))
    .p(px(14.))
    .rounded(px(13.))
    .bg(ACCENT_A07)
    .border_1()
    .border_color(hexa(0x54a8ff, 0.18))
    .child(
      div()
        .mt(px(1.))
        .child(icons::icon(Icon::AuthSaml, 20., 1.8, usage::BODY_ACCENT_ICON.text)),
    )
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .text_size(text_px(13.))
            .font_weight(W600)
            .text_color(usage::NOTE_HEAD.text)
            .child(i18n::manager_sso_title()),
        )
        .child(
          div()
            .mt(px(3.))
            .text_size(text_px(12.))
            .line_height(relative(1.5))
            .text_color(usage::NOTE_TEXT.text)
            .child(i18n::manager_sso_note()),
        ),
    )
}

impl Editor {
  fn input(&self, text: Text, placeholder: impl Into<SharedString>) -> Field {
    Field::new(self.field(text), placeholder, HINT)
  }

  fn menu(&self, id: &'static str, pick: Pick) -> Dropdown {
    Dropdown::new(id, self.dropdown(pick), i18n::common_select())
  }

  /// A row the user may reveal: it slides in when they did (ui-manager 13), and reports where it was
  /// drawn for the scroll that follows it.
  fn revealed(&self, reveal: Reveal, content: Div) -> AnyElement {
    use gpui_kit::base::ElementExt as _;
    let at = self.rows[&reveal].clone();
    let content = content
      .debug_selector(move || format!("editor-reveal-{}", reveal.name()))
      .on_prepaint(move |bounds, _, _| at.set(bounds));
    if !self.animate.contains(&reveal) {
      return content.into_any_element();
    }
    content
      .overflow_hidden()
      .with_animation(
        ElementId::Name(format!("editor-reveal-{}", reveal.name()).into()),
        Animation::new(T_IDN_SLIDE).with_easing(idn_slide()),
        |row, t| row.opacity(t).max_h(px(400. * t)).relative().top(px(-8. * (1. - t))),
      )
      .into_any_element()
  }

  pub(super) fn header(&self, frame: &Frame) -> impl IntoElement {
    let sub = if frame.editing {
      i18n::editor_editing()
    } else {
      i18n::editor_creating()
    };
    let avatar = div()
      .flex_none()
      .size(px(30.))
      .rounded(px(9.))
      .bg(gradient::accent())
      .flex()
      .items_center()
      .justify_center()
      .text_size(text_px(13.))
      .font_weight(W700)
      .text_color(usage::ON_ACCENT_BUTTON.text)
      .child(form::avatar(&frame.draft));
    let titles = div()
      .min_w_0()
      .when(!COMPACT, |this| this.pt(px(2.)))
      // The texts of the compact design are larger in proportion: lower lines leave space around them.
      .when(COMPACT, |this| this.line_height(relative(LINE_HEIGHT_CONTROL)))
      .flex()
      .flex_col()
      .child(
        div()
          .debug_selector(|| "editor-title".into())
          .truncate()
          .text_size(text_px(14.5))
          .font_weight(W650)
          .text_color(usage::BRAND.text)
          .child(form::title(&frame.draft, frame.editing)),
      )
      .child(
        div()
          .debug_selector(|| "editor-sub".into())
          .mt(if COMPACT { exact(3.) } else { px(1.) })
          .truncate()
          .text_size(text_px(11.))
          .text_color(usage::BODY_FAINT.text)
          .child(sub),
      );
    Header::new()
      .left(
        div()
          .flex_1()
          .min_w_0()
          .flex()
          .items_center()
          .gap(px(10.))
          .child(avatar)
          .child(titles),
      )
      .child(
        WindowButton::new("editor-close", Icon::Close, 13., 2.2, i18n::common_close())
          .kind(WindowKind::Close)
          .on_click(|window, cx| windows::close(Surface::Editor, window, cx)),
      )
  }

  pub(super) fn rail(&self, frame: &Frame, cx: &mut Context<Self>) -> impl IntoElement {
    let this = cx.entity().downgrade();
    let entries = [
      (Tab::Details, i18n::editor_details(), Icon::Person),
      (Tab::Auth, i18n::settings_nav_auth(), Icon::Lock),
      (Tab::Connection, i18n::settings_nav_connection(), Icon::Wifi),
    ]
    .into_iter()
    .map(|(tab, label, icon)| Entry::Tab(rail::Tab::new(tab.value(), label, icon)))
    .collect();
    Rail::new("editor-rail", entries, frame.tab().value(), move |value, _, cx| {
      if let Some(tab) = Tab::from_value(value) {
        let _ = this.update(cx, |editor, cx| editor.select_tab(tab, cx));
      }
    })
  }

  pub(super) fn content(&self, frame: &Frame, cx: &mut Context<Self>) -> impl IntoElement {
    let this = cx.entity().downgrade();
    let pane = match frame.tab() {
      Tab::Details => self.details(frame, &this),
      Tab::Auth => self.auth(frame, &this),
      Tab::Connection => self.connection(frame, &this),
    };
    div().flex_1().min_w_0().h_full().child(
      ScrollArea::new("editor-content", &self.scroll).child(
        div()
          .debug_selector(|| "editor-pane".into())
          .pt(px(20.))
          .px(px(22.))
          .pb(px(28.))
          .child(pane),
      ),
    )
  }

  pub(super) fn footer(&self, frame: &Frame, cx: &mut Context<Self>) -> impl IntoElement {
    let invalid = form::invalid(&frame.draft, frame.session.scripts.as_deref(), frame.engine);
    let (log, color): (Option<SharedString>, _) = if frame.unsaved {
      (Some(i18n::manager_unsaved_switch().into()), usage::FOOTER_LOG.text)
    } else {
      let log = frame.session.log.as_ref().map(Log::text);
      (
        log.or_else(|| invalid.clone().map(SharedString::from)),
        usage::FOOTER_ERROR.text,
      )
    };
    let busy = frame.session.busy;
    let store = self.store.clone();
    let left: AnyElement = if frame.editing {
      let store = store.clone();
      ConfirmButton::new(
        "editor-delete",
        Kind::OutlineDanger,
        i18n::manager_delete(),
        i18n::manager_confirm_delete(),
        move |_, cx| actions::delete(&store, cx),
      )
      .disabled(busy)
      .into_any_element()
    } else {
      let store = store.clone();
      let this = cx.entity().downgrade();
      Button::new("editor-clear", Kind::OutlineDanger)
        .label(i18n::manager_clear())
        .disabled(busy)
        .on_click(move |_, cx| {
          actions::clear(&store, cx);
          let _ = this.update(cx, |editor, cx| editor.select_tab(Tab::Details, cx));
        })
        .into_any_element()
    };
    div()
      .flex_none()
      .flex()
      .items_center()
      .px(px(18.))
      .py(px(12.))
      .border_t_1()
      .border_color(LINE2)
      .child(
        div()
          .debug_selector(|| "editor-log".into())
          .flex_1()
          .min_w_0()
          .min_h(px(15.))
          .text_size(text_px(11.5))
          .text_color(color)
          .children(log),
      )
      .child(div().ml(px(10.)).child(left))
      .child(
        div().ml(px(10.)).child(
          Button::new("editor-save", Kind::Action)
            .auto()
            .pad(22., 11.)
            .label(i18n::manager_save_identity())
            .busy(busy)
            .disabled(invalid.is_some())
            .on_click(move |_, cx| actions::save(&store, cx)),
        ),
      )
  }

  fn details(&self, frame: &Frame, this: &WeakEntity<Self>) -> Div {
    card::section(i18n::editor_details(), Some(i18n::editor_details_desc().into()))
      .child(label(i18n::manager_name()))
      .child(self.input(Text::Name, i18n::manager_name_placeholder()))
      .when(frame.session.duplicate_name, |pane| {
        pane.child(error(i18n::manager_err_duplicate_name()).debug_selector(|| "editor-duplicate-name".into()))
      })
      .child(label(i18n::manager_portal()).mt(px(14.)))
      .child(
        self
          .input(Text::Portal, i18n::manager_portal_placeholder())
          .leading(Icon::GlobePortal),
      )
      .child(
        row(
          this,
          "editor-as-gateway",
          Toggle::AsGateway,
          &frame.draft,
          i18n::manager_as_gateway(),
        )
        .desc(i18n::manager_as_gateway_sub())
        .look(RowLook::Row),
      )
  }

  fn auth(&self, frame: &Frame, this: &WeakEntity<Self>) -> Div {
    let store = self.store.clone();
    let detect = Button::new("editor-detect", Kind::Detect)
      .icon(Icon::AuthAuto, 14., 1.9)
      .label(i18n::manager_detect())
      .tooltip(i18n::manager_detect_tooltip())
      .busy(frame.session.probing)
      .on_click(move |_, cx| actions::detect(&store, cx));
    let method = match frame.method() {
      AuthMethod::Auto => None,
      AuthMethod::SmartCard => Some(self.smart_card(frame, this)),
      AuthMethod::CertFile => Some(self.cert_file(frame)),
      AuthMethod::Saml => Some(sso_note()),
      AuthMethod::Password => Some(self.password()),
    };
    let forget = frame.editing && form::sign_in_saved(&frame.draft);
    let store = self.store.clone();
    card::section(i18n::settings_nav_auth(), Some(i18n::editor_auth_desc().into()))
      .child(label(i18n::manager_authentication()))
      .child(with_button(self.menu("editor-method", Pick::Method), detect))
      .child(
        line()
          .debug_selector(|| "editor-hint".into())
          .children(frame.session.hint.text()),
      )
      .children(method.map(|block| block.mt(px(16.))))
      .when(!frame.draft.as_gateway, |pane| {
        pane
          .child(
            row(
              this,
              "editor-remember",
              Toggle::Remember,
              &frame.draft,
              i18n::manager_remember_sign_in(),
            )
            .desc(i18n::manager_remember_sign_in_sub())
            .look(RowLook::Row),
          )
          .when(forget, |pane| {
            pane.child(
              div().mt(px(6.)).ml(px(-8.)).flex().child(
                Button::new("editor-forget", Kind::Link)
                  .label(i18n::manager_forget_sign_in())
                  .disabled(frame.session.busy)
                  .on_click(move |_, cx| actions::forget(&store, cx)),
              ),
            )
          })
      })
      .child(
        div()
          .mt(px(18.))
          .pt(px(15.))
          .border_t_1()
          .border_color(LINE2)
          .child(label(i18n::settings_sso_method()))
          .child(self.menu("editor-sso", Pick::Sso))
          .child(card::help(i18n::settings_sso_help())),
      )
  }

  fn smart_card(&self, frame: &Frame, this: &WeakEntity<Self>) -> Div {
    let draft = &frame.draft;
    let store_cert = form::store_cert(draft);
    let has_cert = !draft.cert_id.is_empty();
    let store = self.store.clone();
    let rescan = Button::new("editor-rescan", Kind::Icon)
      .icon(Icon::Refresh, 15., 1.8)
      .tooltip(i18n::manager_rescan_tooltip())
      .busy(frame.session.scanning)
      .on_click(move |_, cx| actions::scan(&store, cx));
    let certificate = div()
      .mt(px(16.))
      .child(label(i18n::manager_smartcard_cert()))
      .child(with_button(
        Dropdown::new("editor-cert", self.dropdown(Pick::Cert), i18n::manager_no_certs()),
        rescan,
      ))
      .when(has_cert, |block| block.child(self.cert_detail(frame)))
      .when(
        cfg!(windows) && !has_cert && frame.session.certs.as_ref().is_some_and(Vec::is_empty),
        |block| {
          block.child(card::help(i18n::manager_no_certs_help_windows()).debug_selector(|| "editor-no-certs".into()))
        },
      );
    div()
      .when(!cfg!(windows), |block| {
        block
          .child(label(i18n::manager_module()))
          .child(self.menu("editor-module", Pick::Module))
      })
      .child(
        div().when(!cfg!(windows), |row| row.mt(px(16.))).child(
          row(
            this,
            "editor-store-cert",
            Toggle::StoreCert,
            draft,
            i18n::manager_store_cert(),
          )
          .desc(i18n::manager_store_cert_sub())
          .look(RowLook::Card),
        ),
      )
      .when(store_cert, |block| {
        block.child(self.revealed(Reveal::Certificate, certificate))
      })
      .when(store_cert && has_cert, |block| {
        block.child(
          self.revealed(
            Reveal::StorePin,
            div().mt(px(12.)).child(
              row(
                this,
                "editor-store-pin",
                Toggle::StorePin,
                draft,
                i18n::manager_store_pin(),
              )
              .desc(i18n::manager_store_pin_sub())
              .look(RowLook::Card),
            ),
          ),
        )
      })
      .when(store_cert && has_cert && form::store_pin(draft), |block| {
        block.child(
          self.revealed(
            Reveal::Pin,
            div()
              .child(secret_label(i18n::manager_pin()).mt(px(16.)))
              .child(self.input(Text::Pin, i18n::manager_pin_placeholder())),
          ),
        )
      })
  }

  /// The selected certificate's origin and expiry, or that the scan does not show it (M1, M15). On Windows its issuer is
  /// on a line of its own, since that name can be long.
  fn cert_detail(&self, frame: &Frame) -> Div {
    let line = detail().debug_selector(|| "editor-cert-detail".into());
    let uri = frame.draft.cert_uri();
    let cert = frame.session.certs.iter().flatten().find(|c| Some(c.uri()) == uri);
    let Some(cert) = cert else {
      if cfg!(windows) && frame.session.certs.is_none() {
        return line.child(i18n::main_reading_token());
      }
      return line.child(form::missing_cert_sub(&frame.draft));
    };
    let color = match form::expiry(&cert.expiry, form::today()) {
      form::Expiry::Soon => Some(usage::BODY_WARN.text),
      form::Expiry::Expired => Some(usage::BODY_ERROR.text),
      form::Expiry::Valid | form::Expiry::Unknown => None,
    };
    let origin = form::cert_origin(cert);
    let alone = cfg!(windows) && origin.is_empty();
    let about = line
      .when(!alone, |line| line.child(origin))
      .when(!cert.expiry.is_empty(), |line| {
        line
          .when(!alone, |line| {
            line.child(div().text_color(usage::BODY_SEPARATOR.text).child("\u{b7}"))
          })
          .child(
            div()
              .when_some(color, |exp, color| exp.text_color(color).font_weight(W600))
              .child(i18n::manager_expires(&cert.expiry)),
          )
      });
    div()
      .child(about)
      .children(form::cert_issuer(cert).map(|issuer| self::line().mt(px(3.)).child(issuer)))
  }

  fn cert_file(&self, frame: &Frame) -> Div {
    let browse = |id: &'static str, text: Text| {
      let store = self.store.clone();
      Button::new(id, Kind::Soft)
        .label(i18n::manager_browse())
        .disabled(frame.session.busy)
        .on_click(move |window, cx| actions::browse(&store, text, window, cx))
    };
    div()
      .child(label(i18n::manager_certfile_label()))
      .child(with_button(
        self
          .input(Text::CertFile, i18n::manager_certfile_placeholder())
          .look(Look::Mono),
        browse("editor-browse-cert", Text::CertFile),
      ))
      .child(label(i18n::manager_keyfile_label()).mt(px(14.)))
      .child(with_button(
        self
          .input(Text::KeyFile, i18n::manager_keyfile_placeholder())
          .look(Look::Mono),
        browse("editor-browse-key", Text::KeyFile),
      ))
      .child(secret_label(i18n::manager_key_passphrase()).mt(px(14.)))
      .child(self.input(Text::KeyPassword, ""))
  }

  fn password(&self) -> Div {
    div()
      .child(label(i18n::manager_username()))
      .child(self.input(Text::Username, i18n::manager_username_placeholder()))
      .child(secret_label(i18n::manager_password()).mt(px(14.)))
      .child(self.input(Text::Password, ""))
  }

  /// The tunnel engine with, beside it, the rekey policy that only the native engine uses. Windows has only
  /// the native engine, so there is nothing to choose.
  fn engine(&self, draft: &Identity) -> Div {
    let minutes = NumericField::RekeyMinutes;
    let openconnect = draft.tunnel_engine() == EngineSetting::Openconnect;
    let rekey = div()
      .child(label(i18n::settings_rekey()))
      .child(self.menu("editor-rekey", Pick::Rekey).disabled(openconnect))
      .when(openconnect, |column| {
        column.child(
          line()
            .debug_selector(|| "editor-rekey-native".into())
            .child(i18n::settings_rekey_native()),
        )
      })
      .when(draft.uses_rekey_minutes(), |column| {
        column
          .child(label(i18n::settings_lbl_rekey_minutes()).mt(px(14.)))
          .child(self.input(Text::RekeyMinutes, ""))
          .when(!minutes.accepts(draft.rekey_minutes), |column| {
            column.child(error(form::numeric_rule(minutes)).debug_selector(|| "editor-rekey-error".into()))
          })
      });
    if cfg!(windows) {
      return rekey;
    }
    grid(
      12.,
      vec![
        div()
          .child(label(i18n::settings_engine()))
          .child(self.menu("editor-engine", Pick::Engine))
          .when(openconnect, |column| {
            column.child(
              line()
                .debug_selector(|| "editor-engine-deprecated".into())
                .child(i18n::settings_engine_deprecated()),
            )
          }),
        rekey,
      ],
    )
  }

  /// The proxy and, once it is filled in, its login. Each error shows under the value it is about.
  fn proxy(&self, frame: &Frame) -> Div {
    let draft = &frame.draft;
    let errors = form::proxy_errors(draft, frame.engine);
    let line =
      |found: Option<&'static str>| found.map(|found| error(found).debug_selector(|| "editor-proxy-error".into()));
    let field = |text: Text, placeholder: &'static str, name: &'static str| {
      div()
        .debug_selector(move || name.into())
        .child(self.input(text, placeholder))
    };
    div()
      .child(label(i18n::settings_lbl_proxy()))
      .child(field(Text::Proxy, PROXY_PLACEHOLDER, "editor-proxy"))
      .children(line(errors.address))
      .when(draft.has_proxy(), |proxy| {
        proxy
          .child(label(i18n::manager_username()).mt(px(14.)))
          .child(field(
            Text::ProxyUsername,
            i18n::manager_username_placeholder(),
            "editor-proxy-username",
          ))
          .child(secret_label(i18n::manager_password()).mt(px(14.)))
          .child(field(Text::ProxyPassword, "", "editor-proxy-password"))
          .children(line(errors.login))
      })
  }

  fn connection(&self, frame: &Frame, this: &WeakEntity<Self>) -> Div {
    let draft = &frame.draft;
    let numbers = [
      (Text::Mtu, i18n::settings_lbl_mtu(), "editor-mtu"),
      (Text::Reconnect, i18n::settings_lbl_reconnect(), "editor-reconnect"),
      (Text::Dpd, i18n::settings_lbl_force_dpd(), "editor-dpd"),
    ]
    .into_iter()
    .map(|(text, name, id)| {
      let field = div().debug_selector(move || id.into()).child(self.input(text, ""));
      div().child(label(name)).child(field)
    })
    .collect();
    // On Windows an identity reports this Windows, whatever it holds.
    let reported = (!cfg!(windows)).then(|| {
      let os = div()
        .child(label(i18n::settings_lbl_os()))
        .child(self.menu("editor-os", Pick::Os));
      let os_version = div()
        .debug_selector(|| "editor-os-version".into())
        .child(label(i18n::settings_lbl_os_version()))
        .child(self.input(Text::OsVersion, i18n::settings_ph_auto()));
      grid(12., vec![os, os_version]).mt(px(14.))
    });
    let script_error = form::script_error(draft.script(), frame.session.scripts.as_deref());
    let toggles = [
      (
        "editor-disable-ipv6",
        Toggle::DisableIpv6,
        i18n::settings_disable_ipv6(),
        i18n::settings_disable_ipv6_desc(),
      ),
      (
        "editor-no-dtls",
        Toggle::NoDtls,
        i18n::settings_no_dtls(),
        i18n::settings_no_dtls_desc(),
      ),
      (
        "editor-hip",
        Toggle::Hip,
        i18n::settings_hip(),
        i18n::settings_hip_desc(),
      ),
      (
        "editor-auto-extend",
        Toggle::AutoExtend,
        i18n::settings_auto_extend(),
        i18n::settings_auto_extend_desc(),
      ),
      (
        "editor-no-xmlpost",
        Toggle::NoXmlpost,
        i18n::settings_no_xmlpost(),
        i18n::settings_no_xmlpost_desc(),
      ),
      (
        "editor-ignore-tls",
        Toggle::IgnoreTls,
        i18n::settings_ignore_tls(),
        i18n::settings_ignore_tls_desc(),
      ),
    ];
    card::section(i18n::settings_nav_connection(), Some(i18n::settings_conn_desc().into()))
      .child(label(i18n::settings_gateway_mode()))
      .child(self.menu("editor-gateway-mode", Pick::GatewayMode))
      .child(label(i18n::settings_gateway_ip()).mt(px(14.)))
      .child(self.menu("editor-gateway-ip", Pick::GatewayIp))
      .when(frame.engine, |tab| tab.child(self.engine(draft).mt(px(14.))))
      .when(frame.proxy, |tab| tab.child(self.proxy(frame).mt(px(14.))))
      .children(reported)
      .child(label(i18n::settings_lbl_user_agent()).mt(px(14.)))
      .child(self.input(Text::UserAgent, ""))
      .child(label(i18n::settings_lbl_client_version()).mt(px(14.)))
      .child(self.input(Text::ClientVersion, i18n::settings_ph_default()))
      // A label that takes two lines leaves its field beside the others.
      .child(grid(10., numbers).items_end().mt(px(16.)))
      .children(
        form::numeric_errors(draft, false)
          .into_iter()
          .map(|text| error(text).debug_selector(|| "editor-numeric-error".into())),
      )
      .when(!cfg!(windows), |tab| {
        tab
          .child(
            label(i18n::settings_lbl_vpnc_script())
              .mt(px(16.))
              .debug_selector(|| "editor-script".into()),
          )
          .child(self.input(Text::VpncScript, VPNC_SCRIPT_PLACEHOLDER))
          .children(script_error.map(|text| error(text).debug_selector(|| "editor-script-error".into())))
      })
      .child(label(i18n::settings_lbl_local_hostname()).mt(px(14.)))
      .child(self.input(Text::LocalHostname, i18n::settings_ph_auto()))
      .child(
        div().mt(px(36.)).pt(px(6.)).border_t_1().border_color(LINE2).children(
          toggles
            .into_iter()
            .map(|(id, toggle, title, desc)| row(this, id, toggle, draft, title).desc(desc)),
        ),
      )
      .child(self.dns(frame))
  }

  fn dns(&self, frame: &Frame) -> Div {
    let domains = &frame.draft.dns_domains;
    let rejected = &frame.session.dns_rejected;
    let store = self.store.clone();
    let chips = domains.iter().enumerate().map(|(i, domain)| {
      let store = store.clone();
      let remove = domain.clone();
      card::chip(domain.clone()).flex().items_center().gap(px(6.)).child(
        BaseButton::new(("editor-dns-remove", i))
          .accessibility_label(i18n::manager_dns_remove(domain))
          .debug_selector(move || format!("editor-dns-remove-{i}"))
          .ml(px(2.))
          .text_size(text_px(13.))
          .line_height(relative(1.))
          .cursor_pointer()
          .child("\u{d7}")
          .on_click(move |_, _, cx| actions::remove_dns(&store, &remove, cx)),
      )
    });
    let add = {
      let store = self.store.clone();
      Button::new("editor-dns-add", Kind::Soft)
        .label(i18n::manager_dns_add())
        .on_click(move |_, cx| actions::add_dns(&store, cx))
    };
    let hint = if domains.is_empty() {
      i18n::manager_dns_all_hint()
    } else {
      i18n::manager_dns_scoped_hint()
    };
    div()
      .mt(px(16.))
      .child(label(i18n::manager_dns_domains()))
      .child(with_button(
        self
          .input(Text::DnsEntry, i18n::manager_dns_domains_placeholder())
          .look(Look::Mono),
        add,
      ))
      .when(!rejected.is_empty(), |dns| {
        dns.child(error(i18n::manager_dns_invalid(rejected.join(", "))).debug_selector(|| "editor-dns-error".into()))
      })
      .when(!domains.is_empty(), |dns| {
        dns.child(
          div()
            .debug_selector(|| "editor-dns-chips".into())
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .mt(px(9.))
            .children(chips),
        )
      })
      .child(line().child(hint))
      .children((!cfg!(windows)).then(chrome_advice))
  }
}

/// How Chrome looks up names beside a VPN on Linux (ui-manager 9.1): what it gets wrong there is its use of
/// systemd-resolved.
fn chrome_advice() -> Div {
  detail()
    .debug_selector(|| "editor-dns-chrome".into())
    .mt(px(7.))
    .items_center()
    .text_color(usage::DNS_WARNING.text)
    .child(icons::icon(Icon::Warning, 13., 1.9, usage::DNS_WARNING.text).mr(px(5.)))
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(wrap::keep_urls_whole(i18n::manager_dns_chrome_warn())),
    )
    .child(
      div()
        .id("editor-dns-learn")
        .flex_none()
        .text_color(usage::DNS_WARNING_LINK.text)
        .underline()
        .cursor_pointer()
        .hover(|style| style.text_color(usage::DNS_WARNING_LINK_HOVER.text))
        .child(i18n::manager_dns_chrome_learn())
        .on_click(|_, _, cx| crate::platform::open_url(SCOPED_DNS_DOC, cx)),
    )
}
