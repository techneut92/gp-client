//! Dropdowns (1.10): the `.dd-trigger` select, the identity picker (`.id-trigger`) and the
//! certificate picker (`.pin-card`) on one state. The menu hangs below its trigger, flips above it
//! and clamps at the window edge (Q14, M13). Up and Down open a closed trigger; in the menu the
//! arrow keys, Home, End, Enter and Escape work (Q20, S12), and a scroll inside its own list keeps
//! it open while any other scroll closes it. The menu also closes when its trigger moves or stops
//! being drawn, and a disabled dropdown does not open by any path.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::input::InputEvent;
use gpui_kit::base::{Button as BaseButton, ElementExt as _, Transition, transition};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, AppContext as _, Bounds, Context, ElementId, Entity, EventEmitter, FocusHandle, InteractiveElement,
  IntoElement, ParentElement, Pixels, RenderOnce, ScrollHandle, SharedString, StatefulInteractiveElement, Styled,
  Subscription, Transformation, Window, div, percentage, relative,
};

use super::field::{self, Field, FieldState};
use super::icons::{self, Icon};
use super::scroll::ScrollArea;
use super::{Mark as _, focus_ring, halo, keyboard_focused, menu};
use crate::i18n;
use crate::theme::tokens::*;
use crate::theme::{control_line_height, exact, gradient, motion, px, shadow, text_px};

/// One option: what it stands for, its label, an optional sub-line and, in the identity and
/// certificate pickers, its icon.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
  pub value: SharedString,
  pub label: SharedString,
  pub sub: Option<SharedString>,
  pub icon: Option<Icon>,
}

impl Choice {
  pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
    Self {
      value: value.into(),
      label: label.into(),
      sub: None,
      icon: None,
    }
  }

  pub fn sub(mut self, sub: impl Into<SharedString>) -> Self {
    self.sub = Some(sub.into());
    self
  }

  pub fn icon(mut self, icon: Icon) -> Self {
    self.icon = Some(icon);
    self
  }

  /// The search looks at neither case nor accents.
  fn matches(&self, query: &str) -> bool {
    let query = i18n::folded(query.trim());
    let found = |text: &SharedString| i18n::folded(text).contains(&query);
    found(&self.label) || self.sub.as_ref().is_some_and(found)
  }
}

/// The trigger and menu chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
  /// `.dd-trigger` and `.dd-opt`.
  Select,
  /// `.id-trigger` with the avatar, and `.id-item` rows.
  Identity,
  /// `.pin-card` and `.pin-opt`: opens only with a choice that is not selected, its chevron does not turn.
  Certificate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropdownEvent {
  /// The user picked the choice with this value.
  Changed(SharedString),
}

/// The choices, the selection and the open menu. Create with
/// `cx.new(|cx| DropdownState::new(choices, selected, cx))`, plus `.searchable(window, cx)` for
/// the search field.
pub struct DropdownState {
  choices: Vec<Choice>,
  selected: Option<usize>,
  open: bool,
  disabled: bool,
  highlighted: Option<usize>,
  query: String,
  search: Option<Entity<FieldState>>,
  trigger_focus: FocusHandle,
  list_focus: FocusHandle,
  trigger_bounds: Rc<Cell<Bounds<Pixels>>>,
  scroll: ScrollHandle,
  _subscriptions: Vec<Subscription>,
}

impl EventEmitter<DropdownEvent> for DropdownState {}

impl DropdownState {
  pub fn new(choices: Vec<Choice>, selected: Option<&str>, cx: &mut Context<Self>) -> Self {
    let selected = selected.and_then(|value| choices.iter().position(|c| c.value.as_ref() == value));
    Self {
      choices,
      selected,
      open: false,
      disabled: false,
      highlighted: None,
      query: String::new(),
      search: None,
      trigger_focus: cx.focus_handle(),
      list_focus: cx.focus_handle(),
      trigger_bounds: Rc::default(),
      scroll: ScrollHandle::new(),
      _subscriptions: Vec::new(),
    }
  }

