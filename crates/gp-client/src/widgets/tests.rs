//! Headless tests per component on the GPUI test platform: clicks, keys, focus and popup placement.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::FutureExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, AppContext as _, AssetSource, Background, Bounds, Context, DevicePixels, Entity, HeadlessAppContext,
  HeadlessAtlas, Hsla, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
  ParentElement, Pixels, PlatformAtlas, PlatformHeadlessRenderer, Point, Render, Rgba, ScaledPixels, Scene,
  ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Size, Styled, TestAppContext, VisualTestContext, Window,
  WindowBounds, WindowOptions, div, point, size,
};

use super::button::{Button, CopyButton, Kind};
use super::challenge::{self, GatewayList, GatewayRow, Link, Ping};
use super::confirm::ConfirmButton;
use super::dropdown::{Choice, Dropdown, DropdownEvent, DropdownState, Look};
use super::field::{self as field_mod, Field, FieldState};
use super::gallery::{self, Gallery, GalleryPage};
use super::header::{self, Header, StatusPill, WindowButton, WindowKind};
use super::hero::Hero;
use super::icons::{self, Art, Icon};
use super::language::{self, LanguagePicker};
use super::menu;
use super::rail::{Entry, Rail, Tab};
use super::scroll::{self, ScrollArea};
use super::switch::{self as switch_mod, CheckRow, OptinRow, Switch, SwitchRow};
use super::toast::{Toast, ToastState};
use crate::i18n::Locale;
use crate::theme::tokens::{
  BG, DISABLED_BG, HINT, MAIN_SIZE, MUTED, PLACEHOLDER_UA, RAISE, RING_WIDTH, SWITCH_OFF, TEXT, WHITE,
};
use crate::theme::{exact, motion, px};

type Build<S> = Rc<dyn Fn(&S, &mut Window, &mut Context<Host<S>>) -> AnyElement>;

/// A window whose root holds `state` and draws what `build` makes of it.
struct Host<S: 'static> {
  state: S,
  build: Build<S>,
}

impl<S: 'static> Render for Host<S> {
  fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
    let build = self.build.clone();
    div().size_full().bg(BG).child(build(&self.state, window, cx))
  }
}

fn mount<S: 'static>(
  cx: &mut TestAppContext,
  width: f32,
  height: f32,
  init: impl FnOnce(&mut Window, &mut Context<Host<S>>) -> S + 'static,
  build: impl Fn(&S, &mut Window, &mut Context<Host<S>>) -> AnyElement + 'static,
) -> (Entity<Host<S>>, VisualTestContext) {
  let opening = cx.update(|cx| {
    gpui_kit::init(cx);
    super::init(cx);
    let options = WindowOptions {
      window_bounds: Some(WindowBounds::Windowed(Bounds::new(
        point(px(0.), px(0.)),
        size(px(width), px(height)),
      ))),
      ..WindowOptions::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| {
      cx.new(|cx| Host {
        state: init(window, cx),
        build: Rc::new(build),
      })
    })
  });
  cx.run_until_parked();
  let (window, host) = opening
    .now_or_never()
    .expect("the window opened")
    .expect("a headless window");
  let mut vcx = VisualTestContext::from_window(window, cx);
  draw(&mut vcx);
  (host, vcx)
}

