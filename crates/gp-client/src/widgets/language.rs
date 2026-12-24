//! The language picker (13.2): the globe and `language_label`, then a searchable dropdown of the
//! catalog languages with their English names as sub-lines. It owns its catalog keys. Picking emits
//! `DropdownEvent::Changed` with a value [`choice_of`] turns into the config's `LocaleChoice`.

use gp_client_core::config::LocaleChoice;
use gpui_kit::{
  App, AppContext as _, Entity, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
};

use super::dropdown::{Choice, Dropdown, DropdownState};
use super::icons::{self, Icon};
use crate::i18n;
use crate::theme::tokens::{COMPACT, FAINT};
use crate::theme::{px, text_px};

const SYSTEM: &str = "system";

/// The dropdown value of a choice: the locale code, or `system`.
pub fn value_of(choice: &LocaleChoice) -> SharedString {
  match choice {
    LocaleChoice::System => SYSTEM.into(),
    LocaleChoice::Fixed(code) => code.clone().into(),
  }
}

pub fn choice_of(value: &str) -> LocaleChoice {
  if value == SYSTEM {
    LocaleChoice::System
  } else {
    LocaleChoice::Fixed(value.to_owned())
  }
}

/// The options in 1.6.1's order, labelled in the current language.
pub fn choices() -> Vec<Choice> {
  i18n::language_options()
    .into_iter()
    .map(|option| {
      let choice = Choice::new(value_of(&option.choice), option.label);
      match option.sub {
        Some(sub) => choice.sub(sub),
        None => choice,
      }
    })
    .collect()
}

/// The picker's state for `Config.locale`.
pub fn state(configured: Option<&str>, window: &mut Window, cx: &mut App) -> Entity<DropdownState> {
  let selected = value_of(&i18n::choice(configured));
  cx.new(|cx| DropdownState::new(choices(), Some(&selected), cx).searchable(window, cx))
}

/// The dropdown alone, for the settings row that puts it beside its own title.
pub fn dropdown(state: &Entity<DropdownState>, cx: &mut App) -> Dropdown {
  state.update(cx, |state, cx| state.set_choices(choices(), cx));
  Dropdown::new("language", state, i18n::language_system())
    .search_texts(i18n::language_search(), i18n::language_no_matches())
}

/// The 13.2 row: centred, the label on the left and the dropdown on the right.
#[derive(IntoElement)]
pub struct LanguagePicker {
  state: Entity<DropdownState>,
}

/// The least width of the dropdown and of its menu. The compact design needs more of it for the text in
/// the search field.
const WIDTH: f32 = if COMPACT { 180.0 } else { 170.0 };

impl LanguagePicker {
  pub fn new(state: &Entity<DropdownState>) -> Self {
    Self { state: state.clone() }
  }
}

impl RenderOnce for LanguagePicker {
  fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
    div()
      .w_full()
      .mt(px(14.))
      .flex()
      .items_center()
      .justify_center()
      .child(
        div()
          .flex()
          .items_center()
          .mr(px(22.))
          .text_size(text_px(12.))
          .text_color(FAINT)
          .child(
            div()
              .mr(px(10.))
              .child(icons::icon(Icon::GlobeLanguage, 14., 1.8, FAINT)),
          )
          .child(i18n::language_label()),
      )
      .child(div().min_w(px(WIDTH)).child(dropdown(&self.state, cx)))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn values_round_trip_to_the_config_choice() {
    for choice in [LocaleChoice::System, LocaleChoice::Fixed("fy".into())] {
      assert_eq!(choice_of(&value_of(&choice)), choice);
    }
  }

  #[test]
  fn the_options_keep_their_endonyms_in_every_language() {
    for locale in [i18n::Locale::En, i18n::Locale::Nl, i18n::Locale::Fy] {
      let choices = i18n::with_locale(locale, choices);
      let labels: Vec<_> = choices.iter().skip(1).map(|c| c.label.to_string()).collect();
      assert_eq!(labels, ["English", "Nederlands", "Frysk"]);
      assert_eq!(choices[0].value, "system");
      assert_eq!(choices[3].sub.as_deref(), Some("Frisian"));
    }
  }
}
