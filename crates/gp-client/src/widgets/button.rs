//! Every 1.6.1 button class on gpui-base's `Button` (focus, Enter and Space, disabled), with the
//! 1.6.1 gradients, borders and shadows per class, the focus ring on keyboard focus and visible
//! disabled styling (Q22).

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, App, Background, BoxShadow, ClipboardItem, DefiniteLength, ElementId,
  FontWeight, InteractiveElement, IntoElement, ParentElement, RenderOnce, Rgba, SharedString,
  StatefulInteractiveElement, Styled, Task, Window, div, relative,
};

use super::icons::{self, Icon};
use super::{Handler, Mark as _, field, focus_handle, focus_ring, keyboard_focused, tooltip};
use crate::theme::tokens::*;
use crate::theme::{control_line_height, gradient, motion, px, shadow, text_px};

/// The 1.6.1 class a button draws as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
  /// `.btn-action`: the accent gradient, full width.
  Action,
  /// `.btn-action.ghost`: footer Cancel.
  Ghost,
  /// `.btn-action.danger`: footer Disconnect, reset confirm.
  Danger,
  /// `.btn.danger`: the editor's Delete and Clear, red outline.
  OutlineDanger,
  /// `.chal-btn`: the amber challenge button.
  Challenge,
  /// `.btn-soft`: Browse, Add.
  Soft,
  /// The About tab's Check again: transparent with a light outline.
  Outline,
  /// `.svc-secondary`: Copy all commands, green while done.
  Secondary,
  /// `.iconbtn`: 44 wide, one glyph (rescan).
  Icon,
  /// `.detect-btn`: accent text with an icon.
  Detect,
  /// `.link`: text only.
  Link,
  /// `.banner-btn`: the update banner's small gradient button.
  Banner,
}

struct Look {
  bg: Option<Background>,
  hover_bg: Option<Background>,
  text: Rgba,
  hover_text: Option<Rgba>,
  border: Option<Rgba>,
  hover_border: Option<Rgba>,
  radius: f32,
  pad_x: f32,
  pad_y: f32,
  size: f32,
  weight: FontWeight,
  shadow: Vec<BoxShadow>,
  full: bool,
  width: Option<f32>,
  height: Option<f32>,
  gap: f32,
}

impl Kind {
  fn look(self) -> Look {
    let action = Look {
      bg: Some(gradient::accent()),
      hover_bg: Some(gradient::accent_hover()),
      text: ON_ACCENT,
      hover_text: None,
      border: None,
      hover_border: None,
      radius: 13.0,
      pad_x: 14.0,
      pad_y: 14.0,
      size: 14.5,
      weight: W650,
      shadow: shadow::btn_action(),
      full: true,
      width: None,
      height: None,
      gap: 8.0,
    };
    let raised = Look {
      bg: Some(RAISE.into()),
      hover_bg: Some(RAISE_HOVER.into()),
      text: TEXT_SOFT,
      border: Some(LINE),
      radius: RADIUS_SM,
      pad_x: 14.0,
      pad_y: 0.0,
      size: 12.5,
      weight: W400,
      shadow: Vec::new(),
      full: false,
      height: Some(40.0),
      ..action
    };
    match self {
      Kind::Action => action,
      Kind::Ghost => Look {
        bg: None,
        hover_bg: None,
        text: TEXT_DIM,
        border: Some(hexa(0xffffff, 0.12)),
        shadow: Vec::new(),
        ..action
      },
      Kind::Danger => Look {
        bg: None,
        hover_bg: None,
        text: RED,
        border: Some(hexa(0xffffff, 0.12)),
        hover_border: Some(RED),
        shadow: Vec::new(),
        ..action
      },
      Kind::OutlineDanger => Look {
        bg: None,
        hover_bg: Some(RED_A08.into()),
        text: RED,
        border: Some(hexa(0xfb7185, 0.3)),
        hover_border: Some(RED),
        radius: 12.0,
        pad_x: 16.0,
        pad_y: 11.0,
        size: 13.5,
        weight: W550,
        shadow: Vec::new(),
        full: false,
        ..action
      },
      Kind::Challenge => Look {
        bg: Some(gradient::amber()),
        hover_bg: Some(gradient::amber_hover()),
        text: ON_AMBER,
        radius: 12.0,
        pad_x: 13.0,
        pad_y: 13.0,
        weight: W680,
        shadow: shadow::chal_btn(),
        ..action
      },
      Kind::Soft => raised,
      Kind::Outline => Look {
        bg: None,
        hover_bg: Some(WHITE_A04.into()),
        text: TEXT_DIM,
        border: Some(hexa(0xffffff, 0.1)),
        pad_x: 16.0,
        size: 13.0,
        weight: W550,
        height: Some(38.0),
        ..raised
      },
      Kind::Secondary => Look {
        bg: Some(FIELD.into()),
        hover_bg: Some(WHITE_A04.into()),
        size: 13.0,
        weight: W550,
        full: true,
        height: Some(42.0),
        ..raised
      },
      Kind::Icon => Look {
        text: TEXT_DIM,
        hover_text: Some(TEXT_SOFT),
        pad_x: 0.0,
        width: Some(44.0),
        ..raised
      },
      Kind::Detect => Look {
        text: ACCENT_SOFT,
        weight: W550,
        gap: 6.0,
        ..raised
      },
      Kind::Link => Look {
        bg: None,
        hover_bg: Some(WHITE_A04.into()),
        text: MUTED,
        hover_text: Some(TEXT_SOFT),
        border: None,
        radius: 8.0,
        pad_x: 8.0,
        pad_y: 8.0,
        height: None,
        ..raised
      },
      Kind::Banner => Look {
        hover_bg: None,
        radius: 8.0,
        pad_x: 13.0,
        pad_y: 7.0,
        size: 12.0,
        shadow: Vec::new(),
        full: false,
        ..action
      },
    }
  }
}