fn draw(vcx: &mut VisualTestContext) {
  vcx.run_until_parked();
  vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn bounds(vcx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
  vcx
    .debug_bounds(selector)
    .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn click(vcx: &mut VisualTestContext, selector: &'static str) {
  let at = bounds(vcx, selector).center();
  click_at(vcx, at);
}

fn click_at(vcx: &mut VisualTestContext, at: Point<Pixels>) {
  vcx.simulate_click(at, Modifiers::none());
  draw(vcx);
}

fn keys(vcx: &mut VisualTestContext, keystrokes: &str) {
  vcx.simulate_keystrokes(keystrokes);
  draw(vcx);
}

/// Key down and up, as a keyboard click on a focused element needs both.
fn press(vcx: &mut VisualTestContext, key: &str) {
  let keystroke = vcx.update(|_, cx| Keystroke::parse_with_os(key, cx.platform_info().os).expect("a key"));
  vcx.simulate_event(KeyDownEvent {
    keystroke: keystroke.clone(),
    is_held: false,
    prefer_character_input: false,
  });
  vcx.simulate_event(KeyUpEvent { keystroke });
  draw(vcx);
}

fn counter() -> (
  Rc<Cell<usize>>,
  impl Fn(&mut Window, &mut gpui_kit::App) + Clone + 'static,
) {
  let count = Rc::new(Cell::new(0));
  let bump = {
    let count = count.clone();
    move |_: &mut Window, _: &mut gpui_kit::App| count.set(count.get() + 1)
  };
  (count, bump)
}

#[gpui_kit::test]
fn a_button_takes_clicks_enter_and_space_and_a_disabled_or_busy_one_does_not(cx: &mut TestAppContext) {
  let (clicks, bump) = counter();
  let (off, bump_off) = counter();
  let (_, mut vcx) = mount(
    cx,
    400.,
    300.,
    |_, _| (),
    move |_, _, _| {
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(Button::new("go", Kind::Action).label("Go").on_click(bump.clone()))
        .child(
          Button::new("off", Kind::Challenge)
            .label("Off")
            .disabled(true)
            .on_click(bump_off.clone()),
        )
        .child(
          Button::new("busy", Kind::Challenge)
            .label("Busy")
            .busy(true)
            .on_click(bump_off.clone()),
        )
        .into_any_element()
    },
  );
  click(&mut vcx, "button-go");
  assert_eq!(clicks.get(), 1);
  press(&mut vcx, "enter");
  assert_eq!(clicks.get(), 2, "the click focused it; Enter activates it");
  press(&mut vcx, "space");
  assert_eq!(clicks.get(), 3);
  click(&mut vcx, "button-off");
  click(&mut vcx, "button-busy");
  press(&mut vcx, "enter");
  assert_eq!(off.get(), 0);
  assert_eq!(clicks.get(), 4, "focus stayed on the enabled button");
}

#[gpui_kit::test]
fn the_copy_button_copies_its_text(cx: &mut TestAppContext) {
  let (_, mut vcx) = mount(
    cx,
    300.,
    200.,
    |_, _| (),
    |_, _, _| {
      div()
        .p(px(20.))
        .h(px(80.))
        .child(CopyButton::new("cmd", "sudo dnf install gpservice", "Copy"))
        .into_any_element()
    },
  );
  click(&mut vcx, "button-cmd");
  let copied = cx.read_from_clipboard().and_then(|item| item.text());
  assert_eq!(copied.as_deref(), Some("sudo dnf install gpservice"));
}

#[gpui_kit::test]
fn delete_needs_a_second_click_within_three_seconds(cx: &mut TestAppContext) {
  let (confirmed, bump) = counter();
  let (_, mut vcx) = mount(
    cx,
    300.,
    200.,
    |_, _| (),
    move |_, _, _| {
      div()
        .p(px(20.))
        .child(ConfirmButton::new(
          "delete",
          Kind::OutlineDanger,
          "Delete",
          "Click again",
          bump.clone(),
        ))
        .into_any_element()
    },
  );
  click(&mut vcx, "button-delete");
  assert_eq!(confirmed.get(), 0);
  click(&mut vcx, "button-delete");
  assert_eq!(confirmed.get(), 1);

  click(&mut vcx, "button-delete");
  cx.executor()
    .advance_clock(super::confirm::WINDOW + Duration::from_millis(10));
  draw(&mut vcx);
  click(&mut vcx, "button-delete");
  assert_eq!(confirmed.get(), 1, "the window ran out, so this click armed it again");
  click(&mut vcx, "button-delete");
  assert_eq!(confirmed.get(), 2);
}

#[gpui_kit::test]
fn switches_and_check_rows_report_the_new_value(cx: &mut TestAppContext) {
  let seen = Rc::new(RefCell::new(Vec::<(&'static str, bool)>::new()));
  let record = seen.clone();
  let (_, mut vcx) = mount(
    cx,
    400.,
    300.,
    |_, _| (),
    move |_, _, _| {
      let on = |name: &'static str| {
        let record = record.clone();
        move |value: bool, _: &mut Window, _: &mut gpui_kit::App| record.borrow_mut().push((name, value))
      };
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(Switch::new("wifi", false, "Wifi").on_toggle(on("wifi")))
        .child(
          Switch::new("locked", true, "Locked")
            .disabled(true)
            .on_toggle(on("locked")),
        )
        .child(CheckRow::new("always", true, "Always").on_toggle(on("always")))
        .into_any_element()
    },
  );
  click(&mut vcx, "switch-wifi");
  press(&mut vcx, "space");
  click(&mut vcx, "switch-locked");
  click(&mut vcx, "check-always");
  assert_eq!(*seen.borrow(), [("wifi", true), ("wifi", true), ("always", false)]);
}

struct Picker {
  state: Entity<DropdownState>,
  events: Rc<RefCell<Vec<DropdownEvent>>>,
}

fn picker(
  choices: Vec<Choice>,
  selected: Option<&'static str>,
  searchable: bool,
) -> impl FnOnce(&mut Window, &mut Context<Host<Picker>>) -> Picker {
  move |window, cx| {
    let state = cx.new(|cx| {
      let state = DropdownState::new(choices, selected, cx);
      if searchable {
        state.searchable(window, cx)
      } else {
        state
      }
    });
    let events = Rc::new(RefCell::new(Vec::new()));
    let record = events.clone();
    cx.subscribe(&state, move |_, _, event: &DropdownEvent, _| {
      record.borrow_mut().push(event.clone())
    })
    .detach();
    Picker { state, events }
  }
}

fn methods() -> Vec<Choice> {
  vec![
    Choice::new("auto", "Auto-detect"),
    Choice::new("saml", "SAML / SSO").sub("Browser"),
    Choice::new("card", "Smart card"),
    Choice::new("file", "Certificate file"),
  ]
}

/// A dropdown `top` px down a 400x`height` window.
fn dropdown_at(
  cx: &mut TestAppContext,
  height: f32,
  top: f32,
  look: Look,
  choices: Vec<Choice>,
  selected: Option<&'static str>,
) -> (Entity<Host<Picker>>, VisualTestContext) {
  mount(
    cx,
    400.,
    height,
    picker(choices, selected, false),
    move |picker, _, _| {
      div()
        .pt(px(top))
        .px(px(20.))
        .child(Dropdown::new("pick", &picker.state, "Select").look(look))
        .into_any_element()
    },
  )
}

fn open(host: &Entity<Host<Picker>>, vcx: &mut VisualTestContext) -> bool {
  host.read_with(vcx, |host, cx| host.state.state.read(cx).is_open())
}

fn selected(host: &Entity<Host<Picker>>, vcx: &mut VisualTestContext) -> Option<SharedString> {
  host.read_with(vcx, |host, cx| host.state.state.read(cx).selected_value())
}

fn events(host: &Entity<Host<Picker>>, vcx: &mut VisualTestContext) -> Vec<DropdownEvent> {
  host.read_with(vcx, |host, _| host.state.events.borrow().clone())
}

fn trigger_focused(host: &Entity<Host<Picker>>, vcx: &mut VisualTestContext) -> bool {
  let state = host.read_with(vcx, |host, _| host.state.state.clone());
  vcx.update(|window, cx| state.read(cx).trigger_focus().is_focused(window))
}

#[gpui_kit::test]
fn a_click_opens_the_menu_and_a_pick_selects_closes_and_reports(cx: &mut TestAppContext) {
  let (host, mut vcx) = dropdown_at(cx, 500., 20., Look::Select, methods(), Some("auto"));
  click(&mut vcx, "dropdown-pick");
  assert!(open(&host, &mut vcx));
  let menu = bounds(&mut vcx, "pick-menu");
  let trigger = bounds(&mut vcx, "dropdown-pick");
  let gap = f32::from(menu.top() - trigger.bottom());
  assert!(
    (gap - f32::from(px(super::menu::OFFSET))).abs() <= 1.0,
    "6 px below the trigger, snapped to the pixel grid: {gap}"
  );
  assert_eq!(menu.size.width, trigger.size.width, "as wide as the trigger");

  click(&mut vcx, "pick-option-2");
  assert!(!open(&host, &mut vcx));
  assert_eq!(selected(&host, &mut vcx).as_deref(), Some("card"));
  assert_eq!(events(&host, &mut vcx), [DropdownEvent::Changed("card".into())]);
  assert!(trigger_focused(&host, &mut vcx));
}

#[gpui_kit::test]
fn the_trigger_closes_its_open_menu_and_a_click_outside_closes_it_too(cx: &mut TestAppContext) {
  let (host, mut vcx) = dropdown_at(cx, 500., 20., Look::Select, methods(), None);
  click(&mut vcx, "dropdown-pick");
  click(&mut vcx, "dropdown-pick");
  assert!(
    !open(&host, &mut vcx),
    "the trigger toggles; its own mousedown is not an outside one"
  );
  click(&mut vcx, "dropdown-pick");
  click_at(&mut vcx, point(px(390.), px(480.)));
  assert!(!open(&host, &mut vcx));
  assert!(events(&host, &mut vcx).is_empty());
}

#[gpui_kit::test]
fn arrow_keys_open_move_and_pick_and_escape_closes_back_to_the_trigger(cx: &mut TestAppContext) {
  let (host, mut vcx) = dropdown_at(cx, 500., 20., Look::Select, methods(), Some("saml"));
  keys(&mut vcx, "tab");
  assert!(trigger_focused(&host, &mut vcx));
  keys(&mut vcx, "down");
  assert!(open(&host, &mut vcx), "Down opens a closed dropdown");
  let highlighted = host.read_with(&vcx, |host, cx| {
    host.state.state.read(cx).highlighted().map(|c| c.value.clone())
  });
  assert_eq!(
    highlighted.as_deref(),
    Some("saml"),
    "the highlight starts on the selection"
  );

  keys(&mut vcx, "down enter");
  assert!(!open(&host, &mut vcx));
  assert_eq!(selected(&host, &mut vcx).as_deref(), Some("card"));
  assert!(trigger_focused(&host, &mut vcx));

  keys(&mut vcx, "up");
  assert!(open(&host, &mut vcx));
  keys(&mut vcx, "end");
  keys(&mut vcx, "down");
  let highlighted = host.read_with(&vcx, |host, cx| {
    host.state.state.read(cx).highlighted().map(|c| c.value.clone())
  });
  assert_eq!(
    highlighted.as_deref(),
    Some("file"),
    "End goes to the last row and Down stops there"
  );
  keys(&mut vcx, "home enter");
  assert_eq!(selected(&host, &mut vcx).as_deref(), Some("auto"));

  keys(&mut vcx, "down");
  assert!(open(&host, &mut vcx));
  keys(&mut vcx, "down escape");
  assert!(!open(&host, &mut vcx));
  assert_eq!(
    selected(&host, &mut vcx).as_deref(),
    Some("auto"),
    "Escape picks nothing"
  );
  assert!(trigger_focused(&host, &mut vcx));
  assert_eq!(
    events(&host, &mut vcx),
    [
      DropdownEvent::Changed("card".into()),
      DropdownEvent::Changed("auto".into())
    ]
  );
}

#[gpui_kit::test]
fn a_menu_without_room_below_flips_above_its_trigger_and_stays_in_the_window(cx: &mut TestAppContext) {
  let (host, mut vcx) = dropdown_at(cx, 300., 240., Look::Select, methods(), None);
  click(&mut vcx, "dropdown-pick");
  assert!(open(&host, &mut vcx));
  let menu = bounds(&mut vcx, "pick-menu");
  let trigger = bounds(&mut vcx, "dropdown-pick");
  assert!(
    menu.bottom() <= trigger.top(),
    "flipped up (Q14): {menu:?} over {trigger:?}"
  );
  assert!(
    menu.top() >= px(super::menu::WINDOW_MARGIN),
    "clamped into the window: {menu:?}"
  );
}

#[gpui_kit::test]
fn a_long_list_fills_the_menu_to_its_largest_height_with_a_search_field_too(cx: &mut TestAppContext) {
  for searchable in [false, true] {
    let many: Vec<Choice> = (0..20)
      .map(|i| Choice::new(format!("v{i}"), format!("Option {i}")))
      .collect();
    let (host, mut vcx) = mount(cx, 400., 600., picker(many, None, searchable), |picker, _, _| {
      crate::theme::text_root(div())
        .p(px(20.))
        .child(Dropdown::new("pick", &picker.state, "Select"))
        .into_any_element()
    });
    click(&mut vcx, "dropdown-pick");
    assert!(open(&host, &mut vcx));
    let height = bounds(&mut vcx, "pick-menu").size.height;
    // Each part of the menu is rounded to the pixel grid by itself.
    let short = f32::from(px(super::menu::MAX_HEIGHT) - height);
    assert!(
      (-0.5..=1.5).contains(&short),
      "the list takes what the field leaves: {height:?}"
    );
  }
}

#[gpui_kit::test]
fn a_scroll_in_the_list_keeps_the_menu_open_and_any_other_scroll_closes_it(cx: &mut TestAppContext) {
  let many: Vec<Choice> = (0..20)
    .map(|i| Choice::new(format!("v{i}"), format!("Option {i}")))
    .collect();
  let (host, mut vcx) = dropdown_at(cx, 600., 20., Look::Select, many, None);
  click(&mut vcx, "dropdown-pick");
  let menu = bounds(&mut vcx, "pick-menu");
  assert!(menu.size.height <= px(super::menu::MAX_HEIGHT), "{menu:?}");
  let scroll = |at: Point<Pixels>| ScrollEvent {
    position: at,
    delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
    ..ScrollEvent::default()
  };
  vcx.simulate_event(scroll(menu.center()));
  draw(&mut vcx);
  assert!(open(&host, &mut vcx), "S12: scrolling its own list keeps it open");
  vcx.simulate_event(scroll(point(px(390.), px(590.))));
  draw(&mut vcx);
  assert!(!open(&host, &mut vcx));
}

#[gpui_kit::test]
fn the_certificate_picker_opens_only_with_a_choice_to_make(cx: &mut TestAppContext) {
  let one = vec![Choice::new("piv", "PIV Authentication")];
  let (host, mut vcx) = dropdown_at(cx, 400., 20., Look::Certificate, one.clone(), Some("piv"));
  click(&mut vcx, "dropdown-pick");
  assert!(!open(&host, &mut vcx));
  let (host, mut vcx) = dropdown_at(cx, 400., 20., Look::Certificate, one, None);
  click(&mut vcx, "dropdown-pick");
  assert!(open(&host, &mut vcx), "nothing is chosen yet");
  let (host, mut vcx) = dropdown_at(cx, 400., 20., Look::Certificate, Vec::new(), None);
  click(&mut vcx, "dropdown-pick");
  assert!(!open(&host, &mut vcx));

  let two = vec![
    Choice::new("piv", "PIV Authentication"),
    Choice::new("sign", "Signature"),
  ];
  let (host, mut vcx) = dropdown_at(cx, 400., 20., Look::Certificate, two, Some("piv"));
  click(&mut vcx, "dropdown-pick");
  assert!(open(&host, &mut vcx));
}

/// The language picker `top` px down a window of the width of the main one.
fn languages_at(
  cx: &mut TestAppContext,
  height: f32,
  top: f32,
  configured: &'static str,
) -> (Entity<Host<Picker>>, VisualTestContext) {
  mount(
    cx,
    MAIN_SIZE.0,
    height,
    move |window, cx| {
      let state = language::state(Some(configured), window, cx);
      let events = Rc::new(RefCell::new(Vec::new()));
      let record = events.clone();
      cx.subscribe(&state, move |_, _, event: &DropdownEvent, _| {
        record.borrow_mut().push(event.clone())
      })
      .detach();
      Picker { state, events }
    },
    move |picker, _, _| {
      div()
        .pt(px(top))
        .px(px(20.))
        .child(LanguagePicker::new(&picker.state))
        .into_any_element()
    },
  )
}

/// The rows of the language menu: the first and the last one.
const LANGUAGE_ROWS: [&str; 2] = ["language-option-0", "language-option-15"];

fn assert_in_view(vcx: &mut VisualTestContext, row: &'static str) {
  let (menu, place) = (bounds(vcx, "language-menu"), bounds(vcx, row));
  assert!(
    place.top() >= menu.top() && place.bottom() <= menu.bottom(),
    "{row} at {place:?} in {menu:?}"
  );
}

/// Also where neither side of the trigger has room for a whole menu, as on the screen of a low window.
#[gpui_kit::test]
fn every_language_can_be_reached_with_the_wheel_and_the_keys(cx: &mut TestAppContext) {
  assert_eq!(LANGUAGE_ROWS[1], format!("language-option-{}", Locale::ALL.len()));
  for (height, top) in [(824., 20.), (824., 740.), (560., 260.), (430., 190.)] {
    let (host, mut vcx) = languages_at(cx, height, top, "en");
    let trigger = bounds(&mut vcx, "dropdown-language");
    click(&mut vcx, "dropdown-language");
    let menu = bounds(&mut vcx, "language-menu");
    let (first, last) = (px(menu::WINDOW_MARGIN), px(height - menu::WINDOW_MARGIN));
    assert!(
      menu.top() >= first - PIXEL && menu.bottom() <= last + PIXEL,
      "{menu:?} in a window of {height}"
    );
    assert!(!menu.intersects(&trigger), "{menu:?} over {trigger:?}");
    assert_in_view(&mut vcx, "language-option-4");

    vcx.simulate_event(ScrollEvent {
      position: point(menu.center().x, menu.bottom() - px(20.)),
      delta: ScrollDelta::Pixels(point(px(0.), px(-2000.))),
      ..ScrollEvent::default()
    });
    draw(&mut vcx);
    assert_in_view(&mut vcx, LANGUAGE_ROWS[1]);
    click(&mut vcx, LANGUAGE_ROWS[1]);
    assert_eq!(selected(&host, &mut vcx).as_deref(), Some("sv"));

    click(&mut vcx, "dropdown-language");
    assert_in_view(&mut vcx, LANGUAGE_ROWS[1]);
    keys(&mut vcx, "pageup");
    assert_in_view(&mut vcx, LANGUAGE_ROWS[0]);
    for _ in 1..Locale::ALL.len() {
      keys(&mut vcx, "down");
    }
    assert_in_view(&mut vcx, "language-option-14");
    keys(&mut vcx, "enter");
    assert_eq!(selected(&host, &mut vcx).as_deref(), Some("fi"));
  }
}

#[gpui_kit::test]
fn the_language_search_finds_a_language_by_both_names_without_accents(cx: &mut TestAppContext) {
  let (host, mut vcx) = languages_at(cx, 400., 20., "en");
  for (query, found) in [
    ("espanol", "es"),
    ("Spanish", "es"),
    ("portugues", "pt"),
    ("gaidhlig", "gd"),
    ("scottish", "gd"),
    ("bokmal", "nb"),
    ("cym", "cy"),
    ("welsh", "cy"),
  ] {
    click(&mut vcx, "dropdown-language");
    vcx.simulate_input(query);
    keys(&mut vcx, "down enter");
    assert!(!open(&host, &mut vcx), "{query}");
    assert_eq!(selected(&host, &mut vcx).as_deref(), Some(found), "{query}");
  }
}

#[gpui_kit::test]
fn the_language_search_filters_and_the_arrow_keys_reach_the_list_from_the_field(cx: &mut TestAppContext) {
  let (host, mut vcx) = languages_at(cx, 400., 20., "en");
  click(&mut vcx, "dropdown-language");
  assert!(open(&host, &mut vcx));
  let search = host.read_with(&vcx, |host, cx| {
    host.state.state.read(cx).search().cloned().expect("searchable")
  });
  let focused = vcx.update(|window, cx| search.read(cx).focus_handle(cx).is_focused(window));
  assert!(focused, "the search field takes the focus on open");

  vcx.simulate_input("fris");
  draw(&mut vcx);
  let visible = host.read_with(&vcx, |host, cx| host.state.state.read(cx).visible());
  assert_eq!(visible, [6], "the English sub-line matches too");
  keys(&mut vcx, "down enter");
  assert!(!open(&host, &mut vcx));
  assert_eq!(events(&host, &mut vcx), [DropdownEvent::Changed("fy".into())]);
  assert_eq!(
    language::choice_of("fy"),
    gp_client_core::config::LocaleChoice::Fixed("fy".into())
  );

  click(&mut vcx, "dropdown-language");
  let query = host.read_with(&vcx, |host, cx| host.state.state.read(cx).query().to_owned());
  assert_eq!(query, "", "the query resets on each open");
  vcx.simulate_input("zz");
  draw(&mut vcx);
  let visible = host.read_with(&vcx, |host, cx| host.state.state.read(cx).visible());
  assert!(visible.is_empty());
  keys(&mut vcx, "escape");
  assert!(!open(&host, &mut vcx), "Escape in the search field closes the menu");
}

#[gpui_kit::test]
fn a_masked_field_offers_only_paste_and_enter_submits(cx: &mut TestAppContext) {
  let (submits, bump) = counter();
  let (host, mut vcx) = mount(
    cx,
    400.,
    300.,
    move |window, cx| {
      let field = cx.new(|cx| FieldState::new(window, cx, |input| input.masked(true)));
      field.update(cx, |field, _| field.set_on_submit(Some(Rc::new(bump))));
      field
    },
    |field, _, _| {
      div()
        .p(px(20.))
        .child(
          div()
            .debug_selector(|| "pin".into())
            .child(Field::new(field, "Enter PIN", PLACEHOLDER_UA)),
        )
        .into_any_element()
    },
  );
  let field = host.read_with(&vcx, |host, _| host.state.clone());
  let at = bounds(&mut vcx, "pin").center();
  vcx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
  vcx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
  draw(&mut vcx);
  let items = field.read_with(&vcx, |field, _| field.menu_items());
  let edits: Option<Vec<_>> = items.map(|items| items.into_iter().map(|item| item.edit).collect());
  assert_eq!(edits, Some(vec![super::field::Edit::Paste]));
  keys(&mut vcx, "escape");
  assert!(!field.read_with(&vcx, |field, _| field.menu_open()));
  let refocused = vcx.update(|window, cx| field.read(cx).focus_handle(cx).is_focused(window));
  assert!(refocused, "Escape gives the focus back to the field");

  vcx.simulate_input("1234");
  keys(&mut vcx, "enter");
  assert_eq!(submits.get(), 1);
  assert_eq!(field.read_with(&vcx, |field, cx| field.value(cx)), "1234");
}

#[gpui_kit::test]
fn the_rail_and_the_gateway_list_move_with_the_arrow_keys(cx: &mut TestAppContext) {
  struct Picks {
    tab: SharedString,
    gateway: Option<SharedString>,
  }
  let (host, mut vcx) = mount(
    cx,
    600.,
    500.,
    |_, _| {
      Rc::new(RefCell::new(Picks {
        tab: "general".into(),
        gateway: None,
      }))
    },
    |picks, _, cx| {
      let host = cx.entity().downgrade();
      let set_tab = {
        let (picks, host) = (picks.clone(), host.clone());
        move |value: &SharedString, _: &mut Window, cx: &mut gpui_kit::App| {
          picks.borrow_mut().tab = value.clone();
          let _ = host.update(cx, |_, cx| cx.notify());
        }
      };
      let set_gateway = {
        let picks = picks.clone();
        move |value: &SharedString, _: &mut Window, cx: &mut gpui_kit::App| {
          picks.borrow_mut().gateway = Some(value.clone());
          let _ = host.update(cx, |_, cx| cx.notify());
        }
      };
      let tabs = vec![
        Entry::Tab(Tab::new("general", "General", Icon::Gear)),
        Entry::Divider,
        Entry::Tab(Tab::new("connection", "Connection", Icon::Wifi)),
        Entry::Tab(Tab::new("about", "About", Icon::Info)),
      ];
      let rows = vec![
        GatewayRow::new("auto", "Automatic", "Try each gateway"),
        GatewayRow::new("ams", "Amsterdam", "gw-ams").ping(Ping::Ms(20)),
        GatewayRow::new("fra", "Frankfurt", "gw-fra").ping(Ping::Pending),
      ];
      let picks = picks.borrow();
      div()
        .size_full()
        .flex()
        .child(Rail::new("rail", tabs, picks.tab.clone(), set_tab))
        .child(
          div()
            .flex_1()
            .p(px(10.))
            .child(GatewayList::new("gws", rows, picks.gateway.clone(), set_gateway)),
        )
        .into_any_element()
    },
  );
  let picks = host.read_with(&vcx, |host, _| host.state.clone());
  click(&mut vcx, "rail-general");
  keys(&mut vcx, "down");
  assert_eq!(picks.borrow().tab, "connection", "Down skips the divider");
  keys(&mut vcx, "end");
  assert_eq!(picks.borrow().tab, "about");
  keys(&mut vcx, "home");
  assert_eq!(picks.borrow().tab, "general");

  click(&mut vcx, "gateway-ams");
  assert_eq!(picks.borrow().gateway.as_deref(), Some("ams"));
  keys(&mut vcx, "down");
  assert_eq!(picks.borrow().gateway.as_deref(), Some("fra"));
  keys(&mut vcx, "up up up");
  assert_eq!(picks.borrow().gateway.as_deref(), Some("auto"));
}

#[gpui_kit::test]
fn the_toast_shows_for_its_time_after_a_save(cx: &mut TestAppContext) {
  let (host, mut vcx) = mount(
    cx,
    400.,
    300.,
    |_, cx| {
      let toast = cx.new(|_| ToastState::default());
      cx.observe(&toast, |_, _, cx| cx.notify()).detach();
      toast
    },
    |toast, _, _| {
      div()
        .relative()
        .size_full()
        .child(Toast::new("saved", toast))
        .into_any_element()
    },
  );
  let toast = host.read_with(&vcx, |host, _| host.state.clone());
  assert!(!toast.read_with(&vcx, |toast, _| toast.is_visible()));
  assert!(vcx.debug_bounds("toast").is_none());
  vcx.update(|_, cx| toast.update(cx, |toast, cx| toast.show("Saved", cx)));
  draw(&mut vcx);
  assert!(toast.read_with(&vcx, |toast, _| toast.is_visible()));
  cx.executor().advance_clock(motion::T_SAVED + Duration::from_millis(10));
  draw(&mut vcx);
  let pill = bounds(&mut vcx, "toast");
  assert_near(pill.right(), px(400. - 18.), "18 px from the right");
  assert_near(pill.bottom(), px(300. - 16.), "16 px from the bottom once it has risen");
  cx.executor()
    .advance_clock(motion::SAVED_TOAST_VISIBLE + Duration::from_millis(10));
  draw(&mut vcx);
  assert!(!toast.read_with(&vcx, |toast, _| toast.is_visible()));
  cx.executor().advance_clock(motion::T_SAVED + Duration::from_millis(10));
  draw(&mut vcx);
  assert!(vcx.debug_bounds("toast").is_none(), "faded out");
}

#[gpui_kit::test]
fn a_scroll_area_takes_its_gutter_only_while_the_content_overflows(cx: &mut TestAppContext) {
  let (host, mut vcx) = mount(
    cx,
    300.,
    400.,
    |_, _| (ScrollHandle::new(), ScrollHandle::new()),
    |(long, short), _, _| {
      let rows = |n: usize, name: &'static str| {
        (0..n).map(move |i| {
          div()
            .when(i == 0, |row| row.debug_selector(move || name.into()))
            .flex_none()
            .h(px(30.))
            .w_full()
        })
      };
      div()
        .p(px(10.))
        .child(
          ScrollArea::new("long", long)
            .max_h(px(100.))
            .children(rows(10, "long-row")),
        )
        .child(
          ScrollArea::new("short", short)
            .max_h(px(100.))
            .children(rows(2, "short-row")),
        )
        .into_any_element()
    },
  );
  draw(&mut vcx);
  let (long, short) = host.read_with(&vcx, |host, _| host.state.clone());
  assert!(scroll::overflows(&long));
  assert!(!scroll::overflows(&short));
  let long = bounds(&mut vcx, "long-row").size.width;
  let short = bounds(&mut vcx, "short-row").size.width;
  assert_near(short, px(280.), "no gutter without overflow");
  assert_near(long, short - px(scroll::TRACK), "the rows make room for the bar");
}

#[gpui_kit::test]
fn the_gallery_draws_every_component(cx: &mut TestAppContext) {
  cx.update(|cx| {
    gpui_kit::init(cx);
    super::init(cx);
  });
  let (mut vcx, _) = open_gallery(cx, GalleryPage::Rest);
  for selector in [
    "button-g-action",
    "button-g-busy",
    "dropdown-g-search",
    "dropdown-g-identity",
    "dropdown-g-certificate",
    "dropdown-language",
    "switch-g-switch",
    "check-g-always",
    "gateway-ams",
    "rail-about",
    "button-g-gear",
  ] {
    assert!(vcx.debug_bounds(selector).is_some(), "{selector} is in the gallery");
  }
  let size = vcx.update(|window, _| window.viewport_size());
  assert_eq!(size, gpui_kit::size(px(gallery::SIZE.width), px(gallery::SIZE.height)));
  let content = bounds(&mut vcx, "gallery-content");
  let columns = [
    "gallery-inputs",
    "gallery-buttons",
    "gallery-challenge",
    "gallery-cards",
  ]
  .map(|column| bounds(&mut vcx, column).size.height);
  assert!(
    content.size.height <= size.height,
    "the capture shows the whole gallery without scrolling: {content:?}, columns {columns:?}"
  );
}

/// A pixel of the test screen, whose scale is 2. Every length is drawn in whole ones.
const PIXEL: Pixels = exact(0.5);

fn assert_near(actual: Pixels, expected: Pixels, what: &str) {
  assert!(
    (actual - expected).abs() <= PIXEL,
    "{what}: {actual:?}, not {expected:?}"
  );
}

/// `outer` lies `by` px outside `inner` on every side.
fn assert_around(inner: Bounds<Pixels>, outer: Bounds<Pixels>, by: f32, what: &str) {
  let want = inner.dilate(px(by));
  assert_near(outer.left(), want.left(), what);
  assert_near(outer.top(), want.top(), what);
  assert_near(outer.right(), want.right(), what);
  assert_near(outer.bottom(), want.bottom(), what);
}

/// The background of the quad painted exactly over `selector`.
fn fill(vcx: &mut VisualTestContext, selector: &'static str) -> Background {
  let at = bounds(vcx, selector);
  vcx.update(|window, _| {
    let at = at.scale(window.scale_factor());
    let close = |a: ScaledPixels, b: ScaledPixels| (a.0 - b.0).abs() <= 1.0;
    window
      .painted_quads()
      .into_iter()
      .find(|quad| {
        close(quad.bounds.origin.x, at.origin.x)
          && close(quad.bounds.origin.y, at.origin.y)
          && close(quad.bounds.size.width, at.size.width)
          && close(quad.bounds.size.height, at.size.height)
      })
      .unwrap_or_else(|| panic!("{selector} paints a quad"))
      .background
  })
}

fn solid(vcx: &mut VisualTestContext, selector: &'static str) -> Hsla {
  fill(vcx, selector)
    .as_solid()
    .unwrap_or_else(|| panic!("{selector} is a solid fill"))
}

fn assert_colour(actual: Hsla, expected: Hsla, what: &str) {
  let (a, e) = (Rgba::from(actual), Rgba::from(expected));
  let close =
    (a.r - e.r).abs() < 0.01 && (a.g - e.g).abs() < 0.01 && (a.b - e.b).abs() < 0.01 && (a.a - e.a).abs() < 0.01;
  assert!(close, "{what}: {a:?}, not {e:?}");
}

fn notify<S: 'static>(host: &Entity<Host<S>>, vcx: &mut VisualTestContext) {
  vcx.update(|_, cx| host.update(cx, |_, cx| cx.notify()));
  draw(vcx);
}

/// What the headless renderer was last given: each glyph's bounds and colour.
type Glyphs = Arc<Mutex<Vec<(Bounds<ScaledPixels>, Hsla)>>>;
/// And the bounds of each image, in paint order.
type Images = Arc<Mutex<Vec<Bounds<ScaledPixels>>>>;

struct Recorder {
  glyphs: Glyphs,
  images: Images,
  atlas: Arc<dyn PlatformAtlas>,
}

impl PlatformHeadlessRenderer for Recorder {
  fn render_scene_to_image(&mut self, scene: &Scene, size: Size<DevicePixels>) -> anyhow::Result<image::RgbaImage> {
    self.render_scene(scene, size)?;
    Ok(image::RgbaImage::new(
      u32::try_from(size.width.0)?,
      u32::try_from(size.height.0)?,
    ))
  }

  fn render_scene(&mut self, scene: &Scene, _: Size<DevicePixels>) -> anyhow::Result<()> {
    let mono = scene.monochrome_sprites.iter().map(|s| (s.bounds, s.color));
    let subpixel = scene.subpixel_sprites.iter().map(|s| (s.bounds, s.color));
    *self.glyphs.lock().expect("the glyph list") = mono.chain(subpixel).collect();
    *self.images.lock().expect("the image list") = scene.polychrome_sprites.iter().map(|s| s.bounds).collect();
    Ok(())
  }

  fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
    self.atlas.clone()
  }
}

/// A headless app with the real text system and `assets`, whose renderer records every frame.
fn recording(assets: Arc<dyn AssetSource>) -> (HeadlessAppContext, Glyphs, Images) {
  let text_system = crate::theme::fonts::tests::text_system();
  let (glyphs, images) = (Glyphs::default(), Images::default());
  let recorded = (glyphs.clone(), images.clone());
  let mut hcx = HeadlessAppContext::with_platform(text_system, assets, move || {
    Ok(Some(Box::new(Recorder {
      glyphs: recorded.0.clone(),
      images: recorded.1.clone(),
      atlas: Arc::new(HeadlessAtlas::default()),
    }) as Box<dyn PlatformHeadlessRenderer>))
  });
  hcx.update(|cx| {
    gpui_kit::init(cx);
    crate::theme::fonts::register(cx);
    super::init(cx);
  });
  (hcx, glyphs, images)
}

/// Fields drawn with the real text system: each placeholder's glyphs come out in the colour its field
/// was given, whatever the look, and a value is drawn in the look's text colour instead.
#[test]
fn each_field_draws_its_placeholder_in_the_colour_it_was_given() {
  let (mut hcx, glyphs, _) = recording(Arc::new(()));
  let magenta = Rgba {
    r: 1.0,
    g: 0.0,
    b: 1.0,
    a: 1.0,
  };
  let fields: [(field_mod::Look, Rgba, &str); 5] = [
    (field_mod::Look::Field, HINT, ""),
    (field_mod::Look::Vault, PLACEHOLDER_UA, ""),
    (field_mod::Look::Challenge, magenta, ""),
    (field_mod::Look::Search, PLACEHOLDER_UA, ""),
    (field_mod::Look::Field, magenta, "typed"),
  ];
  let places: Rc<Vec<Rc<Cell<Bounds<Pixels>>>>> = Rc::new(fields.iter().map(|_| Rc::default()).collect());
  let rows = places.clone();
  let window = hcx
    .open_window(size(px(400.), px(420.)), move |window, cx| {
      cx.new(|cx| {
        let states: Vec<Entity<FieldState>> = fields
          .iter()
          .map(|(_, _, value)| {
            let value = value.to_string();
            cx.new(|cx| FieldState::new(window, cx, |input| input.default_value(value)))
          })
          .collect();
        Host {
          state: states,
          build: Rc::new(
            move |states: &Vec<Entity<FieldState>>, _: &mut Window, _: &mut Context<Host<Vec<Entity<FieldState>>>>| {
              use gpui_kit::base::ElementExt as _;
              crate::theme::text_root(div().size_full().bg(BG))
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(20.))
                .children(
                  states
                    .iter()
                    .zip(fields)
                    .zip(rows.iter())
                    .map(|((state, (look, color, _)), place)| {
                      let place = place.clone();
                      div()
                        .on_prepaint(move |bounds, _, _| place.set(bounds))
                        .child(Field::new(state, "Placeholder", color).look(look))
                    }),
                )
                .into_any_element()
            },
          ),
        }
      })
    })
    .expect("a headless window");
  hcx.run_until_parked();
  hcx
    .capture_screenshot(window.into())
    .expect("the frame reaches the renderer");
  let scale = hcx
    .update_window(window.into(), |_, window, _| window.scale_factor())
    .expect("the window");
  let glyphs = glyphs.lock().expect("the glyph list").clone();
  for (index, (look, color, value)) in fields.iter().enumerate() {
    let place = places[index].get().scale(scale);
    let inside: Vec<Hsla> = glyphs
      .iter()
      .filter(|(bounds, _)| place.contains(&bounds.center()))
      .map(|(_, color)| *color)
      .collect();
    assert!(!inside.is_empty(), "{look:?} draws its text");
    if value.is_empty() {
      for glyph in inside {
        assert_colour(glyph, (*color).into(), &format!("{look:?} placeholder"));
      }
    } else {
      for glyph in inside {
        assert_colour(glyph, TEXT.into(), &format!("{look:?} value, in the text colour"));
      }
    }
  }
}

