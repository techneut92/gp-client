//! Cards and the small blocks inside them: `.card`, `.lbl`, `.detail-card` rows, tiles, chips,
//! notes, settings sections, the form log, the terminal card with its steps, update rows and the
//! status box.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, App, Div, ElementId, InteractiveElement as _, IntoElement, ParentElement,
  RenderOnce, Rgba, SharedString, Styled, Transformation, Window, div, percentage, relative,
};

use super::button::CopyButton;
use super::icons::{self, Icon};
use crate::i18n;
use crate::theme::tokens::*;
use crate::theme::{fonts, motion, px, text_px};

/// `.card`: the panel every main-window block sits in.
pub fn card() -> Div {
  div()
    .w_full()
    .bg(PANEL)
    .border_1()
    .border_color(LINE2)
    .rounded(px(RADIUS))
    .p(px(16.))
}

/// `.lbl`: 11 px, 600, upper case, faint, 8 px above what it labels.
pub fn label(text: impl Into<SharedString>) -> Div {
  let text: SharedString = text.into();
  div()
    .mb(px(8.))
    .text_size(text_px(11.))
    .font_weight(W600)
    .text_color(FAINT)
    .child(i18n::capitals(&text))
}

/// One `.drow`: a key on the left, a value on the right in its own colour if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct DetailRow {
  pub key: SharedString,
  pub value: SharedString,
  pub color: Option<Rgba>,
}

impl DetailRow {
  pub fn new(key: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
    Self {
      key: key.into(),
      value: value.into(),
      color: None,
    }
  }

  pub fn color(mut self, color: Rgba) -> Self {
    self.color = Some(color);
    self
  }
}

/// Above and below the text of a tight row. On Linux four of them fit below the update banner at every scale.
const TIGHT_PADDING: f32 = match DESIGN {
  Design::Linux => 7.5,
  Design::Windows => 8.0,
};

/// `.detail-card`: key and value rows with hairlines between them.
#[derive(IntoElement)]
pub struct DetailCard {
  rows: Vec<DetailRow>,
  tight: bool,
}

impl DetailCard {
  pub fn new(rows: Vec<DetailRow>) -> Self {
    Self { rows, tight: false }
  }

  /// Lower rows, for a card with many of them that has to fit in the window.
  pub fn tight(mut self, tight: bool) -> Self {
    self.tight = tight;
    self
  }
}

impl RenderOnce for DetailCard {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let last = self.rows.len().saturating_sub(1);
    let row = |row| detail_row(row).when(self.tight, |this| this.py(px(TIGHT_PADDING)));
    div()
      .w_full()
      .bg(PANEL)
      .border_1()
      .border_color(WHITE_A06)
      .rounded(px(RADIUS))
      .px(px(16.))
      .py(px(2.))
      .children(
        self
          .rows
          .into_iter()
          .enumerate()
          .map(|(i, detail)| row(detail).when(i != last, |this| this.border_b_1().border_color(LINE2))),
      )
  }
}

/// A `.drow` on its own, for the connection details view's sections.
pub fn detail_row(row: DetailRow) -> Div {
  div()
    .flex()
    .justify_between()
    .gap(px(12.))
    .py(px(11.))
    .text_size(text_px(12.5))
    .child(div().flex_none().text_color(MUTED).child(row.key))
    .child(
      div()
        .min_w_0()
        .text_right()
        .font_features(tabular_nums())
        .text_color(row.color.unwrap_or(TEXT_SOFT))
        .child(row.value),
    )
}

/// `.tile`: an upper-case key over a 15 px value (`Your IP`, `Interface`).
pub fn tile(key: impl Into<SharedString>, value: impl Into<SharedString>, value_color: Rgba) -> Div {
  let key: SharedString = key.into();
  div()
    .flex_1()
    .min_w_0()
    .bg(PANEL)
    .border_1()
    .border_color(LINE2)
    .rounded(px(14.))
    .px(px(14.))
    .py(px(13.))
    .child(
      div()
        .text_size(text_px(10.5))
        .text_color(FAINT)
        .child(i18n::capitals(&key)),
    )
    .child(
      div()
        .mt(px(5.))
        .truncate()
        .text_size(text_px(15.))
        .font_weight(W620)
        .font_features(tabular_nums())
        .text_color(value_color)
        .child(value.into()),
    )
}

