//! The editor in a headless window over an unserved core whose replies the tests give (ui-manager
//! 20, 1.18). Browse runs against a fake portal on a private bus; "Learn more" is never clicked, as it
//! opens the browser.

use std::time::Duration;

use gp_client_core::identity::{AuthMethod, Identity, RekeySetting};
use gp_client_core::protocol::{Failure, FailureKind, features};
use gp_client_core::session::{ProbeOutcome, ProxyRefusal};
use gp_client_core::system::BackendInfo;
use gp_client_core::vault::VaultError;
use gp_client_core::{CertInfo, Held};
use gpui_kit::{AnyWindowHandle, Entity, Modifiers, TestAppContext, VisualTestContext, point};

use super::session::{Hint, Log, Tab};
use super::{Pick, Text, actions, form};
use crate::editor_fixtures;
use crate::i18n::{self, Locale, with_locale};
use crate::store::headless::{Core, english, real_text, start};
use crate::store::{EditorState, Store};
#[cfg(windows)]
use crate::theme::motion::T_IDN_SLIDE;
use crate::theme::{exact, px};
use crate::widgets::header::HEIGHT;
use crate::windows::{self, Surface};

const MODULE: &str = "/usr/lib64/pkcs11/opensc-pkcs11.so";

struct Harness {
  core: Core,
  vcx: VisualTestContext,
}

fn draw(vcx: &mut VisualTestContext) {
  vcx.run_until_parked();
  vcx.update(|window, cx| window.draw(cx).clear(cx));
}

fn window(cx: &mut TestAppContext) -> AnyWindowHandle {
  let windows = cx.update(|cx| cx.windows());
  assert_eq!(windows.len(), 1, "only the editor is open");
  windows[0]
}

fn certificate(id: &str) -> CertInfo {
  CertInfo {
    manufacturer: "piv_II".into(),
    id: id.into(),
    subject: "CN=Jane Doe".into(),
    model: "YubiKey 5".into(),
    slot: "PIV Authentication".into(),
    expiry: "2099-06-30".into(),
    ..CertInfo::default()
  }
}

/// Opens the editor as `windows::open_editor` does, or on a capture fixture's state.
fn open(identity: Option<&str>, fixture: Option<&str>, cx: &mut TestAppContext) -> Harness {
  open_in(Locale::En, identity, fixture, cx)
}

/// `open` in a language. It is the one of this thread only, so the caller draws within `with_locale` too.
fn open_in(locale: Locale, identity: Option<&str>, fixture: Option<&str>, cx: &mut TestAppContext) -> Harness {
  let core = start(english(), cx);
  with_locale(locale, || {
    cx.update(|cx| match fixture {
      Some(name) => {
        let ui = editor_fixtures::ui(name).unwrap_or_else(|| panic!("no fixture {name}"));
        core.store.update(cx, |store, _| store.ui = ui);
        windows::show(Surface::Editor, cx);
      }
      None => windows::open_editor(identity.map(str::to_owned), cx),
    })
  });
  cx.run_until_parked();
  let window = window(cx);
  window
    .update(cx, |_, window, _| window.activate_window())
    .expect("the window is open");
  let mut vcx = VisualTestContext::from_window(window, cx);
  draw(&mut vcx);
  Harness { core, vcx }
}

impl Harness {
  fn editor<R>(&mut self, f: impl FnOnce(&EditorState) -> R) -> R {
    let store = self.core.store.clone();
    store.read_with(&self.vcx, |store, _| f(&store.ui.editor))
  }

  fn draft(&mut self) -> Identity {
    self.editor(|e| e.draft.clone().expect("a loaded form"))
  }

  fn update(&mut self, f: impl FnOnce(&mut EditorState)) {
    let store = self.core.store.clone();
    store.update(&mut self.vcx, |store, cx| {
      f(&mut store.ui.editor);
      cx.notify();
    });
    draw(&mut self.vcx);
  }

  /// The names of the commands sent since the last look; their replies are dropped.
  fn sent(&mut self) -> Vec<&'static str> {
    std::iter::from_fn(|| self.core.sent.try_next()).collect()
  }

  /// The next command, held for its answer; it must be `name`.
  fn next(&mut self, name: &str) -> Held {
    let held = self.core.sent.next_held().unwrap_or_else(|| panic!("{name} was sent"));
    assert_eq!(held.name(), name);
    held
  }

  /// Lets the answer just given land.
  fn settle(&mut self) {
    self.vcx.run_until_parked();
  }

  fn editor_open(&mut self) -> bool {
    self.vcx.cx.update(|cx| windows::is_open(Surface::Editor, cx))
  }

  fn drawn(&mut self, selector: &'static str) -> bool {
    self.vcx.debug_bounds(selector).is_some()
  }

  fn click(&mut self, selector: &'static str) {
    let at = self
      .vcx
      .debug_bounds(selector)
      .unwrap_or_else(|| panic!("{selector} is drawn"))
      .center();
    self.vcx.simulate_click(at, Modifiers::none());
    draw(&mut self.vcx);
  }

  /// The backend answers with these features.
  fn backend(&mut self, features: &[&str]) {
    self.core.app.send_modify(|app| {
      app.system.backend = Some(BackendInfo {
        version: "1.8.0 (abcdef123)".into(),
        protocol: (5, 6),
        features: features.iter().map(|&name| name.to_owned()).collect(),
      });
    });
    draw(&mut self.vcx);
  }

  fn view(&mut self) -> Entity<super::Editor> {
    let handle = window(&mut self.vcx);
    handle
      .update(&mut self.vcx, |_, window, cx| {
        gpui_kit::base::Root::read(window, cx).view().clone()
      })
      .expect("the window is open")
      .downcast::<crate::views::SurfaceView>()
      .expect("a surface")
      .read_with(&self.vcx, |view, _| view.content.clone())
      .expect("the editor's view")
      .downcast::<super::Editor>()
      .expect("the editor")
  }

  /// Types into the input of `text`, as the user does after clicking it.
  fn type_into(&mut self, text: Text, typed: &str) {
    let field = self.view().read_with(&self.vcx, |editor, _| editor.field(text).clone());
    self.vcx.update(|window, cx| {
      let focus = field.read(cx).focus_handle(cx);
      focus.focus(window, cx);
    });
    self.vcx.simulate_input(typed);
    draw(&mut self.vcx);
  }

  fn shown(&mut self, text: Text) -> String {
    let field = self.view().read_with(&self.vcx, |editor, _| editor.field(text).clone());
    field.read_with(&self.vcx, |field, cx| field.value(cx).to_string())
  }

  fn keys(&mut self, keys: &str) {
    self.vcx.simulate_keystrokes(keys);
    draw(&mut self.vcx);
  }

  fn store(&self) -> Entity<Store> {
    self.core.store.clone()
  }
}