  /// Adds the search field: it takes the focus on open, filters on label and sub-line, and leaves
  /// the arrow keys, Enter and Escape to the menu.
  pub fn searchable(mut self, window: &mut Window, cx: &mut Context<Self>) -> Self {
    let search = cx.new(|cx| FieldState::new(window, cx, |input| input));
    let input = search.read(cx).input().clone();
    let subscription = cx.subscribe_in(&input, window, |this, input, event, _, cx| {
      let query = input.read(cx).value();
      if let InputEvent::Change = event
        && query.as_ref() != this.query
      {
        this.query = query.to_string();
        this.highlighted = None;
        this.scroll.set_offset(Default::default());
        cx.notify();
      }
    });
    self.search = Some(search);
    self._subscriptions.push(subscription);
    self
  }

  pub fn choices(&self) -> &[Choice] {
    &self.choices
  }

  /// Replaces the choices and keeps the selection by value. Notifies only on a change, so a view may
  /// call it on every render.
  pub fn set_choices(&mut self, choices: Vec<Choice>, cx: &mut Context<Self>) {
    if choices == self.choices {
      return;
    }
    let value = self.selected_value();
    self.selected = value.and_then(|value| choices.iter().position(|c| c.value == value));
    self.choices = choices;
    self.highlighted = None;
    cx.notify();
  }

  pub fn selected(&self) -> Option<&Choice> {
    self.selected.and_then(|i| self.choices.get(i))
  }

  pub fn selected_value(&self) -> Option<SharedString> {
    self.selected().map(|c| c.value.clone())
  }

  /// Selects by value without an event (the store changed it).
  pub fn select(&mut self, value: Option<&str>, cx: &mut Context<Self>) {
    let selected = value.and_then(|value| self.choices.iter().position(|c| c.value.as_ref() == value));
    if selected != self.selected {
      self.selected = selected;
      cx.notify();
    }
  }

  pub fn is_open(&self) -> bool {
    self.open
  }

  pub fn query(&self) -> &str {
    &self.query
  }

  /// The indices of the choices the search lets through, in order.
  pub fn visible(&self) -> Vec<usize> {
    (0..self.choices.len())
      .filter(|i| self.choices[*i].matches(&self.query))
      .collect()
  }

  /// The choice the keyboard points at.
  pub fn highlighted(&self) -> Option<&Choice> {
    let visible = self.visible();
    self
      .highlighted
      .and_then(|h| visible.get(h))
      .and_then(|i| self.choices.get(*i))
  }

  pub fn trigger_focus(&self) -> &FocusHandle {
    &self.trigger_focus
  }

  pub fn search(&self) -> Option<&Entity<FieldState>> {
    self.search.as_ref()
  }

