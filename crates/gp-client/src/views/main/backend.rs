//! The backend screens (ui-main 11, 12, 1.16, 1.18): install or update the backend from C3's install
//! table, or update this app when the backend is newer; Re-check asks the gate again. On Windows the
//! installer of the app brings a backend too, so the screens say to run it and offer only Re-check.

use gp_client_core::session::snapshot::AppSnapshot;
use gp_client_core::system::{InstallKind, InstallOption, InstallOutcome, ManualUpdate, SelfUpdateOutcome};
use gpui_kit::{
  Animation, AnimationExt as _, AnyElement, App, ClipboardItem, Context, Div, InteractiveElement, IntoElement,
  ParentElement, Rgba, Styled, Transformation, Window, div, percentage, relative,
};

use super::{DASH, IconLink, MainView, StatusLine};
use crate::i18n;
use crate::platform;
use crate::store::{AppUpdate, Install};
use crate::theme::tokens::*;
use crate::theme::{exact, gradient, line_carry, motion, px, shadow, text_px, text_size};
use crate::views::{RELEASES_URL, app_version};
use crate::widgets::button::{Button, Kind};
use crate::widgets::card::{self, Status, TermCard};
use crate::widgets::dropdown::{Choice, Dropdown};
use crate::widgets::icons::{self, Icon};
use crate::widgets::language::LanguagePicker;
use crate::widgets::scroll::ScrollArea;

/// The install kind a system-type value names.
pub(super) fn kind_of(value: &str) -> Option<InstallKind> {
  InstallKind::ALL.into_iter().find(|kind| kind.as_str() == value)
}