/// Every line of the hero's sub-line lies in the middle of the main window, however many it takes.
#[test]
fn the_hero_centres_every_line_of_its_sub_line() {
  let long = "The sign-in window could not be displayed. Restart GP Client to finish its update.";
  for (sub, lines) in [("Your traffic is not encrypted", 1), (long, 2)] {
    let (mut hcx, glyphs, _) = recording(Arc::new(()));
    let window = hcx
      .open_window(size(px(MAIN_SIZE.0), px(400.)), move |_, cx| {
        cx.new(|_| Host {
          state: (),
          build: Rc::new(move |(), _: &mut Window, _: &mut Context<Host<()>>| {
            crate::theme::text_root(div().size_full())
              .px(px(18.))
              .child(Hero::new(3, "Connection failed").sub(sub))
              .into_any_element()
          }),
        })
      })
      .expect("a headless window");
    hcx.run_until_parked();
    hcx
      .capture_screenshot(window.into())
      .expect("the frame reaches the renderer");
    let scale = hcx
      .update_window(window.into(), |_, window, _| window.scale_factor())
      .expect("the window");
    let muted: Hsla = MUTED.into();
    let mut drawn: Vec<Bounds<f32>> = glyphs
      .lock()
      .expect("the glyph list")
      .iter()
      .filter(|(_, color)| *color == muted)
      .map(|(bounds, _)| bounds.map(|at| at.as_f32() / scale))
      .collect();
    drawn.sort_by(|a, b| a.center().y.total_cmp(&b.center().y));
    let rows: Vec<_> = drawn.chunk_by(|a, b| b.center().y - a.center().y < 6.).collect();
    assert_eq!(rows.len(), lines, "{sub:?}");
    for row in rows {
      let left = row.iter().map(Bounds::left).fold(f32::MAX, f32::min);
      let right = row.iter().map(Bounds::right).fold(0., f32::max);
      let off = f32::midpoint(left, right) - f32::from(px(MAIN_SIZE.0)) / 2.;
      assert!(off.abs() < 3., "{sub:?}: a line lies {off} px off the middle");
    }
  }
}

