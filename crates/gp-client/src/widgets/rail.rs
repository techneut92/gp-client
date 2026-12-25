//! The side rail of the settings and editor windows (`.settings-nav`): one tab per section. The arrow
//! keys, Home and End move to another tab and open it.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, ElementId, FocusHandle, InteractiveElement, IntoElement, KeyBinding, ParentElement, RenderOnce,
  SharedString, Styled, Window, div, relative,
};

use super::icons::{self, Art, Icon};
use super::{Mark as _, focus_handle, focus_ring, keyboard_focused, menu};
use crate::theme::tokens::*;
use crate::theme::{exact, px, shadow, text_px};

/// A group of tabs or radio rows: the arrow keys, Home and End move the selection (the rail, the
/// gateway list).
pub const ROVING: &str = "GpRoving";

pub fn init(cx: &mut App) {
  cx.bind_keys([
    KeyBinding::new("up", menu::Up, Some(ROVING)),
    KeyBinding::new("down", menu::Down, Some(ROVING)),
    KeyBinding::new("home", menu::First, Some(ROVING)),
    KeyBinding::new("end", menu::Last, Some(ROVING)),
  ]);
}

pub const WIDTH: f32 = if COMPACT { 186.0 } else { 168.0 };

/// One tab: its value, label and icon, and whether it carries the update badge.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
  pub value: SharedString,
  pub label: SharedString,
  pub icon: Icon,
  pub badge: bool,
}

impl Tab {
  pub fn new(value: impl Into<SharedString>, label: impl Into<SharedString>, icon: Icon) -> Self {
    Self {
      value: value.into(),
      label: label.into(),
      icon,
      badge: false,
    }
  }

  pub fn badge(mut self, badge: bool) -> Self {
    self.badge = badge;
    self
  }
}

/// A rail entry: a tab or a divider between groups.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
  Tab(Tab),
  Divider,
}

pub type OnSelect = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Rail {
  id: ElementId,
  entries: Vec<Entry>,
  active: SharedString,
  on_select: OnSelect,
  footer: Vec<AnyElement>,
}

impl Rail {
  pub fn new(
    id: impl Into<ElementId>,
    entries: Vec<Entry>,
    active: impl Into<SharedString>,
    on_select: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      id: id.into(),
      entries,
      active: active.into(),
      on_select: Rc::new(on_select),
      footer: Vec::new(),
    }
  }
}

impl ParentElement for Rail {
  /// Children go below the tabs (the editor's identity list, the settings footer).
  fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
    self.footer.extend(elements);
  }
}

/// The tab `delta` steps from `active` among `values`, clamped at the ends.
pub fn neighbour(values: &[SharedString], active: &SharedString, delta: isize) -> Option<SharedString> {
  let at = values.iter().position(|v| v == active);
  menu::step(at, values.len(), delta).map(|i| values[i].clone())
}

impl RenderOnce for Rail {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let tabs: Vec<(Tab, FocusHandle)> = self
      .entries
      .iter()
      .filter_map(|entry| match entry {
        Entry::Tab(tab) => Some(tab.clone()),
        Entry::Divider => None,
      })
      .map(|tab| {
        let id = ElementId::NamedChild(Arc::new(self.id.clone()), tab.value.clone());
        let focus = focus_handle(&id, window, cx);
        (tab, focus)
      })
      .collect();
    let values: Rc<Vec<SharedString>> = Rc::new(tabs.iter().map(|(tab, _)| tab.value.clone()).collect());
    let focuses: Rc<Vec<FocusHandle>> = Rc::new(tabs.iter().map(|(_, focus)| focus.clone()).collect());
    let mover = |delta: isize| {
      let (values, focuses, active, on_select) = (
        values.clone(),
        focuses.clone(),
        self.active.clone(),
        self.on_select.clone(),
      );
      move |window: &mut Window, cx: &mut App| {
        if let Some(next) = neighbour(&values, &active, delta) {
          if let Some(i) = values.iter().position(|v| *v == next) {
            focuses[i].focus(window, cx);
          }
          on_select(&next, window, cx);
        }
      }
    };
    let (up, down, first, last) = (mover(-1), mover(1), mover(isize::MIN), mover(isize::MAX));

    let mut focus_iter = focuses.iter();
    let items: Vec<AnyElement> = self
      .entries
      .into_iter()
      .map(|entry| match entry {
        Entry::Divider => div()
          .h(exact(1.))
          .mx(px(6.))
          .my(px(8.))
          .bg(WHITE_A08)
          .into_any_element(),
        Entry::Tab(tab) => {
          let focus = focus_iter.next().cloned().expect("one focus handle per tab");
          let active = tab.value == self.active;
          let ring = keyboard_focused(&focus, window);
          let on_select = self.on_select.clone();
          let value = tab.value.clone();
          let selector = format!("rail-{}", tab.value);
          let badge_selector = format!("{selector}-badge");
          let badge = tab.badge.then(|| {
            div()
              .debug_selector(move || badge_selector)
              .absolute()
              .right(px(10.))
              .size(px(14.))
              .child(icons::art(Art::UpdateBadge, window).size_full())
          });
          let color = if active { ACCENT_PALE } else { MUTED };
          BaseButton::new(ElementId::NamedChild(Arc::new(self.id.clone()), tab.value.clone()))
            .track_focus(&focus)
            .tab_stop(active)
            .accessibility_label(tab.label.clone())
            .mark(selector)
            .relative()
            .w_full()
            .justify_start()
            .gap(px(9.))
            .pl(px(11.))
            .pr(px(6.))
            .py(px(9.))
            .rounded(px(10.))
            .text_size(text_px(13.))
            .line_height(relative(LINE_HEIGHT_CONTROL))
            .font_weight(if active { W600 } else { W500 })
            .text_color(color)
            .cursor_pointer()
            .when(active, |this| {
              this.bg(ACCENT_A12).shadow(shadow::inner_ring(hexa(0x54a8ff, 0.25)))
            })
            .when(!active, |this| this.hover(|s| s.text_color(TEXT_SOFT)))
            .on_click(move |_, window, cx| on_select(&value, window, cx))
            .child(icons::icon(tab.icon, 15., 1.9, color))
            .child(div().truncate().child(tab.label))
            .children(badge)
            .when(ring, |this| this.child(focus_ring(10.0, 0.0)))
            .into_any_element()
        }
      })
      .collect();

    div()
      .id(self.id)
      .key_context(ROVING)
      .flex_none()
      .w(px(WIDTH))
      .h_full()
      .flex()
      .flex_col()
      .gap(px(4.))
      .px(px(10.))
      .py(px(14.))
      .border_r_1()
      .border_color(LINE2)
      .on_action(move |_: &menu::Up, window, cx| up(window, cx))
      .on_action(move |_: &menu::Down, window, cx| down(window, cx))
      .on_action(move |_: &menu::First, window, cx| first(window, cx))
      .on_action(move |_: &menu::Last, window, cx| last(window, cx))
      .children(items)
      .children(self.footer)
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_arrows_stop_at_the_first_and_last_tab() {
    let values: Vec<SharedString> = ["general", "connection", "about"].map(Into::into).to_vec();
    let at = |v: &str| SharedString::from(v.to_owned());
    assert_eq!(neighbour(&values, &at("general"), 1), Some(at("connection")));
    assert_eq!(neighbour(&values, &at("about"), 1), Some(at("about")));
    assert_eq!(neighbour(&values, &at("general"), -1), Some(at("general")));
    assert_eq!(neighbour(&values, &at("connection"), isize::MAX), Some(at("about")));
    assert_eq!(neighbour(&[], &at("general"), 1), None);
  }
}
