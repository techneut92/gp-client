//! The editor's rules without a window: the new and loaded forms, what Save stores (ui-manager 10,
//! M5), the header texts, the numeric, script and DNS checks (G10, 1.18, ui-manager 9.1) and the
//! certificate lines.

use gp_client_core::CertInfo;
use gp_client_core::identity::{AuthMethod, Identity, NumericField};
use gp_client_core::protocol::{Secret, features};
use gp_client_core::session::snapshot::AppSnapshot;
use gp_sso::proxy::ProxyError;
use gpui_kit::SharedString;

use crate::i18n;
use crate::views::unix_now_ms;

pub(crate) const DEFAULT_OS: &str = "Windows";
pub(crate) const OSES: [&str; 3] = ["Linux", "Windows", "Mac"];
/// What 1.6.1 showed for an empty User-Agent; empty still means this default at connect (M14).
pub(crate) const DEFAULT_USER_AGENT: &str = "PAN GlobalProtect";
pub(crate) const WEBVIEW: &str = "webview";
pub(crate) const BROWSER: &str = "browser";
const NEW_RECONNECT_SECS: u32 = 30;
/// The longest number the numeric fields take: every such number fits a `u32`.
pub(crate) const MAX_DIGITS: usize = 9;
const SOON_DAYS: i64 = 30;

/// A new identity: auto-detect, certificate and PIN asked at connect, the module found first (M11).
pub(crate) fn blank(module: Option<&str>) -> Identity {
  Identity {
    auth_method: AuthMethod::Auto.code(),
    module_path: module.unwrap_or_default().to_owned(),
    ask_cert: true,
    ask_pin: true,
    auth_view: WEBVIEW.to_owned(),
    os: DEFAULT_OS.to_owned(),
    user_agent: DEFAULT_USER_AGENT.to_owned(),
    reconnect_timeout: NEW_RECONNECT_SECS,
    ..Identity::default()
  }
}

/// A stored identity as the form shows it: 1.6.1's defaults for empty values, and Store PIN off
/// without a stored PIN.
pub(crate) fn loaded(mut identity: Identity, modules: &[String]) -> Identity {
  if identity.os.is_empty() {
    identity.os = DEFAULT_OS.to_owned();
  }
  if identity.user_agent.is_empty() {
    identity.user_agent = DEFAULT_USER_AGENT.to_owned();
  }
  if identity.auth_view.is_empty() {
    identity.auth_view = WEBVIEW.to_owned();
  }
  if identity.pin.expose().is_empty() {
    identity.ask_pin = true;
  }
  if identity.module_path.is_empty()
    && let Some(first) = modules.first()
  {
    identity.module_path = first.clone();
  }
  identity
}

pub(crate) fn store_cert(draft: &Identity) -> bool {
  !draft.ask_cert
}

pub(crate) fn store_pin(draft: &Identity) -> bool {
  !draft.ask_pin
}

/// What Save stores, or `None` without a name or portal. Only the chosen method's credentials stay
/// (M5); the PIN only with a stored certificate and Store PIN on.
pub(crate) fn for_save(draft: &Identity) -> Option<Identity> {
  let mut identity = draft.clone();
  identity.portal = draft.portal.trim().to_owned();
  identity.name = match draft.name.trim() {
    "" => identity.portal.clone(),
    name => name.to_owned(),
  };
  if identity.name.is_empty() {
    return None;
  }
  let method = draft.auth_method();
  let card = method == AuthMethod::SmartCard;
  let cert = card && store_cert(draft);
  let pin = cert && store_pin(draft);
  identity.ask_cert = card && !cert;
  identity.ask_pin = card && !pin;
  if !cert {
    identity.cert_id.clear();
    identity.cert_manufacturer.clear();
  }
  if !pin {
    identity.pin = Secret::default();
  }
  if method != AuthMethod::CertFile {
    identity.cert_file.clear();
    identity.key_file.clear();
    identity.key_password = Secret::default();
  }
  if method != AuthMethod::Password {
    identity.username.clear();
    identity.password = Secret::default();
  }
  identity.remember_sign_in = draft.remember_sign_in && !draft.as_gateway;
  identity.proxy = Secret::new(draft.proxy.expose().trim());
  if !draft.has_proxy() {
    identity.proxy_username = Secret::default();
    identity.proxy_password = Secret::default();
  }
  Some(identity)
}

/// The header avatar: the first letter of the name, else of the portal, else `+`.
pub(crate) fn avatar(draft: &Identity) -> String {
  [draft.name.trim(), draft.portal.trim()]
    .into_iter()
    .find_map(|text| text.chars().next())
    .map_or_else(|| "+".to_owned(), |c| c.to_uppercase().collect())
}

