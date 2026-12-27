//! The About tab (ui-settings 7, design 1.16, 1.17): the update box with "Update all", "Check again"
//! and the restart it may offer, the app, backend and system rows, and "Copy diagnostics". Every
//! outcome is a typed value of core and shows with its key: a failed check never reads "Up to date"
//! (S1), a missing backend reads "not installed" (S2), "Updated" and Restart follow only an app that
//! installed itself (S3, S4), a backend-only update hides "Update all" (S5), a backend failure skips the
//! app (S6), and "Check again" waits for the running check (S18). The run of "Update all" lives in the
//! store, so a re-created window shows it where it is. On Windows an update of the backend ends every
//! connection, which the button says first, and a missing backend reads "not running": it can be installed
//! and stopped.

use std::pin::pin;

use futures::future::{Either, select};
use gp_client_core::CoreHandle;
use gp_client_core::session::snapshot::AppSnapshot;
use gp_client_core::system::{
  BackendGate, FlatpakInstall, FlatpakOrigin, InstallKind, InstallOutcome, RestartKind, RunningAs, SelfUpdateOutcome,
  UpdateCheckError, UpdateState,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
  AnyElement, App, AsyncApp, ClipboardItem, Context, HighlightStyle, InteractiveElement as _, IntoElement,
  ParentElement, Rgba, Styled, StyledText, Task, WeakEntity, Window, div, relative,
};
use tokio::sync::oneshot;

use super::{SettingsView, footnote, handler, pressable};
use crate::i18n;
use crate::platform;
use crate::store::{self, Store, UpdateRun, UpdateStep};
use crate::theme::tokens::*;
use crate::theme::{gradient, motion, px, shadow, text_px};
use crate::views::{RELEASES_URL, app_version};
use crate::widgets::button::{Button, Kind};
use crate::widgets::card::{self, DetailCard, DetailRow, Pill, Status, UpdateRow};
use crate::widgets::confirm::ConfirmButton;
use crate::widgets::focus_ring;
use crate::widgets::icons::{self, Icon};
use crate::widgets::wrap;

/// Windows has one way to install the app and one for the backend, so no row names it.
const ONE_WAY_IN: bool = cfg!(windows);
/// What a row without a value shows.
const NONE: &str = "-";
const DOT: &str = "\u{b7}";
/// How long the result of "Check again" stays (ui-settings 7.5).
const CHECK_MESSAGE: std::time::Duration = std::time::Duration::from_secs(5);

/// What "Update all" updates now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Plan {
  pub(super) backend: Option<InstallKind>,
  pub(super) app: bool,
}

impl Plan {
  pub(super) fn is_empty(&self) -> bool {
    self.backend.is_none() && !self.app
  }
}

/// Only a bundle updates itself; a Flathub install updates in the software center (R20).
fn from_flathub(app: &AppSnapshot) -> bool {
  matches!(
    app.system.running_as,
    Some(RunningAs::Flatpak(FlatpakInstall {
      origin: FlatpakOrigin::Flathub,
      ..
    }))
  )
}

pub(super) fn plan(app: &AppSnapshot, run: &UpdateRun) -> Plan {
  Plan {
    backend: app
      .backend_update()
      .and(app.system.install_kind)
      .filter(|_| run.backend != UpdateStep::Done),
    app: app.app_update().is_some() && !from_flathub(app) && run.app != UpdateStep::Done,
  }
}

/// A failure without a detail reads "unknown error".
fn install_named(outcome: &InstallOutcome) -> InstallOutcome {
  match outcome {
    InstallOutcome::Failed { detail } if detail.trim().is_empty() => InstallOutcome::Failed {
      detail: i18n::settings_unknown_error().to_owned(),
    },
    outcome => outcome.clone(),
  }
}

fn update_named(outcome: &SelfUpdateOutcome) -> SelfUpdateOutcome {
  match outcome {
    SelfUpdateOutcome::Failed { detail } if detail.trim().is_empty() => SelfUpdateOutcome::Failed {
      detail: i18n::settings_unknown_error().to_owned(),
    },
    outcome => outcome.clone(),
  }
}

/// The status line of a run: what runs now, else, until "Check again", how it ended.
pub(super) fn run_message(run: &UpdateRun) -> Option<(String, Status)> {
  if matches!(run.backend, UpdateStep::Running(_)) {
    return Some((i18n::settings_backend_updating(&run.backend_version), Status::Neutral));
  }
  if matches!(run.app, UpdateStep::Running(_)) {
    return Some((i18n::settings_gui_downloading(&run.app_version), Status::Neutral));
  }
  if !run.reported {
    return None;
  }
  let backend = run
    .backend_outcome
    .as_ref()
    .map(|outcome| i18n::install_outcome_settings(&install_named(outcome), &run.backend_version));
  let app = run
    .app_outcome
    .as_ref()
    .map(|outcome| i18n::self_update_outcome(&update_named(outcome)));
  if run.backend == UpdateStep::Failed {
    return backend.map(|text| (text, Status::Error));
  }
  if run.app == UpdateStep::Failed {
    return app.map(|text| (text, Status::Error));
  }
  if matches!(
    run.backend_outcome,
    Some(InstallOutcome::Cancelled | InstallOutcome::ConnectionBegan)
  ) {
    return backend.map(|text| (text, Status::Neutral));
  }
  if run.app_outcome == Some(SelfUpdateOutcome::Cancelled) {
    return app.map(|text| (text, Status::Neutral));
  }
  let done: Vec<String> = backend.into_iter().chain(app).collect();
  let text = if done.is_empty() {
    i18n::settings_already_up_to_date().to_owned()
  } else {
    done.join(&wrap::separator(DOT))
  };
  Some((text, Status::Ok))
}