  /// Opens the menu, unless it is open or its trigger was drawn disabled.
  pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.open || self.disabled {
      return;
    }
    self.open = true;
    self.query.clear();
    if let Some(search) = &self.search {
      search.update(cx, |search, cx| {
        search.set_value("", window, cx);
        search.focus(window, cx);
      });
    } else {
      self.list_focus.focus(window, cx);
    }
    let visible = self.visible();
    self.highlighted = self.selected.and_then(|s| visible.iter().position(|i| *i == s));
    self.scroll.set_offset(Default::default());
    if let Some(h) = self.highlighted {
      self.scroll.scroll_to_item(h);
    }
    cx.notify();
  }

  /// Closes the menu; `refocus` puts the focus back on the trigger (keyboard close and pick).
  pub fn close(&mut self, refocus: bool, window: &mut Window, cx: &mut Context<Self>) {
    if !self.open {
      return;
    }
    self.open = false;
    self.highlighted = None;
    if refocus {
      self.trigger_focus.focus(window, cx);
    }
    cx.notify();
  }

  pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    if self.open {
      self.close(true, window, cx);
    } else {
      self.open(window, cx);
    }
  }

  /// Closes the menu of a trigger that moved; a focus in the menu goes back to the trigger.
  fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let search = self.search.as_ref().map(|search| search.read(cx).focus_handle(cx));
    let inside = self.list_focus.is_focused(window) || search.is_some_and(|search| search.is_focused(window));
    self.close(inside, window, cx);
  }

  /// Closes the menu without touching the focus: its trigger is gone.
  fn dismiss(&mut self, cx: &mut Context<Self>) {
    if self.open {
      self.open = false;
      self.highlighted = None;
      cx.notify();
    }
  }

  /// What the trigger tells its state as it renders: whether it is disabled, and whether it was just
  /// mounted, that is not drawn in the frame before. Either closes the menu, in this frame already.
  fn sync(&mut self, disabled: bool, mounted: bool) {
    self.disabled = disabled;
    if disabled || mounted {
      self.open = false;
      self.highlighted = None;
    }
  }

  fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) {
    let len = self.visible().len();
    self.highlighted = menu::step(self.highlighted, len, delta);
    if let Some(h) = self.highlighted {
      self.scroll.scroll_to_item(h);
    }
    cx.notify();
  }

  fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
    let visible = self.visible();
    if let Some(index) = self.highlighted.and_then(|h| visible.get(h).copied()) {
      self.pick(index, window, cx);
    }
  }

  /// Picks choice `index`: selects it, tells the subscribers, closes and refocuses the trigger.
  pub fn pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
    let Some(value) = self.choices.get(index).map(|c| c.value.clone()) else {
      return;
    };
    self.selected = Some(index);
    cx.emit(DropdownEvent::Changed(value));
    self.close(true, window, cx);
  }
}

/// The avatar letter: the first character of the trimmed name, upper-cased, `?` for an empty one.
pub fn avatar_letter(name: &str) -> String {
  name
    .trim()
    .chars()
    .next()
    .map_or_else(|| "?".to_owned(), |c| c.to_uppercase().collect())
}

#[derive(IntoElement)]
pub struct Dropdown {
  id: ElementId,
  state: Entity<DropdownState>,
  look: Look,
  placeholder: SharedString,
  placeholder_sub: Option<SharedString>,
  search_placeholder: SharedString,
  empty: SharedString,
  disabled: bool,
}

impl Dropdown {
  /// `placeholder` shows while nothing is selected (`common_select`; the identity picker's
  /// `main_no_identity`).
  pub fn new(id: impl Into<ElementId>, state: &Entity<DropdownState>, placeholder: impl Into<SharedString>) -> Self {
    Self {
      id: id.into(),
      state: state.clone(),
      look: Look::Select,
      placeholder: placeholder.into(),
      placeholder_sub: None,
      search_placeholder: SharedString::default(),
      empty: SharedString::default(),
      disabled: false,
    }
  }

  pub fn look(mut self, look: Look) -> Self {
    self.look = look;
    self
  }

  /// The identity picker's second line while nothing is selected (`main_add_one_to_connect`).
  pub fn placeholder_sub(mut self, sub: impl Into<SharedString>) -> Self {
    self.placeholder_sub = Some(sub.into());
    self
  }

  /// The search field's placeholder and the text for no match.
  pub fn search_texts(mut self, placeholder: impl Into<SharedString>, empty: impl Into<SharedString>) -> Self {
    self.search_placeholder = placeholder.into();
    self.empty = empty.into();
    self
  }

  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }
}

const SELECT_RADIUS: f32 = RADIUS_SM;
const CERTIFICATE_MAX_HEIGHT: f32 = 246.0;