/// Art in boxes of another shape than its image, in a flex row as the gallery places it and in a plain
/// block: each image is drawn whole inside its box, centred, in its own aspect ratio.
#[test]
fn art_keeps_its_aspect_ratio_in_any_box() {
  use image::GenericImageView as _;
  const PLACED: [(Art, f32, f32, bool); 5] = [
    (Art::KofiButton, 120., 36., true),
    (Art::KofiButton, 120., 36., false),
    (Art::KofiButton, 20., 60., true),
    (Art::EthQr, 64., 64., true),
    (Art::RevolutQr, 150., 40., false),
  ];
  let (mut hcx, _, images) = recording(Arc::new(crate::app::Assets));
  let places: Rc<Vec<Rc<Cell<Bounds<Pixels>>>>> = Rc::new(PLACED.iter().map(|_| Rc::default()).collect());
  let boxes = places.clone();
  let window = hcx
    .open_window(size(px(400.), px(400.)), move |_, cx| {
      cx.new(|_| Host {
        state: (),
        build: Rc::new(move |_: &(), window: &mut Window, _: &mut Context<Host<()>>| {
          use gpui_kit::base::ElementExt as _;
          div()
            .p(px(20.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .children(
              PLACED
                .iter()
                .zip(boxes.iter())
                .map(|((art, width, height, in_row), place)| {
                  let place = place.clone();
                  let boxed = div()
                    .w(px(*width))
                    .h(px(*height))
                    .on_prepaint(move |bounds, _, _| place.set(bounds))
                    .child(icons::art(*art, window).size_full());
                  let parent = if *in_row {
                    div().flex().items_center().gap(px(10.))
                  } else {
                    div()
                  };
                  parent.child(boxed)
                }),
            )
            .into_any_element()
        }),
      })
    })
    .expect("a headless window");
  for _ in 0..2 {
    hcx.run_until_parked();
    hcx
      .update_window(window.into(), |_, window, cx| window.draw(cx).clear(cx))
      .expect("the window");
  }
  hcx
    .capture_screenshot(window.into())
    .expect("the frame reaches the renderer");
  let scale = hcx
    .update_window(window.into(), |_, window, _| window.scale_factor())
    .expect("the window");
  let drawn = images.lock().expect("the image list").clone();
  assert_eq!(drawn.len(), PLACED.len(), "each art is drawn once: {drawn:?}");
  let near = |a: ScaledPixels, b: ScaledPixels| (a.0 - b.0).abs() <= 1.0;
  for ((art, ..), (place, image)) in PLACED.iter().zip(places.iter().zip(drawn)) {
    let place = place.get().scale(scale);
    let file = icons::asset(&art.path(scale)).expect("the art is served");
    let (width, height) = image::load_from_memory(&file).expect("a PNG").dimensions();
    let ratio = width as f32 / height as f32;
    let what = format!("{art:?} in {place:?}, drawn at {image:?}");
    assert!(
      near(image.size.height, ScaledPixels(image.size.width.0 / ratio)),
      "{what}: not its {width}x{height} ratio"
    );
    assert!(
      near(image.size.width, place.size.width) || near(image.size.height, place.size.height),
      "{what}: it fills one side"
    );
    assert!(
      image.size.width.0 <= place.size.width.0 + 1.0 && image.size.height.0 <= place.size.height.0 + 1.0,
      "{what}: it stays in its box"
    );
    let (centre, middle) = (image.center(), place.center());
    assert!(near(centre.x, middle.x) && near(centre.y, middle.y), "{what}: centred");
  }
}

#[gpui_kit::test]
fn a_disabled_challenge_button_greys_out_and_any_other_disabled_button_fades(cx: &mut TestAppContext) {
  let (_, mut vcx) = mount(
    cx,
    400.,
    300.,
    |_, _| (),
    |_, _, _| {
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(Button::new("chal", Kind::Challenge).label("Verify").disabled(true))
        .child(Button::new("soft", Kind::Soft).label("Browse"))
        .child(Button::new("soft-off", Kind::Soft).label("Browse").disabled(true))
        .into_any_element()
    },
  );
  assert_colour(
    solid(&mut vcx, "button-chal"),
    DISABLED_BG.into(),
    "the grey, not faded",
  );
  assert_colour(solid(&mut vcx, "button-soft"), RAISE.into(), "enabled");
  assert_colour(
    solid(&mut vcx, "button-soft-off"),
    Hsla::from(RAISE).opacity(0.6),
    "faded to .6",
  );
}

#[gpui_kit::test]
fn the_focus_ring_lies_outside_the_border_of_every_control(cx: &mut TestAppContext) {
  let (_, mut vcx) = mount(
    cx,
    400.,
    400.,
    |window, cx| {
      (
        cx.new(|cx| FieldState::new(window, cx, |input| input)),
        cx.new(|cx| DropdownState::new(methods(), None, cx)),
      )
    },
    |(field, picker), _, _| {
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(20.))
        .child(Button::new("soft", Kind::Soft).label("Browse"))
        .child(Switch::new("sw", false, "Wifi"))
        .child(
          div()
            .w_full()
            .debug_selector(|| "pin".into())
            .child(Field::new(field, "PIN", PLACEHOLDER_UA)),
        )
        .child(Dropdown::new("pick", picker, "Select"))
        .into_any_element()
    },
  );
  keys(&mut vcx, "tab");
  let soft = bounds(&mut vcx, "button-soft");
  assert_around(
    soft,
    bounds(&mut vcx, "focus-border"),
    0.0,
    "the accent border covers the 1 px border",
  );
  assert_around(
    soft,
    bounds(&mut vcx, "focus-halo"),
    RING_WIDTH,
    "the halo starts at the border's edge",
  );

  keys(&mut vcx, "tab");
  let switch = bounds(&mut vcx, "switch-sw");
  assert_around(
    switch,
    bounds(&mut vcx, "focus-border"),
    0.0,
    "a control without a border",
  );
  assert_around(
    switch,
    bounds(&mut vcx, "focus-halo"),
    RING_WIDTH,
    "a control without a border",
  );

  click(&mut vcx, "pin");
  assert!(
    vcx.debug_bounds("focus-border").is_none(),
    "a field keeps its own border"
  );
  let pin = bounds(&mut vcx, "pin");
  assert_around(pin, bounds(&mut vcx, "focus-halo"), RING_WIDTH, "the field's halo");

  click(&mut vcx, "dropdown-pick");
  let trigger = bounds(&mut vcx, "dropdown-pick");
  assert_around(
    trigger,
    bounds(&mut vcx, "focus-halo"),
    RING_WIDTH,
    "the open dropdown's halo",
  );
}

#[gpui_kit::test]
fn the_window_buttons_click_without_moving_the_window_and_the_bar_moves_it(cx: &mut TestAppContext) {
  let (closes, close) = counter();
  let (minimizes, minimize) = counter();
  let (_, mut vcx) = mount(
    cx,
    500.,
    120.,
    |_, _| (),
    move |_, _, _| {
      Header::new()
        .left(header::brand("GP", "Client"))
        .child(WindowButton::new("min", Icon::Minus, 14., 2., "Minimize").on_click(minimize.clone()))
        .child(
          WindowButton::new("close", Icon::Close, 14., 2., "Close")
            .kind(WindowKind::Close)
            .on_click(close.clone()),
        )
        .into_any_element()
    },
  );
  let moves = header::moves();
  click(&mut vcx, "button-close");
  click(&mut vcx, "button-min");
  assert_eq!((closes.get(), minimizes.get()), (1, 1));
  assert_eq!(
    header::moves(),
    moves,
    "a press on a window button does not move the window"
  );

  click_at(&mut vcx, point(px(250.), px(header::HEIGHT / 2.)));
  assert_eq!(header::moves(), moves + 1, "a press on the bar moves the window");
  click_at(&mut vcx, point(px(250.), px(header::HEIGHT + 20.)));
  assert_eq!(header::moves(), moves + 1, "below the bar nothing moves");

  keys(&mut vcx, "tab");
  press(&mut vcx, "enter");
  assert_eq!(
    minimizes.get(),
    2,
    "Tab reaches the first window button and Enter clicks it"
  );
  assert_eq!(header::moves(), moves + 1);
}

#[gpui_kit::test]
fn a_long_state_leaves_the_window_buttons_in_the_header(cx: &mut TestAppContext) {
  let (_, mut vcx) = mount(
    cx,
    300.,
    120.,
    |_, _| (),
    |_, _, _| {
      Header::new()
        .left(header::brand("GP", "Client").debug_selector(|| "brand".into()))
        .child(div().min_w_0().debug_selector(|| "state".into()).child(StatusPill::new(
          "A state that takes more words than there is room for",
          crate::theme::tokens::GREEN,
          true,
        )))
        .child(WindowButton::new("close", Icon::Close, 14., 2., "Close"))
        .into_any_element()
    },
  );
  let close = bounds(&mut vcx, "button-close");
  assert_near(close.size.width, px(30.), "the whole button");
  assert_eq!(close.right(), px(292.));
  let (brand, state) = (bounds(&mut vcx, "brand"), bounds(&mut vcx, "state"));
  assert_near(state.left() - brand.right(), px(10.), "the gap");
}

#[gpui_kit::test]
fn a_tooltip_shows_after_the_delay_and_hides_when_the_mouse_leaves(cx: &mut TestAppContext) {
  let (_, mut vcx) = mount(
    cx,
    400.,
    200.,
    |_, _| (),
    |_, _, _| {
      div()
        .p(px(40.))
        .child(WindowButton::new("gear", Icon::Gear, 16., 1.8, "Settings"))
        .into_any_element()
    },
  );
  let button = bounds(&mut vcx, "button-gear");
  vcx.simulate_mouse_move(button.center(), None, Modifiers::none());
  draw(&mut vcx);
  assert!(vcx.debug_bounds("tooltip").is_none(), "not before the delay");
  cx.executor().advance_clock(Duration::from_millis(600));
  draw(&mut vcx);
  let tip = bounds(&mut vcx, "tooltip");
  assert!(tip.size.width > px(0.) && tip.size.width <= px(280.), "{tip:?}");

  vcx.simulate_mouse_move(point(px(350.), px(180.)), None, Modifiers::none());
  draw(&mut vcx);
  assert!(vcx.debug_bounds("tooltip").is_none(), "gone once the mouse leaves");
}

#[gpui_kit::test]
fn switch_and_optin_rows_toggle_and_a_disabled_switch_fades(cx: &mut TestAppContext) {
  #[derive(Default)]
  struct Rows {
    wifi: bool,
    optin: bool,
    info: usize,
    locked: usize,
  }
  let (host, mut vcx) = mount(
    cx,
    500.,
    500.,
    |_, _| Rc::new(RefCell::new(Rows::default())),
    |rows, _, cx| {
      let host = cx.entity().downgrade();
      let set = |field: fn(&mut Rows, bool)| {
        let (rows, host) = (rows.clone(), host.clone());
        move |value: bool, _: &mut Window, cx: &mut gpui_kit::App| {
          field(&mut rows.borrow_mut(), value);
          let _ = host.update(cx, |_, cx| cx.notify());
        }
      };
      let info = {
        let rows = rows.clone();
        Rc::new(move |_: &mut Window, _: &mut gpui_kit::App| rows.borrow_mut().info += 1)
      };
      let locked = {
        let rows = rows.clone();
        move |_: bool, _: &mut Window, _: &mut gpui_kit::App| rows.borrow_mut().locked += 1
      };
      let now = rows.borrow();
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(
          SwitchRow::new(
            Switch::new("wifi", now.wifi, "Wifi").on_toggle(set(|r, v| r.wifi = v)),
            "Wifi",
          )
          .desc("Reconnect on a new network"),
        )
        .child(
          OptinRow::new(
            Switch::new("optin", now.optin, "Unlock").on_toggle(set(|r, v| r.optin = v)),
            "Unlock automatically",
            "With the keyring",
          )
          .on(now.optin)
          .info("About", info.clone()),
        )
        .child(
          OptinRow::new(
            Switch::new("off", true, "Unlock").on_toggle(locked),
            "Unlock automatically",
            "No keyring",
          )
          .on(true)
          .disabled(true)
          .info("About", info),
        )
        .child(Switch::new("alone", false, "Alone").disabled(true))
        .into_any_element()
    },
  );
  let rows = host.read_with(&vcx, |host, _| host.state.clone());
  click(&mut vcx, "switch-wifi");
  assert!(rows.borrow().wifi);
  cx.executor()
    .advance_clock(motion::T_SWITCH + Duration::from_millis(20));
  draw(&mut vcx);
  draw(&mut vcx);
  let knob = bounds(&mut vcx, "switch-wifi-knob").left() - bounds(&mut vcx, "switch-wifi").left();
  assert_near(knob, px(switch_mod::knob_left(true)), "the knob slid to the on side");

  click(&mut vcx, "switch-optin");
  assert!(rows.borrow().optin);
  click(&mut vcx, "optin-info-optin");
  assert_eq!(rows.borrow().info, 1);
  press(&mut vcx, "space");
  assert_eq!(rows.borrow().info, 2, "the info button takes the keyboard too");

  click(&mut vcx, "switch-off");
  assert_eq!(rows.borrow().locked, 0, "a disabled row's switch stops");
  assert!(vcx.debug_bounds("optin-info-off").is_none(), "and has no info button");
  let row_knob = solid(&mut vcx, "switch-off-knob");
  assert_colour(
    row_knob,
    Hsla::from(WHITE).opacity(0.5),
    "the switch of a disabled row fades to .5",
  );
  let lone_knob = solid(&mut vcx, "switch-alone-knob");
  assert_colour(
    lone_knob,
    Hsla::from(WHITE).opacity(0.5),
    "a disabled switch alone fades to .5",
  );
}

#[test]
fn a_disabled_optin_row_keeps_its_text_readable() {
  let (mut hcx, glyphs, _) = recording(Arc::new(()));
  let window = hcx
    .open_window(size(px(400.), px(120.)), move |_, cx| {
      cx.new(|_| Host {
        state: (),
        build: Rc::new(move |(), _: &mut Window, _: &mut Context<Host<()>>| {
          let switch = Switch::new("off", false, "Unlock");
          let row = OptinRow::new(switch, "Unlock automatically", "No keyring").disabled(true);
          crate::theme::text_root(div().size_full()).child(row).into_any_element()
        }),
      })
    })
    .expect("a headless window");
  hcx.run_until_parked();
  hcx
    .capture_screenshot(window.into())
    .expect("the frame reaches the renderer");
  let mut drawn: Vec<f32> = glyphs
    .lock()
    .expect("the glyph list")
    .iter()
    .map(|(_, color)| color.a)
    .collect();
  drawn.dedup();
  assert_eq!(drawn, [1.0]);
}

#[gpui_kit::test]
fn the_identity_picker_draws_its_avatar_and_rows_and_picks(cx: &mut TestAppContext) {
  let identities = || {
    vec![
      Choice::new("work", "Work").sub("vpn.example.com").icon(Icon::AuthSaml),
      Choice::new("lab", "Lab")
        .sub("lab.example.org")
        .icon(Icon::AuthSmartCard),
    ]
  };
  let (host, mut vcx) = mount(
    cx,
    400.,
    500.,
    move |_, cx| {
      (
        cx.new(|cx| DropdownState::new(identities(), Some("work"), cx)),
        cx.new(|cx| DropdownState::new(Vec::new(), None, cx)),
      )
    },
    |(picker, nobody), _, _| {
      div()
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(20.))
        .child(Dropdown::new("pick", picker, "No identity").look(Look::Identity))
        .child(
          Dropdown::new("none", nobody, "No identity")
            .look(Look::Identity)
            .placeholder_sub("Add one"),
        )
        .into_any_element()
    },
  );
  let picker = host.read_with(&vcx, |host, _| host.state.0.clone());
  assert_near(bounds(&mut vcx, "dropdown-pick").size.height, px(62.), "the picker");
  let avatar = bounds(&mut vcx, "pick-avatar").size;
  assert_near(avatar.width, px(42.), "the avatar");
  assert_eq!(avatar.width, avatar.height, "the avatar is square");
  assert!(
    fill(&mut vcx, "pick-avatar").as_solid().is_none(),
    "a chosen identity's avatar has the accent gradient"
  );
  assert_colour(
    solid(&mut vcx, "none-avatar"),
    SWITCH_OFF.into(),
    "no identity: the grey avatar",
  );

  click(&mut vcx, "dropdown-pick");
  assert!(picker.read_with(&vcx, |picker, _| picker.is_open()));
  for icon in ["pick-option-0-icon", "pick-option-1-icon"] {
    let drawn = bounds(&mut vcx, icon).size;
    assert_near(drawn.width, px(30.), icon);
    assert_eq!(drawn.width, drawn.height, "{icon} is square");
  }
  let trigger = bounds(&mut vcx, "dropdown-pick");
  assert!(bounds(&mut vcx, "pick-menu").top() > trigger.bottom());
  click(&mut vcx, "pick-option-1");
  let chosen = picker.read_with(&vcx, |picker, _| picker.selected_value());
  assert_eq!(chosen.as_deref(), Some("lab"));
  assert!(!picker.read_with(&vcx, |picker, _| picker.is_open()));
}