/// `.chip`: a small pill of text.
pub fn chip(text: impl Into<SharedString>) -> Div {
  div()
    .flex_none()
    .px(px(10.))
    .py(px(5.))
    .rounded_full()
    .bg(WHITE_A05)
    .border_1()
    .border_color(LINE)
    .text_size(text_px(11.5))
    .text_color(TEXT_SOFT)
    .child(text.into())
}

/// `.note`: an accent-tinted box with a heading and a paragraph.
pub fn note(head: impl Into<SharedString>, text: impl Into<SharedString>) -> Div {
  div()
    .w_full()
    .p(px(14.))
    .rounded(px(13.))
    .bg(ACCENT_A07)
    .border_1()
    .border_color(hexa(0x54a8ff, 0.18))
    .child(
      div()
        .text_size(text_px(12.5))
        .font_weight(W600)
        .text_color(TEXT_SOFT)
        .child(head.into()),
    )
    .child(
      div()
        .mt(px(4.))
        .text_size(text_px(12.))
        .line_height(relative(1.5))
        .text_color(MUTED)
        .child(text.into()),
    )
}

/// `.settings-sec`: a 16 px heading, its description, then the section's content.
pub fn section(title: impl Into<SharedString>, desc: Option<SharedString>) -> Div {
  div()
    .w_full()
    .child(
      div()
        .text_size(text_px(16.))
        .font_weight(W680)
        .text_color(TEXT_HEADING)
        .child(title.into()),
    )
    .map(|this| match desc {
      Some(desc) => this.child(
        div()
          .mt(px(5.))
          .mb(px(18.))
          .text_size(text_px(12.5))
          .text_color(MUTED)
          .child(desc),
      ),
      None => this.child(div().h(px(18.))),
    })
}

/// `.settings-sec .help`: the footnote under a section.
pub fn help(text: impl Into<SharedString>) -> Div {
  div()
    .mt(px(10.))
    .text_size(text_px(12.))
    .line_height(relative(1.5))
    .text_color(TEXT_HELP)
    .child(text.into())
}

/// `.formlog`: one centred line under a form, red for an error; it keeps its height when empty.
pub fn formlog(text: impl Into<SharedString>, error: bool) -> Div {
  let text: SharedString = text.into();
  div()
    .w_full()
    .min_h(px(15.))
    .mt(px(4.))
    .text_center()
    .text_size(text_px(11.5))
    .text_color(if error { RED } else { FAINT })
    .when(!text.is_empty(), |this| this.child(text))
}

/// `.term-card`: the terminal window frame with its three dots and a mono label.
#[derive(IntoElement)]
pub struct TermCard {
  label: SharedString,
  children: Vec<AnyElement>,
}

impl TermCard {
  pub fn new(label: impl Into<SharedString>) -> Self {
    Self {
      label: label.into(),
      children: Vec::new(),
    }
  }
}

impl ParentElement for TermCard {
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.children.extend(elements);
  }
}

impl RenderOnce for TermCard {
  fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
    let dot = |color: Rgba| div().size(px(9.)).rounded_full().bg(color);
    div()
      .w_full()
      .bg(FIELD)
      .border_1()
      .border_color(LINE)
      .rounded(px(RADIUS))
      .overflow_hidden()
      .child(
        div()
          .flex()
          .items_center()
          .gap(px(9.))
          .px(px(14.))
          .py(px(11.))
          .border_b_1()
          .border_color(LINE)
          .bg(WHITE_A015)
          .child(
            div()
              .flex()
              .gap(px(6.))
              .child(dot(TERM_RED))
              .child(dot(YELLOW))
              .child(dot(GREEN)),
          )
          .child(
            div()
              .text_size(text_px(11.5))
              .font_family(fonts::MONO_FAMILY)
              .text_color(TEXT_HELP)
              .child(self.label),
          ),
      )
      .child(div().px(px(14.)).pt(px(6.)).pb(px(12.)).children(self.children))
  }
}