/// What a lookup and the backend gate say about one component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Cell {
  /// No answer yet.
  Init,
  Current,
  /// `from` as shown (`v1.7.0`), `to` the release's version.
  Available {
    from: String,
    to: String,
  },
  CheckFailed(UpdateCheckError),
  /// The backend is not installed (S2).
  Missing,
}

pub(super) fn app_cell(app: &AppSnapshot) -> Cell {
  match &app.updates.app {
    None => Cell::Init,
    Some(Err(e)) => Cell::CheckFailed(*e),
    Some(Ok(_)) => match app.app_update() {
      Some(release) => Cell::Available {
        from: app_version(),
        to: release.version.clone(),
      },
      None => Cell::Current,
    },
  }
}

pub(super) fn backend_cell(app: &AppSnapshot) -> Cell {
  match app.system.gate {
    None => Cell::Init,
    Some(BackendGate::Missing | BackendGate::Untrusted) => Cell::Missing,
    Some(_) => match &app.updates.backend {
      None => Cell::Init,
      Some(Err(e)) => Cell::CheckFailed(*e),
      Some(Ok(_)) => match app.backend_update() {
        Some(release) => Cell::Available {
          from: backend_text(app),
          to: release.version.clone(),
        },
        None => Cell::Current,
      },
    },
  }
}

/// The backend's version as the rows show it: its release, as an update names it; the commit the
/// service also reports goes into the diagnostics.
pub(super) fn backend_text(app: &AppSnapshot) -> String {
  match (app.system.gate, &app.system.backend) {
    (None, _) => NONE.to_owned(),
    (Some(BackendGate::Missing), _) => i18n::settings_not_installed().to_owned(),
    (Some(BackendGate::Untrusted), _) => i18n::settings_backend_untrusted().to_owned(),
    (Some(_), Some(info)) => info
      .release()
      .map_or_else(|| info.version.clone(), |release| format!("v{release}")),
    (Some(_), None) => i18n::settings_installed().to_owned(),
  }
}

/// An update row's look (ui-settings 7.3, the first rule that matches wins).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RowLook {
  pub(super) version: String,
  pub(super) pill: Option<(Pill, String)>,
  pub(super) spinning: bool,
  pub(super) checked: bool,
}

pub(super) fn row(step: UpdateStep, cell: &Cell, current: &str, checking: bool) -> RowLook {
  let look = |pill: Option<(Pill, &str)>| RowLook {
    version: current.to_owned(),
    pill: pill.map(|(pill, text)| (pill, text.to_owned())),
    spinning: false,
    checked: false,
  };
  let spinning = |text: String| RowLook {
    spinning: true,
    pill: Some((Pill::Running, text)),
    ..look(None)
  };
  match step {
    UpdateStep::Running(secs) => spinning(i18n::settings_updating_secs(secs)),
    UpdateStep::Queued => look(Some((Pill::Muted, i18n::settings_queued()))),
    UpdateStep::Done => RowLook {
      checked: true,
      ..look(Some((Pill::Ok, i18n::settings_updated())))
    },
    UpdateStep::Failed => look(Some((Pill::Failed, i18n::settings_failed()))),
    UpdateStep::Skipped => look(Some((Pill::Muted, i18n::settings_skipped()))),
    UpdateStep::Idle => match cell {
      Cell::Missing => look(None),
      _ if checking => spinning(i18n::settings_checking().to_owned()),
      Cell::Init => spinning(i18n::settings_checking().to_owned()),
      Cell::Available { from, to } => RowLook {
        version: i18n::settings_version_change(i18n::SettingsVersionChange {
          from,
          to: format!("v{to}"),
        }),
        ..look(Some((Pill::Available, i18n::settings_update_ready())))
      },
      Cell::CheckFailed(_) => look(None),
      Cell::Current => look(Some((Pill::Ok, i18n::settings_up_to_date()))),
    },
  }
}

/// The hero's version line: the version and, once both lookups answered, whether an update waits.
pub(super) fn hero(cells: [&Cell; 2], checking: bool) -> String {
  let version = app_version();
  if cells.iter().any(|c| matches!(c, Cell::Available { .. })) {
    format!("{version} {DOT} {}", i18n::settings_update_ready())
  } else if checking || cells.iter().any(|c| matches!(c, Cell::Init | Cell::CheckFailed(_))) {
    version
  } else {
    format!("{version} {DOT} {}", i18n::settings_up_to_date())
  }
}

