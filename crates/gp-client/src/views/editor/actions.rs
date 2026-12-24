//! What the editor asks core and does with the replies (ui-manager 11, 1.18). Every reply lands in the
//! store when it still belongs to the opening that asked, whatever window shows it by then.

use gp_client_core::CertInfo;
use gp_client_core::identity::{AuthMethod, Identity};
use gp_client_core::protocol::{Failure, FailureKind, Secret};
use gp_client_core::session::{ProbeForm, ProbeOutcome, refuses_pin};
use gp_client_core::vault::VaultError;
use gpui_kit::{App, AsyncApp, Entity, Window};
use tokio::sync::oneshot;

use super::session::{Hint, Log, Session, Tab};
use super::{Text, form};
use crate::i18n;
use crate::store::{self, EditorState, Store};
use crate::widgets::file_chooser;
use crate::windows::{self, Surface};

/// Runs `f` on the editor when it still shows opening `id`.
fn apply<R>(store: &Entity<Store>, id: u64, cx: &mut AsyncApp, f: impl FnOnce(&mut EditorState) -> R) -> Option<R> {
  store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    if editor.session.id != id {
      return None;
    }
    let result = f(editor);
    cx.notify();
    Some(result)
  })
}

/// A new opening: the modules here, the backend's VPNC scripts, and the identity or a new form.
pub(super) fn load(store: &Entity<Store>, cx: &mut App) {
  let core = store::core(cx);
  let modules = core.pkcs11_modules();
  let id = Session::opening();
  let fetch = store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    editor.session = Session {
      id,
      modules: modules.clone(),
      ..Session::default()
    };
    let fetch = match (&editor.draft, &editor.identity) {
      (Some(_), _) => None,
      (None, Some(name)) => Some(name.clone()),
      (None, None) => {
        editor.draft = Some(form::blank(modules.first().map(String::as_str)));
        editor.session.hint = Hint::Detect;
        None
      }
    };
    cx.notify();
    fetch
  });

  read_scripts(store, id, cx);
  let Some(name) = fetch else {
    ensure_scan(store, cx);
    return;
  };
  let reply = core.identity(&name);
  let target = store.clone();
  cx.spawn(async move |cx| {
    let Ok(result) = reply.await else { return };
    if apply(&target, id, cx, |editor| loaded(editor, result)).is_some() {
      cx.update(|cx| ensure_scan(&target, cx));
    }
  })
  .detach();
}

/// The backend's scripts for opening `id`, which flag the stored script from the first render.
fn read_scripts(store: &Entity<Store>, id: u64, cx: &mut App) {
  let scripts = store::core(cx).vpnc_scripts();
  let target = store.clone();
  cx.spawn(async move |cx| {
    if let Some(scripts) = allowed(scripts.await) {
      apply(&target, id, cx, |editor| editor.session.scripts = Some(scripts));
    }
  })
  .detach();
}

fn allowed(reply: Result<Result<Vec<String>, Failure>, oneshot::error::RecvError>) -> Option<Vec<String>> {
  match reply {
    Ok(Ok(scripts)) => Some(scripts),
    Ok(Err(failure)) => {
      tracing::info!("VPNC scripts not read: {}", failure.detail);
      None
    }
    Err(_) => None,
  }
}

/// The stored identity into the form; one that cannot be read leaves a new identity and says why.
pub(super) fn loaded(editor: &mut EditorState, result: Result<Identity, VaultError>) {
  match result {
    Ok(identity) => {
      let draft = form::loaded(identity, &editor.session.modules);
      if draft.auth_method() == AuthMethod::Auto {
        editor.session.hint = Hint::Detect;
      }
      editor.session.had_proxy = draft.has_proxy();
      editor.draft = Some(draft);
    }
    Err(error) => {
      editor.identity = None;
      editor.draft = Some(form::blank(editor.session.modules.first().map(String::as_str)));
      editor.session.hint = Hint::Detect;
      editor.session.log = Some(Log::Vault(error));
    }
  }
}

/// Scans the module when the smart-card block needs its certificates and has none of it yet.
pub(super) fn ensure_scan(store: &Entity<Store>, cx: &mut App) {
  let editor = &store.read(cx).ui.editor;
  let Some(draft) = editor.draft.as_ref() else {
    return;
  };
  let session = &editor.session;
  let current = session.certs.is_some() && session.scanned == draft.module_path;
  if draft.auth_method() == AuthMethod::SmartCard && !session.scanning && !current {
    scan(store, cx);
  }
}

