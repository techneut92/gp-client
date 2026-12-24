//! The editor states of the capture cases (`tests/golden/cases/editor.toml`), named as the cases use
//! them. Each is a loaded opening, so the window asks core for nothing. The identities are those of
//! the re-shoot's fixture vault (reshoot.toml); the run had no PKCS#11 module and no reader. Only the
//! capture binary and the editor's tests compile it, as `crate::editor_fixtures`.

use std::time::Instant;

use gp_client_core::CertInfo;
use gp_client_core::identity::{AuthMethod, EngineSetting, GatewayModeSetting, Identity, RekeySetting, StoredGateway};
use gp_client_core::protocol::FailureKind;
use gp_client_core::vault::VaultError;
use gpui_kit::point;

use crate::store::{EditorState, UiState};
use crate::theme::px;
use crate::views::editor::form;
use crate::views::editor::session::{Hint, Log, Session, Tab};

const PORTAL: &str = "vpn.example.com";
const MODULE: &str = "/usr/lib64/pkcs11/opensc-pkcs11.so";
/// The backend's allowed scripts as `VpncScripts()` lists them.
const SCRIPTS: [&str; 2] = ["/etc/vpnc/vpnc-script", "/usr/libexec/vpnc-scripts/vpnc-script"];
/// Past the end of any pane: the draw clamps it to the end.
const END: f32 = -10_000.;

fn session(tab: Tab) -> Session {
  Session {
    id: Session::opening(),
    tab,
    certs: Some(Vec::new()),
    scripts: Some(SCRIPTS.map(str::to_owned).to_vec()),
    ..Session::default()
  }
}

fn stored(name: &str, method: AuthMethod) -> Identity {
  let mut identity = Identity {
    name: name.to_owned(),
    portal: PORTAL.to_owned(),
    ..Identity::default()
  };
  identity.set_auth_method(method);
  form::loaded(identity, &[])
}

fn card(name: &str, ask_cert: bool, ask_pin: bool) -> Identity {
  let mut identity = Identity {
    name: name.to_owned(),
    portal: PORTAL.to_owned(),
    module_path: MODULE.to_owned(),
    cert_id: "03".to_owned(),
    cert_manufacturer: if cfg!(windows) { "" } else { "piv_II" }.to_owned(),
    pin: if ask_pin { "".into() } else { "S3cr3t-PIN-4711".into() },
    ask_cert,
    ask_pin,
    ..Identity::default()
  };
  identity.set_auth_method(AuthMethod::SmartCard);
  form::loaded(identity, &[])
}

/// The identities of the fixture vault in its order.
fn vault(name: &str) -> Option<Identity> {
  Some(match name {
    "auto" => stored("Auto detect", AuthMethod::Auto),
    "card" => card("Card stored", false, false),
    "card-ask-both" => card("Card ask both", true, true),
    "cert-file" => Identity {
      cert_file: "/home/user/certs/me.pem".to_owned(),
      key_file: "/home/user/certs/me.key".to_owned(),
      key_password: "hunter2-pw".into(),
      ..stored("Cert file", AuthMethod::CertFile)
    },
    "saml" => Identity {
      auth_view: form::BROWSER.to_owned(),
      dns_domains: vec!["corp.example.com".to_owned(), "example.internal".to_owned()],
      ..stored("SAML browser", AuthMethod::Saml)
    },
    "password" => Identity {
      username: "jdoe".to_owned(),
      password: "Pa55word".into(),
      mtu: 9216,
      reconnect_timeout: 100_000,
      ..stored("Password", AuthMethod::Password)
    },
    _ => return None,
  })
}

/// The certificates a reader with a PIV card shows: authentication valid, signature expired.
fn certs() -> Vec<CertInfo> {
  if cfg!(windows) {
    let cert = |id: &str, issuer: &str, expiry: &str| CertInfo {
      id: id.to_owned(),
      name: "Jane Doe".to_owned(),
      issuer: issuer.to_owned(),
      expiry: expiry.to_owned(),
      ..CertInfo::default()
    };
    return vec![
      // As long as those of a real authority, whose number shows where two are alike.
      CertInfo {
        serial: "1f00005f029a3c61d27be48f05000000005f02".to_owned(),
        ..cert("01", "Example Organization Issuing CA 02", "2099-06-30")
      },
      cert("03", "Example Old CA", "2020-01-31"),
    ];
  }
  let cert = |id: &str, slot: &str, expiry: &str| CertInfo {
    manufacturer: "piv_II".to_owned(),
    id: id.to_owned(),
    label: format!("Certificate for {slot}"),
    subject: "CN=Jane Doe,O=Example".to_owned(),
    token: "Jane Doe".to_owned(),
    model: "YubiKey 5".to_owned(),
    slot: slot.to_owned(),
    expiry: expiry.to_owned(),
    ..CertInfo::default()
  };
  vec![
    cert("01", "PIV Authentication", "2099-06-30"),
    cert("03", "Digital Signature", "2020-01-31"),
  ]
}