#[gpui_kit::test]
fn a_new_identity_opens_on_details_with_the_detect_hint(cx: &mut TestAppContext) {
  let mut h = open(None, None, cx);
  let (identity, tab, hint, loaded) = h.editor(|e| {
    (
      e.identity.clone(),
      e.session.tab,
      e.session.hint.clone(),
      e.session.loaded(),
    )
  });
  assert_eq!((identity, tab, hint, loaded), (None, Tab::Details, Hint::Detect, true));
  let draft = h.draft();
  assert_eq!(draft.auth_method(), AuthMethod::Auto);
  assert!(!draft.as_gateway);
  with_locale(Locale::En, || {
    assert_eq!(form::title(&draft, false), "New identity");
    assert_eq!(form::avatar(&draft), "+");
  });
  assert_eq!(
    h.sent(),
    ["vpnc_scripts"],
    "a new identity reads nothing from the vault"
  );
  for selector in [
    "editor-title",
    "rail-details",
    "switch-editor-as-gateway",
    "button-editor-clear",
    "button-editor-save",
  ] {
    assert!(h.drawn(selector), "{selector}");
  }
  assert!(!h.drawn("button-editor-delete"));
  assert!(
    !h.drawn("dropdown-editor-method"),
    "the method sits on the Authentication tab (1.18)"
  );
}

#[gpui_kit::test]
fn an_existing_identity_is_read_from_the_vault(cx: &mut TestAppContext) {
  let mut h = open(Some("Work"), None, cx);
  let mut sent = h.sent();
  sent.sort_unstable();
  assert_eq!(sent, ["identity", "vpnc_scripts"]);
  assert!(h.drawn("button-editor-delete"));

  let store = h.store();
  store.update(&mut h.vcx, |store, _| {
    actions::loaded(&mut store.ui.editor, Err(VaultError::Locked));
  });
  let (identity, log) = h.editor(|e| (e.identity.clone(), e.session.log.clone()));
  assert_eq!((identity, log), (None, Some(Log::Vault(VaultError::Locked))));
}

#[gpui_kit::test]
fn typing_a_name_moves_the_avatar_and_title(cx: &mut TestAppContext) {
  let mut h = open(None, None, cx);
  h.type_into(Text::Portal, "vpn.example.com");
  let draft = h.draft();
  assert_eq!(
    (form::avatar(&draft), form::title(&draft, false).to_string()),
    ("V".into(), "vpn.example.com".into()),
    "without a name the title follows the portal (M16)"
  );
  assert!(h.editor(|e| e.dirty));

  h.type_into(Text::Name, "Acme Corp");
  let draft = h.draft();
  assert_eq!(draft.name, "Acme Corp");
  assert_eq!(
    (form::avatar(&draft), form::title(&draft, false).to_string()),
    ("A".into(), "Acme Corp".into())
  );
}

#[gpui_kit::test]
fn save_without_name_or_portal_says_so_on_details(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new"), cx);
  h.click("rail-conn");
  assert_eq!(h.editor(|e| e.session.tab), Tab::Connection);
  h.click("button-editor-save");
  let (tab, log) = h.editor(|e| (e.session.tab, e.session.log.clone()));
  assert_eq!((tab, log), (Tab::Details, Some(Log::NeedName)));
  assert!(h.sent().is_empty());
  with_locale(Locale::En, || {
    assert_eq!(Log::NeedName.text(), "Give it a name or portal.")
  });
}

#[gpui_kit::test]
fn the_smart_card_rows_reveal_in_order(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-auth"), cx);
  h.update(|e| {
    e.session.modules = vec![MODULE.to_owned()];
    e.draft.as_mut().expect("a form").module_path = MODULE.to_owned();
  });
  h.click("dropdown-editor-method");
  h.click("editor-method-option-1");
  assert_eq!(h.draft().auth_method(), AuthMethod::SmartCard);
  assert!(
    h.editor(|e| e.session.scanning),
    "choosing the smart card scans the module (M22)"
  );
  assert_eq!(
    h.drawn("dropdown-editor-module"),
    !cfg!(windows),
    "Windows has no module"
  );
  assert!(h.drawn("switch-editor-store-cert"));
  assert!(!h.drawn("editor-reveal-certificate"), "Store certificate starts off");

  h.click("switch-editor-store-cert");
  assert!(h.drawn("editor-reveal-certificate"));
  assert!(!h.drawn("editor-reveal-store-pin"), "no certificate chosen yet");

  let cert = certificate("01");
  h.next("scan_certs").answer_certs(vec![cert.clone()]);
  h.settle();
  draw(&mut h.vcx);
  assert_eq!(
    h.draft().cert_uri(),
    Some(cert.uri()),
    "the first certificate is chosen"
  );
  assert!(h.drawn("editor-reveal-store-pin"));
  assert!(h.drawn("editor-cert-detail"));
  assert!(!h.drawn("editor-reveal-pin"));

  h.click("switch-editor-store-pin");
  assert!(h.drawn("editor-reveal-pin"));
  h.type_into(Text::Pin, "123456");
  assert_eq!(h.draft().pin.expose(), "123456");
}

#[gpui_kit::test]
fn a_scan_of_another_module_is_dropped_and_a_missing_certificate_stays(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auth-card-missing"), cx);
  let (choices, selected) = h.editor(|e| {
    let draft = e.draft.as_ref().expect("a form");
    (Pick::Cert.choices(e), Pick::Cert.selected(draft))
  });
  let missing = choices.last().expect("choices");
  with_locale(Locale::En, || assert_eq!(missing.label, "Not present"));
  assert_eq!(Some(missing.value.to_string()), selected, "M1");
  assert!(h.drawn("editor-cert-detail"));

  h.update(|e| actions::scanned(e, "/other.so", Vec::new()));
  assert!(h.editor(|e| e.session.certs.as_ref().is_some_and(|c| c.len() == 2)));

  h.update(|e| actions::scanned(e, MODULE, vec![certificate("01")]));
  let (cert_id, certs) = h.editor(|e| (e.draft.as_ref().map(|d| d.cert_id.clone()), e.session.certs.clone()));
  assert_eq!(
    cert_id.as_deref(),
    Some("05"),
    "a rescan keeps the stored certificate (M1)"
  );
  assert_eq!(certs, Some(vec![certificate("01")]));
}