impl RenderOnce for Dropdown {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let state = self.state.read(cx);
    let settled = self.look == Look::Certificate && state.choices.len() <= usize::from(state.selected.is_some());
    let disabled = self.disabled || settled;
    let mut mounted = false;
    let drawn = window.use_keyed_state(
      ElementId::NamedChild(Arc::new(self.id.clone()), "drawn".into()),
      cx,
      |_, _| mounted = true,
    );
    if mounted {
      let state = self.state.downgrade();
      cx.observe_release(&drawn, move |_, cx| {
        let _ = state.update(cx, |state, cx| state.dismiss(cx));
      })
      .detach();
    }
    self.state.update(cx, |state, _| state.sync(disabled, mounted));
    let state = self.state.read(cx);
    let open = state.open;
    let trigger_focus = state.trigger_focus.clone();
    let bounds = state.trigger_bounds.clone();
    let selected = state.selected().cloned();
    let ring = !open && !disabled && keyboard_focused(&trigger_focus, window);
    let chevron_turn = if self.look == Look::Certificate {
      0.0
    } else {
      let id = ElementId::NamedChild(Arc::new(self.id.clone()), "chevron".into());
      let target = if open { 0.5 } else { 0.0 };
      transition(
        id,
        target,
        Transition::new(motion::T_CHEVRON).ease(motion::ease()),
        window,
        cx,
      )
    };
    let chevron = (!settled).then(|| {
      icons::icon(Icon::ChevronDown, 12., 1.8, TEXT_SUBTLE)
        .with_transformation(Transformation::rotate(percentage(chevron_turn)))
    });

    let body: Vec<AnyElement> = match self.look {
      Look::Select => vec![
        div()
          .flex_1()
          .min_w_0()
          .truncate()
          .text_color(if selected.is_some() { TEXT } else { HINT })
          .child(selected.as_ref().map_or(self.placeholder.clone(), |c| c.label.clone()))
          .into_any_element(),
      ],
      Look::Identity => identity_body(
        format!("{}-avatar", self.id),
        selected.as_ref(),
        &self.placeholder,
        self.placeholder_sub.clone(),
      ),
      Look::Certificate => certificate_body(selected.as_ref(), &self.placeholder, self.placeholder_sub.clone()),
    };

    let state_entity = self.state.clone();
    let on_open = self.state.clone();
    let selector = format!("dropdown-{}", self.id);
    let radius = SELECT_RADIUS;
    let trigger = BaseButton::new(self.id.clone())
      .track_focus(&trigger_focus)
      .disabled(disabled)
      .mark(selector)
      .when(!open && !disabled, |this| {
        this
          .key_context(menu::TRIGGER_CONTEXT)
          .on_action(move |_: &menu::Open, window, cx| on_open.update(cx, |state, cx| state.open(window, cx)))
      })
      .relative()
      .w_full()
      .justify_start()
      .line_height(relative(LINE_HEIGHT_CONTROL))
      .bg(FIELD)
      .border_1()
      .rounded(px(radius))
      .when(self.disabled, |this| this.opacity(0.6))
      .cursor(if disabled {
        gpui_kit::CursorStyle::Arrow
      } else {
        gpui_kit::CursorStyle::PointingHand
      })
      .map(|this| match self.look {
        Look::Select => this
          .gap(px(10.))
          .px(px(12.))
          .py(px(11.))
          .text_size(text_px(13.))
          .border_color(if open { FOCUS_BORDER } else { LINE }),
        Look::Identity => this
          .gap(px(12.))
          .px(px(12.))
          .py(px(9.))
          .border_color(if open { FOCUS_BORDER } else { LINE }),
        Look::Certificate => {
          this
            .gap(px(11.))
            .px(px(12.))
            .py(px(10.))
            .border_color(if open { FOCUS_BORDER } else { hexa(0xffffff, 0.07) })
        }
      })
      .on_click(move |_, window, cx| state_entity.update(cx, |state, cx| state.toggle(window, cx)))
      .children(body)
      .children(chevron.map(|chevron| div().flex_none().ml_auto().child(chevron)))
      .when(open, |this| this.child(halo(radius, RING_ACCENT, 1.0)))
      .when(ring, |this| this.child(focus_ring(radius, 1.0)));

    let menu = open.then(|| self.render_menu(window, cx));
    let moved = self.state.clone();
    div()
      .relative()
      .w_full()
      .child(trigger)
      .on_prepaint(move |b, window, cx| {
        if bounds.replace(b) != b && open {
          let state = moved.clone();
          window.defer(cx, move |window, cx| {
            state.update(cx, |state, cx| state.moved(window, cx))
          });
        }
      })
      .children(menu)
  }
}

