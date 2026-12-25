//! The challenge card (`.chal-card`, ui-main 7.6) with its head, error, hint and links, and the
//! gateway list of the gateway picker (7.9 and 1.18): the "Automatic" row, latencies as the pings
//! answer, and the arrow keys moving the choice (Q20).

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, App, Div, ElementId, FocusHandle, InteractiveElement, IntoElement,
  ParentElement, RenderOnce, ScrollHandle, SharedString, Styled, Window, div, relative,
};

use super::icons::{self, Icon};
use super::scroll::ScrollArea;
use super::{Handler, Mark as _, focus_handle, focus_ring, keyboard_focused, menu, rail};
use crate::theme::tokens::*;
use crate::theme::{motion, px, shadow, text_px};

/// `.chal-card`: amber-edged, fading in over 220 ms each time it mounts.
#[derive(IntoElement)]
pub struct ChallengeCard {
  id: ElementId,
  icon: Icon,
  title: SharedString,
  sub: Option<SharedString>,
  wrap_sub: bool,
  children: Vec<AnyElement>,
}

impl ChallengeCard {
  /// `id` names this card's mount: a new id plays the fade again (the PIN card after the MFA card).
  pub fn new(id: impl Into<ElementId>, icon: Icon, title: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      icon,
      title: title.into(),
      sub: None,
      wrap_sub: false,
      children: Vec::new(),
    }
  }

  pub fn sub(mut self, sub: impl Into<SharedString>) -> Self {
    self.sub = Some(sub.into());
    self
  }

  /// The sub-line wraps instead of ending in an ellipsis: a gateway's MFA message (5.1).
  pub fn wrap_sub(mut self) -> Self {
    self.wrap_sub = true;
    self
  }
}

impl ParentElement for ChallengeCard {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

/// The fade's opacity and downward offset at progress `t`.
pub fn fade(t: f32) -> (f32, f32) {
  (t, 6.0 * (1.0 - t))
}

impl RenderOnce for ChallengeCard {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let wrap = self.wrap_sub;
    let head = div()
      .flex()
      .items_center()
      .child(
        div()
          .flex_none()
          .size(px(38.))
          .mr(px(12.))
          .rounded(px(11.))
          .bg(AMBER_A14)
          .flex()
          .items_center()
          .justify_center()
          .child(icons::icon(self.icon, 20., 1.8, YELLOW)),
      )
      .child(
        div()
          .min_w_0()
          .flex_1()
          .child(
            div()
              .text_size(text_px(14.))
              .font_weight(W680)
              .text_color(TEXT_HEADING)
              .child(self.title),
          )
          .when_some(self.sub, |this, sub| {
            this.child(
              div()
                .debug_selector(|| "chal-sub".into())
                .mt(px(2.))
                // Its text shrinks less than the card, so one line is too short for it.
                .when(!wrap, |this| this.line_clamp(2).text_ellipsis())
                .text_size(text_px(11.5))
                .text_color(TEXT_PILL)
                .child(sub),
            )
          }),
      );
    div()
      .relative()
      .w_full()
      .bg(PANEL)
      .border_1()
      .border_color(hexa(0xfbbf24, 0.28))
      .rounded(px(18.))
      .pt(px(19.))
      .px(px(18.))
      .pb(px(18.))
      .shadow(shadow::chal_card())
      .child(head)
      .children(self.children)
      .with_animation(
        self.id,
        Animation::new(motion::T_CHAL_FADE).with_easing(motion::ease()),
        |card, t| {
          let (opacity, offset) = fade(t);
          card.opacity(opacity).top(px(offset))
        },
      )
  }
}

/// `.chal-err`: a centred red line.
pub fn error(text: impl Into<SharedString>) -> Div {
  div()
    .mt(px(11.))
    .text_center()
    .text_size(text_px(11.5))
    .text_color(RED)
    .child(text.into())
}

/// `.chal-hint`: a centred muted line.
pub fn hint(text: impl Into<SharedString>) -> Div {
  div()
    .mt(px(11.))
    .text_center()
    .text_size(text_px(11.5))
    .line_height(relative(1.5))
    .text_color(MUTED)
    .child(text.into())
}

/// `.chal-dot`: the separator between two links.
pub fn dot() -> Div {
  div()
    .flex_none()
    .size(px(3.))
    .mx(px(12.))
    .rounded_full()
    .bg(SEPARATOR_DOT)
}

/// `.chal-link`: a text button under the card's button; `accent` for the leading one.
#[derive(IntoElement)]
pub struct Link {
  id: ElementId,
  text: SharedString,
  accent: bool,
  on_click: Option<Handler>,
}