#[cfg(windows)]
#[gpui_kit::test]
fn a_card_on_windows_needs_no_module(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-auth"), cx);
  h.update(|e| e.session.certs = None);
  h.click("dropdown-editor-method");
  h.click("editor-method-option-1");
  h.next("scan_certs").answer_certs(Vec::new());
  h.settle();
  h.click("switch-editor-store-cert");
  assert!(h.drawn("editor-no-certs"), "it says what to do");
  assert!(!h.drawn("editor-reveal-store-pin"));

  // The button answers once the block has opened.
  h.vcx.executor().advance_clock(T_IDN_SLIDE);
  draw(&mut h.vcx);
  h.click("button-editor-rescan");
  let listed = |container: &str| CertInfo {
    id: container.into(),
    name: "Jane Doe".into(),
    issuer: "Example CA".into(),
    ..CertInfo::default()
  };
  h.next("scan_certs").answer_certs(vec![listed("one"), listed("two")]);
  h.settle();
  draw(&mut h.vcx);
  assert!(!h.drawn("editor-no-certs"));
  assert!(h.drawn("editor-cert-detail"));
  assert_eq!(h.draft().cert_uri().as_deref(), Some("one"));
  h.click("dropdown-editor-cert");
  h.click("editor-cert-option-1");
  let draft = h.draft();
  assert_eq!(
    (
      draft.cert_id.as_str(),
      draft.cert_manufacturer.as_str(),
      draft.module_path.as_str()
    ),
    ("two", "", "")
  );
}

#[cfg(unix)]
#[gpui_kit::test]
fn picking_the_chosen_module_again_keeps_the_stored_certificate(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auth-card-expired"), cx);
  h.click("dropdown-editor-module");
  h.click("editor-module-option-0");
  let (cert_id, dirty) = h.editor(|e| (e.draft.as_ref().map(|d| d.cert_id.clone()), e.dirty));
  assert_eq!(
    cert_id.as_deref(),
    Some("03"),
    "the second certificate stays chosen (M1)"
  );
  assert!(!dirty);
  assert!(h.sent().is_empty(), "no rescan");
}

#[gpui_kit::test]
fn clear_drops_the_scan_and_what_is_in_flight(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-auth"), cx);
  h.update(|e| {
    e.session.modules = vec![MODULE.to_owned()];
    e.draft.as_mut().expect("a form").module_path = MODULE.to_owned();
  });
  h.click("dropdown-editor-method");
  h.click("editor-method-option-1");
  h.next("scan_certs").answer_certs(vec![certificate("01")]);
  h.settle();
  assert_eq!(h.draft().cert_id, "01", "the first certificate is chosen");

  let before = h.editor(|e| e.session.id);
  h.click("button-editor-clear");
  let (id, certs, scanned) = h.editor(|e| (e.session.id, e.session.certs.clone(), e.session.scanned.clone()));
  assert_ne!(id, before, "Clear is a fresh opening");
  assert_eq!((certs, scanned.as_str()), (None, ""));
  h.click("rail-auth");
  h.click("dropdown-editor-method");
  h.click("editor-method-option-1");
  let scan = h.next("scan_certs");
  h.click("button-editor-clear");
  scan.answer_certs(vec![certificate("01")]);
  h.settle();
  assert_eq!(
    h.draft(),
    form::blank(Some(MODULE)),
    "a scan from before Clear lands nowhere"
  );

  h.click("rail-auth");
  h.click("dropdown-editor-method");
  h.click("editor-method-option-1");
  h.next("scan_certs").answer_certs(vec![certificate("01")]);
  h.settle();
  assert_eq!(
    h.draft().cert_id,
    "01",
    "the next smart card scans again and chooses the first"
  );
}

#[gpui_kit::test]
fn detect_probes_the_draft_and_takes_the_answer(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-auth"), cx);
  h.click("button-editor-detect");
  assert_eq!(h.editor(|e| e.session.hint.clone()), Hint::PortalEmpty);
  assert!(h.sent().is_empty(), "no probe without a portal");

  h.update(|e| {
    let draft = e.draft.as_mut().expect("a form");
    draft.portal = " vpn.example.com ".into();
    draft.ignore_tls_errors = true;
    draft.user_agent = "Custom agent".into();
  });
  h.click("button-editor-detect");
  let probe = h.next("probe");
  let form = probe.probed().expect("a probe form");
  assert_eq!(form.draft.portal, "vpn.example.com", "the portal is trimmed");
  assert!(
    form.draft.ignore_tls_errors && form.draft.user_agent == "Custom agent",
    "the whole draft goes to the probe (M7)"
  );
  let (hint, probing) = h.editor(|e| (e.session.hint.clone(), e.session.probing));
  assert_eq!((hint, probing), (Hint::Detecting, true));
  h.click("button-editor-detect");
  assert!(h.sent().is_empty(), "one probe at a time (M8)");

  probe.answer_probe(ProbeOutcome::Saml { supports_browser: true });
  h.settle();
  draw(&mut h.vcx);
  let (hint, probing, dirty) = h.editor(|e| (e.session.hint.clone(), e.session.probing, e.dirty));
  assert_eq!((hint, probing, dirty), (Hint::Saml { browser: true }, false, true));
  assert_eq!(h.draft().auth_method(), AuthMethod::Saml);
  assert!(h.drawn("editor-sso-note"));
  with_locale(Locale::En, || {
    assert_eq!(
      h.editor(|e| e.session.hint.text()).as_deref(),
      Some(i18n::manager_hint_saml_browser())
    );
  });
}

/// The card gets a PIN that it refused again only when the user typed it again.
#[gpui_kit::test]
fn a_pin_that_the_card_refused_leaves_the_form(cx: &mut TestAppContext) {
  const PIN: &str = "S3cr3t-PIN-4711";
  let failed = |kind| {
    ProbeOutcome::Failed(Failure {
      kind,
      detail: String::new(),
      server: None,
      unsupported: None,
    })
  };
  let mut h = open(None, Some("editor-auth-card"), cx);
  h.sent();
  h.click("button-editor-detect");
  let probe = h.next("probe");
  assert_eq!(probe.probed().map(|form| form.draft.pin.expose()), Some(PIN));
  probe.answer_probe(failed(FailureKind::TokenError));
  h.settle();
  assert_eq!(h.draft().pin.expose(), PIN, "the card did not refuse it");

  for kind in [
    FailureKind::PinIncorrect,
    FailureKind::PinRejected,
    FailureKind::PinLocked,
  ] {
    let typed = h.editor(|e| e.session.pin_typed);
    h.click("button-editor-detect");
    if typed {
      h.next("pin_typed");
    }
    h.next("probe").answer_probe(failed(kind.clone()));
    h.settle();
    draw(&mut h.vcx);
    assert_eq!(
      (h.draft().pin.expose(), h.shown(Text::Pin).as_str()),
      ("", ""),
      "{kind:?}"
    );
    assert_eq!(h.editor(|e| e.session.hint.clone()), Hint::Failed(kind));
    assert!(!h.editor(|e| e.session.pin_typed));
    h.type_into(Text::Pin, PIN);
    assert!(h.editor(|e| e.session.pin_typed));
  }

  h.click("button-editor-detect");
  h.next("pin_typed");
  let probe = h.next("probe");
  h.type_into(Text::Pin, "0");
  let changed = h.draft().pin;
  assert_ne!(changed.expose(), PIN);
  probe.answer_probe(failed(FailureKind::PinIncorrect));
  h.settle();
  assert_eq!(h.draft().pin, changed, "the user typed another one meanwhile");

  h.click("button-editor-save");
  h.next("pin_typed");
  assert_eq!(
    h.next("save_identity").saved().map(|(_, saved)| saved.pin.clone()),
    Some(changed)
  );
}