impl MainView {
  /// The install option shown: the user's pick, else the detected kind, else the first.
  fn install_option<'a>(&self, app: &'a AppSnapshot, cx: &App) -> Option<&'a InstallOption> {
    let options = &app.system.install_options;
    let wanted = self.store.read(cx).ui.install_kind.or(app.system.install_kind);
    wanted
      .and_then(|kind| options.iter().find(|o| o.kind == kind))
      .or_else(|| options.first())
  }

  /// Backend missing, or too old to talk to (ui-main 11).
  pub(super) fn backend(&mut self, outdated: bool, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let (title, sub) = if outdated {
      (i18n::main_backend_title_update(), i18n::main_backend_sub_update())
    } else {
      (i18n::main_backend_title(), i18n::main_backend_sub())
    };
    let mut content =
      wrap()
        .child(LanguagePicker::new(&self.language))
        .child(hero(Icon::ServerRack, Icon::Exclaim, title, sub));
    content = if cfg!(windows) {
      self.with_installer(content, app, cx)
    } else {
      self.with_install(content, outdated, app, cx)
    };
    content = content.child(self.recheck(false, cx));
    scrolled("backend", &self.scroll, content)
  }

  /// `content` with the way to the installer of Windows, which brings the backend: the update that waits, or else the
  /// page with the releases.
  fn with_installer(&mut self, content: Div, app: &AppSnapshot, cx: &mut Context<Self>) -> Div {
    if app.app_update().is_some() {
      return self.with_app_update(content, app, cx);
    }
    content.child(
      div().mt(px(18.)).child(
        Button::new("get-installer", Kind::Action)
          .label(i18n::main_backend_get_installer())
          .on_click(|_, cx| platform::open_url(RELEASES_URL, cx)),
      ),
    )
  }

  /// Something else has the name of the backend. An install would not take it away, so there is only advice.
  pub(super) fn untrusted(&mut self, cx: &mut Context<Self>) -> AnyElement {
    let content = wrap()
      .child(LanguagePicker::new(&self.language))
      .child(hero(
        Icon::ShieldAlert,
        Icon::Exclaim,
        i18n::main_backend_title_untrusted(),
        i18n::main_backend_sub_untrusted(),
      ))
      .child(self.recheck(false, cx));
    scrolled("backend-untrusted", &self.scroll, content)
  }

  /// `content` with the system type, the install button and the commands to install by hand.
  fn with_install(&mut self, content: Div, outdated: bool, app: &AppSnapshot, cx: &mut Context<Self>) -> Div {
    let option = self.install_option(app, cx).cloned();
    let choices: Vec<Choice> = app
      .system
      .install_options
      .iter()
      .map(|o| Choice::new(o.kind.as_str(), i18n::install_kind(o.kind)))
      .collect();
    let selected = option.as_ref().map(|o| o.kind.as_str());
    self.system_type.update(cx, |state, cx| {
      if state.choices() != choices.as_slice() {
        state.set_choices(choices, cx);
      }
      if state.selected_value().as_deref() != selected {
        state.select(selected, cx);
      }
    });
    let install_state = self.store.read(cx).ui.backend.install.clone();
    let installing = matches!(install_state, Some(Install::Asking | Install::Running));
    let label = match (installing, outdated) {
      (true, true) => i18n::main_updating(),
      (true, false) => i18n::main_installing(),
      (false, true) => i18n::main_update_backend(),
      (false, false) => i18n::main_install_backend(),
    };
    let install = self.act(cx, Self::install);
    let mut content = content
      .child(
        div()
          .mt(px(26.))
          .child(
            div()
              .flex()
              .items_baseline()
              .gap(px(8.))
              .mb(px(9.))
              .child(
                div()
                  .text_size(text_px(11.))
                  .font_weight(W600)
                  .text_color(FAINT)
                  .child(i18n::capitals(i18n::main_system_type())),
              )
              .child(
                div()
                  .text_size(text_px(11.))
                  .text_color(HINT)
                  .child(i18n::main_system_type_hint()),
              ),
          )
          .child(Dropdown::new("system-type", &self.system_type, i18n::common_select())),
      )
      .child(
        div().mt(px(16.)).child(
          Button::new("install", Kind::Action)
            .icon(Icon::Install, 17., 2.)
            .label(label)
            .disabled(installing || option.is_none())
            .on_click(move |window, cx| install(window, cx)),
        ),
      )
      .children(install_state.as_ref().map(install_status).map(status))
      .child(or_rule(i18n::main_or_manual()));
    if let Some(option) = option {
      let count = option.steps.len();
      let all = option
        .steps
        .iter()
        .map(|s| s.command.as_str())
        .collect::<Vec<_>>()
        .join("\n");
      content = content
        .child(
          div().mt(px(18.)).child(
            TermCard::new(i18n::main_term_label())
              .children(option.steps.iter().enumerate().map(|(i, step)| {
                card::term_step(
                  i + 1,
                  i18n::install_step(step.action),
                  step.command.clone(),
                  i18n::main_copy(),
                  i + 1 == count,
                )
              }))
              .child(card::term_note(i18n::install_note(option.kind))),
          ),
        )
        .child(self.copy_all(all, cx));
    }
    content
  }

  fn copy_all(&self, all: String, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let done = self.local.copied_all;
    let copy = self.act(cx, move |this, _, cx| {
      cx.write_to_clipboard(ClipboardItem::new_string(all.clone()));
      this.local.copied_all = true;
      this.local.copied_reset = Some(cx.spawn(async move |this, cx| {
        cx.background_executor().timer(motion::COPY_FEEDBACK).await;
        let _ = this.update(cx, |this, cx| {
          this.local.copied_all = false;
          cx.notify();
        });
      }));
      cx.notify();
    });
    div().mt(px(14.)).child(
      Button::new("copy-all", Kind::Secondary)
        .icon(if done { Icon::Check } else { Icon::Copy }, 16., 2.)
        .label(if done {
          i18n::main_copied()
        } else {
          i18n::main_copy_all()
        })
        .done(done)
        .on_click(move |window, cx| copy(window, cx)),
    )
  }

  fn install(&mut self, _: &mut Window, cx: &mut Context<Self>) {
    let kind = {
      let app = &self.store.read(cx).app;
      self.install_option(app, cx).map(|o| o.kind)
    };
    if let Some(kind) = kind {
      self.store.update(cx, |store, cx| store.install_backend(kind, cx));
    }
  }

  /// The backend is newer than this app (ui-main 12).
  pub(super) fn too_new(&mut self, app: &AppSnapshot, cx: &mut Context<Self>) -> AnyElement {
    let backend = app
      .system
      .backend
      .as_ref()
      .map_or_else(|| DASH.to_owned(), |b| format!("v{}", b.version));
    let mut content = wrap()
      .child(LanguagePicker::new(&self.language))
      .child(hero(
        Icon::ShieldAlert,
        Icon::ArrowUpNarrow,
        i18n::main_bknew_title(),
        i18n::main_bknew_sub(),
      ))
      .child(
        div()
          .mt(px(22.))
          .flex()
          .gap(px(10.))
          .child(version_card(i18n::main_bknew_gui(), app_version(), false))
          .child(
            div()
              .flex_none()
              .flex()
              .items_center()
              .child(icons::icon(Icon::ArrowRight, 18., 2., HINT)),
          )
          .child(version_card(i18n::main_bknew_backend(), backend, true)),
      );
    content = self.with_app_update(content, app, cx);
    content = content.child(self.recheck(true, cx));
    scrolled("backend-new", &self.scroll, content)
  }

  /// `content` with the button that updates this app, and the command that does it by hand. Windows has no such
  /// command: the text above already says to run the installer.
  fn with_app_update(&mut self, content: Div, app: &AppSnapshot, cx: &mut Context<Self>) -> Div {
    let update_state = self.store.read(cx).ui.backend.update.clone();
    let updating = matches!(update_state, Some(AppUpdate::Running(_)));
    let update = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| store.update_app(cx))
    });
    let mut content = content
      .child(
        div().mt(px(18.)).child(
          Button::new("update-app", Kind::Action)
            .icon(Icon::ArrowUp, 17., 2.2)
            .label(if updating {
              i18n::main_bknew_updating()
            } else {
              i18n::main_bknew_update()
            })
            .disabled(updating)
            .on_click(move |window, cx| update(window, cx)),
        ),
      )
      .children(update_state.as_ref().and_then(update_status).map(status));
    let manual = app.manual_app_update().filter(|_| !cfg!(windows));
    if let Some(manual) = manual {
      let (title, command) = match manual {
        ManualUpdate::Command(command) => (i18n::main_bknew_cmd_title(), command),
        ManualUpdate::ReleasePage(url) => (i18n::install_step_install_release(), url),
      };
      content = content.child(or_rule(i18n::main_bknew_or_manual())).child(
        div().mt(px(18.)).child(
          TermCard::new(i18n::main_bknew_term_label())
            .child(
              div()
                .mt(px(6.))
                .mb(px(9.))
                .text_size(text_px(12.5))
                .font_weight(W550)
                .text_color(STEP_LABEL)
                .child(title),
            )
            .child(card::command_row("update-copy", command, i18n::main_copy()))
            .child(card::term_note(i18n::main_bknew_cmd_note())),
        ),
      );
    }
    content
  }

  /// `.svc-recheck`: asks the gate again; the screen follows the snapshot. On the backend screen the
  /// glyph turns once a check starts and back once it ended; on the too-new screen it spins.
  fn recheck(&self, spin: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let backend = &self.store.read(cx).ui.backend;
    let (checking, turned) = (backend.checking, backend.turned);
    let run = self.act(cx, |this, _, cx| {
      this.store.update(cx, |store, cx| store.check_backend(cx))
    });
    let glyph = icons::icon(Icon::Refresh, 14., 1.9, MUTED).group_hover("recheck", |s| s.text_color(TEXT_DIM));
    let glyph = match (spin, turned) {
      (true, _) if checking && motion::looping(cx) => glyph
        .with_animation(
          "recheck-spin",
          Animation::new(motion::T_SPIN_RECHECK).repeat(),
          |glyph, t| glyph.with_transformation(Transformation::rotate(percentage(t))),
        )
        .into_any_element(),
      (false, Some(turned)) => {
        let (id, from, to) = if turned {
          ("recheck-turn", 0., 1.)
        } else {
          ("recheck-back", 1., 0.)
        };
        glyph
          .with_animation(
            id,
            Animation::new(motion::T_RECHECK_ROTATE).with_easing(motion::ease()),
            move |glyph, t| glyph.with_transformation(Transformation::rotate(percentage(from + (to - from) * t))),
          )
          .into_any_element()
      }
      _ => glyph.into_any_element(),
    };
    div().mt(px(6.)).flex().justify_center().child(IconLink {
      id: "recheck",
      label: if checking {
        i18n::main_checking()
      } else {
        i18n::main_recheck()
      }
      .into(),
      leading: glyph,
      trailing: None,
      full: false,
      pad: (12., 10.),
      gap: 7.,
      hover: TEXT_DIM,
      on_click: run,
    })
  }
}