impl Dropdown {
  fn render_menu(&self, window: &mut Window, cx: &mut App) -> AnyElement {
    let state = self.state.read(cx);
    let trigger = state.trigger_bounds.get();
    let keyboard = window.last_input_was_keyboard();
    let visible = state.visible();
    let search = state.search.clone();
    let scroll = state.scroll.clone();
    let list_focus = state.list_focus.clone();
    let max_h = if self.look == Look::Certificate {
      CERTIFICATE_MAX_HEIGHT
    } else {
      menu::MAX_HEIGHT
    };
    let max_h = px(max_h).min(menu::room(trigger, window.viewport_size().height));
    // What the padding, the borders and the search field leave of the menu.
    let mut list_max = max_h - px(2.0 * menu::PADDING) - exact(2.0);
    if search.is_some() {
      list_max -= field::search_height() + px(menu::PADDING);
    }

    let rows: Vec<AnyElement> = if visible.is_empty() {
      vec![
        div()
          .p(px(11.))
          .text_size(text_px(12.))
          .text_color(TEXT_HELP)
          .text_center()
          .child(self.empty.clone())
          .into_any_element(),
      ]
    } else {
      visible
        .iter()
        .enumerate()
        .map(|(position, index)| {
          let choice = &state.choices[*index];
          let chosen = state.selected == Some(*index);
          let highlighted = keyboard && state.highlighted == Some(position);
          let entity = self.state.clone();
          let index = *index;
          let selector = format!("{}-option-{index}", self.id);
          let row = div()
            .id(ElementId::NamedChild(
              Arc::new(self.id.clone()),
              format!("option-{index}").into(),
            ))
            .mark(selector)
            .relative()
            .flex_none()
            .w_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .on_click(move |_, window, cx| entity.update(cx, |state, cx| state.pick(index, window, cx)));
          let (row, radius) = match self.look {
            Look::Select => (select_row(row, choice, chosen), 8.0),
            Look::Identity => (
              identity_row(row, format!("{}-option-{index}-icon", self.id), choice, chosen),
              10.0,
            ),
            Look::Certificate => (certificate_row(row, choice, chosen), 8.0),
          };
          menu::highlight(row, radius, highlighted).into_any_element()
        })
        .collect()
    };

    let on = |f: fn(&mut DropdownState, &mut Window, &mut Context<DropdownState>)| {
      let state = self.state.clone();
      move |window: &mut Window, cx: &mut App| state.update(cx, |dropdown, cx| f(dropdown, window, cx))
    };
    let (up, down, first, last) = (
      on(|d, _, cx| d.move_highlight(-1, cx)),
      on(|d, _, cx| d.move_highlight(1, cx)),
      on(|d, _, cx| d.move_highlight(isize::MIN, cx)),
      on(|d, _, cx| d.move_highlight(isize::MAX, cx)),
    );
    let confirm = on(|d, window, cx| d.confirm(window, cx));
    let dismiss = on(|d, window, cx| d.close(true, window, cx));
    let scroll_close = on(|d, window, cx| d.close(false, window, cx));
    let outside = self.state.clone();
    let field = search.map(|search| {
      div()
        .mb(px(menu::PADDING))
        .child(Field::new(&search, self.search_placeholder.clone(), PLACEHOLDER_UA).look(field::Look::Search))
    });
    let surface = menu::surface()
      .id(ElementId::NamedChild(Arc::new(self.id.clone()), "menu".into()))
      .debug_selector({
        let selector = format!("{}-menu", self.id);
        move || selector
      })
      .relative()
      .w(trigger.size.width)
      .map(|this| {
        if field.is_some() {
          this.key_context(menu::CONTEXT)
        } else {
          this.key_context(menu::LIST_KEYS).track_focus(&list_focus)
        }
      })
      .on_action(move |_: &menu::Up, window, cx| up(window, cx))
      .on_action(move |_: &menu::Down, window, cx| down(window, cx))
      .on_action(move |_: &menu::First, window, cx| first(window, cx))
      .on_action(move |_: &menu::Last, window, cx| last(window, cx))
      .on_action(move |_: &menu::Confirm, window, cx| confirm(window, cx))
      .on_action(move |_: &menu::Dismiss, window, cx| dismiss(window, cx))
      .on_mouse_down_out(move |event, window, cx| {
        if !trigger.contains(&event.position) {
          outside.update(cx, |state, cx| state.close(false, window, cx));
        }
      })
      .child(menu::close_on_outside_scroll(scroll_close))
      .children(field)
      .child(
        ScrollArea::new(ElementId::NamedChild(Arc::new(self.id.clone()), "list".into()), &scroll)
          .max_h(list_max)
          .children(rows),
      );
    menu::below(trigger, surface).into_any_element()
  }
}