/// Lists the module's certificates, on Windows those of the user, off the UI thread (M22). Without a stored
/// certificate the first one is chosen; a stored one stays chosen when the card does not show it (M1).
pub(super) fn scan(store: &Entity<Store>, cx: &mut App) {
  let editor = &store.read(cx).ui.editor;
  let id = editor.session.id;
  let module = editor.draft.as_ref().map(|d| d.module_path.clone()).unwrap_or_default();
  let source = cfg!(windows) || !module.is_empty();
  store.update(cx, |store, cx| {
    let session = &mut store.ui.editor.session;
    session.scanned = module.clone();
    session.scanning = source;
    if !source {
      session.certs = Some(Vec::new());
    }
    cx.notify();
  });
  if !source {
    return;
  }
  let reply = store::core(cx).scan_certs(&module);
  let target = store.clone();
  cx.spawn(async move |cx| {
    let certs = reply.await.unwrap_or_default();
    apply(&target, id, cx, |editor| scanned(editor, &module, certs));
  })
  .detach();
}

/// The scan of `module` into the form, unless another module was chosen since.
pub(super) fn scanned(editor: &mut EditorState, module: &str, certs: Vec<CertInfo>) {
  if editor.session.scanned != module {
    return;
  }
  editor.session.scanning = false;
  if let Some(draft) = editor.draft.as_mut()
    && draft.cert_id.is_empty()
    && let Some(first) = certs.first()
  {
    form::choose_cert(draft, first);
  }
  editor.session.certs = Some(certs);
}

/// Detect (ui-manager 11.4): the whole draft goes to the probe, so its TLS and client settings apply
/// (M7); the button is busy until the answer (M8).
pub(super) fn detect(store: &Entity<Store>, cx: &mut App) {
  let editor = &store.read(cx).ui.editor;
  let id = editor.session.id;
  let Some(mut draft) = editor.draft.clone() else {
    return;
  };
  if editor.session.probing {
    return;
  }
  let pin_typed = editor.session.pin_typed;
  draft.portal = draft.portal.trim().to_owned();
  let empty = draft.portal.is_empty();
  store.update(cx, |store, cx| {
    let session = &mut store.ui.editor.session;
    session.hint = if empty { Hint::PortalEmpty } else { Hint::Detecting };
    session.probing = !empty;
    session.pin_typed &= empty;
    cx.notify();
  });
  if empty {
    return;
  }
  let pin = draft.pin.clone();
  if pin_typed {
    store::core(cx).pin_typed(pin.clone());
  }
  let reply = store::core(cx).probe(ProbeForm { draft });
  let target = store.clone();
  cx.spawn(async move |cx| {
    let outcome = reply.await.unwrap_or_else(|_| {
      ProbeOutcome::Failed(Failure {
        kind: FailureKind::Internal,
        detail: "core did not answer the probe".into(),
        server: None,
        unsupported: None,
      })
    });
    let scan = apply(&target, id, cx, |editor| {
      editor.session.probing = false;
      if matches!(&outcome, ProbeOutcome::Failed(failure) if refuses_pin(&failure.kind)) {
        forget_pin(editor, &pin);
      }
      detected(editor, outcome)
    });
    if scan == Some(true) {
      cx.update(|cx| ensure_scan(&target, cx));
    }
  })
  .detach();
}

/// Takes the PIN that the card refused out of the form, unless the user typed another one meanwhile. The card gets it
/// again only when it is typed again.
fn forget_pin(editor: &mut EditorState, refused: &Secret) {
  if let Some(draft) = editor.draft.as_mut()
    && draft.pin == *refused
  {
    draft.pin = Secret::default();
    editor.session.pin_typed = false;
  }
}

/// Takes the probe's answer into the form. A portal that wants a certificate selects the method the
/// identity has one for, the file when one is set, else the smart card with its picker shown (M9).
/// Returns whether the smart-card block now needs a scan.
pub(super) fn detected(editor: &mut EditorState, outcome: ProbeOutcome) -> bool {
  let Some(draft) = editor.draft.as_mut() else {
    return false;
  };
  let (method, hint) = match outcome {
    ProbeOutcome::Saml { supports_browser } => (
      AuthMethod::Saml,
      Hint::Saml {
        browser: supports_browser,
      },
    ),
    ProbeOutcome::Password {
      username_label,
      password_label,
    } => (
      AuthMethod::Password,
      Hint::Password {
        username: username_label,
        password: password_label,
      },
    ),
    ProbeOutcome::Failed(failure) if failure.kind == FailureKind::ClientCertificateRequired => {
      if draft.cert_file.is_empty() {
        draft.ask_cert = false;
        (AuthMethod::SmartCard, Hint::CertRequired)
      } else {
        (AuthMethod::CertFile, Hint::CertRequired)
      }
    }
    ProbeOutcome::Failed(failure) => {
      tracing::info!("detection failed: {}", failure.detail);
      editor.session.hint = Hint::Failed(failure.kind);
      return false;
    }
    ProbeOutcome::ProxyRefused(refusal) => {
      editor.session.hint = Hint::ProxyRefused(refusal);
      return false;
    }
  };
  draft.set_auth_method(method);
  editor.session.hint = hint;
  editor.dirty = true;
  method == AuthMethod::SmartCard
}