#[gpui_kit::test]
fn a_probe_from_before_clear_lands_nowhere(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-auth"), cx);
  h.update(|e| e.draft.as_mut().expect("a form").portal = "vpn.example.com".into());
  h.click("button-editor-detect");
  let probe = h.next("probe");
  h.click("button-editor-clear");
  assert!(!h.editor(|e| e.session.probing));
  probe.answer_probe(ProbeOutcome::Saml {
    supports_browser: false,
  });
  h.settle();
  let (hint, dirty) = h.editor(|e| (e.session.hint.clone(), e.dirty));
  assert_eq!((hint, dirty), (Hint::Detect, false));
  assert_eq!(h.draft().auth_method(), AuthMethod::Auto);
}

#[test]
fn a_certificate_probe_picks_what_the_identity_has() {
  let required = || {
    ProbeOutcome::Failed(Failure {
      kind: FailureKind::ClientCertificateRequired,
      detail: String::new(),
      server: None,
      unsupported: None,
    })
  };
  let mut editor = EditorState {
    draft: Some(form::blank(None)),
    ..EditorState::default()
  };
  assert!(
    actions::detected(&mut editor, required()),
    "the smart card needs a scan"
  );
  let draft = editor.draft.as_ref().expect("a form");
  assert_eq!(draft.auth_method(), AuthMethod::SmartCard);
  assert!(form::store_cert(draft), "the picker shows (M9)");
  assert_eq!(editor.session.hint, Hint::CertRequired);

  editor.draft.as_mut().expect("a form").cert_file = "/home/user/me.pem".into();
  assert!(!actions::detected(&mut editor, required()));
  assert_eq!(
    editor.draft.as_ref().expect("a form").auth_method(),
    AuthMethod::CertFile
  );

  let password = ProbeOutcome::Password {
    username_label: "Email".into(),
    password_label: String::new(),
  };
  assert!(!actions::detected(&mut editor, password));
  assert_eq!(
    editor.draft.as_ref().expect("a form").auth_method(),
    AuthMethod::Password
  );
  with_locale(Locale::En, || {
    assert_eq!(
      editor.session.hint.text().as_deref(),
      Some("Username & password (fields: Email / ?).")
    );
  });
}

#[gpui_kit::test]
fn a_new_identity_connects_with_1_6_1_defaults(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-connection"), cx);
  let draft = h.draft();
  assert_eq!(
    (draft.os.as_str(), draft.user_agent.as_str()),
    ("Windows", "PAN GlobalProtect")
  );
  let numbers: Vec<String> = [Text::Mtu, Text::Reconnect, Text::Dpd]
    .into_iter()
    .map(|t| h.shown(t))
    .collect();
  assert_eq!(numbers, ["0", "30", "0"]);
  for toggle in [
    "disable-ipv6",
    "no-dtls",
    "hip",
    "auto-extend",
    "no-xmlpost",
    "ignore-tls",
  ] {
    let selector: &'static str = format!("switch-editor-{toggle}").leak();
    assert!(h.drawn(selector), "{selector}");
  }
  assert!(
    !(draft.disable_ipv6
      || draft.no_dtls
      || draft.hip
      || draft.auto_extend_session
      || draft.no_xmlpost
      || draft.ignore_tls_errors)
  );
  assert!(draft.dns_domains.is_empty());
  assert!(!h.drawn("editor-numeric-error"));
}

#[gpui_kit::test]
fn dns_entries_become_chips_and_bad_tokens_stay(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-connection"), cx);
  h.type_into(Text::DnsEntry, "Corp.Example.com, bad..x; .lab.local.");
  h.keys("enter");
  assert_eq!(h.draft().dns_domains, ["corp.example.com", "lab.local"]);
  assert_eq!(h.shown(Text::DnsEntry), "bad..x");
  assert!(h.drawn("editor-dns-error"));
  assert!(h.drawn("editor-dns-chips"));
  with_locale(Locale::En, || {
    assert_eq!(i18n::manager_dns_invalid("bad..x"), "Not a valid domain: bad..x");
  });

  let view = h.view();
  view.update(&mut h.vcx, |editor, _| {
    editor.scroll.set_offset(point(px(0.), px(-10_000.)))
  });
  draw(&mut h.vcx);
  h.click("editor-dns-remove-0");
  assert_eq!(h.draft().dns_domains, ["lab.local"]);
}

#[gpui_kit::test]
fn numbers_and_the_script_are_checked_from_the_first_render(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-connection-invalid"), cx);
  assert!(h.drawn("editor-numeric-error"));
  let script = ["editor-script", "editor-script-error"].map(|selector| h.drawn(selector));
  assert_eq!(script, [!cfg!(windows); 2], "Windows has no script");
  assert_eq!(form::numeric_errors(&h.draft(), false).len(), 2);

  h.click("rail-details");
  h.click("button-editor-save");
  assert_eq!(
    h.editor(|e| e.session.tab),
    Tab::Details,
    "Save is disabled while a value is invalid (M6); a Save that ran would show the Connection tab"
  );
  assert!(h.sent().is_empty());
  let footer = |h: &mut Harness| {
    h.editor(|e| {
      let draft = e.draft.as_ref().expect("a form");
      with_locale(Locale::En, || form::invalid(draft, e.session.scripts.as_deref(), false))
    })
  };
  assert_eq!(
    footer(&mut h).as_deref(),
    Some("MTU: Use 0 or a number from 576 to 9000"),
    "the footer says why"
  );

  h.click("rail-conn");
  h.type_into(Text::Mtu, "x");
  assert_eq!(h.draft().mtu, 9216, "digits only");
  h.keys("ctrl-a");
  h.type_into(Text::Mtu, "1400");
  assert_eq!(h.draft().mtu, 1400);
  assert_eq!(form::numeric_errors(&h.draft(), false).len(), 1);
  h.update(|e| e.draft.as_mut().expect("a form").reconnect_timeout = 30);
  let refused = "VPNC script: Only scripts in /etc/vpnc, /usr/libexec/vpnc-scripts can be used";
  assert_eq!(footer(&mut h).as_deref(), (!cfg!(windows)).then_some(refused));
  h.update(|e| e.draft.as_mut().expect("a form").vpnc_script.clear());
  assert_eq!(footer(&mut h), None);
  h.click("button-editor-save");
  assert_eq!(h.sent(), ["save_identity"], "an empty script needs no check");
}

