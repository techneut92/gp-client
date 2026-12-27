//! The confirmation of a delete (M3), and of an update that ends every connection: no overlay. The first
//! click arms the button and changes its label; a second click within 3 s confirms, otherwise it disarms.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::{App, Context, ElementId, IntoElement, RenderOnce, SharedString, Task, Window};

use super::Handler;
use super::button::{Button, Kind};

pub const WINDOW: Duration = Duration::from_secs(3);

/// Whether the first click happened less than [`WINDOW`] ago.
#[derive(Default)]
pub struct Armed {
  armed: bool,
  _disarm: Option<Task<()>>,
}

impl Armed {
  pub fn is_armed(&self) -> bool {
    self.armed
  }

  /// A click: returns `true` when it confirms, else arms for [`WINDOW`].
  pub fn click(&mut self, cx: &mut Context<Self>) -> bool {
    if self.armed {
      self.armed = false;
      self._disarm = None;
      cx.notify();
      return true;
    }
    self.armed = true;
    self._disarm = Some(cx.spawn(async move |this, cx| {
      cx.background_executor().timer(WINDOW).await;
      let _ = this.update(cx, |this, cx| {
        this.armed = false;
        cx.notify();
      });
    }));
    cx.notify();
    false
  }
}

#[derive(IntoElement)]
pub struct ConfirmButton {
  id: ElementId,
  kind: Kind,
  label: SharedString,
  armed_label: SharedString,
  compact: bool,
  disabled: bool,
  on_confirm: Handler,
}

impl ConfirmButton {
  /// `armed_label` replaces `label` between the clicks (`manager_confirm_delete`, `settings_update_disconnects`).
  pub fn new(
    id: impl Into<ElementId>,
    kind: Kind,
    label: impl Into<SharedString>,
    armed_label: impl Into<SharedString>,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
  ) -> Self {
    Self {
      id: id.into(),
      kind,
      label: label.into(),
      armed_label: armed_label.into(),
      compact: false,
      disabled: false,
      on_confirm: Rc::new(on_confirm),
    }
  }

  pub fn compact(mut self) -> Self {
    self.compact = true;
    self
  }

  pub fn disabled(mut self, disabled: bool) -> Self {
    self.disabled = disabled;
    self
  }
}

impl RenderOnce for ConfirmButton {
  fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
    let key = ElementId::NamedChild(Arc::new(self.id.clone()), "armed".into());
    let state = window.use_keyed_state(key, cx, |_, _| Armed::default());
    let armed = state.read(cx).armed;
    let on_confirm = self.on_confirm;
    let button = Button::new(self.id, self.kind);
    let button = if self.compact { button.compact() } else { button };
    button
      .label(if armed { self.armed_label } else { self.label })
      .disabled(self.disabled)
      .on_click(move |window, cx| {
        if state.update(cx, |state, cx| state.click(cx)) {
          on_confirm(window, cx);
        }
      })
  }
}