/// The detail card's "Updates" value and its colour.
pub(super) fn updates_value(cell: &Cell, checking: bool) -> (String, Rgba) {
  match cell {
    Cell::Available { to, .. } => (i18n::settings_update_ready_version(to), GREEN_LIGHT),
    Cell::Missing | Cell::CheckFailed(_) => (NONE.to_owned(), MUTED),
    _ if checking => (i18n::settings_checking().to_owned(), MUTED),
    Cell::Init => (i18n::settings_checking().to_owned(), MUTED),
    Cell::Current => (i18n::settings_up_to_date().to_owned(), MUTED),
  }
}

pub(super) fn running_as(app: &AppSnapshot) -> String {
  match &app.system.running_as {
    None => NONE.to_owned(),
    Some(RunningAs::Flatpak(_)) => i18n::settings_running_flatpak().to_owned(),
    Some(RunningAs::Package { .. }) => match app.system.install_kind {
      Some(kind) => format!("{} ({})", i18n::settings_running_package(), kind.as_str()),
      None => i18n::settings_running_package().to_owned(),
    },
    Some(RunningAs::Source) => i18n::settings_running_source().to_owned(),
    Some(RunningAs::Other) => i18n::settings_running_other().to_owned(),
    #[cfg(windows)]
    Some(RunningAs::Installer) => i18n::settings_installed().to_owned(),
  }
}

fn flatpak_runtime(app: &AppSnapshot) -> Option<String> {
  match &app.system.running_as {
    Some(RunningAs::Flatpak(install)) => install.runtime.clone(),
    _ => None,
  }
}

/// The app's rows: its version, how it was installed, and whether an update waits.
fn app_rows(app: &AppSnapshot) -> Vec<DetailRow> {
  let mut rows = vec![DetailRow::new(i18n::settings_lbl_version(), app_version())];
  if !ONE_WAY_IN {
    rows.push(DetailRow::new(i18n::settings_running_as(), running_as(app)));
    rows.extend(flatpak_runtime(app).map(|runtime| DetailRow::new(i18n::settings_flatpak_runtime(), runtime)));
  }
  let (updates, color) = updates_value(&app_cell(app), app.updates.checking);
  rows.push(DetailRow::new(i18n::settings_updates(), updates).color(color));
  rows
}

/// The backend's rows, as [`app_rows`].
fn backend_rows(app: &AppSnapshot) -> Vec<DetailRow> {
  let version = DetailRow::new(i18n::settings_lbl_version(), backend_text(app));
  let mut rows = vec![if backend_cell(app) == Cell::Missing {
    version.color(RED)
  } else {
    version
  }];
  if !ONE_WAY_IN {
    let kind = app.system.install_kind.map_or(NONE, InstallKind::as_str);
    rows.push(DetailRow::new(i18n::settings_install_type(), kind));
  }
  let (updates, color) = updates_value(&backend_cell(app), app.updates.checking);
  rows.push(DetailRow::new(i18n::settings_updates(), updates).color(color));
  rows
}

/// The rail's update badge on About (7.6).
pub(super) fn has_update(app: &AppSnapshot) -> bool {
  app.app_update().is_some() || app.backend_update().is_some()
}

/// The status line under the rows when no run or check result is on show: a failed lookup (S1), a
/// backend update on a host with no installer, which "Update all" leaves out, then the Flathub note
/// (R20).
pub(super) fn standing_message(app: &AppSnapshot) -> Option<(String, Status)> {
  let failed = [app_cell(app), backend_cell(app)]
    .into_iter()
    .find_map(|cell| match cell {
      Cell::CheckFailed(e) => Some(e),
      _ => None,
    });
  if let Some(e) = failed.filter(|_| !app.updates.checking) {
    return Some((i18n::settings_update_error(i18n::update_check_error(e)), Status::Error));
  }
  let detected = app.system.running_as.is_some();
  if let Some(release) = app
    .backend_update()
    .filter(|_| detected && app.system.install_kind.is_none())
  {
    return Some((i18n::settings_backend_update_manual(&release.version), Status::Neutral));
  }
  (app.app_update().is_some() && from_flathub(app))
    .then(|| (i18n::settings_update_via_store().to_owned(), Status::Neutral))
}

/// The result "Check again" shows once its lookup answered; a failure shows as the standing message.
pub(super) fn check_result(app: &AppSnapshot) -> Option<(String, Status)> {
  let cells = [app_cell(app), backend_cell(app)];
  if cells.iter().any(|c| matches!(c, Cell::Available { .. })) {
    Some((i18n::settings_check_found().to_owned(), Status::Neutral))
  } else if cells.iter().any(|c| matches!(c, Cell::CheckFailed(_))) {
    None
  } else {
    Some((i18n::settings_check_uptodate().to_owned(), Status::Ok))
  }
}

/// A "Check again" the user started, until its lookup answers.
#[derive(Debug, Default)]
struct Check {
  requested: bool,
  saw_running: bool,
  before: UpdateState,
}

#[derive(Default)]
pub(super) struct About {
  check: Check,
  pub(super) check_message: Option<(String, Status)>,
  /// The diagnostics were just copied: the button reads `main_copied`.
  pub(super) copied: bool,
  check_timer: Option<Task<()>>,
  copy_reset: Option<Task<()>>,
}