#[gpui_kit::test]
fn the_rekey_policy_follows_the_backend(cx: &mut TestAppContext) {
  const SHOWN: &str = "dropdown-editor-rekey";
  let mut h = open(None, Some("editor-new-connection"), cx);
  assert!(!h.drawn(SHOWN), "an unknown backend");
  h.backend(&[features::PROXY]);
  assert!(!h.drawn(SHOWN), "a backend without it");
  h.backend(&[features::TUNNEL_ENGINE]);
  assert!(h.drawn(SHOWN));
  let choice = |h: &mut Harness| {
    let draft = h.draft();
    (draft.rekey_policy(), draft.rekey_minutes)
  };
  assert_eq!(choice(&mut h), (RekeySetting::Default, 60));
  assert!(!h.editor(|e| e.dirty));

  h.click(SHOWN);
  h.click("editor-rekey-option-3");
  assert_eq!(choice(&mut h), (RekeySetting::Minutes, 60));
  assert!(h.editor(|e| e.dirty), "an unsaved change");
  assert_eq!(h.shown(Text::RekeyMinutes), "60");
  assert!(!h.drawn("editor-rekey-error"));
}

#[gpui_kit::test]
fn the_rekey_minutes_have_limits_where_they_show(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-engine-invalid"), cx);
  h.backend(&[features::TUNNEL_ENGINE]);
  assert!(h.drawn("editor-rekey-error"));
  assert!(!h.drawn("editor-numeric-error"), "not under the other numbers");
  h.click("button-editor-save");
  assert!(h.sent().is_empty(), "Save is disabled");

  h.keys("ctrl-a");
  for (typed, minutes, valid) in [("0", 0, false), ("1441", 1441, false), ("1440", 1440, true)] {
    h.type_into(Text::RekeyMinutes, "");
    h.keys("ctrl-a");
    h.type_into(Text::RekeyMinutes, typed);
    assert_eq!(h.draft().rekey_minutes, minutes);
    assert_eq!(!h.drawn("editor-rekey-error"), valid, "{typed}");
  }
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(
    (identity.rekey_policy(), identity.rekey_minutes),
    (RekeySetting::Minutes, 1440)
  );
}

/// The policy is out of sight without the feature, and the engine that 2.1.0 stored always: they neither
/// block a save nor get lost in one.
#[gpui_kit::test]
fn a_hidden_choice_survives_a_save(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-engine-invalid"), cx);
  h.backend(&[]);
  h.update(|e| {
    let draft = e.draft.as_mut().expect("a form");
    draft.rest.insert("tunnel_engine".into(), "openconnect".into());
  });
  assert!(!h.drawn("dropdown-editor-rekey") && !h.drawn("editor-rekey-error"));
  h.type_into(Text::Mtu, "1");
  h.keys("ctrl-a");
  h.type_into(Text::Mtu, "1400");
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(identity.mtu, 1400);
  assert_eq!(
    (identity.rekey_policy(), identity.rekey_minutes),
    (RekeySetting::Minutes, 1441)
  );
  assert_eq!(identity.rest["tunnel_engine"], "openconnect");
}

/// The former name of a policy, which no release stored, is an unknown value: it means the default and
/// goes only when the user chooses another.
#[gpui_kit::test]
fn an_unknown_rekey_policy_reads_as_the_default_and_survives_a_save(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-engine"), cx);
  h.backend(&[features::TUNNEL_ENGINE]);
  h.update(|e| e.draft.as_mut().expect("a form").rekey_policy = "openconnect".into());
  let draft = h.draft();
  assert_eq!(draft.rekey_policy(), RekeySetting::Default);
  assert_eq!(draft.tunnel_options().rekey, None);
  h.type_into(Text::Mtu, "1");
  h.keys("ctrl-a");
  h.type_into(Text::Mtu, "1400");
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!((identity.mtu, identity.rekey_policy.as_str()), (1400, "openconnect"));
}

#[gpui_kit::test]
fn the_proxy_takes_a_login_once_it_is_filled_in(cx: &mut TestAppContext) {
  const LOGIN: [&str; 2] = ["editor-proxy-username", "editor-proxy-password"];
  let mut h = open(None, Some("editor-new-connection"), cx);
  h.update(|e| e.draft.as_mut().expect("a form").name = "Work".into());
  assert!(!h.drawn("editor-proxy"), "an unknown backend");
  h.backend(&[features::TUNNEL_ENGINE]);
  assert!(!h.drawn("editor-proxy"), "a backend without it");
  h.backend(&[features::PROXY]);
  assert!(h.drawn("editor-proxy") && !LOGIN.iter().any(|selector| h.drawn(selector)));

  h.type_into(Text::Proxy, "proxy.example.com");
  assert!(LOGIN.iter().all(|selector| h.drawn(selector)));
  assert!(h.drawn("editor-proxy-error"));
  h.click("button-editor-save");
  assert!(h.sent().is_empty(), "Save is disabled");
  h.keys("ctrl-a");
  h.type_into(Text::Proxy, "http://proxy.example.com:3128");
  assert!(!h.drawn("editor-proxy-error"));

  h.type_into(Text::ProxyPassword, "hunter2-pw");
  assert!(h.drawn("editor-proxy-error"), "a password without a username");
  h.type_into(Text::ProxyUsername, "jdoe");
  assert!(!h.drawn("editor-proxy-error"));
  let view = h.view();
  let copied = view.read_with(&h.vcx, |editor, _| {
    editor.seen.values().any(|text| text == "hunter2-pw")
  });
  assert!(!copied, "the password stays in the draft and its input");
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(
    [&identity.proxy, &identity.proxy_username, &identity.proxy_password].map(|value| value.expose()),
    ["http://proxy.example.com:3128", "jdoe", "hunter2-pw"]
  );
}

/// An identity with a proxy shows it whatever the backend lists, also while the user empties the field.
#[gpui_kit::test]
fn a_stored_proxy_can_always_be_seen_and_removed(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-connection"), cx);
  h.backend(&[]);
  h.update(|e| {
    let stored = Identity {
      name: "Work".into(),
      proxy: "http://proxy.example.com:3128".into(),
      proxy_username: "jdoe".into(),
      proxy_password: "hunter2-pw".into(),
      ..form::blank(None)
    };
    actions::loaded(e, Ok(stored));
  });
  assert!(h.drawn("editor-proxy") && h.drawn("editor-proxy-password"));
  assert_eq!(h.shown(Text::Proxy), "http://proxy.example.com:3128");
  h.type_into(Text::Proxy, "");
  h.keys("ctrl-a backspace");
  assert_eq!(h.draft().proxy.expose(), "");
  assert!(h.drawn("editor-proxy") && !h.drawn("editor-proxy-password"));
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(
    [&identity.proxy, &identity.proxy_username, &identity.proxy_password].map(|value| value.expose()),
    [""; 3]
  );
}

