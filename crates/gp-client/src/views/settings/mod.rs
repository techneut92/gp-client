//! Settings (A4, ui-settings): the header, the tab rail and one scroll pane per tab (S17), with the
//! "Saved" toast anchored to the visible pane (S10). Escape closes the window, as the tabs save as they
//! change (design 5.5). It opens on General (S22).

mod about;
mod general;
mod identities;
mod support;
#[cfg(all(test, feature = "capture"))]
mod tests;

use std::collections::HashMap;

use gpui_kit::base::Button as BaseButton;
use gpui_kit::{
  AnyView, App, AppContext as _, Context, ElementId, Entity, FocusHandle, Global, InteractiveElement, IntoElement,
  KeyBinding, ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, Styled, Subscription, Window, div,
};

use crate::i18n;
use crate::store::{self, SettingsTab};
use crate::theme;
use crate::theme::tokens::{ACCENT_SOFT, TEXT, W650};
use crate::theme::{px, text_px};
use crate::widgets::card;
use crate::widgets::header::{Header, WindowButton, WindowKind};
use crate::widgets::icons::{self, Icon};
use crate::widgets::rail::{Entry, Rail, Tab};
use crate::widgets::scroll::ScrollArea;
use crate::widgets::toast::{Toast, ToastState};
use crate::widgets::{Mark as _, focus_handle, keyboard_focused};
use crate::windows::{self, Surface};

gpui_kit::actions!(gp_settings, [CloseSettings]);

const CONTEXT: &str = "GpSettings";

/// Every tab in rail order, with its rail value.
const TABS: [(SettingsTab, &str); 4] = [
  (SettingsTab::Identities, "identities"),
  (SettingsTab::General, "general"),
  (SettingsTab::Support, "support"),
  (SettingsTab::About, "about"),
];

fn tab_value(tab: SettingsTab) -> &'static str {
  TABS.iter().find(|(t, _)| *t == tab).map_or("general", |(_, v)| v)
}

fn tab_of(value: &str) -> Option<SettingsTab> {
  TABS.iter().find(|(_, v)| *v == value).map(|(t, _)| *t)
}

/// The window's keys, bound once per app.
struct KeysBound;

impl Global for KeysBound {}

fn bind_keys(cx: &mut App) {
  if !cx.has_global::<KeysBound>() {
    cx.bind_keys([KeyBinding::new("escape", CloseSettings, Some(CONTEXT))]);
    cx.set_global(KeysBound);
  }
}

pub(crate) fn view(window: &mut Window, cx: &mut App) -> Option<AnyView> {
  bind_keys(cx);
  let view = cx.new(|cx| SettingsView::new(window, cx));
  Some(view.into())
}

pub(crate) struct SettingsView {
  focus: FocusHandle,
  scroll: HashMap<SettingsTab, ScrollHandle>,
  /// The offsets last restored or written to the store.
  kept: HashMap<SettingsTab, Point<Pixels>>,
  toast: Entity<ToastState>,
  general: general::General,
  about: about::About,
  support: support::Support,
  _subscriptions: Vec<Subscription>,
}

impl SettingsView {
  fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
    let store = store::entity(cx);
    let kept = store.read(cx).ui.settings_scroll.clone();
    let scroll = TABS
      .iter()
      .map(|(tab, _)| {
        let handle = ScrollHandle::new();
        if let Some(offset) = kept.get(tab) {
          handle.set_offset(*offset);
        }
        (*tab, handle)
      })
      .collect();
    let toast = cx.new(|_| ToastState::default());
    let (general, language) = general::General::new(window, cx);
    let about = about::About::default();
    let focus = cx.focus_handle();
    focus.focus(window, cx);
    let subscriptions = vec![
      cx.observe(&store, |this, store, cx| {
        let (saved, updates) = {
          let store = store.read(cx);
          (general::saved_form(&store.app), store.app.updates.clone())
        };
        this.general.store_changed(&saved);
        this.about_store_changed(&updates, cx);
        this.show_saved(cx);
        cx.notify();
      }),
      cx.observe(&toast, |_, _, cx| cx.notify()),
      language,
    ];
    let mut view = Self {
      focus,
      scroll,
      kept,
      toast,
      general,
      about,
      support: support::Support::default(),
      _subscriptions: subscriptions,
    };
    view.show_saved(cx);
    view
  }

  /// Shows the "Saved" toast for a save the store reports, once.
  fn show_saved(&mut self, cx: &mut Context<Self>) {
    let store = store::entity(cx);
    if !store.read(cx).ui.settings_saved {
      return;
    }
    store.update(cx, |store, _| store.ui.settings_saved = false);
    self
      .toast
      .update(cx, |toast, cx| toast.show(i18n::settings_saved(), cx));
  }

  fn select(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
    store::entity(cx).update(cx, |store, cx| {
      store.ui.settings_tab = tab;
      cx.notify();
    });
    if tab == SettingsTab::About {
      store::core(cx).check_updates(false);
    }
  }

  /// Keeps the visible tab's scroll offset in the store once it moved, so a re-created window shows
  /// each tab where the user left it (S17), and a close that clears them is not undone. Only a new
  /// window reads them, so the other windows are not told.
  fn keep_offset(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
    let Some(offset) = self.scroll.get(&tab).map(ScrollHandle::offset) else {
      return;
    };
    if self.kept.get(&tab).copied().unwrap_or_default() == offset {
      return;
    }
    self.kept.insert(tab, offset);
    let store = store::entity(cx);
    cx.defer(move |cx| {
      store.update(cx, |store, _| {
        store.ui.settings_scroll.insert(tab, offset);
      });
    });
  }
}