/// Save (ui-manager 11.5): a rename is one write (M19); a taken name shows under the name field (M2).
/// A script is checked against a fresh `VpncScripts()` read first (1.18). The window closes once the
/// identity is stored.
pub(super) fn save(store: &Entity<Store>, cx: &mut App) {
  add_dns(store, cx);
  let request = store.update(cx, |store, cx| {
    let rekey = form::takes_rekey(&store.app);
    let editor = &mut store.ui.editor;
    let draft = editor.draft.as_ref()?;
    if editor.session.busy {
      return None;
    }
    let request = if !form::valid(draft, editor.session.scripts.as_deref(), rekey) {
      show_invalid(editor);
      None
    } else if let Some(identity) = form::for_save(draft) {
      editor.session.busy = true;
      editor.session.log = None;
      Some((
        editor.session.id,
        editor.identity.clone(),
        identity,
        editor.session.pin_typed,
      ))
    } else {
      editor.session.log = Some(Log::NeedName);
      editor.session.tab = Tab::Details;
      editor.session.scroll = None;
      None
    };
    cx.notify();
    request
  });
  let Some((id, previous, identity, pin_typed)) = request else {
    return;
  };
  let scripts = (!identity.script().is_empty()).then(|| store::core(cx).vpnc_scripts());
  let target = store.clone();
  cx.spawn(async move |cx| {
    if let Some(scripts) = scripts {
      let listed = allowed(scripts.await);
      if apply(&target, id, cx, |editor| {
        script_checked(editor, identity.script(), listed)
      }) != Some(true)
      {
        return;
      }
    }
    let name = identity.name.clone();
    let reply = cx.update(|cx| {
      let core = store::core(cx);
      if pin_typed {
        core.pin_typed(identity.pin.clone());
      }
      core.save_identity(previous, identity)
    });
    let result = reply.await;
    let done = apply(&target, id, cx, |editor| match result {
      Ok(result) => saved(editor, name, result),
      Err(_) => {
        editor.session.busy = false;
        false
      }
    });
    if done == Some(true) {
      cx.update(|cx| windows::close_shown(Surface::Editor, cx));
    }
  })
  .detach();
}

/// A value Save refuses: the Connection tab, where its error shows.
fn show_invalid(editor: &mut EditorState) {
  editor.session.tab = Tab::Connection;
  editor.session.scroll = None;
}

/// The scripts read at Save: the saved `script` must be one of them. A read that failed keeps the
/// opening's list; without any list the backend decides at connect. Returns whether Save goes on.
pub(super) fn script_checked(editor: &mut EditorState, script: &str, listed: Option<Vec<String>>) -> bool {
  if listed.is_some() {
    editor.session.scripts = listed;
  }
  if form::script_error(script, editor.session.scripts.as_deref()).is_none() {
    return true;
  }
  editor.session.busy = false;
  show_invalid(editor);
  false
}

/// Core's answer to Save; returns whether the identity is stored, which closes the window.
pub(super) fn saved(editor: &mut EditorState, name: String, result: Result<(), VaultError>) -> bool {
  editor.session.busy = false;
  match result {
    Ok(()) => {
      editor.identity = Some(name);
      editor.dirty = false;
      true
    }
    Err(VaultError::DuplicateName) => {
      editor.session.duplicate_name = true;
      editor.session.tab = Tab::Details;
      editor.session.scroll = None;
      false
    }
    Err(error) => {
      if let VaultError::Write { detail } = &error {
        tracing::warn!("saving the identity failed: {detail}");
      }
      editor.session.log = Some(Log::Vault(error));
      false
    }
  }
}

