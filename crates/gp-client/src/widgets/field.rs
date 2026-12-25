//! Text, password and search inputs (1.10): gpui-base `InputState` in our `Field`, which owns the
//! placeholder colour, the masking and the localized context menu.
//!
//! The placeholder colour is a required argument (C13): `--hint` for `input.field` (master PIN,
//! editor fields), [`PLACEHOLDER_UA`](crate::theme::tokens::PLACEHOLDER_UA) for the setup PINs, the
//! PIN challenge, the MFA response and the dropdown search.

use std::rc::Rc;

use gpui_kit::base::input::{self, Input, InputEditorStyle, InputEvent, InputState};
use gpui_kit::{
  App, AppContext, Context, Entity, FocusHandle, Focusable, InteractiveElement, IntoElement, MouseButton,
  ParentElement, Pixels, Point, RenderOnce, Rgba, SharedString, StatefulInteractiveElement, Styled, Subscription,
  TextAlign, Window, div, relative,
};

use gpui_kit::prelude::FluentBuilder as _;

use super::icons::{self, Icon};
use super::{Handler, Mark as _, halo, keyboard_focused, menu};
use crate::i18n;
use crate::theme::tokens::*;
use crate::theme::{exact, fonts, px, text_px, text_size};

/// An edit the context menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
  Cut,
  Copy,
  Paste,
  SelectAll,
}

impl Edit {
  fn label(self) -> &'static str {
    match self {
      Edit::Cut => i18n::menu_cut(),
      Edit::Copy => i18n::menu_copy(),
      Edit::Paste => i18n::menu_paste(),
      Edit::SelectAll => i18n::menu_select_all(),
    }
  }

  fn run(self, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    match self {
      Edit::Cut => focus.dispatch_action(&input::Cut, window, cx),
      Edit::Copy => focus.dispatch_action(&input::Copy, window, cx),
      Edit::Paste => focus.dispatch_action(&input::Paste, window, cx),
      Edit::SelectAll => focus.dispatch_action(&input::SelectAll, window, cx),
    }
  }
}

/// A context menu row: what it does and whether it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
  pub edit: Edit,
  pub enabled: bool,
}

/// The rows for an input: a masked field offers only Paste, so its value never leaves it.
pub fn items(capabilities: input::InputContextMenuCapabilities) -> Vec<Item> {
  let editable = capabilities.is_editable();
  if capabilities.is_masked() {
    return vec![Item {
      edit: Edit::Paste,
      enabled: editable,
    }];
  }
  let copyable = capabilities.is_copyable();
  vec![
    Item {
      edit: Edit::Cut,
      enabled: editable && copyable,
    },
    Item {
      edit: Edit::Copy,
      enabled: copyable,
    },
    Item {
      edit: Edit::Paste,
      enabled: editable,
    },
    Item {
      edit: Edit::SelectAll,
      enabled: !capabilities.is_disabled(),
    },
  ]
}

struct ContextMenu {
  position: Point<Pixels>,
  items: Vec<Item>,
  highlighted: Option<usize>,
}

/// The input and its context menu. Create with `cx.new(|cx| FieldState::new(window, cx, |s| s))`.
pub struct FieldState {
  input: Entity<InputState>,
  menu: Option<ContextMenu>,
  menu_focus: FocusHandle,
  placeholder: SharedString,
  on_submit: Option<Handler>,
  _subscriptions: Vec<Subscription>,
}

impl FieldState {
  /// `build` configures the input: `.masked(true)`, [`max_chars`], `.default_value(..)`.
  pub fn new(window: &mut Window, cx: &mut Context<Self>, build: impl FnOnce(InputState) -> InputState) -> Self {
    let input = cx.new(|cx| build(InputState::new(window, cx)));
    let field = cx.entity().downgrade();
    input.update(cx, |state, _| {
      state.on_context_menu(Rc::new(move |_, capabilities, position, window, cx| {
        let _ = field.update(cx, |field, cx| field.open_menu(capabilities, position, window, cx));
      }));
    });
    let submit = cx.subscribe_in(&input, window, |field, _, event, window, cx| {
      if let InputEvent::PressEnter { .. } = event
        && let Some(on_submit) = field.on_submit.clone()
      {
        on_submit(window, cx);
      }
    });
    Self {
      input,
      menu: None,
      menu_focus: cx.focus_handle(),
      placeholder: SharedString::default(),
      on_submit: None,
      _subscriptions: vec![submit],
    }
  }

  pub fn input(&self) -> &Entity<InputState> {
    &self.input
  }

  pub fn value(&self, cx: &App) -> SharedString {
    self.input.read(cx).value()
  }

