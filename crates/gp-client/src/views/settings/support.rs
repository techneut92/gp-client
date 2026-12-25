//! The Support tab (ui-settings 6): Ko-fi and Revolut open in the browser, the Ethereum address copies.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, Background, ClipboardItem, Context, Div, InteractiveElement as _, IntoElement, ObjectFit, ParentElement,
  Rgba, SharedString, StatefulInteractiveElement as _, Styled, StyledImage as _, Task, Window, div, img, relative,
};

use super::{SettingsView, footnote, handler, pressable};
use crate::i18n;
use crate::platform;
use crate::theme::tokens::*;
use crate::theme::{fonts, gradient, motion, px, shadow, text_px};
use crate::widgets::card;
use crate::widgets::icons::{self, Art, Icon};
use crate::widgets::{focus_ring, tooltip};

pub(super) const KOFI_URL: &str = "https://ko-fi.com/techneut92?amount=2.50#checkoutModal";
pub(super) const REVOLUT_URL: &str = "https://revolut.me/techneut92";
pub(super) const ETH_ADDR: &str = "0x15d9B8383A7cbe9f99F72aC29106C53bbcf4ea40";

#[derive(Default)]
pub(super) struct Support {
  /// The address was just copied: the button reads `settings_eth_copied` for 1.6 s.
  pub(super) eth_copied: bool,
  _reset: Option<Task<()>>,
}

impl SettingsView {
  pub(super) fn copy_eth(&mut self, cx: &mut Context<Self>) {
    cx.write_to_clipboard(ClipboardItem::new_string(ETH_ADDR.to_owned()));
    self.support.eth_copied = true;
    self.support._reset = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(motion::ETH_COPY_FEEDBACK).await;
      let _ = this.update(cx, |this, cx| {
        this.support.eth_copied = false;
        cx.notify();
      });
    }));
    cx.notify();
  }

  pub(super) fn support_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
    let kofi = brand_card(gradient::kofi_card(), hexa(0xff5e5b, 0.28))
      .child(head(
        Art::Kofi,
        27.,
        WHITE,
        0xff5e5b,
        i18n::settings_kofi_title(),
        i18n::settings_kofi_sub(),
        window,
      ))
      .child(link_button(
        "settings-kofi",
        Art::KofiButton,
        i18n::settings_kofi_btn(),
        (KOFI, KOFI_HOVER, 0xff5e5b),
        KOFI_URL,
        window,
        cx,
      ));
    let revolut = brand_card(gradient::revolut_card(), hexa(0x0666eb, 0.30))
      .mt(px(14.))
      .child(head(
        Art::Revolut,
        26.,
        ON_ACCENT,
        0x0666eb,
        i18n::settings_revolut_title(),
        i18n::settings_revolut_sub(),
        window,
      ))
      .child(qr(
        "settings-revolut-qr",
        Art::RevolutQr,
        i18n::settings_revolut_qr_alt(),
        i18n::settings_revolut_qr_cap(),
        window,
      ))
      .child(link_button(
        "settings-revolut",
        Art::RevolutButton,
        i18n::settings_revolut_btn(),
        (REVOLUT, REVOLUT_HOVER, 0x0666eb),
        REVOLUT_URL,
        window,
        cx,
      ));
    let copied = self.support.eth_copied;
    let (copy, ring) = pressable(
      "settings-eth-copy",
      if copied {
        i18n::settings_eth_copied()
      } else {
        i18n::settings_eth_copy()
      },
      window,
      cx,
    );
    let copy = copy
      .flex_none()
      .gap(px(6.))
      .px(px(14.))
      .rounded(px(10.))
      .text_size(text_px(12.5))
      .font_weight(W700)
      .map(|this| {
        if copied {
          this.bg(GREEN).text_color(ON_GREEN)
        } else {
          this.bg(ETH).text_color(WHITE).hover(|s| s.bg(ETH_HOVER))
        }
      })
      .on_click({
        let copy = handler(cx, |this, _, cx| this.copy_eth(cx));
        move |_, window, cx| copy(window, cx)
      })
      .child(icons::icon(Icon::Copy, 14., 2.0, if copied { ON_GREEN } else { WHITE }))
      .child(if copied {
        i18n::settings_eth_copied()
      } else {
        i18n::settings_eth_copy()
      })
      .when(ring, |this| this.child(focus_ring(10., 0.)));
    let address = div()
      .id("settings-eth-address")
      .flex_1()
      .min_w_0()
      .px(px(11.))
      .py(px(9.))
      .rounded(px(10.))
      .bg(WHITE_A05)
      .border_1()
      .border_color(WHITE_A08)
      .font_family(fonts::MONO_FAMILY)
      .text_size(text_px(11.))
      .text_color(ETH_ADDR_TEXT)
      .truncate()
      .tooltip(tooltip::build(ETH_ADDR))
      .child(ETH_ADDR);
    let eth = brand_card(gradient::eth_card(), hexa(0x627eea, 0.32))
      .mt(px(14.))
      .child(head(
        Art::Eth,
        22.,
        ON_ACCENT,
        0x627eea,
        i18n::settings_eth_title(),
        i18n::settings_eth_sub(),
        window,
      ))
      .child(qr(
        "settings-eth-qr",
        Art::EthQr,
        i18n::settings_eth_qr_alt(),
        i18n::settings_eth_qr_cap(),
        window,
      ))
      .child(
        div()
          .mt(px(14.))
          .flex()
          .items_stretch()
          .gap(px(8.))
          .child(address)
          .child(copy),
      )
      .child(
        div()
          .mt(px(10.))
          .text_center()
          .text_size(text_px(11.5))
          .text_color(TEXT_PILL)
          .child(i18n::settings_eth_net()),
      );
    card::section(i18n::settings_nav_support(), Some(i18n::settings_support_desc().into()))
      .child(kofi)
      .child(revolut)
      .child(eth)
      .child(footnote(i18n::settings_support_help()))
      .into_any_element()
  }
}