/// A button of one [`Kind`]. Its label, icon and tooltip are the caller's.
#[derive(IntoElement)]
pub struct Button {
  id: ElementId,
  kind: Kind,
  label: Option<SharedString>,
  icon: Option<(Icon, f32, f32)>,
  auto: bool,
  compact: bool,
  disabled: bool,
  busy: bool,
  done: bool,
  in_line: bool,
  pad: Option<(f32, f32)>,
  tooltip: Option<SharedString>,
  on_click: Option<Handler>,
}

impl Button {
  pub fn new(id: impl Into<ElementId>, kind: Kind) -> Self {
    Self {
      id: id.into(),
      kind,
      label: None,
      icon: None,
      auto: false,
      compact: false,
      disabled: false,
      busy: false,
      done: false,
      in_line: false,
      pad: None,
      tooltip: None,
      on_click: None,
    }
  }

  pub fn label(mut self, label: impl Into<SharedString>) -> Self {
    self.label = Some(label.into());
    self
  }

  /// A leading icon of `size` px drawn with `stroke`.
  pub fn icon(mut self, icon: Icon, size: f32, stroke: f32) -> Self {
    self.icon = Some((icon, size, stroke));
    self
  }

  /// `.btn-action.auto`: as wide as its label, padding 11 18 (Q15: 1.6.1 stayed full width).
  pub fn auto(mut self) -> Self {
    self.auto = true;
    self
  }

  /// `.update-actions .btn-action`: auto width, 38 high, padding 0 18, radius 11, 13 px, no shadow.
  pub fn compact(mut self) -> Self {
    self.compact = true;
    self
  }

  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }

  /// In flight: the dot animation in place of the label, and no clicks.
  pub fn busy(mut self, busy: bool) -> Self {
    self.busy = busy;
    self
  }

  /// `.svc-secondary.done`: the green confirmation look.
  pub fn done(mut self, done: bool) -> Self {
    self.done = done;
    self
  }

  /// A layout override of the class padding, as the editor footer does (`11 22`).
  pub fn pad(mut self, x: f32, y: f32) -> Self {
    self.pad = Some((x, y));
    self
  }

  /// A link in a line of text, as high as that line, so that both texts have the same baseline.
  pub fn in_line(mut self) -> Self {
    self.in_line = true;
    self.pad(6., 0.)
  }

  pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
    self.tooltip = Some(text.into());
    self
  }

  pub fn on_click(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
    self.on_click = Some(Rc::new(handler));
    self
  }
}