#[gpui_kit::test]
fn detect_never_goes_past_the_proxy(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-proxy-login"), cx);
  h.update(|e| {
    actions::detected(e, ProbeOutcome::ProxyRefused(ProxyRefusal::Backend));
  });
  assert_eq!(h.draft().auth_method(), AuthMethod::Saml, "the method stays");
  let hint = h.editor(|e| e.session.hint.clone());
  assert_eq!(hint, Hint::ProxyRefused(ProxyRefusal::Backend));
  with_locale(Locale::En, || {
    assert_eq!(
      hint.text().as_deref(),
      Some("Probe failed: This backend does not support a proxy. Update the backend to connect.")
    );
  });
}

#[gpui_kit::test]
#[cfg_attr(windows, ignore = "Windows has no VPNC script")]
fn save_checks_the_script_with_the_backend_first(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auto"), cx);
  h.update(|e| e.draft.as_mut().expect("a form").vpnc_script = "/etc/vpnc/vpnc-script".into());
  h.click("button-editor-save");
  let read = h.next("vpnc_scripts");
  assert!(h.editor(|e| e.session.busy));
  read.answer_scripts(Ok(vec!["/usr/libexec/vpnc-scripts/vpnc-script".into()]));
  h.settle();
  draw(&mut h.vcx);
  assert!(h.sent().is_empty(), "a script the backend no longer lists is not saved");
  let (busy, tab) = h.editor(|e| (e.session.busy, e.session.tab));
  assert_eq!((busy, tab), (false, Tab::Connection));
  assert!(h.drawn("editor-script-error"));

  h.update(|e| e.draft.as_mut().expect("a form").vpnc_script = "/usr/libexec/vpnc-scripts/vpnc-script".into());
  h.click("button-editor-save");
  h.next("vpnc_scripts")
    .answer_scripts(Ok(vec!["/usr/libexec/vpnc-scripts/vpnc-script".into()]));
  h.settle();
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(identity.vpnc_script, "/usr/libexec/vpnc-scripts/vpnc-script");
  save.answer_vault(Ok(()));
  h.settle();
  assert!(!h.editor_open());
}

/// An identity made on Linux: the form shows none of what only Linux has, and a save keeps it without a
/// question to the backend.
#[cfg(windows)]
#[gpui_kit::test]
fn the_parts_of_linux_are_not_shown_and_survive_a_save(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-proxy"), cx);
  h.update(|e| {
    e.session.scripts = Some(Vec::new());
    let draft = e.draft.as_mut().expect("a form");
    draft.os = "Linux".into();
    draft.os_version = "Fedora 44".into();
    draft.vpnc_script = "/etc/vpnc/vpnc-script".into();
    draft.proxy = "http://proxy.example.com:3128".into();
    draft.rest.insert("tunnel_engine".into(), "openconnect".into());
  });
  h.backend(&[features::TUNNEL_ENGINE, features::PROXY]);
  for selector in [
    "dropdown-editor-os",
    "editor-os-version",
    "editor-dns-chrome",
    "editor-proxy-error",
    "editor-script",
    "editor-script-error",
  ] {
    assert!(!h.drawn(selector), "{selector}");
  }
  h.click("dropdown-editor-rekey");
  h.click("editor-rekey-option-3");
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (_, identity) = save.saved().expect("an identity");
  assert_eq!(identity.rekey_policy(), RekeySetting::Minutes);
  assert_eq!(
    [&identity.os_version, &identity.os, &identity.vpnc_script],
    ["Fedora 44", "Linux", "/etc/vpnc/vpnc-script"]
  );
  assert_eq!(identity.rest["tunnel_engine"], "openconnect");
}

#[test]
fn a_failed_script_read_leaves_the_opening_list_or_the_backend_to_decide() {
  let mut editor = EditorState {
    draft: Some(form::blank(None)),
    ..EditorState::default()
  };
  editor.session.busy = true;
  assert!(actions::script_checked(&mut editor, "/home/u/script", None));
  editor.session.scripts = Some(vec!["/etc/vpnc/vpnc-script".into()]);
  assert!(!actions::script_checked(&mut editor, "/home/u/script", None));
  assert_eq!((editor.session.busy, editor.session.tab), (false, Tab::Connection));
  assert!(actions::script_checked(&mut editor, "/etc/vpnc/vpnc-script", None));
}

/// Parity scenario 9.
#[gpui_kit::test]
fn a_rename_is_one_save_and_the_window_closes_once_it_is_stored(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auto"), cx);
  h.type_into(Text::Name, " EU");
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let (previous, identity) = save.saved().expect("an identity");
  assert_eq!(
    (previous, identity.name.as_str()),
    (Some("Auto detect"), "Auto detect EU"),
    "one write that replaces the old name (M19)"
  );
  assert!(h.editor(|e| e.session.busy));
  h.update(|e| e.session.tab = Tab::Connection);
  save.answer_vault(Err(VaultError::DuplicateName));
  h.settle();
  draw(&mut h.vcx);
  let (busy, tab) = h.editor(|e| (e.session.busy, e.session.tab));
  assert_eq!((busy, tab), (false, Tab::Details));
  assert!(h.drawn("editor-duplicate-name"), "M2");
  assert!(h.editor_open());

  h.type_into(Text::Name, " 2");
  assert!(!h.drawn("editor-duplicate-name"));
  h.click("button-editor-save");
  h.next("save_identity").answer_vault(Ok(()));
  h.settle();
  assert!(!h.editor_open(), "the window closes");
  assert!(h.vcx.windows().is_empty());
  let (identity, draft, loaded) = h.editor(|e| (e.identity.clone(), e.draft.clone(), e.session.loaded()));
  assert_eq!((identity, draft, loaded), (None, None, false), "and drops its form");
}

#[gpui_kit::test]
fn a_save_closes_the_editor_window_shown_when_it_ends(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auto"), cx);
  h.click("button-editor-save");
  let save = h.next("save_identity");
  let first = window(&mut h.vcx);
  h.vcx.cx.update(|cx| windows::show(Surface::Settings, cx));
  h.vcx.executor().advance_clock(Duration::from_secs(2));
  h.settle();
  let settings = h
    .vcx
    .windows()
    .into_iter()
    .find(|w| *w != first)
    .expect("the settings window");
  settings
    .update(&mut h.vcx.cx, |_, window, _| window.activate_window())
    .expect("open");
  h.settle();
  h.vcx
    .cx
    .update(|cx| windows::open_editor(Some("Auto detect".into()), cx));
  h.settle();
  let windows = h.vcx.windows();
  assert_eq!(windows.len(), 2);
  assert!(!windows.contains(&first), "the editor window was re-created");

  save.answer_vault(Ok(()));
  h.settle();
  assert!(!h.editor_open());
  assert_eq!(h.vcx.windows(), [settings]);
}