/// `.kofi-card`, `.revolut-card`, `.eth-card`.
fn brand_card(background: Background, border: Rgba) -> Div {
  div()
    .w_full()
    .p(px(20.))
    .rounded(px(RADIUS))
    .bg(background)
    .border_1()
    .border_color(border)
}

/// `.kofi-head`: the 46 px logo tile, the title and the line under it.
fn head(
  logo: Art,
  size: f32,
  tile: Rgba,
  glow: u32,
  title: &'static str,
  sub: &'static str,
  window: &mut Window,
) -> Div {
  div()
    .flex()
    .items_center()
    .gap(px(13.))
    .child(
      div()
        .flex_none()
        .size(px(46.))
        .rounded(px(13.))
        .bg(tile)
        .shadow(shadow::logo(glow, 0.6))
        .flex()
        .items_center()
        .justify_center()
        .child(icons::art(logo, window).size(px(size))),
    )
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .text_size(text_px(14.5))
            .font_weight(W680)
            .text_color(TEXT_HEADING)
            .child(title),
        )
        .child(
          div()
            .mt(px(2.))
            .text_size(text_px(12.))
            .text_color(TEXT_PILL)
            .child(sub),
        ),
    )
}

/// The QR code at 150 px in its own aspect (S19), with its caption.
fn qr(id: &'static str, code: Art, alt: &'static str, caption: &'static str, window: &mut Window) -> Div {
  div()
    .mt(px(16.))
    .flex()
    .flex_col()
    .items_center()
    .gap(px(8.))
    .child(
      img(code.path(window.scale_factor()))
        .id(id)
        .aria_label(alt)
        .size(px(150.))
        .rounded(px(14.))
        .object_fit(ObjectFit::Contain),
    )
    .child(div().text_size(text_px(11.5)).text_color(TEXT_PILL).child(caption))
}

/// `.kofi-btn` and `.revolut-btn`: the brand colour, its art and label; opens `url`.
fn link_button(
  id: &'static str,
  art: Art,
  label: &'static str,
  (color, hover, glow): (Rgba, Rgba, u32),
  url: &'static str,
  window: &mut Window,
  cx: &mut Context<SettingsView>,
) -> AnyElement {
  let (button, ring) = pressable(id, SharedString::from(label), window, cx);
  button
    .mt(px(16.))
    .w_full()
    .gap(px(9.))
    .p(px(12.))
    .rounded(px(12.))
    .bg(color)
    .hover(move |s| s.bg(hover))
    .shadow(shadow::brand_btn(glow))
    .text_size(text_px(13.5))
    .line_height(relative(LINE_HEIGHT_TEXT))
    .font_weight(W700)
    .text_color(WHITE)
    .on_click(move |_, _, cx| platform::open_url(url, cx))
    .child(icons::art(art, window).size(px(18.)))
    .child(label)
    .when(ring, |this| this.child(focus_ring(12., 0.)))
    .into_any_element()
}
