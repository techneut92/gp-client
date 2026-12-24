//! The proxy of the sign-in: every load of the session goes through it, and its request for a login is answered here
//! and never by the user.

use std::cell::Cell;
use std::path::Path;

use gp_protocol::{ProxyOptions, Secret};
use gp_sso::proxy::{self, ProxyAddress, ProxyKind};
use gtk4::glib;
use webkit6::prelude::*;
use webkit6::{
  AuthenticationRequest, Credential, CredentialPersistence, NetworkProxyMode, NetworkProxySettings, NetworkSession,
  SecurityOrigin, UserContentFilterStore, WebView,
};

use crate::end::note;

const UNUSABLE: &str = "the proxy address cannot be used";
const HTTP_PORT: u32 = 80;
/// WebKit asks the filters about the lookup for a `dns-prefetch` link as if it were a ping, so this also stops the
/// pings of a page.
const NO_PREFETCH: &[u8] = br#"[{"trigger":{"url-filter":".*","resource-type":["ping"]},"action":{"type":"block"}}]"#;

pub struct Proxy {
  /// The host WebKit names when this proxy asks for a login, and the port.
  asks_as: (String, u32),
  /// The login of an HTTP proxy; a SOCKS5 proxy never asks, so its login is part of the URI.
  login: Option<(String, Secret)>,
  refused: Cell<bool>,
}

impl Proxy {
  /// Sends every later load of `session` through the proxy. WebKit and GLib each parse the URI and go past a proxy
  /// they cannot read, so an address one of them refuses is an error here.
  pub fn set(session: &NetworkSession, options: &ProxyOptions) -> Result<Self, &'static str> {
    let address = proxy::check(options).map_err(|_| UNUSABLE)?;
    let login = options
      .username
      .clone()
      .map(|username| (username, options.password.clone().unwrap_or_else(|| Secret::new(""))));
    let uri = uri(&address, login.as_ref());
    let readable = SecurityOrigin::for_uri(&format!("http://{}:{}", address.host, address.port));
    if readable.host().is_none() || glib::Uri::is_valid(uri.expose(), glib::UriFlags::NONE).is_err() {
      return Err(UNUSABLE);
    }
    let settings = NetworkProxySettings::new(Some(uri.expose()), &[]);
    session.set_proxy_settings(NetworkProxyMode::Custom, Some(&settings));
    note!("the sign-in goes through the {} proxy", address.kind.as_str());
    Ok(Self {
      asks_as: asks_as(&address),
      login: login.filter(|_| address.kind == ProxyKind::Http),
      refused: Cell::new(false),
    })
  }

  /// Keeps the pages of `web` from looking up names ahead of a load: WebKit does that with the system's resolver, past
  /// the proxy, and has no setting for it any more. `dir` keeps the compiled filter.
  pub async fn block_prefetch(web: &WebView, dir: &Path) -> Result<(), glib::Error> {
    let store = UserContentFilterStore::new(dir.to_str().unwrap_or_default());
    let filter = store
      .save_future("no-prefetch", &glib::Bytes::from_static(NO_PREFETCH))
      .await?;
    if let Some(manager) = web.user_content_manager() {
      manager.add_filter(&filter);
    }
    Ok(())
  }

  /// Answers the proxy's request for a login. `false` when there is none to give or the proxy refused it before: the
  /// request is then cancelled, so a wrong password is sent once.
  pub fn authenticate(&self, request: &AuthenticationRequest) -> bool {
    let host = request.host().unwrap_or_default();
    let asked = asked_by(&self.asks_as, &host, request.port());
    match &self.login {
      Some((username, password)) if !request.is_retry() && !self.refused.get() && asked => {
        let credential = Credential::new(username, password.expose(), CredentialPersistence::None);
        request.authenticate(Some(&credential));
        true
      }
      login => {
        note!(
          "the proxy {}",
          if login.is_some() {
            "refused the login"
          } else {
            "asks for a login and none is set"
          }
        );
        self.refused.set(true);
        request.cancel();
        false
      }
    }
  }
}

