//! The challenge cards under the compact hero while connecting (ui-main 7.6 to 7.9, 1.18, 5.1): the
//! smart-card PIN, the MFA response, the gateway picker, the gateway sign-in, the browser wait and, on Windows, the
//! network adapters of other programs.

use gp_client_core::CertInfo;
use gp_client_core::protocol::Gateway;
use gp_client_core::session::ChallengeAnswer;
use gp_client_core::session::snapshot::{
  Challenge, ConnSnapshot, GatewayRow as Row, GatewaySignInPrompt, HandlerStatus, Latency, OtherAdapter,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div, relative,
};

use super::{MainView, PinError, Secret};
use crate::i18n;
use crate::store::{self, GatewayChoice};
use crate::theme::tokens::{PLACEHOLDER_UA, WARN_TEXT};
use crate::theme::{px, text_px};
use crate::views::editor::form;
use crate::widgets::Mark as _;
use crate::widgets::button::{Button, Kind};
use crate::widgets::card;
use crate::widgets::challenge::{self, ChallengeCard, GatewayList, GatewayRow, Link, Ping};
use crate::widgets::dropdown::{Choice, Dropdown, Look};
use crate::widgets::field::{Field, Look as FieldLook};
use crate::widgets::icons::Icon;
use crate::widgets::switch::CheckRow;

/// The "Automatic" row's value: no gateway address is empty.
const AUTOMATIC: &str = "";

impl MainView {
  pub(super) fn challenge(&mut self, conn: &ConnSnapshot, cx: &mut Context<Self>) -> Option<AnyElement> {
    let card = match conn.challenge.as_ref()? {
      Challenge::Pin {
        card,
        module,
        certs,
        preselect,
        missing,
      } => self.pin_card(card, module, certs, preselect.as_deref(), *missing, cx),
      Challenge::Mfa { message, .. } => self.mfa_card(message, cx),
      Challenge::Gateway {
        prompt_id,
        preferred,
        gateways,
      } => self.gateway_card(conn, *prompt_id, preferred, gateways, cx),
      Challenge::GatewaySignIn { gateway, prompt, .. } => self.sign_in_card(gateway, prompt, cx),
      Challenge::BrowserWait { paste_error, handler } => self.browser_card(*paste_error, handler, cx),
      Challenge::OtherAdapters { adapters } => self.adapters_card(adapters, cx),
    };
    Some(card)
  }

  /// The certificate the PIN answer carries: the user's pick, else the prompt's, else the first.
  fn chosen_cert(&self, certs: &[CertInfo], preselect: Option<&str>, cx: &Context<Self>) -> Option<String> {
    let picked = self.store.read(cx).ui.prompt.certificate.clone();
    let listed = |uri: &str| certs.iter().any(|c| c.uri() == uri);
    picked
      .filter(|uri| listed(uri))
      .or_else(|| preselect.filter(|uri| listed(uri)).map(str::to_owned))
      .or_else(|| certs.first().map(CertInfo::uri))
  }