/// The selector of a status box of `status`, for the tests.
fn status_selector(status: Status) -> &'static str {
  match status {
    Status::Neutral => "settings-status-neutral",
    Status::Ok => "settings-status-ok",
    Status::Error => "settings-status-error",
  }
}

/// Waits for `reply` while the running step's clock counts the seconds; `None` when core or the store
/// went away.
async fn ticking<T>(mut reply: oneshot::Receiver<T>, store: &WeakEntity<Store>, cx: &mut AsyncApp) -> Option<T> {
  loop {
    let tick = pin!(cx.background_executor().timer(motion::ELAPSED_TICK));
    match select(&mut reply, tick).await {
      Either::Left((answer, _)) => return answer.ok(),
      Either::Right(((), _)) => store
        .update(cx, |store, cx| {
          store.ui.settings_update.tick();
          cx.notify();
        })
        .ok()?,
    }
  }
}

/// Runs `plan` on core to its end: the backend first, then the app unless the backend failed (S6).
/// The run lives in the store, whichever window shows it.
fn run_plan(plan: Plan, core: CoreHandle, store: WeakEntity<Store>, cx: &App) {
  cx.spawn(async move |cx| {
    let mut app_runs = plan.backend.is_none() && plan.app;
    if let Some(kind) = plan.backend {
      let outcome = ticking(core.install_backend(kind), &store, cx)
        .await
        .unwrap_or(InstallOutcome::Failed { detail: String::new() });
      let Ok(next) = store.update(cx, |store, cx| {
        cx.notify();
        store.ui.settings_update.backend_finished(outcome)
      }) else {
        return;
      };
      app_runs = next;
    }
    if app_runs {
      let outcome = ticking(core.update_app(), &store, cx)
        .await
        .unwrap_or(SelfUpdateOutcome::Failed { detail: String::new() });
      let _ = store.update(cx, |store, cx| {
        store.ui.settings_update.app_finished(outcome);
        cx.notify();
      });
    }
  })
  .detach();
}