/// The header title: the name, else the portal (M16), else "New identity".
pub(crate) fn title(draft: &Identity, editing: bool) -> SharedString {
  match [draft.name.trim(), draft.portal.trim()]
    .into_iter()
    .find(|t| !t.is_empty())
  {
    Some(text) => text.to_owned().into(),
    None if editing => i18n::manager_new_identity().into(),
    None => i18n::editor_new_title().into(),
  }
}

/// Whether a numeric field takes `text`: digits only, at most [`MAX_DIGITS`] (G10).
pub(crate) fn digits(text: &str) -> bool {
  text.len() <= MAX_DIGITS && text.bytes().all(|b| b.is_ascii_digit())
}

/// A numeric field's value; empty is 0, the default.
pub(crate) fn number(text: &str) -> u32 {
  text.parse().unwrap_or(0)
}

/// Whether the backend takes an engine and a rekey policy, so the form shows them.
pub(crate) fn takes_engine(app: &AppSnapshot) -> bool {
  lists(app, features::TUNNEL_ENGINE)
}

/// Whether the backend takes a proxy.
pub(crate) fn takes_proxy(app: &AppSnapshot) -> bool {
  lists(app, features::PROXY)
}

fn lists(app: &AppSnapshot, feature: &str) -> bool {
  let backend = app.system.backend.as_ref();
  backend.is_some_and(|backend| backend.has(feature))
}

/// Why the proxy of the form cannot be used, by the value the error is about; at most one.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ProxyErrors {
  pub address: Option<&'static str>,
  pub login: Option<&'static str>,
}

/// None without a proxy. That openconnect cannot use one goes first, and counts with `engine`, as the form
/// shows the choice only when [`takes_engine`] says so.
pub(crate) fn proxy_errors(draft: &Identity, engine: bool) -> ProxyErrors {
  let mut errors = ProxyErrors::default();
  if engine && draft.engine_refuses_proxy() {
    errors.address = Some(i18n::manager_err_proxy_engine());
  } else if let Err(error) = draft.proxy_options() {
    let about = match error {
      ProxyError::Address | ProxyError::LoginInAddress => &mut errors.address,
      ProxyError::NoUsername | ProxyError::Login(_) => &mut errors.login,
    };
    *about = Some(i18n::proxy_error(error));
  }
  errors
}

/// The values a numeric field takes (G10).
pub(crate) fn numeric_rule(field: NumericField) -> String {
  match field {
    NumericField::Mtu => i18n::manager_err_mtu().to_owned(),
    NumericField::ReconnectTimeout | NumericField::ForceDpd | NumericField::RekeyMinutes => {
      let (min, max) = field.range();
      i18n::manager_err_range(i18n::ManagerErrRange { min, max })
    }
  }
}

/// The error for a value outside its range, with the field's label (G10).
pub(crate) fn numeric_error(field: NumericField, value: u32) -> Option<String> {
  if field.accepts(value) {
    return None;
  }
  let message = numeric_rule(field);
  let label = match field {
    NumericField::Mtu => i18n::settings_lbl_mtu(),
    NumericField::ReconnectTimeout => i18n::settings_lbl_reconnect(),
    NumericField::ForceDpd => i18n::settings_lbl_force_dpd(),
    NumericField::RekeyMinutes => i18n::settings_lbl_rekey_minutes(),
  };
  Some(format!("{label}: {message}"))
}

/// The errors of the numbers out of range; the rekey minutes count with `engine`, as the form shows them
/// only when [`takes_engine`] says so.
pub(crate) fn numeric_errors(draft: &Identity, engine: bool) -> Vec<String> {
  draft
    .numeric_errors()
    .into_iter()
    .filter(|field| engine || *field != NumericField::RekeyMinutes)
    .filter_map(|field| numeric_error(field, field.value(draft)))
    .collect()
}

/// The error under the VPNC script field when the backend does not list the script (1.18); none
/// while the list is unknown.
pub(crate) fn script_error(script: &str, allowed: Option<&[String]>) -> Option<String> {
  let allowed = allowed?;
  (!script.is_empty() && !allowed.iter().any(|a| a == script))
    .then(|| i18n::manager_err_script_not_allowed(script_dirs(allowed)))
}

/// The directories of the allowed scripts, in order and once each.
pub(crate) fn script_dirs(allowed: &[String]) -> String {
  let mut dirs: Vec<&str> = Vec::new();
  for script in allowed {
    let dir = script
      .rsplit_once('/')
      .map_or("/", |(dir, _)| if dir.is_empty() { "/" } else { dir });
    if !dirs.contains(&dir) {
      dirs.push(dir);
    }
  }
  dirs.join(", ")
}