/// The window header: the gear, the title and the close button.
fn header() -> Header {
  let brand = div()
    .flex()
    .items_center()
    .gap(px(10.))
    .child(icons::icon(Icon::GearSettings, 15., 1.9, ACCENT_SOFT))
    .child(
      div()
        .text_size(text_px(14.5))
        .font_weight(W650)
        .text_color(TEXT)
        .child(i18n::settings_title()),
    );
  Header::new().left(brand).child(
    WindowButton::new("settings-close", Icon::Close, 13., 2.2, i18n::common_close())
      .kind(WindowKind::Close)
      .on_click(|window, cx| windows::close(Surface::Settings, window, cx)),
  )
}

/// A callback for a widget that runs `f` on the view.
fn handler(
  cx: &mut Context<SettingsView>,
  f: impl Fn(&mut SettingsView, &mut Window, &mut Context<SettingsView>) + 'static,
) -> impl Fn(&mut Window, &mut App) + 'static {
  let view = cx.entity().downgrade();
  move |window, cx| {
    let _ = view.update(cx, |this, cx| f(this, window, cx));
  }
}

/// `<p class="help">`: the footnote keeps the paragraph's 1em bottom margin, which 1.6.1 scrolls to.
fn footnote(text: impl Into<SharedString>) -> gpui_kit::Div {
  card::help(text).mb(px(12.))
}

/// A hand-built control on gpui-base's button (Enter, Space, focus) with the button line height: the
/// button, selectable as `button-{id}`, and whether it shows the focus ring.
fn pressable(
  id: &'static str,
  label: impl Into<SharedString>,
  window: &mut Window,
  cx: &mut App,
) -> (BaseButton, bool) {
  pressable_id(ElementId::Name(id.into()), label, window, cx)
}

fn pressable_id(
  id: ElementId,
  label: impl Into<SharedString>,
  window: &mut Window,
  cx: &mut App,
) -> (BaseButton, bool) {
  let focus = focus_handle(&id, window, cx);
  let ring = keyboard_focused(&focus, window);
  let selector = format!("button-{id}");
  let button = theme::control_text(BaseButton::new(id))
    .track_focus(&focus)
    .accessibility_label(label.into())
    .mark(selector)
    .relative()
    .cursor_pointer();
  (button, ring)
}

impl Render for SettingsView {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let store = store::entity(cx);
    let (app, tab, run, error) = {
      let store = store.read(cx);
      (
        store.app.clone(),
        store.ui.settings_tab,
        store.ui.settings_update.clone(),
        store.ui.settings_save_error.clone(),
      )
    };
    self.keep_offset(tab, cx);
    let badge = about::has_update(&app);
    let entries = vec![
      Entry::Tab(Tab::new(
        tab_value(SettingsTab::Identities),
        i18n::settings_nav_identities(),
        Icon::People,
      )),
      Entry::Divider,
      Entry::Tab(Tab::new(
        tab_value(SettingsTab::General),
        i18n::settings_nav_general(),
        Icon::Sliders,
      )),
      Entry::Tab(Tab::new(
        tab_value(SettingsTab::Support),
        i18n::settings_nav_support(),
        Icon::Heart,
      )),
      Entry::Tab(
        Tab::new(
          tab_value(SettingsTab::About),
          i18n::settings_nav_about(),
          Icon::InfoAbout,
        )
        .badge(badge),
      ),
    ];
    let view = cx.entity().downgrade();
    let rail = Rail::new("settings-rail", entries, tab_value(tab), move |value, _, cx| {
      if let Some(tab) = tab_of(value) {
        let _ = view.update(cx, |this, cx| this.select(tab, cx));
      }
    });
    let content = match tab {
      SettingsTab::Identities => identities::render(&app, window, cx),
      SettingsTab::General => self.general_tab(&app, error.as_ref(), window, cx),
      SettingsTab::Support => self.support_tab(window, cx),
      SettingsTab::About => self.about_tab(&app, &run, window, cx),
    };
    let handle = self.scroll.get(&tab).cloned().unwrap_or_default();
    let still = match tab {
      SettingsTab::General => self.general.size_below(&handle),
      _ => Pixels::ZERO,
    };
    // The footnote at the end of these has a margin of its own. With less below it, a page that just fits gets
    // no scroll bar for empty space.
    let bottom = match tab {
      SettingsTab::Identities | SettingsTab::General => 6.,
      SettingsTab::Support | SettingsTab::About => 28.,
    };
    let pane = div()
      .relative()
      .flex_1()
      .min_w_0()
      .h_full()
      .child(
        ScrollArea::new(
          ElementId::Name(format!("settings-pane-{}", tab_value(tab)).into()),
          &handle,
        )
        .still(still)
        .child(div().px(px(22.)).pt(px(20.)).pb(px(bottom)).child(content)),
      )
      .child(Toast::new("settings-saved", &self.toast));
    div()
      .key_context(CONTEXT)
      .track_focus(&self.focus)
      .on_action(cx.listener(|_, _: &CloseSettings, window, cx| {
        windows::close(Surface::Settings, window, cx);
      }))
      .size_full()
      .flex()
      .flex_col()
      .child(header())
      .child(div().flex_1().min_h_0().flex().child(rail).child(pane))
  }
}