impl SettingsView {
  /// Follows a "Check again" to its answer.
  pub(super) fn about_store_changed(&mut self, updates: &UpdateState, cx: &mut Context<Self>) {
    let check = &mut self.about.check;
    if !check.requested {
      return;
    }
    if updates.checking {
      check.saw_running = true;
      return;
    }
    if !check.saw_running && *updates == check.before {
      return;
    }
    self.about.check = Check::default();
    self.about.check_message = check_result(&store::entity(cx).read(cx).app);
    self.about.check_timer = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(CHECK_MESSAGE).await;
      let _ = this.update(cx, |this, cx| {
        this.about.check_message = None;
        cx.notify();
      });
    }));
  }

  pub(super) fn check_again(&mut self, cx: &mut Context<Self>) {
    let store = store::entity(cx);
    let (updates, running) = {
      let store = store.read(cx);
      (store.app.updates.clone(), store.ui.settings_update.running())
    };
    if updates.checking || running {
      return;
    }
    self.about.check = Check {
      requested: true,
      saw_running: false,
      before: updates,
    };
    self.about.check_message = None;
    self.about.check_timer = None;
    store.update(cx, |store, cx| {
      store.ui.settings_update.reported = false;
      cx.notify();
    });
    store::core(cx).check_updates(true);
    cx.notify();
  }

  pub(super) fn update_all(&mut self, cx: &mut Context<Self>) {
    let store = store::entity(cx);
    let (app, run) = {
      let store = store.read(cx);
      (store.app.clone(), store.ui.settings_update.clone())
    };
    let plan = plan(&app, &run);
    if run.running() || plan.is_empty() {
      return;
    }
    let app_version = app.app_update().map(|r| r.version.clone()).unwrap_or_default();
    store.update(cx, |store, cx| {
      store.ui.settings_update = UpdateRun::start(
        plan.backend.is_some(),
        plan.app,
        app.backend_install_version(),
        app_version,
      );
      cx.notify();
    });
    self.about.check_message = None;
    self.about.check_timer = None;
    run_plan(plan, store::core(cx), store.downgrade(), cx);
  }

  pub(super) fn restart(&mut self, cx: &mut Context<Self>) {
    if let Some(what) = store::entity(cx).read(cx).ui.settings_update.restart() {
      store::core(cx).restart(what);
    }
  }

  pub(super) fn copy_diagnostics(&mut self, cx: &mut Context<Self>) {
    let reply = store::core(cx).diagnostics();
    cx.spawn(async move |this, cx| {
      let Ok(text) = reply.await else {
        tracing::warn!("no diagnostics: core did not answer");
        return;
      };
      let _ = this.update(cx, |this, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        this.about.copied = true;
        this.about.copy_reset = Some(cx.spawn(async move |this, cx| {
          cx.background_executor().timer(motion::COPY_FEEDBACK).await;
          let _ = this.update(cx, |this, cx| {
            this.about.copied = false;
            cx.notify();
          });
        }));
        cx.notify();
      });
    })
    .detach();
  }

  pub(super) fn about_tab(
    &mut self,
    app: &AppSnapshot,
    run: &UpdateRun,
    window: &mut Window,
    cx: &mut Context<Self>,
  ) -> AnyElement {
    let checking = app.updates.checking;
    let (app_cell, backend_cell) = (app_cell(app), backend_cell(app));
    let app_row = row(run.app, &app_cell, &app_version(), checking);
    let backend_row = row(run.backend, &backend_cell, &backend_text(app), checking);
    let message = run_message(run)
      .or_else(|| self.about.check_message.clone())
      .or_else(|| standing_message(app));
    let running = run.running();
    let restart = run.restart();
    let plan = plan(app, run);
    // Also without a connection here: that of another user of this computer ends too, and the backend does not show
    // it. The installer of the app asks by itself.
    let asks = cfg!(windows) && !running && plan.backend.is_some();
    let update_all = (!plan.is_empty() && restart.is_none()).then(|| {
      let (id, update) = ("settings-update-all", handler(cx, |this, _, cx| this.update_all(cx)));
      if asks {
        let (label, armed) = (i18n::settings_update_all(), i18n::settings_update_disconnects());
        return ConfirmButton::new(id, Kind::Action, label, armed, update)
          .compact()
          .into_any_element();
      }
      Button::new(id, Kind::Action)
        .compact()
        .label(if running {
          i18n::settings_updating()
        } else {
          i18n::settings_update_all()
        })
        .disabled(running)
        .on_click(update)
        .into_any_element()
    });
    let restart = restart.map(|what| {
      Button::new("settings-restart", Kind::Action)
        .compact()
        .label(match what {
          RestartKind::Reboot => i18n::settings_reboot_now(),
          RestartKind::App => i18n::settings_restart_app(),
        })
        .on_click(handler(cx, |this, _, cx| this.restart(cx)))
    });
    let check = Button::new("settings-check-again", Kind::Outline)
      .label(i18n::settings_check_again())
      .disabled(checking || running)
      .on_click(handler(cx, |this, _, cx| this.check_again(cx)));
    let update_box = div()
      .w_full()
      .bg(PANEL)
      .border_1()
      .border_color(WHITE_A06)
      .rounded(px(RADIUS))
      .overflow_hidden()
      .child(update_row(
        "settings-row-app",
        Icon::Shield,
        i18n::settings_app_section(),
        app_row,
        false,
      ))
      .child(update_row(
        "settings-row-backend",
        Icon::Backend,
        i18n::settings_backend_section(),
        backend_row,
        true,
      ))
      .child(
        div()
          .px(px(14.))
          .py(px(13.))
          .border_t_1()
          .border_color(WHITE_A06)
          .flex()
          .flex_col()
          .gap(px(11.))
          .children(message.map(|(text, status)| {
            card::status_box(text, status).debug_selector(move || status_selector(status).into())
          }))
          .child(
            div()
              .flex()
              .flex_wrap()
              .gap(px(9.))
              .children(update_all)
              .children(restart)
              .child(check),
          ),
      );
    let os = app.system.os_name.clone().unwrap_or_else(|| NONE.to_owned());
    let copied = self.about.copied;
    let diagnostics = Button::new("settings-copy-diagnostics", Kind::Secondary)
      .icon(if copied { Icon::Check } else { Icon::Copy }, 14., 2.0)
      .label(if copied {
        i18n::main_copied()
      } else {
        i18n::settings_copy_diagnostics()
      })
      .done(copied)
      .on_click(handler(cx, |this, _, cx| this.copy_diagnostics(cx)));
    card::section(i18n::settings_about_title(), Some(i18n::settings_about_desc().into()))
      .child(hero_block(hero([&app_cell, &backend_cell], checking)))
      .child(update_box)
      .child(div().mt(px(18.)).child(card::label(i18n::settings_app_section())))
      .child(DetailCard::new(app_rows(app)))
      .child(div().mt(px(16.)).child(card::label(i18n::settings_backend_section())))
      .child(DetailCard::new(backend_rows(app)))
      .child(div().mt(px(16.)).child(card::label(i18n::settings_system_section())))
      .child(DetailCard::new(vec![DetailRow::new(i18n::settings_lbl_os(), os)]))
      .child(div().mt(px(12.)).child(diagnostics))
      .child(footer(window, cx))
      .into_any_element()
  }
}

fn update_row(id: &'static str, icon: Icon, title: &'static str, look: RowLook, last: bool) -> UpdateRow {
  let row = UpdateRow::new(id, icon, title, look.version)
    .spinning(look.spinning)
    .checked(look.checked)
    .last(last);
  match look.pill {
    Some((pill, text)) => row.pill(pill, text),
    None => row,
  }
}