/// Whether Save may run: every number the form shows in range, the proxy usable and the script allowed.
pub(crate) fn valid(draft: &Identity, scripts: Option<&[String]>, engine: bool) -> bool {
  invalid(draft, scripts, engine).is_none()
}

/// The footer's line while Save is disabled: the first number out of range, else the proxy, else the script.
/// `engine` as in [`numeric_errors`] and [`proxy_errors`].
pub(crate) fn invalid(draft: &Identity, scripts: Option<&[String]>, engine: bool) -> Option<String> {
  let proxy = || {
    let ProxyErrors { address, login } = proxy_errors(draft, engine);
    address
      .or(login)
      .map(|error| format!("{}: {error}", i18n::settings_lbl_proxy()))
  };
  let script =
    || script_error(draft.script(), scripts).map(|error| format!("{}: {error}", i18n::settings_lbl_vpnc_script()));
  numeric_errors(draft, engine)
    .into_iter()
    .next()
    .or_else(proxy)
    .or_else(script)
}

/// A domain as gpservice accepts it: dot-separated labels of `a-z`, `0-9`, `_` and `-`, none empty
/// and none starting or ending with `-`.
pub(crate) fn valid_domain(domain: &str) -> bool {
  domain.split('.').all(|label| {
    !label.is_empty()
      && !label.starts_with('-')
      && !label.ends_with('-')
      && label
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
  })
}

/// Adds the domains of `entry` to `domains` in order, once each, and returns the tokens that are no
/// domain (ui-manager 9.1).
pub(crate) fn add_domains(entry: &str, domains: &mut Vec<String>) -> Vec<String> {
  let mut rejected = Vec::new();
  for token in entry.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
    let domain = token.trim().to_lowercase();
    let domain = domain.trim_matches('.');
    if domain.is_empty() {
      continue;
    }
    if !valid_domain(domain) {
      rejected.push(domain.to_owned());
    } else if !domains.iter().any(|d| d == domain) {
      domains.push(domain.to_owned());
    }
  }
  rejected
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Expiry {
  Unknown,
  Valid,
  /// Within 30 days.
  Soon,
  Expired,
}

/// Days since 1970-01-01 of a proleptic Gregorian date.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
  let year = if month <= 2 { year - 1 } else { year };
  let era = year.div_euclid(400);
  let yoe = year - era * 400;
  let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
  let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  era * 146_097 + doe - 719_468
}

fn parse_date(date: &str) -> Option<i64> {
  let mut parts = date.splitn(3, '-').map(str::parse::<i64>);
  let (year, month, day) = (parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?);
  ((1..=12).contains(&month) && (1..=31).contains(&day)).then(|| days_from_civil(year, month, day))
}

pub(crate) fn today() -> i64 {
  i64::try_from(unix_now_ms() / 86_400_000).unwrap_or(0)
}

/// A `YYYY-MM-DD` expiry against `today` in days since the epoch (M15: expired is its own state).
pub(crate) fn expiry(date: &str, today: i64) -> Expiry {
  match parse_date(date) {
    None => Expiry::Unknown,
    Some(day) if day < today => Expiry::Expired,
    Some(day) if day - today < SOON_DAYS => Expiry::Soon,
    Some(_) => Expiry::Valid,
  }
}