  pub fn set_value(&self, value: impl Into<SharedString>, window: &mut Window, cx: &mut App) {
    let value: SharedString = value.into();
    self
      .input
      .update(cx, |state, cx| state.set_value(value.to_string(), window, cx));
  }

  pub fn focus_handle(&self, cx: &App) -> FocusHandle {
    self.input.read(cx).focus_handle(cx)
  }

  pub fn focus(&self, window: &mut Window, cx: &mut App) {
    self.focus_handle(cx).focus(window, cx);
  }

  /// What Enter does in this field (Enter submits on the lock, setup, PIN and MFA fields).
  pub fn set_on_submit(&mut self, on_submit: Option<Handler>) {
    self.on_submit = on_submit;
  }

  pub fn menu_open(&self) -> bool {
    self.menu.is_some()
  }

  /// The context menu's rows while it is open.
  pub fn menu_items(&self) -> Option<Vec<Item>> {
    self.menu.as_ref().map(|menu| menu.items.clone())
  }

  fn open_menu(
    &mut self,
    capabilities: input::InputContextMenuCapabilities,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) {
    self.menu = Some(ContextMenu {
      position,
      items: items(capabilities),
      highlighted: None,
    });
    let menu_focus = self.menu_focus.clone();
    self
      .input
      .update(cx, |input, cx| input.set_selection_focus(Some(menu_focus), cx));
    self.menu_focus.focus(window, cx);
    cx.notify();
  }

  fn close_menu(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
    if self.menu.take().is_some() {
      self.input.update(cx, |input, cx| input.set_selection_focus(None, cx));
      if refocus {
        self.focus(window, cx);
      }
      cx.notify();
    }
  }

  fn run(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    let Some(item) = self.menu.as_ref().and_then(|menu| menu.items.get(index).copied()) else {
      return;
    };
    if !item.enabled {
      return;
    }
    self.close_menu(true, window, cx);
    let focus = self.focus_handle(cx);
    item.edit.run(&focus, window, cx);
  }

  fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
    if let Some(menu) = self.menu.as_mut() {
      let enabled: Vec<usize> = (0..menu.items.len()).filter(|i| menu.items[*i].enabled).collect();
      let at = menu.highlighted.and_then(|h| enabled.iter().position(|i| *i == h));
      menu.highlighted = menu::step(at, enabled.len(), delta).map(|i| enabled[i]);
      cx.notify();
    }
  }

  fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if let Some(index) = self.menu.as_ref().and_then(|menu| menu.highlighted) {
      self.run(index, window, cx);
    }
  }
}

/// The field's chrome per 1.6.1 class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
  /// `input.field`: editor fields, the master PIN.
  Field,
  /// `.field.mono`: real monospace (M20).
  Mono,
  /// `.field.pin-input`: the lock screen's master PIN, centred, 13.5 px (Q16, C9).
  Pin,
  /// `.vault-input`: the setup PINs.
  Vault,
  /// `.chal-input`: the smart-card PIN challenge and the gateway sign-in fields.
  Challenge,
  /// The MFA card's one response field: Adwaita Mono at the code box size, the box row's height (5.1).
  Mfa,
  /// `.dd-search`.
  Search,
}

struct Chrome {
  radius: f32,
  pad_x: f32,
  pad_y: f32,
  size: f32,
  text: Rgba,
  border: Rgba,
  focus_border: Rgba,
  ring: Rgba,
  mono: bool,
  centred: bool,
  height: Option<f32>,
}

impl Look {
  fn chrome(self) -> Chrome {
    let base = Chrome {
      radius: RADIUS_SM,
      pad_x: 12.0,
      pad_y: 11.0,
      size: 13.5,
      text: TEXT,
      border: LINE,
      focus_border: FOCUS_BORDER,
      ring: RING_ACCENT,
      mono: false,
      centred: false,
      height: None,
    };
    let vault = Chrome {
      radius: 12.0,
      pad_x: 13.0,
      pad_y: 12.0,
      size: 14.0,
      text: TEXT_HEADING,
      border: hexa(0xffffff, 0.1),
      focus_border: ACCENT,
      ring: RING_ACCENT_STRONG,
      ..base
    };
    match self {
      Look::Field => base,
      Look::Mono => Chrome {
        size: 13.0,
        mono: true,
        ..base
      },
      Look::Pin => Chrome { centred: true, ..base },
      Look::Vault => vault,
      Look::Challenge => Chrome {
        focus_border: YELLOW,
        ring: RING_AMBER,
        ..vault
      },
      Look::Mfa => Chrome {
        focus_border: YELLOW,
        ring: RING_AMBER,
        size: 20.0,
        mono: true,
        centred: true,
        height: Some(50.0),
        border: hexa(0xffffff, 0.12),
        radius: RADIUS_SM,
        ..vault
      },
      Look::Search => Chrome {
        radius: 8.0,
        pad_x: 10.0,
        pad_y: 8.0,
        size: 12.5,
        text: TEXT,
        border: hexa(0xffffff, 0.1),
        focus_border: ACCENT,
        ring: RING_ACCENT_STRONG,
        ..base
      },
    }
  }
}