/// `.about-app`: the app icon, "GP Client" and the version line.
fn hero_block(version: String) -> impl IntoElement {
  let name = StyledText::new("GP Client").with_highlights([(
    3..9,
    HighlightStyle {
      color: Some(ACCENT_SOFT.into()),
      ..HighlightStyle::default()
    },
  )]);
  div()
    .flex()
    .items_center()
    .gap(px(13.))
    .mb(px(16.))
    .child(
      div()
        .flex_none()
        .size(px(46.))
        .rounded(px(13.))
        .bg(gradient::accent())
        .shadow(shadow::logo(SHADOW_BLUE, 0.7))
        .flex()
        .items_center()
        .justify_center()
        .child(icons::icon(Icon::Shield, 26., 2.0, WHITE)),
    )
    .child(
      div()
        .child(
          div()
            .text_size(text_px(15.5))
            .font_weight(W680)
            .text_color(TEXT_HEADING)
            .child(name),
        )
        .child(
          div()
            .mt(px(2.))
            .text_size(text_px(12.))
            .font_features(tabular_nums())
            .text_color(MUTED)
            .child(version),
        ),
    )
}

/// The footnote: the copyright and the project page link.
fn footer(window: &mut Window, cx: &mut Context<SettingsView>) -> impl IntoElement {
  let (link, ring) = pressable(
    "settings-project-page",
    i18n::settings_footer_project_page(),
    window,
    cx,
  );
  footnote(i18n::settings_footer_copyright())
    .flex()
    .flex_wrap()
    .gap(px(4.))
    .child(
      link
        .line_height(relative(1.5))
        .text_color(ACCENT_SOFT)
        .underline()
        .hover(|s| s.text_color(ACCENT_LINK_HOVER))
        .on_click(|_, _, cx| platform::open_url(RELEASES_URL, cx))
        .child(i18n::settings_footer_project_page())
        .when(ring, |this| this.child(focus_ring(4., 0.))),
    )
}

#[cfg(test)]
mod tests {
  use gp_client_core::system::{APP_VERSION, BackendInfo, Release};

  use super::*;
  use crate::i18n::{Locale, with_locale};

  fn release(version: &str) -> Release {
    Release {
      version: version.into(),
      url: String::new(),
    }
  }

  /// Backend 1.7.0 running from dnf, both lookups answered with `app` and `backend`.
  fn snapshot(app: &str, backend: &str) -> AppSnapshot {
    let mut snapshot = AppSnapshot::default();
    snapshot.system.gate = Some(BackendGate::Ok);
    snapshot.system.backend = Some(BackendInfo {
      version: "1.7.0 (abcdef123)".into(),
      protocol: (5, 6),
      features: Vec::new(),
    });
    snapshot.system.install_kind = Some(InstallKind::Dnf);
    snapshot.system.running_as = Some(RunningAs::Package { from_repository: true });
    snapshot.updates.app = Some(Ok(release(app)));
    snapshot.updates.backend = Some(Ok(release(backend)));
    snapshot.updates.backend_known = Some(release(backend));
    snapshot
  }

  fn both() -> UpdateRun {
    UpdateRun::start(true, true, "1.7.1".into(), "2.1.0".into())
  }

  fn app_only() -> UpdateRun {
    UpdateRun::start(false, true, String::new(), "2.1.0".into())
  }

  #[test]
  fn a_failed_lookup_never_reads_up_to_date() {
    let mut app = snapshot(APP_VERSION, "1.7.0");
    app.updates.app = Some(Err(UpdateCheckError::Unreachable));
    let cell = app_cell(&app);
    assert_eq!(cell, Cell::CheckFailed(UpdateCheckError::Unreachable));
    assert_eq!(row(UpdateStep::Idle, &cell, "v2.0.0", false).pill, None);
    assert_eq!(hero([&cell, &backend_cell(&app)], false), app_version());
    assert_eq!(updates_value(&cell, false).0, NONE);
    assert_eq!(
      standing_message(&app),
      Some((
        i18n::settings_update_error(i18n::update_check_error(UpdateCheckError::Unreachable)),
        Status::Error
      ))
    );
    assert_eq!(check_result(&app), None, "the failure shows as the standing message");
    app.updates.checking = true;
    assert_eq!(standing_message(&app), None, "not while the next lookup runs");
  }

  #[test]
  fn a_missing_backend_reads_not_installed_and_offers_nothing() {
    let mut app = snapshot(APP_VERSION, "1.7.1");
    app.system.gate = Some(BackendGate::Missing);
    app.system.backend = None;
    assert_eq!(backend_cell(&app), Cell::Missing);
    let missing = if cfg!(windows) { "not running" } else { "not installed" };
    assert_eq!(with_locale(Locale::En, || backend_text(&app)), missing);
    let look = row(UpdateStep::Idle, &Cell::Missing, &backend_text(&app), false);
    assert_eq!((look.pill, look.spinning), (None, false));
    assert!(!has_update(&app));
    assert!(plan(&app, &UpdateRun::default()).is_empty());

    app.system.gate = Some(BackendGate::Untrusted);
    assert_eq!(backend_cell(&app), Cell::Missing);
    assert_eq!(with_locale(Locale::En, || backend_text(&app)), "unknown program");
    assert!(!has_update(&app));
  }