/// The URI for WebKit. GLib takes the login of a SOCKS5 proxy from it, percent-decoded.
fn uri(address: &ProxyAddress, login: Option<&(String, Secret)>) -> Secret {
  match login {
    Some((username, password)) if address.kind == ProxyKind::Socks5 => {
      let escaped = |text: &str| glib::Uri::escape_string(text, None, false);
      Secret::new(format!(
        "socks5://{}:{}@{}:{}",
        escaped(username),
        escaped(password.expose()),
        address.host,
        address.port
      ))
    }
    _ => Secret::new(address.to_string()),
  }
}

/// WebKit takes the host and port of a request from the URL `http://host:port`, with an IPv6 address without its
/// brackets. That is no valid URL, so such a proxy asks without a name.
fn asks_as(address: &ProxyAddress) -> (String, u32) {
  let host = address.host.trim_matches(['[', ']']);
  let origin = SecurityOrigin::for_uri(&format!("http://{host}:{}", address.port));
  origin
    .host()
    .map(|host| (host.into(), address.port.into()))
    .unwrap_or_default()
}

/// Whether the proxy that `asks_as` is the one a request with this host and port comes from. WebKitGTK gives the
/// default port as 0 up to 2.54.5, and as 80 since.
fn asked_by(asks_as: &(String, u32), host: &str, port: u32) -> bool {
  let port = if port == 0 && !host.is_empty() { HTTP_PORT } else { port };
  (asks_as.0.as_str(), asks_as.1) == (host, port)
}

#[cfg(test)]
mod tests {
  use super::*;

  fn uri_of(url: &str, username: &str, password: &str) -> String {
    let options = proxy::options(url, username, password).unwrap();
    let login = options
      .username
      .map(|username| (username, options.password.unwrap_or_else(|| Secret::new(""))));
    uri(&ProxyAddress::parse(&options.url).unwrap(), login.as_ref())
      .expose()
      .to_owned()
  }

  #[test]
  fn only_a_socks5_uri_holds_the_login() {
    assert_eq!(
      uri_of("http://proxy.example.com:3128", "jdoe", "battery-staple"),
      "http://proxy.example.com:3128"
    );
    assert_eq!(uri_of("socks5://[::1]:1080", "", ""), "socks5://[::1]:1080");
    assert_eq!(
      uri_of("socks5://127.0.0.1:1080", "jdoe", ""),
      "socks5://jdoe:@127.0.0.1:1080"
    );
  }

  #[test]
  fn only_the_proxy_itself_asks_for_its_login() {
    let host = "proxy.example.com";
    let proxy = |port| (host.to_owned(), port);
    assert!(asked_by(&proxy(80), host, 0) && asked_by(&proxy(80), host, 80));
    assert!(asked_by(&proxy(3128), host, 3128));
    assert!(asked_by(&Default::default(), "", 0));
    for (asks_as, asked, port) in [
      (proxy(80), host, 3128),
      (proxy(80), "idp.example.com", 80),
      (proxy(80), "idp.example.com", 0),
      (proxy(80), "", 0),
      (proxy(3128), host, 0),
      (proxy(3128), host, 80),
      (proxy(3128), "idp.example.com", 3128),
      (Default::default(), host, 0),
      (Default::default(), "", 80),
    ] {
      assert!(!asked_by(&asks_as, asked, port), "{asks_as:?} {asked:?} {port}");
    }
  }

  /// What GLib reads back from the URI is the login byte for byte.
  #[test]
  fn a_socks5_login_survives_the_uri() {
    let (username, password) = ("j:d@e/%41", "p@ss:w/r?d#%20\u{e9}\u{20ac} ");
    let uri = uri_of("socks5://127.0.0.1:1080", username, password);
    let parsed = glib::Uri::parse(&uri, glib::UriFlags::HAS_PASSWORD).unwrap();
    assert_eq!(parsed.user().as_deref(), Some(username));
    assert_eq!(parsed.password().as_deref(), Some(password));
    assert_eq!((parsed.host().as_deref(), parsed.port()), (Some("127.0.0.1"), 1080));
    assert!(glib::Uri::is_valid(&uri, glib::UriFlags::NONE).is_ok());
  }
}