fn install_status(install: &Install) -> StatusLine {
  let outcome = match install {
    Install::Asking | Install::Running => {
      let text = if *install == Install::Asking {
        i18n::main_install_prompt()
      } else {
        i18n::main_install_progress()
      };
      return StatusLine {
        text: text.to_owned(),
        tone: Status::Neutral,
      };
    }
    Install::Done(outcome) => outcome,
  };
  let text = i18n::install_outcome_main(outcome);
  match outcome {
    InstallOutcome::Installed { .. } | InstallOutcome::RestartPending => StatusLine {
      text: text.to_owned(),
      tone: Status::Ok,
    },
    InstallOutcome::Failed { detail } if !detail.trim().is_empty() => StatusLine {
      text: format!("{text}\n{}", detail.trim()),
      tone: Status::Error,
    },
    InstallOutcome::Failed { .. }
    | InstallOutcome::Cancelled
    | InstallOutcome::ChecksumMismatch
    | InstallOutcome::NotRunning
    | InstallOutcome::ConnectionBegan => StatusLine {
      text: text.to_owned(),
      tone: Status::Error,
    },
  }
}

/// The app update's line: the version it downloads while it runs, then the outcome.
fn update_status(update: &AppUpdate) -> Option<StatusLine> {
  Some(match update {
    AppUpdate::Running(version) => StatusLine {
      text: i18n::settings_gui_downloading(version.clone()?),
      tone: Status::Neutral,
    },
    AppUpdate::NoUpdate => StatusLine {
      text: i18n::main_bknew_no_update().to_owned(),
      tone: Status::Error,
    },
    AppUpdate::Done(outcome) => StatusLine {
      tone: match outcome {
        SelfUpdateOutcome::Installed => Status::Ok,
        SelfUpdateOutcome::OpenedReleasePage | SelfUpdateOutcome::Cancelled => Status::Neutral,
        SelfUpdateOutcome::ChecksumMismatch | SelfUpdateOutcome::Failed { .. } => Status::Error,
      },
      text: i18n::self_update_outcome(outcome),
    },
  })
}