#[gpui_kit::test]
fn challenge_links_take_clicks_and_keys_and_show_the_ring(cx: &mut TestAppContext) {
  let (uses, use_password) = counter();
  let (cancels, cancel) = counter();
  let (_, mut vcx) = mount(
    cx,
    400.,
    200.,
    |_, _| (),
    move |_, _, _| {
      div()
        .p(px(20.))
        .child(challenge::links(vec![
          Link::new("pw", "Use password")
            .accent(true)
            .on_click(use_password.clone())
            .into_any_element(),
          Link::new("cancel", "Cancel")
            .on_click(cancel.clone())
            .into_any_element(),
        ]))
        .into_any_element()
    },
  );
  let (pw, back) = (bounds(&mut vcx, "link-pw"), bounds(&mut vcx, "link-cancel"));
  assert!(back.left() > pw.right(), "a dot sits between the links");
  assert_near(pw.center().y, back.center().y, "one row");

  keys(&mut vcx, "tab");
  assert_around(pw, bounds(&mut vcx, "focus-border"), 0.0, "the link's ring");
  press(&mut vcx, "enter");
  assert_eq!(uses.get(), 1);
  keys(&mut vcx, "tab");
  press(&mut vcx, "space");
  assert_eq!(cancels.get(), 1);
  click(&mut vcx, "link-pw");
  assert_eq!(uses.get(), 2);
  assert!(vcx.debug_bounds("focus-border").is_none(), "no ring after a click");
}