fn joined(parts: &[&str]) -> String {
  parts
    .iter()
    .filter(|part| !part.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join(" \u{b7} ")
}

/// A certificate's menu label: the common name, then the device and its PIV slot when they are known.
pub(crate) fn cert_label(cert: &CertInfo) -> String {
  if cert.from_windows() {
    return cert.cn().to_owned();
  }
  let device = [cert.model.as_str(), cert.slot_code()]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
  joined(&[cert.cn(), &device])
}

/// What tells a certificate from another one of its holder: the slot's purpose, on Windows the end of its serial number
/// where two are alike. Those that an authority gives out together begin the same.
pub(crate) fn cert_origin(cert: &CertInfo) -> String {
  if !cert.from_windows() {
    return cert.slot.clone();
  }
  let from = cert.serial.len().saturating_sub(8);
  match cert.serial.get(from..) {
    Some(end) if !end.is_empty() => i18n::manager_cert_serial(end),
    _ => String::new(),
  }
}

/// Who issued a certificate that Windows listed.
pub(crate) fn cert_issuer(cert: &CertInfo) -> Option<String> {
  (cert.from_windows() && !cert.issuer.is_empty()).then(|| i18n::manager_issued_by(&cert.issuer))
}

/// A certificate's sub-line: its origin and the expiry when known. The issuer comes last, where a narrow line ends.
pub(crate) fn cert_sub(cert: &CertInfo) -> String {
  let expires = if cert.expiry.is_empty() {
    String::new()
  } else {
    i18n::manager_expires(&cert.expiry)
  };
  joined(&[&cert_origin(cert), &expires, &cert_issuer(cert).unwrap_or_default()])
}

/// The chosen certificate. A module of Linux says nothing about one that Windows listed.
pub(crate) fn choose_cert(draft: &mut Identity, cert: &CertInfo) {
  draft.cert_id = cert.id.clone();
  draft.cert_manufacturer = cert.manufacturer.clone();
  if cert.from_windows() {
    draft.module_path.clear();
  }
}

/// The stored certificate when the scan does not list it (M1): its token and id, on Windows what to do.
pub(crate) fn missing_cert_sub(draft: &Identity) -> String {
  if cfg!(windows) {
    return i18n::manager_cert_missing_windows().to_owned();
  }
  joined(&[&draft.cert_manufacturer, &draft.cert_id])
}

/// Whether "Forget sign-in" has something to forget.
pub(crate) fn sign_in_saved(draft: &Identity) -> bool {
  draft.saved_sign_in.is_some() || !draft.sso_origins.is_empty()
}

#[cfg(test)]
mod tests {
  use gp_client_core::identity::{EngineSetting, RekeySetting, StoredSignIn};
  use gp_client_core::system::BackendInfo;

  use super::*;
  use crate::i18n::{Locale, with_locale};

  fn card(store_cert: bool, store_pin: bool) -> Identity {
    Identity {
      name: "  Acme ".into(),
      portal: " vpn.acme.example ".into(),
      auth_method: 0,
      module_path: "/usr/lib64/opensc-pkcs11.so".into(),
      username: "jane".into(),
      password: "secret".into(),
      pin: "123456".into(),
      cert_id: "03".into(),
      cert_manufacturer: "piv_II".into(),
      ask_cert: !store_cert,
      ask_pin: !store_pin,
      cert_file: "/home/jane/cert.pem".into(),
      key_file: "/home/jane/key.pem".into(),
      key_password: "pass".into(),
      ..blank(None)
    }
  }

  #[test]
  fn a_new_identity_has_the_1_6_1_defaults() {
    let draft = blank(Some("/usr/lib64/opensc-pkcs11.so"));
    assert_eq!(draft.auth_method(), AuthMethod::Auto);
    assert_eq!(draft.os, "Windows");
    assert_eq!(draft.user_agent, "PAN GlobalProtect");
    assert_eq!((draft.mtu, draft.reconnect_timeout, draft.force_dpd), (0, 30, 0));
    assert_eq!(draft.auth_view, "webview");
    assert!(!store_cert(&draft) && !store_pin(&draft));
    assert!(!draft.as_gateway && !draft.disable_ipv6 && !draft.no_dtls && !draft.hip);
    assert_eq!(draft.module_path, "/usr/lib64/opensc-pkcs11.so");
    assert_eq!(blank(None).module_path, "");
  }

  #[test]
  fn loading_fills_1_6_1_defaults_and_turns_store_pin_off_without_a_pin() {
    let stored = Identity {
      name: "Old".into(),
      auth_method: 0,
      ask_pin: false,
      ..Identity::default()
    };
    let modules = vec!["/a.so".to_owned(), "/b.so".to_owned()];
    let form = loaded(stored, &modules);
    assert_eq!(form.os, "Windows");
    assert_eq!(form.user_agent, "PAN GlobalProtect");
    assert_eq!(form.auth_view, "webview");
    assert!(!store_pin(&form));
    assert_eq!(form.module_path, "/a.so");
    let kept = loaded(
      Identity {
        module_path: "/gone.so".into(),
        user_agent: "Custom".into(),
        pin: "1234".into(),
        ..Identity::default()
      },
      &modules,
    );
    assert_eq!(kept.module_path, "/gone.so");
    assert_eq!(kept.user_agent, "Custom");
    assert!(store_pin(&kept));
  }

  #[test]
  fn save_needs_a_name_or_portal_and_trims_both() {
    assert_eq!(for_save(&blank(None)), None);
    let named = for_save(&Identity {
      portal: "  vpn.example.com ".into(),
      ..blank(None)
    })
    .expect("the portal names it");
    assert_eq!(
      (named.name.as_str(), named.portal.as_str()),
      ("vpn.example.com", "vpn.example.com")
    );
    let saved = for_save(&card(true, true)).expect("named");
    assert_eq!(saved.name, "Acme");
  }

  #[test]
  fn a_smart_card_keeps_the_certificate_and_pin_only_as_the_switches_say() {
    let both = for_save(&card(true, true)).expect("named");
    assert_eq!((both.ask_cert, both.ask_pin), (false, false));
    assert_eq!((both.cert_id.as_str(), both.pin.expose()), ("03", "123456"));

    let cert_only = for_save(&card(true, false)).expect("named");
    assert_eq!((cert_only.ask_cert, cert_only.ask_pin), (false, true));
    assert_eq!((cert_only.cert_id.as_str(), cert_only.pin.expose()), ("03", ""));

    let neither = for_save(&card(false, true)).expect("named");
    assert_eq!((neither.ask_cert, neither.ask_pin), (true, true));
    assert_eq!((neither.cert_id.as_str(), neither.cert_manufacturer.as_str()), ("", ""));
    assert_eq!(neither.pin.expose(), "");
  }

  #[test]
  fn only_the_chosen_methods_credentials_are_saved() {
    let saved = for_save(&card(true, true)).expect("named");
    assert_eq!((saved.username.as_str(), saved.password.expose()), ("", ""));
    assert_eq!((saved.cert_file.as_str(), saved.key_password.expose()), ("", ""));
    assert_eq!(saved.module_path, "/usr/lib64/opensc-pkcs11.so");

    let mut draft = card(true, true);
    draft.set_auth_method(AuthMethod::Password);
    let password = for_save(&draft).expect("named");
    assert_eq!(
      (password.username.as_str(), password.password.expose()),
      ("jane", "secret")
    );
    assert_eq!((password.cert_id.as_str(), password.pin.expose()), ("", ""));
    assert!(!password.ask_cert && !password.ask_pin);
    assert_eq!(password.cert_file, "");

    draft.set_auth_method(AuthMethod::CertFile);
    let file = for_save(&draft).expect("named");
    assert_eq!(
      (
        file.cert_file.as_str(),
        file.key_file.as_str(),
        file.key_password.expose()
      ),
      ("/home/jane/cert.pem", "/home/jane/key.pem", "pass")
    );
    assert_eq!(file.username, "");

    for method in [AuthMethod::Saml, AuthMethod::Auto] {
      draft.set_auth_method(method);
      let none = for_save(&draft).expect("named");
      assert_eq!(
        (none.username.as_str(), none.cert_file.as_str(), none.pin.expose()),
        ("", "", "")
      );
    }
  }

  #[test]
  fn remember_sign_in_is_off_for_a_gateway() {
    let draft = Identity {
      name: "a".into(),
      remember_sign_in: true,
      ..blank(None)
    };
    assert!(for_save(&draft).expect("named").remember_sign_in);
    let gateway = Identity {
      as_gateway: true,
      ..draft
    };
    assert!(!for_save(&gateway).expect("named").remember_sign_in);
  }

  #[test]
  fn the_header_follows_the_name_then_the_portal() {
    with_locale(Locale::En, || {
      let mut draft = blank(None);
      assert_eq!(
        (avatar(&draft).as_str(), title(&draft, false).as_ref()),
        ("+", "New identity")
      );
      draft.portal = " vpn.example.com".into();
      assert_eq!(
        (avatar(&draft).as_str(), title(&draft, false).as_ref()),
        ("V", "vpn.example.com")
      );
      draft.name = "acme".into();
      assert_eq!((avatar(&draft).as_str(), title(&draft, true).as_ref()), ("A", "acme"));
    });
  }

  #[test]
  fn numbers_are_digits_and_flagged_outside_their_ranges() {
    assert!(digits("") && digits("576") && digits("123456789"));
    assert!(!digits("-5") && !digits("1.5") && !digits("1234567890") && !digits("12a"));
    assert_eq!((number(""), number("0030")), (0, 30));
    with_locale(Locale::En, || {
      let mtu = |v| numeric_error(NumericField::Mtu, v);
      assert_eq!(mtu(0), None);
      assert_eq!(mtu(575).as_deref(), Some("MTU: Use 0 or a number from 576 to 9000"));
      assert_eq!(mtu(576), None);
      assert_eq!(mtu(9000), None);
      assert!(mtu(9001).is_some());
      let reconnect = |v| numeric_error(NumericField::ReconnectTimeout, v);
      assert_eq!(reconnect(86_400), None);
      assert_eq!(
        reconnect(86_401).as_deref(),
        Some("Reconnect (s): Use a number from 0 to 86400")
      );
      assert_eq!(numeric_error(NumericField::ForceDpd, 3600), None);
      assert!(numeric_error(NumericField::ForceDpd, 3601).is_some());
      let stored = Identity {
        mtu: 9216,
        ..blank(None)
      };
      assert_eq!(numeric_errors(&stored, false).len(), 1);
      assert!(!valid(&stored, None, false));
    });
  }

  #[test]
  fn rekey_minutes_are_checked_only_where_the_form_shows_them() {
    let mut draft = blank(None);
    draft.rekey_policy = RekeySetting::Minutes.as_str().into();
    assert!(valid(&draft, None, true), "60 at first");
    for (minutes, ok) in [(0, false), (1, true), (1440, true), (1441, false)] {
      draft.rekey_minutes = minutes;
      assert_eq!(valid(&draft, None, true), ok, "{minutes}");
      assert!(valid(&draft, None, false), "a backend without the option: {minutes}");
    }
    for (locale, text) in [
      (Locale::En, "Rekey (min): Use a number from 1 to 1440"),
      (Locale::Nl, "Vernieuwen (min): Gebruik een getal van 1 tot en met 1440"),
      (Locale::Fy, "Fernije (min): Brûk in getal fan 1 oant en mei 1440"),
    ] {
      with_locale(locale, || {
        assert_eq!(invalid(&draft, None, true).as_deref(), Some(text));
      });
    }
    draft.tunnel_engine = EngineSetting::Openconnect.as_str().into();
    assert_eq!(
      invalid(&draft, None, true).is_some(),
      cfg!(windows),
      "openconnect has no minutes field, and Windows has no openconnect"
    );
  }

  #[test]
  fn the_engine_shows_only_when_the_backend_lists_it() {
    let mut app = AppSnapshot::default();
    assert!(!takes_engine(&app));
    let mut backend = |features: &[&str]| {
      app.system.backend = Some(BackendInfo {
        version: "1.8.0 (abc)".into(),
        protocol: (5, 6),
        features: features.iter().map(|&name| name.to_owned()).collect(),
      });
      takes_engine(&app)
    };
    assert!(!backend(&[]) && !backend(&["proxy"]) && backend(&["proxy", "tunnelEngine"]));
  }

  fn proxied(proxy: &str, username: &str, password: &str) -> Identity {
    Identity {
      name: "Work".into(),
      proxy: proxy.into(),
      proxy_username: username.into(),
      proxy_password: password.into(),
      ..blank(None)
    }
  }

  #[test]
  fn the_proxy_shows_only_when_the_backend_lists_it() {
    let mut app = AppSnapshot::default();
    assert!(!takes_proxy(&app));
    for (features, takes) in [(&["tunnelEngine"][..], false), (&["proxy"], true)] {
      app.system.backend = Some(BackendInfo {
        version: "1.8.0 (abc)".into(),
        protocol: (5, 6),
        features: features.iter().map(|&name| name.to_owned()).collect(),
      });
      assert_eq!(takes_proxy(&app), takes, "{features:?}");
    }
  }

  /// The error never repeats what was typed, so a login in the address stays out of it.
  #[test]
  fn a_proxy_that_cannot_be_used_blocks_save_in_every_locale() {
    let cases = [
      (
        proxied("proxy.example.com:3128", "", ""),
        [
          "Proxy: Use http://host:port or socks5://host:port",
          "Proxy: Gebruik http://host:port of socks5://host:port",
          "Proxy: Br\u{fb}k http://host:port of socks5://host:port",
        ],
      ),
      (
        proxied("http://jdoe:hunter2-pw@proxy.example.com:3128", "", ""),
        [
          "Proxy: Enter the username and password in their own fields, not in the address",
          "Proxy: Vul de gebruikersnaam en het wachtwoord in hun eigen velden in, niet in het adres",
          "Proxy: Folje de br\u{fb}kersnamme en it wachtwurd yn har eigen fjilden yn, net yn it adres",
        ],
      ),
      (
        proxied("http://proxy.example.com:3128", "", "hunter2-pw"),
        [
          "Proxy: Enter the username that goes with the password",
          "Proxy: Vul de gebruikersnaam in die bij het wachtwoord hoort",
          "Proxy: Folje de br\u{fb}kersnamme yn dy't by it wachtwurd heart",
        ],
      ),
      (
        proxied("http://proxy.example.com:3128", "j:doe", ""),
        [
          "Proxy: The username of an HTTP proxy cannot have a colon in it",
          "Proxy: De gebruikersnaam van een HTTP-proxy mag geen dubbele punt bevatten",
          "Proxy: De br\u{fb}kersnamme fan in HTTP-proxy mei gjin d\u{fb}bele punt hawwe",
        ],
      ),
      (
        proxied("socks5://proxy.example.com:1080", &"j".repeat(256), ""),
        [
          "Proxy: The username and password of a SOCKS5 proxy can have at most 255 bytes each",
          "Proxy: De gebruikersnaam en het wachtwoord van een SOCKS5-proxy mogen elk hoogstens 255 bytes lang zijn",
          "Proxy: De br\u{fb}kersnamme en it wachtwurd fan in SOCKS5-proxy meie elk op syn heechst 255 bytes lang w\u{ea}ze",
        ],
      ),
    ];
    for (draft, texts) in cases {
      assert!(!valid(&draft, None, false));
      for (locale, text) in [Locale::En, Locale::Nl, Locale::Fy].into_iter().zip(texts) {
        with_locale(locale, || {
          assert_eq!(invalid(&draft, None, false).as_deref(), Some(text))
        });
      }
    }
    for draft in [
      proxied("", "jdoe", ""),
      proxied(" http://proxy.example.com:3128 ", "", ""),
      proxied("socks5://[::1]:1080", "j:doe", "hunter2-pw"),
    ] {
      assert!(valid(&draft, None, false));
    }
  }

  #[test]
  #[cfg_attr(windows, ignore = "Windows has no openconnect")]
  fn openconnect_with_a_proxy_blocks_save_where_the_form_shows_the_engine() {
    let mut draft = proxied("http://proxy.example.com:3128", "", "");
    for engine in [EngineSetting::Default, EngineSetting::Native] {
      draft.tunnel_engine = engine.as_str().into();
      assert!(valid(&draft, None, true), "{engine:?}");
    }
    draft.tunnel_engine = EngineSetting::Openconnect.as_str().into();
    assert!(valid(&draft, None, false), "a backend without the option");
    for address in ["http://proxy.example.com:3128", "proxy"] {
      draft.proxy = address.into();
      for (locale, text) in [
        (Locale::En, "Proxy: openconnect cannot use a proxy. Choose Native."),
        (Locale::Nl, "Proxy: openconnect kan geen proxy gebruiken. Kies Native."),
        (Locale::Fy, "Proxy: openconnect kin gjin proxy br\u{fb}ke. Kies Native."),
      ] {
        with_locale(locale, || {
          assert_eq!(invalid(&draft, None, true).as_deref(), Some(text), "{address}")
        });
      }
    }
    draft.proxy = "  ".into();
    assert!(valid(&draft, None, true), "no proxy");
  }

  #[test]
  fn a_login_is_saved_only_with_its_proxy() {
    let saved = |draft: &Identity| {
      let saved = for_save(draft).expect("named");
      [saved.proxy, saved.proxy_username, saved.proxy_password].map(|value| value.expose().to_owned())
    };
    assert_eq!(
      saved(&proxied(" http://proxy.example.com:3128 ", "jdoe", " hunter2-pw ")),
      ["http://proxy.example.com:3128", "jdoe", " hunter2-pw "]
    );
    assert_eq!(saved(&proxied("  ", "jdoe", "hunter2-pw")), ["", "", ""]);
  }

  #[test]
  fn scripts_must_be_listed_once_the_list_is_known() {
    let allowed = vec![
      "/etc/vpnc/vpnc-script".to_owned(),
      "/etc/vpnc/split".to_owned(),
      "/usr/libexec/vpnc-scripts/vpnc-script".to_owned(),
    ];
    assert_eq!(script_dirs(&allowed), "/etc/vpnc, /usr/libexec/vpnc-scripts");
    assert_eq!(script_error("/tmp/evil", None), None);
    assert_eq!(script_error("", Some(&allowed)), None);
    assert_eq!(script_error("/etc/vpnc/split", Some(&allowed)), None);
    with_locale(Locale::En, || {
      assert_eq!(
        script_error("/tmp/evil", Some(&allowed)).as_deref(),
        Some("Only scripts in /etc/vpnc, /usr/libexec/vpnc-scripts can be used")
      );
    });
  }

  #[test]
  #[cfg_attr(windows, ignore = "Windows has no VPNC script")]
  fn a_script_that_is_not_listed_blocks_save_after_a_number() {
    let allowed = vec![
      "/etc/vpnc/vpnc-script".to_owned(),
      "/usr/libexec/vpnc-scripts/vpnc-script".to_owned(),
    ];
    let mut draft = Identity {
      vpnc_script: "/tmp/evil".into(),
      ..blank(None)
    };
    assert!(valid(&draft, None, false));
    assert!(!valid(&draft, Some(&allowed), false));
    with_locale(Locale::En, || {
      assert_eq!(
        invalid(&draft, Some(&allowed), false).as_deref(),
        Some("VPNC script: Only scripts in /etc/vpnc, /usr/libexec/vpnc-scripts can be used")
      );
      draft.mtu = 100;
      assert_eq!(
        invalid(&draft, Some(&allowed), false).as_deref(),
        Some("MTU: Use 0 or a number from 576 to 9000"),
        "a number first"
      );
    });
    assert_eq!(invalid(&blank(None), Some(&allowed), false), None);
  }

  #[cfg(windows)]
  #[test]
  fn what_only_linux_has_never_blocks_save() {
    let draft = Identity {
      tunnel_engine: EngineSetting::Openconnect.as_str().into(),
      vpnc_script: "/tmp/evil".into(),
      ..proxied("http://proxy.example.com:3128", "", "")
    };
    assert_eq!(invalid(&draft, Some(&[]), true), None);
  }

  #[test]
  fn dns_entries_split_lower_and_keep_what_is_not_a_domain() {
    let mut domains = vec!["corp.example.com".to_owned()];
    let rejected = add_domains("Corp.Example.com, bad..x; .lab.local.  -a.b x_y-1", &mut domains);
    assert_eq!(domains, ["corp.example.com", "lab.local", "x_y-1"]);
    assert_eq!(rejected, ["bad..x", "-a.b"]);
    assert!(add_domains(" , ;", &mut domains).is_empty());
    assert!(!valid_domain("a-.b") && !valid_domain("a b") && valid_domain("a.b-c.d"));
  }

  #[test]
  fn expiry_is_soon_within_thirty_days_and_expired_before_today() {
    let today = days_from_civil(2026, 12, 10);
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    assert_eq!(expiry("", today), Expiry::Unknown);
    assert_eq!(expiry("2026-13-01", today), Expiry::Unknown);
    assert_eq!(expiry("2026-12-09", today), Expiry::Expired);
    assert_eq!(expiry("2026-12-10", today), Expiry::Soon);
    assert_eq!(expiry("2027-01-08", today), Expiry::Soon);
    assert_eq!(expiry("2027-01-09", today), Expiry::Valid);
  }

  #[test]
  fn certificate_lines_name_the_holder_device_slot_and_expiry() {
    let cert = CertInfo {
      manufacturer: "piv_II".into(),
      id: "03".into(),
      subject: "CN=Jane Doe,O=Acme".into(),
      model: "YubiKey".into(),
      slot: "Key Management".into(),
      expiry: "2027-03-01".into(),
      ..CertInfo::default()
    };
    with_locale(Locale::En, || {
      assert_eq!(cert_label(&cert), "Jane Doe \u{b7} YubiKey 9d");
      assert_eq!(cert_sub(&cert), "Key Management \u{b7} expires 2027-03-01");
      let bare = CertInfo {
        expiry: String::new(),
        model: String::new(),
        ..cert
      };
      assert_eq!(cert_label(&bare), "Jane Doe \u{b7} 9d");
      assert_eq!(cert_sub(&bare), "Key Management");
    });
  }

  #[cfg(windows)]
  #[test]
  fn a_certificate_of_windows_names_its_issuer_and_no_slot() {
    let cert = CertInfo {
      id: "5ab7e6f2-0000-4000-8000-000000000001".into(),
      name: "Doe, Jane \"JD\"".into(),
      issuer: "Example CA".into(),
      expiry: "2027-03-01".into(),
      ..CertInfo::default()
    };
    let twin = CertInfo {
      serial: "1f00005f029a3c61d27be48f05000000005f02".into(),
      ..cert.clone()
    };
    with_locale(Locale::En, || {
      assert_eq!(cert_label(&cert), "Doe, Jane \"JD\"");
      assert_eq!(cert_sub(&cert), "expires 2027-03-01 \u{b7} issued by Example CA");
      assert_eq!(
        cert_sub(&twin),
        "serial number ending in 00005f02 \u{b7} expires 2027-03-01 \u{b7} issued by Example CA"
      );
    });
    let mut draft = blank(Some("/usr/lib64/opensc-pkcs11.so"));
    choose_cert(&mut draft, &cert);
    assert_eq!((draft.cert_id, draft.module_path), (cert.id, String::new()));
  }

  #[test]
  fn forget_shows_with_a_saved_sign_in_or_sso_origins() {
    let mut draft = blank(None);
    assert!(!sign_in_saved(&draft));
    draft.sso_origins = vec!["https://idp.example.com".into()];
    assert!(sign_in_saved(&draft));
    draft.sso_origins.clear();
    draft.saved_sign_in = Some(StoredSignIn::default());
    assert!(sign_in_saved(&draft));
  }
}