fn check(size: f32) -> impl IntoElement {
  icons::icon(Icon::Check, size, 2.4, ACCENT)
}

fn select_row(
  row: gpui_kit::Stateful<gpui_kit::Div>,
  choice: &Choice,
  chosen: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
  row
    .justify_between()
    .gap(px(10.))
    .px(px(11.))
    .py(px(9.))
    .rounded(px(8.))
    .when(chosen, |this| this.bg(ACCENT_A14))
    .when(!chosen, |this| this.hover(|s| s.bg(menu::ROW_HOVER)))
    .child(
      div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
          div()
            .truncate()
            .text_size(text_px(13.))
            .line_height(control_line_height(13.))
            .text_color(MENU_OPTION_TEXT)
            .child(choice.label.clone()),
        )
        .when_some(choice.sub.clone(), |this, sub| {
          this.child(
            div()
              .truncate()
              .text_size(text_px(11.))
              .line_height(control_line_height(11.))
              .text_color(TEXT_HELP)
              .child(sub),
          )
        }),
    )
    .when(chosen, |this| this.child(check(14.)))
}

fn identity_row(
  row: gpui_kit::Stateful<gpui_kit::Div>,
  icon_selector: String,
  choice: &Choice,
  chosen: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
  row
    .gap(px(10.))
    .px(px(10.))
    .py(px(9.))
    .mb(px(2.))
    .rounded(px(10.))
    .text_color(if chosen { ACCENT_PALE } else { MUTED })
    .when(chosen, |this| {
      this.bg(ACCENT_A12).shadow(shadow::inner_ring(hexa(0x54a8ff, 0.25)))
    })
    .when(!chosen, |this| this.hover(|s| s.bg(WHITE_A04).text_color(TEXT_SOFT)))
    .child(
      div()
        .debug_selector(move || icon_selector)
        .flex_none()
        .size(px(30.))
        .rounded(px(9.))
        .bg(if chosen { ACCENT_A18 } else { WHITE_A05 })
        .flex()
        .items_center()
        .justify_center()
        .children(choice.icon.map(|icon| icons::icon(icon, 15., 1.9, ACCENT_SOFT))),
    )
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .truncate()
            .text_size(text_px(13.))
            .line_height(control_line_height(13.))
            .font_weight(W560)
            .child(choice.label.clone()),
        )
        .when_some(choice.sub.clone(), |this, sub| {
          this.child(
            div()
              .mt(px(1.))
              .truncate()
              .text_size(text_px(11.))
              .line_height(control_line_height(11.))
              .text_color(FAINT)
              .child(sub),
          )
        }),
    )
}