#[gpui_kit::test]
fn a_disabled_dropdown_opens_by_no_path(cx: &mut TestAppContext) {
  let (host, mut vcx) = mount(
    cx,
    400.,
    400.,
    |_, cx| {
      (
        cx.new(|cx| DropdownState::new(methods(), Some("auto"), cx)),
        Rc::new(Cell::new(false)),
      )
    },
    |(picker, disabled), _, _| {
      div()
        .p(px(20.))
        .child(Dropdown::new("pick", picker, "Select").disabled(disabled.get()))
        .into_any_element()
    },
  );
  let (picker, disabled) = host.read_with(&vcx, |host, _| host.state.clone());
  let is_open = |vcx: &mut VisualTestContext| picker.read_with(vcx, |picker, _| picker.is_open());
  keys(&mut vcx, "tab");
  disabled.set(true);
  notify(&host, &mut vcx);

  click(&mut vcx, "dropdown-pick");
  assert!(!is_open(&mut vcx), "not by a click");
  for key in ["down", "up", "enter", "space"] {
    press(&mut vcx, key);
    assert!(!is_open(&mut vcx), "not by {key}");
  }
  let opened = vcx.update(|window, cx| {
    picker.update(cx, |picker, cx| picker.open(window, cx));
    picker.read(cx).is_open()
  });
  assert!(!opened, "not from code");
  draw(&mut vcx);
  assert!(vcx.debug_bounds("pick-menu").is_none());

  disabled.set(false);
  notify(&host, &mut vcx);
  keys(&mut vcx, "tab");
  keys(&mut vcx, "down");
  assert!(is_open(&mut vcx), "enabled again, Down opens it");
  disabled.set(true);
  notify(&host, &mut vcx);
  assert!(!is_open(&mut vcx), "disabling an open dropdown closes it");
  assert!(vcx.debug_bounds("pick-menu").is_none());
}