  #[test]
  fn the_rows_show_the_versions_and_the_lookup() {
    let app = snapshot("2.1.0", "1.7.1");
    assert_eq!(backend_text(&app), "v1.7.0", "the release, not the commit");
    let cell = backend_cell(&app);
    assert_eq!(
      cell,
      Cell::Available {
        from: "v1.7.0".into(),
        to: "1.7.1".into()
      }
    );
    let look = row(UpdateStep::Idle, &cell, &backend_text(&app), false);
    let change = i18n::SettingsVersionChange {
      from: "v1.7.0",
      to: "v1.7.1",
    };
    assert_eq!(look.version, i18n::settings_version_change(change));
    assert_eq!(
      look.pill,
      Some((Pill::Available, i18n::settings_update_ready().to_owned()))
    );
    assert_eq!(
      updates_value(&cell, false).0,
      i18n::settings_update_ready_version("1.7.1")
    );
    assert_eq!(
      hero([&app_cell(&app), &cell], false),
      format!("v{APP_VERSION} {DOT} {}", i18n::settings_update_ready())
    );
    assert!(has_update(&app));
    let checking = row(UpdateStep::Idle, &cell, "v1.7.0", true);
    assert!(checking.spinning);
    assert_eq!(
      checking.pill,
      Some((Pill::Running, i18n::settings_checking().to_owned()))
    );
    let current = snapshot(APP_VERSION, "1.7.0");
    assert_eq!(
      hero([&app_cell(&current), &backend_cell(&current)], false),
      format!("v{APP_VERSION} {DOT} {}", i18n::settings_up_to_date())
    );
    assert_eq!(
      check_result(&current),
      Some((i18n::settings_check_uptodate().to_owned(), Status::Ok))
    );
    assert_eq!(
      check_result(&app),
      Some((i18n::settings_check_found().to_owned(), Status::Neutral))
    );
    assert_eq!(running_as(&app), format!("{} (dnf)", i18n::settings_running_package()));

    let mut candidate = snapshot(APP_VERSION, "1.9.0");
    if let Some(backend) = &mut candidate.system.backend {
      backend.version = "1.9.0-rc.1 (abcdef123)".into();
    }
    assert_eq!(backend_text(&candidate), "v1.9.0-rc.1");
    assert_eq!(
      backend_cell(&candidate),
      Cell::Available {
        from: "v1.9.0-rc.1".into(),
        to: "1.9.0".into()
      }
    );
    candidate.updates.backend = Some(Ok(release("1.8.0")));
    assert_eq!(backend_cell(&candidate), Cell::Current);

    let mut unknown = AppSnapshot::default();
    assert_eq!(
      (backend_text(&unknown), running_as(&unknown)),
      (NONE.into(), NONE.into())
    );
    unknown.system.gate = Some(BackendGate::Ok);
    unknown.system.backend = Some(BackendInfo {
      version: "devel".into(),
      protocol: (6, 6),
      features: Vec::new(),
    });
    assert_eq!(backend_text(&unknown), "devel", "no release in it");
  }

  #[test]
  fn update_all_runs_the_backend_first_then_the_app() {
    let mut run = both();
    assert_eq!((run.backend, run.app), (UpdateStep::Running(0), UpdateStep::Queued));
    assert_eq!(
      run_message(&run),
      Some((i18n::settings_backend_updating("1.7.1"), Status::Neutral))
    );
    run.tick();
    assert_eq!(run.backend, UpdateStep::Running(1));
    assert!(run.backend_finished(InstallOutcome::Installed { reboot: false }));
    assert_eq!((run.backend, run.app), (UpdateStep::Done, UpdateStep::Running(0)));
    assert_eq!(
      run_message(&run),
      Some((i18n::settings_gui_downloading("2.1.0"), Status::Neutral))
    );
    run.app_finished(SelfUpdateOutcome::Installed);
    assert!(!run.running());
    assert_eq!(run.restart(), Some(RestartKind::App));
    let done = [
      i18n::settings_backend_updated("1.7.1"),
      i18n::settings_updated().to_owned(),
    ];
    assert_eq!(run_message(&run), Some((done.join(&wrap::separator(DOT)), Status::Ok)));
    run.reported = false;
    assert_eq!(run_message(&run), None, "Check again puts its own result there");
  }

  #[test]
  fn the_dot_between_two_outcomes_wraps_with_the_second() {
    let backends = [
      InstallOutcome::Installed { reboot: false },
      InstallOutcome::Installed { reboot: true },
      InstallOutcome::RestartPending,
    ];
    for locale in i18n::Locale::ALL {
      for backend in &backends {
        for app in [SelfUpdateOutcome::Installed, SelfUpdateOutcome::OpenedReleasePage] {
          let mut run = both();
          assert!(run.backend_finished(backend.clone()));
          run.app_finished(app);
          let (text, _) = i18n::with_locale(locale, || run_message(&run)).expect("both outcomes show");
          let dot = text.find(DOT).expect("a dot joins the outcomes");
          let next = text[dot + DOT.len()..].trim_start();
          let word_end = text.len() - next.len() + next.find(char::is_whitespace).unwrap_or(next.len());
          wrap::tests::assert_kept_whole(&text, dot..word_end, 12.);
        }
      }
    }
  }