/// Delete, after the second click of M3; the window closes once the identity is gone.
pub(super) fn delete(store: &Entity<Store>, cx: &mut App) {
  let request = store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    let name = editor.identity.clone()?;
    if editor.session.busy {
      return None;
    }
    editor.session.busy = true;
    cx.notify();
    Some((editor.session.id, name))
  });
  let Some((id, name)) = request else {
    return;
  };
  let reply = store::core(cx).delete_identity(&name);
  let target = store.clone();
  cx.spawn(async move |cx| {
    let result = reply.await;
    let gone = apply(&target, id, cx, |editor| match result {
      Ok(result) => deleted(editor, result),
      Err(_) => {
        editor.session.busy = false;
        false
      }
    });
    if gone == Some(true) {
      cx.update(|cx| windows::close_shown(Surface::Editor, cx));
    }
  })
  .detach();
}

/// Core's answer to Delete; returns whether the identity is gone, which closes the window.
pub(super) fn deleted(editor: &mut EditorState, result: Result<(), VaultError>) -> bool {
  editor.session.busy = false;
  match result {
    Ok(()) | Err(VaultError::NotFound) => true,
    Err(error) => {
      editor.session.log = Some(Log::Vault(error));
      false
    }
  }
}

/// "Forget sign-in": the next sign-in begins without the session of the identity provider.
pub(super) fn forget(store: &Entity<Store>, cx: &mut App) {
  let request = store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    let name = editor.identity.clone()?;
    if editor.session.busy {
      return None;
    }
    editor.session.busy = true;
    cx.notify();
    Some((editor.session.id, name))
  });
  let Some((id, name)) = request else {
    return;
  };
  let reply = store::core(cx).forget_sign_in(&name);
  let target = store.clone();
  cx.spawn(async move |cx| {
    let result = reply.await;
    apply(&target, id, cx, |editor| {
      editor.session.busy = false;
      match result {
        Ok(Ok(())) => {
          if let Some(draft) = editor.draft.as_mut() {
            draft.sso_origins.clear();
          }
        }
        Ok(Err(error)) => editor.session.log = Some(Log::Vault(error)),
        Err(_) => {}
      }
    });
  })
  .detach();
}

/// Clear on a new identity: a blank form again, the module included (M4, M11), as a fresh opening, so
/// a scan, Detect or script read still in flight lands nowhere. The modules and scripts stay read.
pub(super) fn clear(store: &Entity<Store>, cx: &mut App) {
  let reread = store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    if editor.identity.is_some() || !editor.session.loaded() {
      return None;
    }
    let old = std::mem::take(&mut editor.session);
    editor.draft = Some(form::blank(old.modules.first().map(String::as_str)));
    editor.session = Session {
      id: Session::opening(),
      hint: Hint::Detect,
      modules: old.modules,
      scripts: old.scripts,
      ..Session::default()
    };
    editor.dirty = false;
    cx.notify();
    editor.session.scripts.is_none().then_some(editor.session.id)
  });
  if let Some(id) = reread {
    read_scripts(store, id, cx);
  }
}

pub(super) fn browse_title(text: Text) -> &'static str {
  match text {
    Text::KeyFile => i18n::manager_browse_key_title(),
    _ => i18n::manager_browse_cert_title(),
  }
}

/// Browse: the portal's file chooser; a chosen path replaces the field and a cancel keeps it.
pub(super) fn browse(store: &Entity<Store>, text: Text, window: &Window, cx: &mut App) {
  let id = store.read(cx).ui.editor.session.id;
  let chooser = file_chooser::open_file(window, browse_title(text), Vec::new(), cx);
  let target = store.clone();
  cx.spawn(async move |cx| match chooser.await {
    Ok(Some(path)) => {
      apply(&target, id, cx, |editor| {
        text.write(editor, path.to_string_lossy().into_owned())
      });
    }
    Ok(None) => {}
    Err(e) => tracing::warn!("the file chooser failed: {e:#}"),
  })
  .detach();
}

/// Adds the entry's domains (Enter, leaving the entry, Add, and before Save).
pub(super) fn add_dns(store: &Entity<Store>, cx: &mut App) {
  store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    let Some(draft) = editor.draft.as_mut() else {
      return;
    };
    let entry = std::mem::take(&mut editor.session.dns_entry);
    if entry.trim().is_empty() {
      editor.session.dns_entry = entry;
      return;
    }
    let rejected = form::add_domains(&entry, &mut draft.dns_domains);
    editor.session.dns_entry = rejected.join(", ");
    editor.session.dns_rejected = rejected;
    editor.dirty = true;
    cx.notify();
  });
}

pub(super) fn remove_dns(store: &Entity<Store>, domain: &str, cx: &mut App) {
  store.update(cx, |store, cx| {
    let editor = &mut store.ui.editor;
    if let Some(draft) = editor.draft.as_mut() {
      draft.dns_domains.retain(|d| d != domain);
      editor.dirty = true;
      cx.notify();
    }
  });
}