fn certificate_row(
  row: gpui_kit::Stateful<gpui_kit::Div>,
  choice: &Choice,
  chosen: bool,
) -> gpui_kit::Stateful<gpui_kit::Div> {
  row
    .gap(px(10.))
    .px(px(9.))
    .py(px(8.))
    .rounded(px(8.))
    .when(chosen, |this| this.bg(ACCENT_A14))
    .when(!chosen, |this| this.hover(|s| s.bg(menu::ROW_HOVER)))
    .child(certificate_tile(16.))
    .child(
      div()
        .flex_1()
        .min_w_0()
        .child(
          div()
            .truncate()
            .text_size(text_px(12.5))
            .line_height(control_line_height(12.5))
            .font_weight(W600)
            .text_color(TEXT)
            .child(choice.label.clone()),
        )
        .when_some(choice.sub.clone(), |this, sub| {
          this.child(
            div()
              .mt(px(1.))
              .truncate()
              .text_size(text_px(11.))
              .line_height(control_line_height(11.))
              .text_color(MUTED)
              .child(sub),
          )
        }),
    )
    .when(chosen, |this| this.child(check(15.)))
}

fn certificate_tile(icon_size: f32) -> impl IntoElement {
  div()
    .flex_none()
    .size(px(32.))
    .rounded(px(9.))
    .bg(WHITE_A05)
    .flex()
    .items_center()
    .justify_center()
    .child(icons::icon(Icon::SmartCard, icon_size, 1.7, TEXT_PILL))
}

fn identity_body(
  avatar_selector: String,
  selected: Option<&Choice>,
  placeholder: &SharedString,
  sub: Option<SharedString>,
) -> Vec<AnyElement> {
  let (letter, name, portal) = match selected {
    Some(choice) => (avatar_letter(&choice.label), choice.label.clone(), choice.sub.clone()),
    None => ("+".to_owned(), placeholder.clone(), sub),
  };
  let avatar = div()
    .debug_selector(move || avatar_selector)
    .flex_none()
    .size(px(42.))
    .rounded(px(13.))
    .flex()
    .items_center()
    .justify_center()
    .text_size(text_px(16.))
    .font_weight(W680)
    .map(|this| {
      if selected.is_some() {
        this
          .bg(gradient::accent())
          .text_color(ON_ACCENT)
          .shadow(shadow::avatar())
      } else {
        this.bg(SWITCH_OFF).text_color(TEXT_SUBTLE)
      }
    })
    .child(letter);
  let meta = div()
    .flex_1()
    .min_w_0()
    .child(
      div()
        .truncate()
        .text_size(text_px(14.))
        .font_weight(W620)
        .text_color(TEXT)
        .child(name),
    )
    .child(
      div()
        .mt(px(1.))
        .truncate()
        .text_size(text_px(12.))
        .text_color(MUTED)
        .child(portal.unwrap_or_default()),
    );
  vec![avatar.into_any_element(), meta.into_any_element()]
}

fn certificate_body(
  selected: Option<&Choice>,
  placeholder: &SharedString,
  sub: Option<SharedString>,
) -> Vec<AnyElement> {
  let (label, sub) = match selected {
    Some(choice) => (choice.label.clone(), choice.sub.clone()),
    None => (placeholder.clone(), sub),
  };
  let body = div()
    .flex_1()
    .min_w_0()
    .child(
      div()
        .truncate()
        .text_size(text_px(12.5))
        .font_weight(W600)
        .text_color(TEXT)
        .child(label),
    )
    .when_some(sub, |this, sub| {
      this.child(
        div()
          .mt(px(1.))
          .truncate()
          .text_size(text_px(11.))
          .text_color(MUTED)
          .child(sub),
      )
    });
  vec![certificate_tile(17.).into_any_element(), body.into_any_element()]
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_avatar_shows_the_first_letter_of_the_trimmed_name() {
    assert_eq!(avatar_letter("  work"), "W");
    assert_eq!(avatar_letter("ûtein"), "Û");
    assert_eq!(avatar_letter("   "), "?");
  }

  #[test]
  fn search_matches_label_or_sub_line_ignoring_case_and_accents() {
    let spanish = Choice::new("es", "Español").sub("Spanish");
    for query in ["", "ESPA", "españ", "espanol", "spanish "] {
      assert!(spanish.matches(query), "{query:?}");
    }
    assert!(!spanish.matches("dutch"));
    assert!(Choice::new("sv", "Svenska").matches("svén"));
  }
}