/// A numbered `.step` with its command and copy button.
pub fn term_step(
  number: usize,
  label: impl Into<SharedString>,
  command: impl Into<SharedString>,
  copy_tooltip: impl Into<SharedString>,
  last: bool,
) -> Div {
  let command: SharedString = command.into();
  div()
    .flex()
    .gap(px(12.))
    .py(px(12.))
    .when(!last, |this| this.border_b_1().border_color(LINE2))
    .child(
      div()
        .flex_none()
        .size(px(22.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(ACCENT_A13)
        .border_1()
        .border_color(hexa(0x54a8ff, 0.28))
        .text_size(text_px(11.5))
        .font_weight(W700)
        .text_color(STEP_NUM)
        .child(number.to_string()),
    )
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .mb(px(7.))
            .text_size(text_px(12.5))
            .font_weight(W550)
            .text_color(STEP_LABEL)
            .child(label.into()),
        )
        .child(command_row(
          ElementId::named_usize("step-copy", number),
          command,
          copy_tooltip,
        )),
    )
}

/// `.step-cmd-row`: a command in a code box and its copy button.
pub fn command_row(
  id: impl Into<ElementId>,
  command: impl Into<SharedString>,
  copy_tooltip: impl Into<SharedString>,
) -> Div {
  let command: SharedString = command.into();
  div()
    .flex()
    .gap(px(8.))
    .child(
      div()
        .flex_1()
        .min_w_0()
        .bg(CODE_BG)
        .border_1()
        .border_color(LINE2)
        .rounded(px(9.))
        .px(px(11.))
        .py(px(9.))
        .text_size(text_px(12.))
        .line_height(relative(1.5))
        .font_family(fonts::MONO_FAMILY)
        .text_color(CODE_TEXT)
        .child(command.clone()),
    )
    .child(CopyButton::new(id, command, copy_tooltip))
}

/// `.term-note`: an info glyph and a line of help.
pub fn term_note(text: impl Into<SharedString>) -> Div {
  div()
    .flex()
    .items_start()
    .gap(px(9.))
    .pt(px(11.))
    .px(px(2.))
    .pb(px(4.))
    .text_size(text_px(11.5))
    .line_height(relative(1.5))
    .text_color(TEXT_HELP)
    .child(div().mt(px(2.)).child(icons::icon(Icon::Info, 14., 1.8, TEXT_HELP)))
    .child(div().flex_1().min_w_0().child(text.into()))
}

/// The pill on an update row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pill {
  Available,
  Ok,
  Running,
  Muted,
  Failed,
}

/// A 13 px spinner: a faint ring with a turning arc (`.upd-spin`); still under reduced motion.
pub fn spinner(id: impl Into<ElementId>, color: Rgba, cx: &App) -> AnyElement {
  let arc = icons::icon(Icon::Spinner, 13., 3.7, color);
  let arc = if motion::looping(cx) {
    arc
      .with_animation(id, Animation::new(motion::T_SPIN_SMALL).repeat(), |arc, t| {
        arc.with_transformation(Transformation::rotate(percentage(t)))
      })
      .into_any_element()
  } else {
    arc.into_any_element()
  };
  div()
    .relative()
    .flex_none()
    .size(px(13.))
    .child(
      div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .rounded_full()
        .border(px(2.))
        .border_color(Rgba { a: 0.25, ..color }),
    )
    .child(div().absolute().top_0().left_0().child(arc))
    .into_any_element()
}

/// `.upd-row`: an icon tile, the component and its version line, then a spinner, a check or a pill.
#[derive(IntoElement)]
pub struct UpdateRow {
  id: ElementId,
  icon: Icon,
  title: SharedString,
  version: SharedString,
  pill: Option<(Pill, SharedString)>,
  spinning: bool,
  checked: bool,
  last: bool,
}