/// Parity scenario 10.
#[gpui_kit::test]
fn delete_takes_a_second_click_and_the_window_closes_once_it_is_gone(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auto"), cx);
  h.click("button-editor-delete");
  assert!(h.sent().is_empty(), "the first click arms it (M3)");
  h.click("button-editor-delete");
  h.next("delete_identity").answer_vault(Err(VaultError::Locked));
  h.settle();
  let (busy, log) = h.editor(|e| (e.session.busy, e.session.log.clone()));
  assert_eq!((busy, log), (false, Some(Log::Vault(VaultError::Locked))));
  assert!(h.editor_open());

  draw(&mut h.vcx);
  h.click("button-editor-delete");
  h.click("button-editor-delete");
  h.next("delete_identity").answer_vault(Ok(()));
  h.settle();
  assert!(!h.editor_open(), "the window closes");
  assert!(h.vcx.windows().is_empty());

  let mut editor = EditorState::default();
  assert!(actions::deleted(&mut editor, Err(VaultError::NotFound)), "already gone");
}

#[gpui_kit::test]
fn clear_empties_a_new_form(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-password"), cx);
  h.type_into(Text::Username, "jdoe");
  h.update(|e| e.session.tab = Tab::Connection);
  h.click("button-editor-clear");
  let (draft, tab, hint, dirty, scripts) = h.editor(|e| {
    (
      e.draft.clone(),
      e.session.tab,
      e.session.hint.clone(),
      e.dirty,
      e.session.scripts.clone(),
    )
  });
  assert_eq!(draft, Some(form::blank(None)), "M4");
  assert_eq!((tab, hint, dirty), (Tab::Details, Hint::Detect, false));
  assert!(scripts.is_some(), "the backend's scripts stay read");
  assert!(h.sent().is_empty());
  assert_eq!(h.shown(Text::Username), "");
}

#[gpui_kit::test]
fn secrets_stay_in_the_draft_and_the_inputs(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auth-password"), cx);
  assert_eq!(h.shown(Text::Password), "Pa55word");
  h.type_into(Text::Password, "!");
  assert_eq!(h.draft().password.expose(), "Pa55word!");
  h.update(|e| e.draft.as_mut().expect("a form").password = "Other".into());
  assert_eq!(h.shown(Text::Password), "Other");
  let view = h.view();
  let kept: Vec<Text> = view.read_with(&h.vcx, |editor, _| editor.seen.keys().copied().collect());
  assert!(
    kept.iter().all(|text| !text.masked()),
    "no copy of a secret outside it: {kept:?}"
  );
}

#[gpui_kit::test]
fn another_identity_while_dirty_takes_a_second_open(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auto"), cx);
  h.type_into(Text::Name, " EU");
  h.sent();
  h.vcx.update(|_, cx| windows::open_editor(Some("Password".into()), cx));
  draw(&mut h.vcx);
  let unsaved = h.editor(|e| super::panes::Frame::of(e, false, false).unsaved);
  assert!(unsaved, "M17");
  assert_eq!(h.editor(|e| e.identity.clone()).as_deref(), Some("Auto detect"));
  assert!(h.sent().is_empty());

  h.vcx.update(|_, cx| windows::open_editor(Some("Password".into()), cx));
  draw(&mut h.vcx);
  assert_eq!(h.editor(|e| e.identity.clone()).as_deref(), Some("Password"));
  let mut sent = h.sent();
  sent.sort_unstable();
  assert_eq!(
    sent,
    ["identity", "vpnc_scripts"],
    "the window loads the other identity"
  );
}

/// The window stays while it goes from one identity to another, as on X11 and Windows. A field that is empty in both is
/// the one that nothing sets.
#[gpui_kit::test]
fn undo_brings_nothing_of_one_identity_into_another(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auth-password"), cx);
  for next in [None, Some("Work")] {
    h.type_into(Text::Password, "S3cret");
    h.keys("ctrl-a backspace");
    assert_eq!(h.draft().password.expose(), "");
    h.keys("ctrl-z");
    assert!(
      h.draft().password.expose().ends_with("S3cret"),
      "in the same form it does"
    );
    h.keys("ctrl-a backspace");

    let view = h.view().entity_id();
    for _ in 0..2 {
      // From another window, as in the app: this one is not in use then.
      h.vcx.cx.update(|cx| windows::open_editor(next.map(str::to_owned), cx));
      draw(&mut h.vcx);
    }
    assert_eq!(h.editor(|e| e.identity.clone()).as_deref(), next);
    assert_eq!(h.view().entity_id(), view, "the window stays");
    h.update(|e| {
      let draft = e.draft.get_or_insert_with(|| form::blank(None));
      draft.set_auth_method(AuthMethod::Password);
      e.session.tab = Tab::Auth;
    });
    h.type_into(Text::Password, "");
    h.keys("ctrl-z");
    assert_eq!(h.draft().password.expose(), "", "{next:?}");
    assert_eq!(h.shown(Text::Password), "", "{next:?}");
  }
}

#[gpui_kit::test]
fn a_single_sign_on_can_be_forgotten_also_for_a_gateway(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-auth-saml"), cx);
  h.update(|e| e.draft.as_mut().expect("a form").as_gateway = true);
  h.click("button-editor-forget");
  assert_eq!(h.sent(), ["forget_sign_in"]);
}

/// In every language, also where a label takes two lines.
#[test]
fn the_three_numbers_of_the_connection_stand_in_one_line() {
  for locale in Locale::ALL {
    with_locale(locale, || {
      let mut h = open_in(locale, None, Some("editor-new-connection-end"), &mut real_text());
      let fields = ["editor-mtu", "editor-reconnect", "editor-dpd"].map(|id| h.vcx.debug_bounds(id).expect("drawn"));
      for field in fields {
        assert_eq!(field.top(), fields[0].top(), "{locale:?}: {fields:?}");
        assert_eq!(field.bottom(), fields[0].bottom(), "{locale:?}: {fields:?}");
      }
    });
  }
}

#[test]
fn the_note_beside_a_secret_stays_within_its_column() {
  for locale in Locale::ALL {
    for fixture in ["editor-auth-cert-file", "editor-auth-card", "editor-auth-password"] {
      with_locale(locale, || {
        let mut h = open_in(locale, None, Some(fixture), &mut real_text());
        let [label, note] = ["secret-label", "secret-note"].map(|id| h.vcx.debug_bounds(id).expect("drawn"));
        assert!(
          note.right() <= label.right(),
          "{locale:?} {fixture}: {note:?} {label:?}"
        );
      });
    }
  }
}

#[test]
fn the_title_and_the_line_below_it_keep_apart_inside_the_header() {
  let mut cx = real_text();
  let mut h = open(None, Some("editor-new-connection-end"), &mut cx);
  let [title, sub] = ["editor-title", "editor-sub"].map(|id| h.vcx.debug_bounds(id).expect("drawn"));
  assert_eq!(sub.top() - title.bottom(), exact(3.));
  let (above, below) = (title.top(), px(HEIGHT) - sub.bottom());
  assert!(above > exact(3.) && below > exact(3.), "{title:?} {sub:?}");
}