impl RenderOnce for Button {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let mut look = self.kind.look();
    if self.auto {
      look.full = false;
      look.pad_x = 18.0;
      look.pad_y = 11.0;
    }
    if self.compact {
      look.full = false;
      look.height = Some(38.0);
      look.pad_x = 18.0;
      look.pad_y = 0.0;
      look.radius = RADIUS_SM;
      look.size = 13.0;
      look.shadow = Vec::new();
    }
    if let Some((x, y)) = self.pad {
      look.pad_x = x;
      look.pad_y = y;
    }
    if self.done {
      look.bg = Some(gradient::green());
      look.hover_bg = None;
      look.text = ON_GREEN;
      look.border = Some(hexa(0, 0.0));
      look.shadow = shadow::copy_all_done();
    }
    let inactive = self.disabled || self.busy;
    let greyed = self.disabled && self.kind == Kind::Challenge;
    if greyed {
      look.bg = Some(DISABLED_BG.into());
      look.text = GREY;
      look.shadow = Vec::new();
    }
    let focus = focus_handle(&self.id, window, cx);
    let ring = !inactive && keyboard_focused(&focus, window);
    let border = if look.border.is_some() { 1.0 } else { 0.0 };
    // A field has more than its share of the height, for its text. The button beside it takes the height of
    // their row, and on Linux the line of the field too: its own put the text a pixel higher.
    let stretches = matches!(self.kind, Kind::Soft | Kind::Icon | Kind::Detect);
    let line: DefiniteLength = if self.in_line {
      relative(LINE_HEIGHT_TEXT)
    } else if stretches && DESIGN == Design::Linux {
      field::line_height().into()
    } else {
      control_line_height(look.size).into()
    };
    let selector = format!("button-{}", self.id);
    let text = look.text;

    let content: Vec<AnyElement> = if self.busy {
      vec![busy_dots(&self.id, text, cx).into_any_element()]
    } else {
      let icon = self
        .icon
        .map(|(icon, size, stroke)| icons::icon(icon, size, stroke, text).into_any_element());
      let label = self
        .label
        .clone()
        .map(|label| div().whitespace_nowrap().child(label).into_any_element());
      icon.into_iter().chain(label).collect()
    };

    let on_click = self.on_click.clone();
    BaseButton::new(self.id.clone())
      .track_focus(&focus)
      .disabled(inactive)
      .mark(selector)
      .when_some(self.label.clone(), |this, label| this.accessibility_label(label))
      .relative()
      .flex_none()
      .gap(px(look.gap))
      .px(px(look.pad_x))
      .py(px(look.pad_y))
      .rounded(px(look.radius))
      .text_size(text_px(look.size))
      .line_height(line)
      .font_weight(look.weight)
      .text_color(text)
      .when(look.full, |this| this.w_full())
      .when_some(look.width, |this, w| this.w(px(w)))
      .when_some(look.height.filter(|_| !stretches), |this, h| this.h(px(h)))
      .when_some(look.height.filter(|_| stretches), |this, h| this.min_h(px(h)))
      .when_some(look.bg, |this, bg| this.bg(bg))
      .when_some(look.border, |this, border| this.border_1().border_color(border))
      .when(!look.shadow.is_empty(), |this| this.shadow(look.shadow))
      .when(inactive, |this| this.cursor_default())
      .when(!inactive, |this| this.cursor_pointer())
      .when(self.disabled && !greyed, |this| this.opacity(0.6))
      .when(!inactive, |this| {
        this.hover(|style| {
          let style = match look.hover_bg {
            Some(bg) => style.bg(bg),
            None => style,
          };
          let style = match look.hover_text {
            Some(color) => style.text_color(color),
            None => style,
          };
          match look.hover_border {
            Some(color) => style.border_color(color),
            None => style,
          }
        })
      })
      .when_some(self.tooltip, |this, text| this.tooltip(tooltip::build(text)))
      .when_some(on_click, |this, on_click| {
        this.on_click(move |_, window, cx| on_click(window, cx))
      })
      .children(content)
      .when(ring, |this| this.child(focus_ring(look.radius, border)))
  }
}