impl UpdateRow {
  pub fn new(
    id: impl Into<ElementId>,
    icon: Icon,
    title: impl Into<SharedString>,
    version: impl Into<SharedString>,
  ) -> Self {
    Self {
      id: id.into(),
      icon,
      title: title.into(),
      version: version.into(),
      pill: None,
      spinning: false,
      checked: false,
      last: false,
    }
  }

  pub fn pill(mut self, pill: Pill, text: impl Into<SharedString>) -> Self {
    self.pill = Some((pill, text.into()));
    self
  }

  pub fn spinning(mut self, spinning: bool) -> Self {
    self.spinning = spinning;
    self
  }

  pub fn checked(mut self, checked: bool) -> Self {
    self.checked = checked;
    self
  }

  pub fn last(mut self, last: bool) -> Self {
    self.last = last;
    self
  }
}

impl RenderOnce for UpdateRow {
  fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
    let pill = self.pill.map(|(pill, text)| {
      let (color, bg, padded) = match pill {
        Pill::Available => (ACCENT_PALE, Some(ACCENT_A14), true),
        Pill::Ok => (GREEN_SOFT, Some(GREEN_A14), true),
        Pill::Running => (YELLOW, None, false),
        Pill::Muted => (MUTED, None, false),
        Pill::Failed => (RED, Some(RED_A12), true),
      };
      div()
        .whitespace_nowrap()
        .rounded_full()
        .text_size(text_px(11.))
        .font_weight(W600)
        .text_color(color)
        .when(padded, |this| this.px(px(9.)).py(px(3.)))
        .when_some(bg, |this, bg| this.bg(bg))
        .child(text)
    });
    let spinner = self.spinning.then(|| spinner(self.id.clone(), YELLOW, cx));
    let selector = self.id.clone();
    div()
      .debug_selector(move || selector.to_string())
      .flex()
      .items_center()
      .gap(px(12.))
      .p(px(14.))
      .when(!self.last, |this| this.border_b_1().border_color(WHITE_A06))
      .child(
        div()
          .flex_none()
          .size(px(34.))
          .rounded(px(10.))
          .bg(WHITE_A05)
          .flex()
          .items_center()
          .justify_center()
          .child(icons::icon(self.icon, 17., 1.8, TEXT_PILL)),
      )
      .child(
        div()
          .flex_1()
          .min_w_0()
          .child(
            div()
              .text_size(text_px(13.))
              .font_weight(W600)
              .text_color(TEXT)
              .child(self.title),
          )
          .child(
            div()
              .mt(px(2.))
              .text_size(text_px(11.5))
              .font_features(tabular_nums())
              .text_color(MUTED)
              .child(self.version),
          ),
      )
      .child(
        div()
          .flex()
          .items_center()
          .gap(px(7.))
          .children(spinner)
          .when(self.checked, |this| {
            this.child(icons::icon(Icon::Check, 15., 2.6, GREEN))
          })
          .children(pill),
      )
  }
}

/// The tone of a `.bk-status` box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
  Neutral,
  Ok,
  Error,
}

/// `.bk-status`: the install and update log box.
pub fn status_box(text: impl Into<SharedString>, status: Status) -> Div {
  let (color, border, bg) = match status {
    Status::Neutral => (TEXT_SOFT, LINE, FIELD),
    Status::Ok => (GREEN_SOFT, hexa(0x34d399, 0.3), GREEN_A07),
    Status::Error => (ERR_TEXT, hexa(0xfb7185, 0.3), RED_A07),
  };
  div()
    .w_full()
    .mt(px(10.))
    .px(px(12.))
    .py(px(10.))
    .rounded(px(RADIUS_SM))
    .border_1()
    .border_color(border)
    .bg(bg)
    .text_size(text_px(12.))
    .line_height(relative(1.5))
    .text_color(color)
    .child(text.into())
}