fn status(line: StatusLine) -> Div {
  card::status_box(line.text, line.tone)
}

/// `.svc-wrap` inside the main window's padding; it flows from the top.
fn wrap() -> Div {
  div().w_full().px(px(4.)).pt(px(16.)).pb(px(6.)).flex().flex_col()
}

fn scrolled(id: &'static str, scroll: &gpui_kit::ScrollHandle, content: Div) -> AnyElement {
  ScrollArea::new(id, scroll)
    .child(div().w_full().px(px(18.)).pt(px(6.)).pb(px(14.)).child(content))
    .into_any_element()
}

/// `.svc-hero`: the amber badge with its alert dot, the title and the sub-line.
fn hero(glyph: Icon, dot: Icon, title: &'static str, sub: &'static str) -> Div {
  div()
    .mt(px(20.))
    .flex()
    .flex_col()
    .items_center()
    .text_center()
    .child(
      div()
        .relative()
        .size(px(78.))
        .rounded(px(22.))
        .bg(gradient::svc_badge())
        .border_1()
        .border_color(hexa(0xfbbf24, 0.28))
        .shadow(shadow::svc_badge())
        .flex()
        .items_center()
        .justify_center()
        .child(icons::icon(glyph, 34., 1.7, YELLOW))
        .child(
          div()
            .absolute()
            .right(px(-5.))
            .bottom(px(-5.))
            .size(px(24.))
            .rounded_full()
            .bg(YELLOW)
            .border(px(3.))
            .border_color(BG)
            .flex()
            .items_center()
            .justify_center()
            .child(icons::icon(dot, 12., 3., BG_GRAD_TO)),
        ),
    )
    .child(
      div()
        .mt(px(18.))
        .text_size(text_px(21.))
        .font_weight(W680)
        .text_color(TEXT_HEADING)
        .child(title),
    )
    .child(
      div()
        .mt(px(7.))
        .max_w(px(330.))
        .text_size(text_px(13.))
        .line_height(relative(SUB_LINE))
        .text_color(MUTED)
        .child(sub),
    )
    // One sub-line stands for any number: the carry is the same pixel for one to four.
    .pb(exact(line_carry(&[
      text_size(21.) * LINE_HEIGHT_TEXT,
      text_size(13.) * SUB_LINE,
    ])))
}