  #[test]
  fn a_backend_failure_skips_the_app() {
    for outcome in [
      InstallOutcome::Cancelled,
      InstallOutcome::ChecksumMismatch,
      InstallOutcome::NotRunning,
      InstallOutcome::ConnectionBegan,
      InstallOutcome::Failed {
        detail: "exit 1".into(),
      },
      InstallOutcome::Failed { detail: " ".into() },
    ] {
      let mut run = both();
      let text = i18n::install_outcome_settings(&install_named(&outcome), "1.7.1");
      let left = outcome == InstallOutcome::ConnectionBegan || (cfg!(windows) && outcome == InstallOutcome::Cancelled);
      let (backend, tone) = if left {
        (UpdateStep::Idle, Status::Neutral)
      } else {
        (UpdateStep::Failed, Status::Error)
      };
      assert!(!run.backend_finished(outcome));
      assert_eq!((run.backend, run.app), (backend, UpdateStep::Skipped));
      assert_eq!(run_message(&run), Some((text, tone)));
      assert_eq!(run.restart(), None);
    }
    assert_eq!(
      install_named(&InstallOutcome::Failed { detail: String::new() }),
      InstallOutcome::Failed {
        detail: i18n::settings_unknown_error().into()
      }
    );
  }

  #[test]
  fn only_an_app_that_installed_itself_offers_a_restart() {
    let mut run = app_only();
    assert_eq!((run.backend, run.app), (UpdateStep::Idle, UpdateStep::Running(0)));
    run.app_finished(SelfUpdateOutcome::OpenedReleasePage);
    assert_eq!((run.app, run.restart()), (UpdateStep::Idle, None));
    assert_eq!(
      run_message(&run),
      Some((i18n::settings_update_opened_release().to_owned(), Status::Ok))
    );
    let mut run = app_only();
    run.app_finished(SelfUpdateOutcome::Cancelled);
    assert_eq!((run.app, run.restart()), (UpdateStep::Idle, None));
    assert_eq!(
      run_message(&run),
      Some((i18n::settings_update_cancelled().to_owned(), Status::Neutral))
    );
    for outcome in [
      SelfUpdateOutcome::ChecksumMismatch,
      SelfUpdateOutcome::Failed {
        detail: "no space".into(),
      },
    ] {
      let mut run = app_only();
      let text = i18n::self_update_outcome(&outcome);
      run.app_finished(outcome);
      assert_eq!((run.app, run.restart()), (UpdateStep::Failed, None));
      assert_eq!(run_message(&run), Some((text, Status::Error)));
    }
  }

  #[test]
  fn a_reboot_wins_over_restarting_the_app() {
    let mut run = both();
    assert!(run.backend_finished(InstallOutcome::Installed { reboot: true }));
    run.app_finished(SelfUpdateOutcome::Installed);
    assert_eq!(run.restart(), Some(RestartKind::Reboot));
    let mut run = both();
    assert!(run.backend_finished(InstallOutcome::Installed { reboot: true }));
    run.app_finished(SelfUpdateOutcome::Failed { detail: "x".into() });
    assert_eq!(run.restart(), Some(RestartKind::Reboot), "the backend still needs it");
  }

  #[test]
  fn a_backend_only_update_leaves_nothing_to_run() {
    let mut app = snapshot(APP_VERSION, "1.7.1");
    let plan_now = plan(&app, &UpdateRun::default());
    assert_eq!(
      plan_now,
      Plan {
        backend: Some(InstallKind::Dnf),
        app: false
      }
    );
    let mut run = UpdateRun::start(true, false, "1.7.1".into(), String::new());
    assert!(!run.backend_finished(InstallOutcome::RestartPending));
    assert_eq!(run.restart(), None);
    assert!(plan(&app, &run).is_empty(), "S5: Update all hides");
    app.updates.backend_installed = Some("1.7.1".into());
    assert!(!has_update(&app));
  }

  #[test]
  fn a_host_without_an_installer_says_how_to_get_the_backend_update() {
    let mut app = snapshot(APP_VERSION, "1.7.1");
    app.system.install_kind = None;
    app.system.running_as = None;
    assert_eq!(standing_message(&app), None, "not while the host is detected");
    app.system.running_as = Some(RunningAs::Source);
    assert!(plan(&app, &UpdateRun::default()).is_empty());
    assert_eq!(
      standing_message(&app),
      Some((i18n::settings_backend_update_manual("1.7.1"), Status::Neutral))
    );
  }

  #[test]
  fn flathub_updates_in_the_software_center() {
    let mut app = snapshot("99.0.0", "1.7.0");
    app.system.running_as = Some(RunningAs::Flatpak(FlatpakInstall {
      origin: FlatpakOrigin::Flathub,
      scope: None,
      branch: None,
      runtime: Some("GNOME Platform 50".into()),
    }));
    assert!(plan(&app, &UpdateRun::default()).is_empty());
    assert_eq!(
      standing_message(&app),
      Some((i18n::settings_update_via_store().to_owned(), Status::Neutral))
    );
    assert_eq!(running_as(&app), i18n::settings_running_flatpak());
    assert_eq!(flatpak_runtime(&app).as_deref(), Some("GNOME Platform 50"));
  }
}