/// The height of a [`Look::Search`] field: its line of text, its padding and its borders.
pub fn search_height() -> Pixels {
  let chrome = Look::Search.chrome();
  exact((text_size(chrome.size) * LINE_HEIGHT_CONTROL).round() + 2.0) + px(2.0 * chrome.pad_y)
}

/// The line of text of a field that has a button beside it.
pub fn line_height() -> Pixels {
  exact(text_size(Look::Mono.chrome().size) * LINE_HEIGHT_CONTROL)
}

/// Limits a field to `max` characters (the setup PINs and the PIN challenge take 63, C9).
pub fn max_chars(max: usize) -> impl Fn(&str, &mut App) -> bool + 'static {
  move |value, _| value.chars().count() <= max
}

#[derive(IntoElement)]
pub struct Field {
  state: Entity<FieldState>,
  placeholder: SharedString,
  placeholder_color: Rgba,
  look: Look,
  leading: Option<Icon>,
}

impl Field {
  /// Every field chooses its placeholder colour (C13).
  pub fn new(state: &Entity<FieldState>, placeholder: impl Into<SharedString>, placeholder_color: Rgba) -> Self {
    Self {
      state: state.clone(),
      placeholder: placeholder.into(),
      placeholder_color,
      look: Look::Field,
      leading: None,
    }
  }

  pub fn look(mut self, look: Look) -> Self {
    self.look = look;
    self
  }

  /// `.field-icon`: a glyph 12 px in from the left, the text after it at 36 (ui-manager 4.3).
  pub fn leading(mut self, icon: Icon) -> Self {
    self.leading = Some(icon);
    self
  }
}

fn editor_style(chrome: &Chrome, placeholder_color: Rgba) -> InputEditorStyle {
  InputEditorStyle {
    foreground: chrome.text.into(),
    muted_foreground: placeholder_color.into(),
    selection: SELECTION.into(),
    caret: chrome.text.into(),
    ..InputEditorStyle::default()
  }
}

impl RenderOnce for Field {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let chrome = self.look.chrome();
    let placeholder = self.placeholder.clone();
    let style = editor_style(&chrome, self.placeholder_color);
    let align = if chrome.centred {
      TextAlign::Center
    } else {
      TextAlign::Left
    };
    self.state.update(cx, |field, cx| {
      let changed = field.placeholder != placeholder;
      field.placeholder = placeholder.clone();
      field.input.update(cx, |input, cx| {
        input.set_editor_style(style);
        if changed {
          input.set_placeholder(placeholder, window, cx);
        }
        if input.presentation().text_align() != align {
          input.set_text_align(align, cx);
        }
      });
    });
    let field = self.state.read(cx);
    let input = field.input.clone();
    let focus = input.read(cx).focus_handle(cx);
    let focused = focus.is_focused(window) || field.menu.is_some();
    let menu = field
      .menu
      .as_ref()
      .map(|menu| render_menu(&self.state, menu, &field.menu_focus, window));

    let frame = div()
      .id("field")
      .relative()
      .w_full()
      .flex()
      .items_center()
      .bg(FIELD)
      .border_1()
      .border_color(if focused { chrome.focus_border } else { chrome.border })
      .rounded(px(chrome.radius))
      .px(px(chrome.pad_x))
      .py(px(chrome.pad_y))
      .text_size(text_px(chrome.size))
      .line_height(relative(LINE_HEIGHT_CONTROL))
      .text_color(chrome.text)
      .cursor_text()
      .when_some(chrome.height, |this, h| this.h(px(h)).py_0())
      .when(chrome.mono, |this| this.font_family(fonts::MONO_FAMILY))
      .when(self.look == Look::Mfa, |this| this.font_weight(W600))
      .when(self.look == Look::Pin, |this| this.font_features(tabular_nums()))
      .on_mouse_down(MouseButton::Left, move |_, window, cx| focus.focus(window, cx))
      .when_some(self.leading, |this, icon| {
        this.pl(px(36.)).child(
          div()
            .absolute()
            .left(px(12.))
            .top_0()
            .bottom_0()
            .flex()
            .items_center()
            .child(icons::icon(icon, 15., 1.8, HINT)),
        )
      })
      .child(div().flex_1().min_w_0().child(Input::new(&input)))
      .when(focused, |this| this.child(halo(chrome.radius, chrome.ring, 1.0)));
    div().w_full().child(frame).children(menu)
  }
}