  fn pin_card(
    &mut self,
    card: &str,
    module: &str,
    certs: &[CertInfo],
    preselect: Option<&str>,
    missing: bool,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let choices: Vec<Choice> = certs
      .iter()
      .map(|c| {
        Choice::new(c.uri(), cert_label(c))
          .sub(cert_sub(c))
          .icon(Icon::SmartCard)
      })
      .collect();
    let chosen = self.chosen_cert(certs, preselect, cx);
    self.certificate.update(cx, |state, cx| {
      if state.choices() != choices.as_slice() {
        state.set_choices(choices, cx);
      }
      if state.selected_value().as_deref() != chosen.as_deref() {
        state.select(chosen.as_deref(), cx);
      }
    });
    let sub = if cfg!(windows) && certs.is_empty() {
      i18n::pin_no_certs_windows().to_owned()
    } else if missing {
      i18n::manager_cert_missing_windows().to_owned()
    } else if card.is_empty() {
      i18n::pin_prompt_default().to_owned()
    } else {
      i18n::pin_prompt_device(card)
    };
    let placeholder = match (certs.is_empty(), card.is_empty()) {
      (true, false) => i18n::pin_card_named(card),
      _ => i18n::pin_card_generic().to_owned(),
    };
    let module = module.rsplit('/').next().unwrap_or_default();
    let module = if cfg!(windows) {
      i18n::manager_no_certs()
    } else if module.is_empty() {
      i18n::pin_card_token()
    } else {
      module
    };
    let empty = self.store.read(cx).ui.typed.pin.is_empty();
    let error = self.local.pin_error.map(|e| match e {
      PinError::PickCert => i18n::pin_pick_cert(),
      PinError::Enter => i18n::pin_enter(),
    });
    let submit = self.act(cx, Self::submit_pin);
    ChallengeCard::new("chal-pin", Icon::SmartCard, i18n::pin_title())
      .sub(sub)
      .child(
        div().mt(px(14.)).child(
          Dropdown::new("pin-cert", &self.certificate, placeholder)
            .look(Look::Certificate)
            .placeholder_sub(module.to_owned()),
        ),
      )
      .child(
        div().id("pin-field").mark("pin-field").mt(px(16.)).child(
          Field::new(self.field(Secret::Pin), i18n::pin_placeholder(), PLACEHOLDER_UA).look(FieldLook::Challenge),
        ),
      )
      .children(error.map(challenge::error))
      .child(challenge::hint(i18n::pin_hint()))
      .child(
        div().mt(px(16.)).child(
          Button::new("pin-unlock", Kind::Challenge)
            .label(i18n::pin_unlock())
            .disabled(empty || unchosen(certs, chosen.as_deref()))
            .on_click(move |window, cx| submit(window, cx)),
        ),
      )
      .into_any_element()
  }