#[test]
fn a_button_is_as_high_as_the_field_beside_it() {
  let mut h = open(None, Some("editor-auth-card"), &mut real_text());
  for scale in [1., 1.25, 1.5, 1.75, 2.] {
    h.vcx.simulate_scale_factor_change(scale);
    draw(&mut h.vcx);
    for pair in [
      ["dropdown-editor-method", "button-editor-detect"],
      ["dropdown-editor-cert", "button-editor-rescan"],
    ] {
      let [field, button] = pair.map(|id| h.vcx.debug_bounds(id).expect("drawn"));
      let [field, button] = [field, button].map(|place| (place.top(), place.bottom()));
      assert_eq!(field, button, "{pair:?} at {scale}");
    }
  }
}

#[gpui_kit::test]
fn a_tab_starts_at_its_top_and_escape_keeps_the_editor(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-connection-end"), cx);
  let view = h.view();
  let offset = view.read_with(&h.vcx, |editor, _| editor.scroll.offset().y);
  assert!(offset < px(0.), "the fixture is scrolled to its end");
  h.click("rail-auth");
  let offset = view.read_with(&h.vcx, |editor, _| editor.scroll.offset());
  assert_eq!(offset, point(px(0.), px(0.)));

  h.keys("escape");
  assert!(h.editor_open(), "Escape does not close the editor");
}

#[gpui_kit::test]
fn a_restored_offset_gives_way_to_the_scrollbar_and_the_store_follows(cx: &mut TestAppContext) {
  let mut h = open(None, Some("editor-new-connection-end"), cx);
  let view = h.view();
  let end = view.read_with(&h.vcx, |editor, _| editor.scroll.max_offset().y);
  assert!(end > px(100.));
  assert_eq!(
    view.read_with(&h.vcx, |editor, _| editor.scroll.offset().y),
    -end,
    "the re-created window shows the end"
  );
  let dragged = point(px(0.), px(-40.));
  view.update(&mut h.vcx, |editor, cx| {
    editor.scroll.set_offset(dragged);
    cx.notify();
  });
  draw(&mut h.vcx);
  draw(&mut h.vcx);
  assert_eq!(view.read_with(&h.vcx, |editor, _| editor.scroll.offset()), dragged);
  assert_eq!(
    h.editor(|e| e.session.scroll),
    Some(dragged),
    "a re-created window shows it"
  );
}

/// Parity scenario 5: Browse asks the desktop portal's file chooser, a fake one on a private bus.
#[cfg(unix)]
mod portal {
  use std::collections::{HashMap, VecDeque};
  use std::sync::{Arc, Mutex, PoisonError};

  use zbus::message::Header;
  use zbus::{OwnedObjectPath, OwnedVariant, Variant};

  use super::*;
  use crate::test_bus::{connect, isolated, settle};

  /// The titles the chooser was opened with, and its next answers: `None` is a cancel.
  #[derive(Default)]
  struct Calls {
    titles: Vec<String>,
    answers: VecDeque<Option<&'static str>>,
  }

  struct Chooser(Arc<Mutex<Calls>>);

  #[zbus::interface(name = "org.freedesktop.portal.FileChooser")]
  impl Chooser {
    async fn open_file(
      &self,
      #[zbus(header)] header: Header<'_>,
      #[zbus(connection)] connection: &zbus::Connection,
      _parent_window: &str,
      title: &str,
      options: HashMap<String, OwnedVariant>,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
      let token = match options.get("handle_token").map(|token| &**token) {
        Some(Variant::Str(token)) => token.as_str().to_owned(),
        _ => String::new(),
      };
      let sender = header
        .sender()
        .map(|name| name.trim_start_matches(':').replace('.', "_"))
        .unwrap_or_default();
      let path = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
      let answer = {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        calls.titles.push(title.to_owned());
        calls.answers.pop_front().flatten()
      };
      let mut results: HashMap<&str, Variant<'_>> = HashMap::new();
      let code = match answer {
        Some(uri) => {
          results.insert("uris", Variant::from(vec![uri]));
          0u32
        }
        None => 1,
      };
      connection
        .emit_signal(
          None::<&str>,
          path.as_str(),
          "org.freedesktop.portal.Request",
          "Response",
          &(code, results),
        )
        .await?;
      OwnedObjectPath::try_from(path).map_err(|e| zbus::fdo::Error::Failed(e.to_string()))
    }

    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
      4
    }
  }

  #[gpui_kit::test]
  fn browse_opens_the_chooser_with_the_title_and_a_cancel_keeps_the_text(cx: &mut TestAppContext) {
    if !isolated(
      module_path!(),
      "browse_opens_the_chooser_with_the_title_and_a_cancel_keeps_the_text",
    ) {
      return;
    }
    cx.executor().allow_parking();
    let calls = Arc::new(Mutex::new(Calls {
      answers: VecDeque::from([None, Some("file:///home/u/My%20Certs/me.key")]),
      ..Calls::default()
    }));
    let _portal = connect(|builder| {
      builder
        .serve_at("/org/freedesktop/portal/desktop", Chooser(calls.clone()))
        .name("org.freedesktop.portal.Desktop")
    });
    let titles = || calls.lock().unwrap_or_else(PoisonError::into_inner).titles.clone();

    let mut h = open(None, Some("editor-auth-cert-file"), cx);
    h.click("button-editor-browse-cert");
    settle(&mut h.vcx, "the chooser opened", |_| titles().len() == 1);
    h.click("button-editor-browse-key");
    let store = h.store();
    settle(&mut h.vcx, "the chosen key in the form", |cx| {
      store.read_with(cx, |store, _| {
        store.ui.editor.draft.as_ref().map(|d| d.key_file.clone()) == Some("/home/u/My Certs/me.key".into())
      })
    });
    draw(&mut h.vcx);
    with_locale(Locale::En, || {
      assert_eq!(
        titles(),
        [i18n::manager_browse_cert_title(), i18n::manager_browse_key_title()]
      )
    });
    assert_eq!(h.shown(Text::KeyFile), "/home/u/My Certs/me.key");
    assert_eq!(
      (h.shown(Text::CertFile), h.draft().cert_file),
      (
        "/home/user/certs/me.pem".to_owned(),
        "/home/user/certs/me.pem".to_owned()
      ),
      "the cancel answered first and kept the text"
    );
  }
}

#[test]
fn browse_titles_name_the_file() {
  with_locale(Locale::En, || {
    assert_eq!(actions::browse_title(Text::CertFile), "Certificate file");
    assert_eq!(actions::browse_title(Text::KeyFile), "Private key file");
  });
}

#[test]
fn every_fixture_of_the_cases_exists() {
  let cases = include_str!("../../../tests/golden/cases/editor.toml");
  for line in cases.lines() {
    if let Some(name) = line.strip_prefix("ui = \"").and_then(|l| l.strip_suffix('"')) {
      assert!(editor_fixtures::ui(name).is_some(), "{name}");
    }
  }
  assert!(editor_fixtures::ui("default").is_none());
}