fn editing(identity: Identity, tab: Tab) -> EditorState {
  EditorState {
    identity: Some(identity.name.clone()),
    draft: Some(identity),
    session: session(tab),
    ..EditorState::default()
  }
}

fn new(tab: Tab) -> EditorState {
  EditorState {
    draft: Some(form::blank(None)),
    session: Session {
      hint: Hint::Detect,
      ..session(tab)
    },
    ..EditorState::default()
  }
}

fn draft(editor: &mut EditorState) -> &mut Identity {
  editor.draft.get_or_insert_with(Identity::default)
}

fn editor(name: &str) -> Option<EditorState> {
  let tab = |suffix: &str| match suffix {
    "auth" => Tab::Auth,
    "connection" => Tab::Connection,
    _ => Tab::Details,
  };
  let mut editor = match name {
    "editor-new" | "editor-new-auth" | "editor-new-connection" => new(tab(name.rsplit('-').next().unwrap_or_default())),
    "editor-new-name" => {
      let mut editor = new(Tab::Details);
      draft(&mut editor).name = "Acme Corp".to_owned();
      editor
    }
    "editor-new-save-empty" => {
      let mut editor = new(Tab::Details);
      editor.session.log = Some(Log::NeedName);
      editor
    }
    "editor-new-password" => {
      let mut editor = new(Tab::Auth);
      draft(&mut editor).set_auth_method(AuthMethod::Password);
      editor.session.hint = Hint::None;
      editor
    }
    "editor-new-detect-saml" | "editor-new-detect-saml-browser" | "editor-new-detect-saml-auth" => {
      let mut editor = new(if name == "editor-new-detect-saml" {
        Tab::Details
      } else {
        Tab::Auth
      });
      let draft = draft(&mut editor);
      draft.portal = PORTAL.to_owned();
      draft.set_auth_method(AuthMethod::Saml);
      editor.session.hint = Hint::Saml {
        browser: name.ends_with("browser"),
      };
      editor
    }
    "editor-new-connection-end" => {
      let mut editor = new(Tab::Connection);
      editor.session.scroll = Some(point(px(0.), px(END)));
      editor
    }
    "editor-new-dns" => {
      let mut editor = new(Tab::Connection);
      draft(&mut editor).dns_domains = vec!["corp.example.com".to_owned(), "lab.local".to_owned()];
      editor.session.dns_entry = "bad..x".to_owned();
      editor.session.dns_rejected = vec!["bad..x".to_owned()];
      editor.session.scroll = Some(point(px(0.), px(END)));
      editor
    }
    "editor-auth-auto" => editing(vault("auto")?, Tab::Auth),
    "editor-auth-portal-empty" => {
      let mut editor = new(Tab::Auth);
      editor.session.hint = Hint::PortalEmpty;
      editor
    }
    "editor-auth-detecting" => {
      let mut editor = editing(vault("auto")?, Tab::Auth);
      editor.session.hint = Hint::Detecting;
      editor.session.probing = true;
      editor
    }
    "editor-auth-probe-failed" => {
      let mut editor = editing(vault("auto")?, Tab::Auth);
      editor.session.hint = Hint::Failed(FailureKind::Network);
      editor
    }
    "editor-auth-cert-required" => {
      let mut editor = new(Tab::Auth);
      let draft = draft(&mut editor);
      draft.portal = PORTAL.to_owned();
      draft.set_auth_method(AuthMethod::SmartCard);
      draft.ask_cert = false;
      draft.module_path = MODULE.to_owned();
      editor.session.modules = vec![MODULE.to_owned()];
      editor.session.hint = Hint::CertRequired;
      editor.session.scanned = MODULE.to_owned();
      editor.session.scanning = true;
      editor.session.certs = None;
      editor
    }
    "editor-auth-card" | "editor-auth-card-end" | "editor-auth-card-expired" | "editor-auth-card-missing" => {
      let mut identity = vault("card")?;
      match name {
        "editor-auth-card" | "editor-auth-card-end" => identity.cert_id = "01".to_owned(),
        "editor-auth-card-missing" => identity.cert_id = "05".to_owned(),
        _ => {}
      }
      let mut editor = editing(identity, Tab::Auth);
      editor.session.modules = vec![MODULE.to_owned()];
      editor.session.scanned = MODULE.to_owned();
      editor.session.certs = Some(certs());
      if name.ends_with("end") {
        editor.session.scroll = Some(point(px(0.), px(END)));
      }
      editor
    }
    "editor-auth-card-ask-both" => {
      let mut editor = editing(vault("card-ask-both")?, Tab::Auth);
      editor.session.modules = vec![MODULE.to_owned()];
      editor
    }
    "editor-auth-cert-file" => editing(vault("cert-file")?, Tab::Auth),
    "editor-auth-saml" => {
      let mut identity = vault("saml")?;
      identity.sso_origins = vec!["https://login.example.com".to_owned()];
      editing(identity, Tab::Auth)
    }
    "editor-auth-password" => {
      let mut editor = editing(vault("password")?, Tab::Auth);
      editor.session.hint = Hint::Password {
        username: "Username".to_owned(),
        password: "Password".to_owned(),
      };
      editor
    }
    "editor-auth-gateway" => {
      let mut identity = vault("saml")?;
      identity.as_gateway = true;
      editing(identity, Tab::Auth)
    }
    "editor-connection" => {
      let mut identity = vault("saml")?;
      identity.gateway_fixed = Some(StoredGateway {
        name: "Amsterdam".to_owned(),
        address: "ams.vpn.example.com".to_owned(),
      });
      identity.set_gateway_mode(GatewayModeSetting::Fixed);
      editing(identity, Tab::Connection)
    }
    "editor-connection-invalid" => {
      let mut identity = vault("password")?;
      identity.vpnc_script = "/home/user/bin/vpnc-script".to_owned();
      let mut editor = editing(identity, Tab::Connection);
      editor.session.scroll = Some(point(px(0.), px(-300.)));
      editor
    }
    "editor-engine" => editing(vault("saml")?, Tab::Connection),
    "editor-engine-minutes" | "editor-engine-invalid" => {
      let mut identity = vault("saml")?;
      identity.tunnel_engine = EngineSetting::Native.as_str().to_owned();
      identity.rekey_policy = RekeySetting::Minutes.as_str().to_owned();
      identity.rekey_minutes = if name.ends_with("invalid") { 1441 } else { 90 };
      editing(identity, Tab::Connection)
    }
    "editor-engine-openconnect" => {
      let mut identity = vault("saml")?;
      identity.tunnel_engine = EngineSetting::Openconnect.as_str().to_owned();
      editing(identity, Tab::Connection)
    }
    "editor-proxy" => editing(vault("saml")?, Tab::Connection),
    "editor-proxy-login" => {
      let mut identity = vault("saml")?;
      identity.proxy = "http://proxy.example.com:3128".into();
      identity.proxy_username = "jdoe".into();
      identity.proxy_password = "hunter2-pw".into();
      editing(identity, Tab::Connection)
    }
    "editor-proxy-refused" => {
      let mut identity = vault("saml")?;
      identity.proxy = "http://jdoe@proxy.example.com:3128".into();
      editing(identity, Tab::Connection)
    }
    "editor-proxy-openconnect" => {
      let mut identity = vault("saml")?;
      identity.tunnel_engine = EngineSetting::Openconnect.as_str().to_owned();
      identity.proxy = "http://proxy.example.com:3128".into();
      editing(identity, Tab::Connection)
    }
    "editor-duplicate-name" => {
      let mut editor = editing(vault("auto")?, Tab::Details);
      draft(&mut editor).name = "Password".to_owned();
      editor.dirty = true;
      editor.session.duplicate_name = true;
      editor
    }
    "editor-unsaved" => {
      let mut editor = editing(vault("auto")?, Tab::Details);
      draft(&mut editor).name = "Auto detect EU".to_owned();
      editor.dirty = true;
      editor.pending = Some((Some("Password".to_owned()), Instant::now()));
      editor
    }
    "editor-vault-error" => {
      let mut editor = editing(vault("auto")?, Tab::Details);
      editor.session.log = Some(Log::Vault(VaultError::Locked));
      editor
    }
    "editor-saving" => {
      let mut editor = editing(vault("auto")?, Tab::Details);
      editor.session.busy = true;
      editor
    }
    "editor-saml-auth" => editing(vault("saml")?, Tab::Auth),
    _ => editing(vault(name.strip_prefix("editor-")?)?, Tab::Details),
  };
  if editor.session.hint == Hint::None && draft(&mut editor).auth_method() == AuthMethod::Auto {
    editor.session.hint = Hint::Detect;
  }
  Some(editor)
}

/// The UiState of the capture fixture `name`, when it is an editor one.
pub(crate) fn ui(name: &str) -> Option<UiState> {
  Some(UiState {
    editor: editor(name)?,
    ..UiState::default()
  })
}