  pub(super) fn submit_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(Challenge::Pin { certs, preselect, .. }) = self.store.read(cx).conn.challenge.clone() else {
      return;
    };
    let chosen = self.chosen_cert(&certs, preselect.as_deref(), cx);
    let pin = self.secret(Secret::Pin, cx);
    if unchosen(&certs, chosen.as_deref()) {
      self.local.pin_error = Some(PinError::PickCert);
    } else if pin.is_empty() {
      self.local.pin_error = Some(PinError::Enter);
    } else {
      self.local.pin_error = None;
      store::core(cx).answer(ChallengeAnswer::Pin {
        pin,
        cert_uri: chosen.unwrap_or_default(),
      });
      self.clear(Secret::Pin, window, cx);
    }
    cx.notify();
  }

  /// The free-text MFA card (5.1). The gateway's message wraps: it tells what to type.
  fn mfa_card(&mut self, message: &str, cx: &mut Context<Self>) -> AnyElement {
    let prompt = if message.trim().is_empty() {
      i18n::mfa_prompt_default().to_owned()
    } else {
      message.trim().to_owned()
    };
    let busy = self.store.read(cx).ui.prompt.answered;
    let submit = self.act(cx, Self::submit_mfa);
    let cancel = self.act(cx, |_, _, cx| store::core(cx).answer(ChallengeAnswer::Cancel));
    ChallengeCard::new("chal-mfa", Icon::MfaLock, i18n::mfa_title())
      .sub(prompt)
      .wrap_sub()
      .child(
        div().id("mfa-field").mark("mfa-field").mt(px(18.)).child(
          Field::new(
            self.field(Secret::Mfa),
            i18n::mfa_response_placeholder(),
            PLACEHOLDER_UA,
          )
          .look(FieldLook::Mfa),
        ),
      )
      .child(
        div().mt(px(16.)).child(
          Button::new("mfa-verify", Kind::Challenge)
            .label(i18n::mfa_verify())
            .busy(busy)
            .on_click(move |window, cx| submit(window, cx)),
        ),
      )
      .child(challenge::links(vec![
        Link::new("mfa-cancel", i18n::common_cancel())
          .on_click(move |window, cx| cancel(window, cx))
          .into_any_element(),
      ]))
      .into_any_element()
  }

  /// Answers the prompt once: the store drops `answered` when the next prompt comes (5.1).
  pub(super) fn submit_mfa(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let current = self.store.read(cx);
    let Some(Challenge::Mfa { prompt_id, .. }) = current.conn.challenge else {
      return;
    };
    if current.ui.prompt.answered {
      return;
    }
    let response = self.secret(Secret::Mfa, cx);
    store::core(cx).answer(ChallengeAnswer::Mfa { prompt_id, response });
    self.store.update(cx, |store, cx| {
      store.ui.prompt.answered = true;
      cx.notify();
    });
    self.clear(Secret::Mfa, window, cx);
  }

  /// The gateway picker with "Automatic" first and the latencies as the pings answer (ui-main 7.9,
  /// 1.18).
  fn gateway_card(
    &mut self,
    conn: &ConnSnapshot,
    prompt_id: u64,
    preferred: &str,
    gateways: &[Row],
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let chosen = self.chosen_gateway(preferred, gateways, cx);
    let always = self.store.read(cx).ui.prompt.always;
    // "Automatic" stores no gateway, so it has nothing to always use.
    let automatic = chosen == GatewayChoice::Automatic;
    let mut rows = vec![GatewayRow::new(AUTOMATIC, i18n::gw_auto(), i18n::gw_auto_sub())];
    rows.extend(gateways.iter().map(|row| {
      let name = if row.gateway.name.trim().is_empty() {
        row.gateway.address.clone()
      } else {
        row.gateway.name.clone()
      };
      GatewayRow::new(row.gateway.address.clone(), name, row.gateway.address.clone()).ping(match row.latency {
        Latency::Pending => Ping::Pending,
        Latency::Millis(ms) => Ping::Ms(ms),
        Latency::Unreachable => Ping::Failed,
      })
    }));
    let selected: SharedString = match &chosen {
      GatewayChoice::Automatic => AUTOMATIC.into(),
      GatewayChoice::Address(address) => address.clone().into(),
    };
    let sub = match conn.identity.as_deref() {
      Some(name) if !name.is_empty() => i18n::gw_sub(name),
      _ => i18n::gw_sub_generic().to_owned(),
    };
    let store = self.store.clone();
    let choose = move |value: &SharedString, _: &mut Window, cx: &mut gpui_kit::App| {
      let choice = if value.is_empty() {
        GatewayChoice::Automatic
      } else {
        GatewayChoice::Address(value.to_string())
      };
      store.update(cx, |store, cx| {
        store.ui.prompt.gateway = Some(choice);
        cx.notify();
      });
    };
    let store = self.store.clone();
    let toggle = move |on: bool, _: &mut Window, cx: &mut gpui_kit::App| {
      store.update(cx, |store, cx| {
        store.ui.prompt.always = on;
        cx.notify();
      });
    };
    let answer = match chosen {
      GatewayChoice::Automatic => ChallengeAnswer::GatewayAuto { prompt_id },
      GatewayChoice::Address(address) => ChallengeAnswer::Gateway {
        prompt_id,
        address,
        always,
      },
    };
    let answer = std::cell::RefCell::new(Some(answer));
    ChallengeCard::new("chal-gateway", Icon::GlobeGateway, i18n::gw_title())
      .sub(sub)
      .child(GatewayList::new("gateways", rows, Some(selected), choose))
      .child(
        div().mt(px(8.)).child(
          CheckRow::new("gw-always", always && !automatic, i18n::gw_always())
            .disabled(automatic)
            .on_toggle(toggle),
        ),
      )
      .child(
        div().mt(px(12.)).child(
          Button::new("gw-continue", Kind::Challenge)
            .label(i18n::gw_continue())
            .on_click(move |_, cx| {
              if let Some(answer) = answer.borrow_mut().take() {
                store::core(cx).answer(answer);
              }
            }),
        ),
      )
      .into_any_element()
  }

  /// The row the picker shows chosen: the user's pick, else the portal's preferred gateway, else the
  /// first one, as 1.6.1 chose.
  pub(super) fn chosen_gateway(&self, preferred: &str, gateways: &[Row], cx: &gpui_kit::App) -> GatewayChoice {
    let listed = |address: &str| gateways.iter().any(|row| row.gateway.address == address);
    match self.store.read(cx).ui.prompt.gateway.clone() {
      Some(GatewayChoice::Address(address)) if listed(&address) => GatewayChoice::Address(address),
      Some(GatewayChoice::Automatic) => GatewayChoice::Automatic,
      _ if listed(preferred) => GatewayChoice::Address(preferred.to_owned()),
      _ => gateways.first().map_or(GatewayChoice::Automatic, |row| {
        GatewayChoice::Address(row.gateway.address.clone())
      }),
    }
  }

  /// A gateway that needs its own sign-in: SAML waits with Cancel, a password asks again (1.18, 3.7).
  fn sign_in_card(&mut self, gateway: &Gateway, prompt: &GatewaySignInPrompt, cx: &mut Context<Self>) -> AnyElement {
    let name = if gateway.name.trim().is_empty() {
      gateway.address.as_str()
    } else {
      gateway.name.as_str()
    };
    let cancel = self.act(cx, |_, _, cx| store::core(cx).answer(ChallengeAnswer::Cancel));
    let links = challenge::links(vec![
      Link::new("sign-in-cancel", i18n::common_cancel())
        .on_click(move |window, cx| cancel(window, cx))
        .into_any_element(),
    ]);
    let card = ChallengeCard::new("chal-sign-in", Icon::GlobeGateway, i18n::sso_gateway_title())
      .sub(i18n::sso_gateway_sub(name));
    let GatewaySignInPrompt::Password {
      username_label,
      password_label,
      rejected,
    } = prompt
    else {
      return card.child(links).into_any_element();
    };
    let submit = self.act(cx, Self::submit_gateway_password);
    card
      .child(
        div()
          .id("gw-username")
          .mark("gw-username")
          .mt(px(14.))
          .child(card::label(username_label.clone()))
          .child(Field::new(&self.username, username_label.clone(), PLACEHOLDER_UA).look(FieldLook::Challenge)),
      )
      .child(
        div()
          .id("gw-password")
          .mark("gw-password")
          .mt(px(12.))
          .child(card::label(password_label.clone()))
          .child(
            Field::new(
              self.field(Secret::GatewayPassword),
              password_label.clone(),
              PLACEHOLDER_UA,
            )
            .look(FieldLook::Challenge),
          ),
      )
      .when(*rejected, |this| {
        this.child(challenge::error(i18n::err_gateway_rejected()))
      })
      .child(
        div().mt(px(16.)).child(
          Button::new("gw-sign-in", Kind::Challenge)
            .label(i18n::gw_continue())
            .on_click(move |window, cx| submit(window, cx)),
        ),
      )
      .child(links)
      .into_any_element()
  }

  pub(super) fn submit_gateway_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let Some(Challenge::GatewaySignIn {
      prompt_id,
      prompt: GatewaySignInPrompt::Password { .. },
      ..
    }) = self.store.read(cx).conn.challenge.clone()
    else {
      return;
    };
    let username = self.gateway_username(cx);
    let password = self.secret(Secret::GatewayPassword, cx);
    store::core(cx).answer(ChallengeAnswer::GatewayPassword {
      prompt_id,
      username,
      password,
    });
    self.clear(Secret::GatewayPassword, window, cx);
    cx.notify();
  }

  /// Browser sign-in: finish in the browser, or paste the link it ended on (1.18, 2.8).
  fn browser_card(&mut self, paste_error: bool, handler: &HandlerStatus, cx: &mut Context<Self>) -> AnyElement {
    let problem = match handler {
      HandlerStatus::Registered => None,
      HandlerStatus::Override { file, .. } => Some(i18n::sso_handler_override(file.display())),
      HandlerStatus::LxqtToolMissing => Some(i18n::sso_handler_lxqt().to_owned()),
      HandlerStatus::OtherProgram => Some(i18n::sso_handler_other_program().to_owned()),
    };
    let cancel = self.act(cx, |_, _, cx| store::core(cx).answer(ChallengeAnswer::Cancel));
    ChallengeCard::new("chal-browser", Icon::GlobePortal, i18n::sso_window_title())
      .sub(i18n::sso_browser_waiting())
      .children(problem.map(|text| {
        div()
          .mt(px(14.))
          .text_size(text_px(11.5))
          .line_height(relative(1.5))
          .text_color(WARN_TEXT)
          .child(text)
      }))
      .child(
        div().id("paste-field").mark("paste-field").mt(px(14.)).child(
          Field::new(
            self.field(Secret::Paste),
            i18n::sso_browser_paste_label(),
            PLACEHOLDER_UA,
          )
          .look(FieldLook::Challenge),
        ),
      )
      .when(paste_error, |this| {
        this.child(challenge::error(i18n::sso_browser_paste_invalid()))
      })
      .child(challenge::links(vec![
        Link::new("browser-cancel", i18n::common_cancel())
          .on_click(move |window, cx| cancel(window, cx))
          .into_any_element(),
      ]))
      .into_any_element()
  }

  /// The tunnel can remove or stop `adapters`, so another VPN may stop working.
  fn adapters_card(&self, adapters: &[OtherAdapter], cx: &mut Context<Self>) -> AnyElement {
    let names: Vec<&str> = adapters.iter().map(|adapter| adapter.name.as_str()).collect();
    let answer = |answer: fn() -> ChallengeAnswer| self.act(cx, move |_, _, cx| store::core(cx).answer(answer()));
    let connect = answer(|| ChallengeAnswer::AllowAdapters);
    let cancel = answer(|| ChallengeAnswer::Cancel);
    ChallengeCard::new("chal-adapters", Icon::Warning, i18n::adapters_title())
      .sub(i18n::adapters_sub(names.join(", ")))
      .wrap_sub()
      .child(
        div().mt(px(16.)).child(
          Button::new("adapters-connect", Kind::Challenge)
            .label(i18n::adapters_connect())
            .on_click(move |window, cx| connect(window, cx)),
        ),
      )
      .child(challenge::links(vec![
        Link::new("adapters-cancel", i18n::common_cancel())
          .on_click(move |window, cx| cancel(window, cx))
          .into_any_element(),
      ]))
      .into_any_element()
  }

  pub(super) fn submit_paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if !matches!(self.store.read(cx).conn.challenge, Some(Challenge::BrowserWait { .. })) {
      return;
    }
    let link = self.secret(Secret::Paste, cx);
    if link.trim().is_empty() {
      return;
    }
    store::core(cx).answer(ChallengeAnswer::PastedCallback(link.trim().to_owned()));
    self.clear(Secret::Paste, window, cx);
    cx.notify();
  }
}

/// Whether a certificate has to be chosen first. Without a list Linux uses that of the identity; what Windows does not
/// list cannot be used.
fn unchosen(certs: &[CertInfo], chosen: Option<&str>) -> bool {
  chosen.is_none() && (cfg!(windows) || !certs.is_empty())
}

/// `cert.display` of 1.6.1: the holder, the device and its PIV slot.
fn cert_label(cert: &CertInfo) -> String {
  if cert.from_windows() {
    return form::cert_label(cert);
  }
  let model = if cert.model.trim().is_empty() {
    i18n::pin_card_generic()
  } else {
    cert.model.as_str()
  };
  format!("{} · {model} {} (slot {})", cert.cn(), cert.slot_code(), cert.id)
}

/// The slot's purpose and the expiry.
fn cert_sub(cert: &CertInfo) -> String {
  if cert.from_windows() {
    return form::cert_sub(cert);
  }
  let slot = if cert.slot.is_empty() {
    i18n::main_cert_id(&cert.id)
  } else {
    cert.slot.clone()
  };
  if cert.expiry.is_empty() {
    slot
  } else {
    format!("{slot} · {}", i18n::manager_expires(&cert.expiry))
  }
}