#[gpui_kit::test]
fn the_menu_closes_when_its_trigger_goes_away_or_moves(cx: &mut TestAppContext) {
  struct Place {
    shown: Cell<bool>,
    top: Cell<f32>,
  }
  let (host, mut vcx) = mount(
    cx,
    400.,
    500.,
    |_, cx| {
      (
        cx.new(|cx| DropdownState::new(methods(), None, cx)),
        Rc::new(Place {
          shown: Cell::new(true),
          top: Cell::new(20.),
        }),
      )
    },
    |(picker, place), _, _| {
      div()
        .pt(px(place.top.get()))
        .px(px(20.))
        .when(place.shown.get(), |this| {
          this.child(Dropdown::new("pick", picker, "Select"))
        })
        .into_any_element()
    },
  );
  let (picker, place) = host.read_with(&vcx, |host, _| host.state.clone());
  let is_open = |vcx: &mut VisualTestContext| picker.read_with(vcx, |picker, _| picker.is_open());
  click(&mut vcx, "dropdown-pick");
  assert!(is_open(&mut vcx));

  place.shown.set(false);
  notify(&host, &mut vcx);
  draw(&mut vcx);
  assert!(!is_open(&mut vcx), "the trigger is gone, so is its menu");
  place.shown.set(true);
  notify(&host, &mut vcx);
  assert!(!is_open(&mut vcx), "and it does not come back with the trigger");
  assert!(vcx.debug_bounds("pick-menu").is_none());

  click(&mut vcx, "dropdown-pick");
  assert!(is_open(&mut vcx));
  place.top.set(120.);
  notify(&host, &mut vcx);
  draw(&mut vcx);
  assert!(!is_open(&mut vcx), "the trigger moved, so the menu closed");
  let refocused = vcx.update(|window, cx| picker.read(cx).trigger_focus().is_focused(window));
  assert!(refocused, "the focus left the closed menu for the trigger");

  click(&mut vcx, "dropdown-pick");
  assert!(is_open(&mut vcx), "it opens again at the new place");
  let menu = bounds(&mut vcx, "pick-menu");
  assert!(menu.top() > bounds(&mut vcx, "dropdown-pick").bottom());
}