fn render_menu(
  state: &Entity<FieldState>,
  menu: &ContextMenu,
  focus: &FocusHandle,
  window: &Window,
) -> impl IntoElement + use<> {
  let keyboard = keyboard_focused(focus, window);
  let rows = menu.items.iter().enumerate().map(|(index, item)| {
    let highlighted = keyboard && menu.highlighted == Some(index);
    let state = state.clone();
    let row = div()
      .id(("field-menu-item", index))
      .mark(format!("field-menu-item-{index}"))
      .relative()
      .px(px(11.))
      .py(px(8.))
      .rounded(px(8.))
      .text_size(text_px(13.))
      .text_color(if item.enabled { MENU_OPTION_TEXT } else { TEXT_HELP })
      .child(item.edit.label())
      .when(item.enabled, |row| {
        row
          .cursor_pointer()
          .hover(|s| s.bg(menu::ROW_HOVER))
          .on_click(move |_, window, cx| state.update(cx, |field, cx| field.run(index, window, cx)))
      });
    menu::highlight(row, 8.0, highlighted)
  });
  let on = |f: fn(&mut FieldState, &mut Window, &mut Context<FieldState>)| {
    let state = state.clone();
    move |window: &mut Window, cx: &mut App| state.update(cx, |field, cx| f(field, window, cx))
  };
  let (up, down, first, last) = (
    on(|f, _, cx| f.move_highlight(-1, cx)),
    on(|f, _, cx| f.move_highlight(1, cx)),
    on(|f, _, cx| f.move_highlight(isize::MIN, cx)),
    on(|f, _, cx| f.move_highlight(isize::MAX, cx)),
  );
  let confirm = on(|f, window, cx| f.confirm(window, cx));
  let dismiss = on(|f, window, cx| f.close_menu(true, window, cx));
  let outside = on(|f, window, cx| f.close_menu(false, window, cx));
  let scroll = on(|f, window, cx| f.close_menu(false, window, cx));
  menu::at(
    menu.position,
    menu::surface()
      .id("field-menu")
      .debug_selector(|| "field-menu".into())
      .relative()
      .min_w(px(150.))
      .key_context(menu::LIST_KEYS)
      .track_focus(focus)
      .on_action(move |_: &menu::Up, window, cx| up(window, cx))
      .on_action(move |_: &menu::Down, window, cx| down(window, cx))
      .on_action(move |_: &menu::First, window, cx| first(window, cx))
      .on_action(move |_: &menu::Last, window, cx| last(window, cx))
      .on_action(move |_: &menu::Confirm, window, cx| confirm(window, cx))
      .on_action(move |_: &menu::Dismiss, window, cx| dismiss(window, cx))
      .on_mouse_down_out(move |_, window, cx| outside(window, cx))
      .child(menu::close_on_outside_scroll(scroll))
      .children(rows),
  )
}

#[cfg(test)]
mod tests {
  use gpui_kit::base::input::InputContextMenuCapabilities;

  use super::*;

  fn edits(items: &[Item]) -> Vec<(Edit, bool)> {
    items.iter().map(|i| (i.edit, i.enabled)).collect()
  }

  #[test]
  fn a_masked_field_offers_only_paste() {
    let masked = InputContextMenuCapabilities::new().masked(true).selection(true);
    assert_eq!(edits(&items(masked)), [(Edit::Paste, true)]);
    let readonly = masked.readonly(true);
    assert_eq!(edits(&items(readonly)), [(Edit::Paste, false)]);
  }

  #[test]
  fn cut_and_copy_need_a_selection() {
    let plain = InputContextMenuCapabilities::new();
    assert_eq!(
      edits(&items(plain)),
      [
        (Edit::Cut, false),
        (Edit::Copy, false),
        (Edit::Paste, true),
        (Edit::SelectAll, true)
      ]
    );
    let selected = plain.selection(true);
    assert_eq!(
      edits(&items(selected)),
      [
        (Edit::Cut, true),
        (Edit::Copy, true),
        (Edit::Paste, true),
        (Edit::SelectAll, true)
      ]
    );
    let readonly = selected.readonly(true);
    assert_eq!(
      edits(&items(readonly)),
      [
        (Edit::Cut, false),
        (Edit::Copy, true),
        (Edit::Paste, false),
        (Edit::SelectAll, true)
      ]
    );
  }

  #[test]
  fn the_menu_reads_the_catalog() {
    i18n::with_locale(i18n::Locale::En, || {
      let labels: Vec<_> = [Edit::Cut, Edit::Copy, Edit::Paste, Edit::SelectAll]
        .map(Edit::label)
        .to_vec();
      assert_eq!(labels, ["Cut", "Copy", "Paste", "Select all"]);
    });
  }
}