/// Three dots that light up in turn; still at the middle phase under reduced motion.
fn busy_dots(id: &ElementId, color: Rgba, cx: &App) -> impl IntoElement + use<> {
  let looping = motion::looping(cx);
  div()
    .flex()
    .items_center()
    .gap(px(5.))
    // The line of the label they stand for.
    .h(control_line_height(14.5))
    .children((0..3).map(|i| {
      let dot = div().size(px(5.)).rounded_full().bg(color);
      if looping {
        dot
          .with_animation(
            ElementId::NamedChild(std::sync::Arc::new(id.clone()), format!("dot-{i}").into()),
            Animation::new(Duration::from_millis(1200)).repeat(),
            move |dot, t| dot.opacity(dot_opacity(t, i)),
          )
          .into_any_element()
      } else {
        dot.opacity(0.6).into_any_element()
      }
    }))
}

/// Dot `index`'s opacity at phase `t`: .3 at rest, rising to 1 a fifth of a cycle after the dot before.
pub fn dot_opacity(t: f32, index: usize) -> f32 {
  let phase = (t - index as f32 * 0.2).rem_euclid(1.0);
  let lift = if phase < 0.4 {
    1.0 - (phase - 0.2).abs() / 0.2
  } else {
    0.0
  };
  0.3 + 0.7 * lift
}

/// `.copy-btn`: copies `text` to the clipboard and shows a green check for 1.5 s. In a row it stretches
/// to the row's height, as `.step-cmd-row` does.
#[derive(IntoElement)]
pub struct CopyButton {
  id: ElementId,
  text: SharedString,
  tooltip: SharedString,
}

impl CopyButton {
  pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>, tooltip: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      text: text.into(),
      tooltip: tooltip.into(),
    }
  }
}

/// How long ago a copy happened, kept per copy button.
#[derive(Default)]
pub struct Copied {
  done: bool,
  _reset: Option<Task<()>>,
}

impl Copied {
  pub fn done(&self) -> bool {
    self.done
  }
}

impl RenderOnce for CopyButton {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let key = ElementId::NamedChild(std::sync::Arc::new(self.id.clone()), "copied".into());
    let state = window.use_keyed_state(key, cx, |_, _| Copied::default());
    let done = state.read(cx).done;
    let focus = focus_handle(&self.id, window, cx);
    let ring = keyboard_focused(&focus, window);
    let selector = format!("button-{}", self.id);
    let text = self.text.clone();
    BaseButton::new(self.id.clone())
      .track_focus(&focus)
      .mark(selector)
      .accessibility_label(self.tooltip.clone())
      .relative()
      .flex_none()
      .w(px(38.))
      .min_h(px(38.))
      .rounded(px(9.))
      .border_1()
      .border_color(LINE)
      .bg(FIELD)
      .text_color(if done { GREEN } else { MUTED })
      .cursor_pointer()
      .hover(|style| style.bg(WHITE_A06).text_color(if done { GREEN } else { TEXT_SOFT }))
      .tooltip(tooltip::build(self.tooltip))
      .on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        state.update(cx, |state, cx| {
          state.done = true;
          state._reset = Some(cx.spawn(async move |state, cx| {
            cx.background_executor().timer(motion::COPY_FEEDBACK).await;
            let _ = state.update(cx, |state, cx| {
              state.done = false;
              cx.notify();
            });
          }));
          cx.notify();
        });
      })
      .child(if done {
        icons::icon(Icon::Check, 15., 1.8, GREEN)
      } else {
        icons::icon(Icon::Copy, 15., 1.8, MUTED)
      })
      .when(ring, |this| this.child(focus_ring(9.0, 1.0)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_dots_light_up_in_turn() {
    assert!((dot_opacity(0.2, 0) - 1.0).abs() < 1e-6);
    assert!((dot_opacity(0.4, 1) - 1.0).abs() < 1e-6);
    assert!((dot_opacity(0.6, 2) - 1.0).abs() < 1e-6);
    assert!((dot_opacity(0.8, 0) - 0.3).abs() < 1e-6);
    for t in [0.0, 0.13, 0.5, 0.99] {
      for i in 0..3 {
        let o = dot_opacity(t, i);
        assert!((0.3..=1.0).contains(&o), "{t} {i} {o}");
      }
    }
  }

  #[test]
  fn every_class_keeps_its_radius_width_and_shadow() {
    assert_eq!(Kind::Action.look().radius, 13.0);
    assert_eq!(Kind::Challenge.look().radius, 12.0);
    assert_eq!(Kind::Icon.look().width, Some(44.0));
    assert!(Kind::Action.look().full && !Kind::Banner.look().full);
    assert!(Kind::Ghost.look().shadow.is_empty());
  }
}