impl Link {
  pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      text: text.into(),
      accent: false,
      on_click: None,
    }
  }

  pub fn accent(mut self, accent: bool) -> Self {
    self.accent = accent;
    self
  }

  pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_click = Some(Rc::new(handler));
    self
  }
}

impl RenderOnce for Link {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let focus = focus_handle(&self.id, window, cx);
    let ring = keyboard_focused(&focus, window);
    let (color, hover) = if self.accent {
      (ACCENT_SOFT, ACCENT_LINK_HOVER)
    } else {
      (TEXT_SUBTLE, TEXT_DIM)
    };
    let selector = format!("link-{}", self.id);
    BaseButton::new(self.id)
      .track_focus(&focus)
      .mark(selector)
      .relative()
      .rounded(px(4.))
      .text_size(text_px(12.))
      .text_color(color)
      .cursor_pointer()
      .hover(|s| s.text_color(hover))
      .when_some(self.on_click, |this, on_click| {
        this.on_click(move |_, window, cx| on_click(window, cx))
      })
      .child(self.text)
      .when(ring, |this| this.child(focus_ring(4.0, 0.0)))
  }
}

/// A row of links with dots between them, centred under the button.
pub fn links(links: Vec<AnyElement>) -> Div {
  let count = links.len();
  div()
    .mt(px(14.))
    .flex()
    .items_center()
    .justify_center()
    .children(links.into_iter().enumerate().flat_map(move |(i, link)| {
      let separator = (i + 1 < count).then(|| dot().into_any_element());
      std::iter::once(link).chain(separator)
    }))
}

/// A gateway's latency as the ping reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ping {
  Pending,
  Ms(u32),
  Failed,
}

impl Ping {
  /// `.gw-ping`: three dots while pending, a dash when unreachable, else "{ms} ms".
  pub fn text(self) -> SharedString {
    match self {
      Ping::Pending => "...".into(),
      Ping::Failed => "-".into(),
      Ping::Ms(ms) => format!("{ms} ms").into(),
    }
  }

  pub fn color(self) -> gpui_kit::Rgba {
    match self {
      Ping::Ms(ms) => ping_color(ms),
      Ping::Pending | Ping::Failed => MUTED,
    }
  }
}

/// One `.gw-row`: the "Automatic" row has no ping.
#[derive(Debug, Clone, PartialEq)]
pub struct GatewayRow {
  pub value: SharedString,
  pub name: SharedString,
  pub sub: SharedString,
  pub ping: Option<Ping>,
}

impl GatewayRow {
  pub fn new(value: impl Into<SharedString>, name: impl Into<SharedString>, sub: impl Into<SharedString>) -> Self {
    Self {
      value: value.into(),
      name: name.into(),
      sub: sub.into(),
      ping: None,
    }
  }

  pub fn ping(mut self, ping: Ping) -> Self {
    self.ping = Some(ping);
    self
  }
}

pub type OnSelect = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// The most that the list of gateways takes, and the space above and below the texts of a row. The line above
/// the list may take two lines, and the card still fits in the window. The list ends below the name of the
/// fourth gateway, which shows that there are more.
const LIST_MAX_HEIGHT: f32 = match DESIGN {
  Design::Linux => 220.0,
  Design::Windows => 216.0,
};
const ROW_PADDING: f32 = match DESIGN {
  Design::Linux => 11.0,
  Design::Windows => 9.0,
};

/// `.gw-list`: a radio group; a click or an arrow key chooses a row.
#[derive(IntoElement)]
pub struct GatewayList {
  id: ElementId,
  rows: Vec<GatewayRow>,
  selected: Option<SharedString>,
  on_select: OnSelect,
}

impl GatewayList {
  pub fn new(
    id: impl Into<ElementId>,
    rows: Vec<GatewayRow>,
    selected: Option<SharedString>,
    on_select: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      id: id.into(),
      rows,
      selected,
      on_select: Rc::new(on_select),
    }
  }
}