/// `.svc-sub`'s line height.
const SUB_LINE: f32 = 1.55;

/// `.svc-or`: a label between two rules. Its 2 px bottom margin collapses into the larger top margin of
/// whatever follows in 1.6.1, so it has none here.
fn or_rule(text: &'static str) -> Div {
  let rule = || div().flex_1().h(exact(1.)).bg(LINE2);
  div()
    .mt(px(18.))
    .flex()
    .items_center()
    .gap(px(12.))
    .text_size(text_px(11.))
    .text_color(FAINT)
    .child(rule())
    .child(text)
    .child(rule())
}

/// `.bknew-card`; `hot` is the amber backend card.
fn version_card(label: &'static str, version: String, hot: bool) -> Div {
  let (bg, border, label_color, version_color): (Rgba, Rgba, Rgba, Rgba) = if hot {
    (AMBER_A08, hexa(0xfbbf24, 0.3), BKNEW_HOT_LABEL, YELLOW)
  } else {
    (FIELD, LINE, FAINT, TEXT)
  };
  div()
    .flex_1()
    .flex_basis(px(0.))
    .min_w_0()
    .bg(bg)
    .border_1()
    .border_color(border)
    .rounded(px(14.))
    .px(px(14.))
    .py(px(13.))
    .child(
      div()
        .text_size(text_px(10.5))
        .text_color(label_color)
        .child(i18n::capitals(label)),
    )
    .child(
      div()
        .mt(px(5.))
        .text_size(text_px(15.))
        .font_weight(W620)
        .font_features(tabular_nums())
        .text_color(version_color)
        .child(version),
    )
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn every_install_kind_reads_back_from_its_value() {
    for kind in InstallKind::ALL {
      assert_eq!(kind_of(kind.as_str()), Some(kind));
    }
    assert_eq!(kind_of("brew"), None);
  }

  #[test]
  fn a_failed_install_shows_its_detail_on_the_next_line() {
    let line = i18n::with_locale(i18n::Locale::En, || {
      install_status(&Install::Done(InstallOutcome::Failed {
        detail: " pkexec: denied ".into(),
      }))
    });
    assert_eq!(line.tone, Status::Error);
    assert!(line.text.ends_with("\npkexec: denied"), "{}", line.text);
    let line = install_status(&Install::Done(InstallOutcome::Installed { reboot: true }));
    assert_eq!(line.tone, Status::Ok);
    let line = install_status(&Install::Running);
    assert_eq!(line.tone, Status::Neutral);
  }

  #[test]
  fn an_app_update_shows_its_version_only_when_a_lookup_found_one() {
    assert_eq!(update_status(&AppUpdate::Running(None)), None);
    let line = update_status(&AppUpdate::NoUpdate).expect("a line");
    assert_eq!(line.tone, Status::Error);
    let line = update_status(&AppUpdate::Done(SelfUpdateOutcome::OpenedReleasePage)).expect("a line");
    assert_eq!(line.tone, Status::Neutral);
  }
}