fn open_gallery(cx: &mut TestAppContext, page: GalleryPage) -> (VisualTestContext, Entity<Gallery>) {
  let opening = cx.update(|cx| Gallery::open(cx, page));
  cx.run_until_parked();
  let (window, gallery) = opening
    .now_or_never()
    .expect("the window opened")
    .expect("the gallery opens");
  let mut vcx = VisualTestContext::from_window(window, cx);
  for _ in 0..3 {
    draw(&mut vcx);
  }
  (vcx, gallery)
}

#[gpui_kit::test]
fn every_gallery_page_stages_its_state(cx: &mut TestAppContext) {
  cx.update(|cx| {
    gpui_kit::init(cx);
    super::init(cx);
  });
  for page in GalleryPage::ALL {
    assert_eq!(GalleryPage::from_name(page.name()), Some(page));
    let (mut vcx, gallery) = open_gallery(cx, page);
    let open: Vec<GalleryPage> = GalleryPage::ALL
      .into_iter()
      .filter(|other| {
        gallery.read_with(&vcx, |gallery, cx| {
          gallery.menu(*other).is_some_and(|menu| menu.read(cx).is_open())
        })
      })
      .collect();
    let field = gallery.read_with(&vcx, |gallery, _| gallery.portal_field().clone());
    let field_menu = field.read_with(&vcx, |field, _| field.menu_open());
    match page {
      GalleryPage::Rest => {
        assert!(open.is_empty() && !field_menu, "nothing open at rest");
        assert!(vcx.debug_bounds("focus-border").is_none());
      }
      GalleryPage::Select | GalleryPage::Identity | GalleryPage::Certificate => {
        assert_eq!(open, [page]);
        let (menu, trigger) = match page {
          GalleryPage::Select => ("g-select-menu", "dropdown-g-select"),
          GalleryPage::Identity => ("g-identity-menu", "dropdown-g-identity"),
          _ => ("g-certificate-menu", "dropdown-g-certificate"),
        };
        assert!(
          bounds(&mut vcx, menu).top() > bounds(&mut vcx, trigger).bottom(),
          "{page:?} opens below"
        );
      }
      GalleryPage::Flipped => {
        assert_eq!(open, [page]);
        let menu = bounds(&mut vcx, "g-flip-menu");
        let trigger = bounds(&mut vcx, "dropdown-g-flip");
        assert!(
          menu.bottom() < trigger.top(),
          "flipped above: {menu:?} over {trigger:?}"
        );
        assert!(
          trigger.bottom() > px(gallery::SIZE.height - 60.),
          "at the window's bottom edge: {trigger:?}"
        );
      }
      GalleryPage::ContextMenu => {
        assert!(open.is_empty() && field_menu, "the portal field's menu is open");
        assert!(vcx.debug_bounds("field-menu").is_some());
      }
      GalleryPage::Focus => {
        assert!(open.is_empty() && !field_menu);
        let (_, second) = gallery.read_with(&vcx, |gallery, _| {
          let (first, second) = gallery.focus_pair();
          (first.clone(), second.clone())
        });
        let focused = vcx.update(|window, cx| second.read(cx).trigger_focus().is_focused(window));
        assert!(focused, "Tab moved the focus to the second dropdown");
        let trigger = bounds(&mut vcx, "dropdown-g-search");
        assert_around(trigger, bounds(&mut vcx, "focus-border"), 0.0, "its ring");
      }
    }
    assert_eq!(
      vcx.update(|window, _| window.viewport_size()),
      size(px(gallery::SIZE.width), px(gallery::SIZE.height))
    );
  }
}