impl RenderOnce for GatewayList {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let scroll = window
      .use_keyed_state(
        ElementId::NamedChild(Arc::new(self.id.clone()), "scroll".into()),
        cx,
        |_, _| ScrollHandle::new(),
      )
      .read(cx)
      .clone();
    let focuses: Vec<FocusHandle> = self
      .rows
      .iter()
      .map(|row| focus_handle(&row_id(&self.id, &row.value), window, cx))
      .collect();
    let values: Rc<Vec<SharedString>> = Rc::new(self.rows.iter().map(|row| row.value.clone()).collect());
    let focuses = Rc::new(focuses);
    let tab_stop = self
      .selected
      .clone()
      .filter(|s| values.contains(s))
      .or_else(|| values.first().cloned());
    let mover = |delta: isize| {
      let (values, focuses, scroll, on_select) =
        (values.clone(), focuses.clone(), scroll.clone(), self.on_select.clone());
      let current = self.selected.clone();
      move |window: &mut Window, cx: &mut App| {
        let at = current.as_ref().and_then(|c| values.iter().position(|v| v == c));
        if let Some(next) = menu::step(at, values.len(), delta) {
          focuses[next].focus(window, cx);
          scroll.scroll_to_item(next);
          on_select(&values[next], window, cx);
        }
      }
    };
    let (up, down, first, last) = (mover(-1), mover(1), mover(isize::MIN), mover(isize::MAX));

    let rows: Vec<AnyElement> = self
      .rows
      .into_iter()
      .zip(focuses.iter().cloned())
      .map(|(row, focus)| {
        let chosen = self.selected.as_ref() == Some(&row.value);
        let ring = keyboard_focused(&focus, window);
        let on_select = self.on_select.clone();
        let value = row.value.clone();
        let selector = format!("gateway-{}", row.value);
        BaseButton::new(row_id(&self.id, &row.value))
          .track_focus(&focus)
          .tab_stop(tab_stop.as_ref() == Some(&row.value))
          .accessibility_label(row.name.clone())
          .mark(selector)
          .relative()
          .flex_none()
          .w_full()
          .justify_start()
          .gap(px(10.))
          .px(px(12.))
          .py(px(ROW_PADDING))
          .rounded(px(RADIUS_SM))
          .border_1()
          .bg(if chosen { GW_ROW_SELECTED } else { FIELD })
          .border_color(if chosen {
            hexa(0x54a8ff, 0.45)
          } else {
            hexa(0xffffff, 0.07)
          })
          .line_height(relative(LINE_HEIGHT_CONTROL))
          .cursor_pointer()
          .on_click(move |_, window, cx| on_select(&value, window, cx))
          .child(
            div()
              .flex_1()
              .min_w_0()
              .child(
                div()
                  .truncate()
                  .text_size(text_px(12.5))
                  .font_weight(W600)
                  .text_color(TEXT)
                  .child(row.name),
              )
              .child(
                div()
                  .mt(px(1.))
                  .truncate()
                  .text_size(text_px(11.))
                  .text_color(MUTED)
                  .child(row.sub),
              ),
          )
          .when_some(row.ping, |this, ping| {
            this.child(
              div()
                .flex_none()
                .text_size(text_px(11.))
                .font_features(tabular_nums())
                .text_color(ping.color())
                .child(ping.text()),
            )
          })
          .when(ring, |this| this.child(focus_ring(RADIUS_SM, 1.0)))
          .into_any_element()
      })
      .collect();

    div()
      .id(self.id.clone())
      .debug_selector(|| "gateway-list".into())
      .key_context(rail::ROVING)
      .w_full()
      .mt(px(14.))
      .on_action(move |_: &menu::Up, window, cx| up(window, cx))
      .on_action(move |_: &menu::Down, window, cx| down(window, cx))
      .on_action(move |_: &menu::First, window, cx| first(window, cx))
      .on_action(move |_: &menu::Last, window, cx| last(window, cx))
      .child(
        ScrollArea::new(ElementId::NamedChild(Arc::new(self.id), "list".into()), &scroll)
          .max_h(px(LIST_MAX_HEIGHT))
          .gap(7.0)
          .children(rows),
      )
  }
}

fn row_id(list: &ElementId, value: &SharedString) -> ElementId {
  ElementId::NamedChild(Arc::new(list.clone()), value.clone())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn pings_read_as_1_6_1_without_its_ellipsis_and_dash_glyphs() {
    assert_eq!(Ping::Pending.text(), "...");
    assert_eq!(Ping::Failed.text(), "-");
    assert_eq!(Ping::Ms(42).text(), "42 ms");
    assert_eq!(Ping::Ms(42).color(), GREEN_LIGHT);
    assert_eq!(Ping::Ms(90).color(), YELLOW);
    assert_eq!(Ping::Ms(300).color(), RED);
    assert_eq!(Ping::Failed.color(), MUTED);
  }

  #[test]
  fn the_card_fades_up_into_place() {
    assert_eq!(fade(0.0), (0.0, 6.0));
    assert_eq!(fade(1.0), (1.0, 0.0));
  }
}
