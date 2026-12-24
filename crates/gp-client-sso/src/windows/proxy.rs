//! The proxy of the sign-in: every load goes through it, and its request for a login is answered here and never by the
//! user.

use std::cell::Cell;

use gp_protocol::{ProxyOptions, Secret};
use gp_sso::proxy::{self, ProxyAddress, ProxyKind};

use crate::end::note;
use crate::uri;

const UNUSABLE: &str = "the proxy address cannot be used";
const NO_LOGIN: &str = "WebView2 cannot log in to a SOCKS5 proxy";

pub struct Proxy {
  address: ProxyAddress,
  login: Option<(String, Secret)>,
  /// The proxy has the login and let nothing through with it yet: when it asks again, the login is wrong.
  given: Cell<bool>,
}

impl Proxy {
  /// Chromium goes past a proxy that it cannot read, so an address that it refuses is an error here.
  pub fn new(options: &ProxyOptions) -> Result<Self, &'static str> {
    let mut address = proxy::check(options).map_err(|_| UNUSABLE)?;
    if address.kind == ProxyKind::Socks5 && options.username.is_some() {
      return Err(NO_LOGIN);
    }
    address.host = url::Url::parse(&format!("http://{}:{}", address.host, address.port))
      .ok()
      .and_then(|url| url.host_str().map(str::to_owned))
      .ok_or(UNUSABLE)?;
    note!("the sign-in goes through the {} proxy", address.kind.as_str());
    Ok(Self {
      address,
      login: options
        .username
        .clone()
        .map(|username| (username, options.password.clone().unwrap_or_else(|| Secret::new("")))),
      given: Cell::new(false),
    })
  }

  /// The arguments that keep the browser engine to the proxy: also for this computer, which Chromium excepts; no packet of
  /// WebRTC, whose switch has two names over the versions; and no name but that of the proxy is looked up here, so whatever
  /// goes past the proxy finds no server.
  pub fn arguments(&self) -> String {
    let host = self.address.host.trim_matches(['[', ']']);
    format!(
      "--proxy-server={} --proxy-bypass-list=<-loopback> --webrtc-ip-handling-policy=disable_non_proxied_udp \
       --force-webrtc-ip-handling-policy=disable_non_proxied_udp --dns-prefetch-disable --host-resolver-rules=\"MAP * ~NOTFOUND , EXCLUDE {host}\"",
      self.address
    )
  }

  /// Whether a request for a login at `target` comes from the proxy.
  pub fn is_at(&self, target: &str) -> bool {
    let own = uri::origin(&format!("http://{}:{}", self.address.host, self.address.port));
    own.is_some() && uri::origin(target) == own
  }

  /// The login for the proxy that asks for it, or none when there is none to give or the proxy refused it: a wrong
  /// password is sent once.
  pub fn login(&self) -> Option<&(String, Secret)> {
    self.login.as_ref().filter(|_| !self.given.replace(true))
  }

  pub fn has_login(&self) -> bool {
    self.login.is_some()
  }

  /// The proxy let a request through.
  pub fn passed(&self) {
    self.given.set(false);
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn options(url: &str, login: Option<(&str, &str)>) -> ProxyOptions {
    let (username, password) = login.unwrap_or_default();
    proxy::options(url, username, password).unwrap()
  }

  #[test]
  fn the_arguments_name_the_proxy_as_chromium_reads_it() {
    for (url, server, excluded) in [
      (
        "http://proxy.example.com:80",
        "http://proxy.example.com:80",
        "proxy.example.com",
      ),
      ("http://127.1:3128", "http://127.0.0.1:3128", "127.0.0.1"),
      ("socks5://[0:0::1]:1080", "socks5://[::1]:1080", "::1"),
    ] {
      let arguments = Proxy::new(&options(url, None)).unwrap().arguments();
      assert!(
        arguments.starts_with(&format!("--proxy-server={server} ")),
        "{arguments}"
      );
      assert!(arguments.ends_with(&format!(" , EXCLUDE {excluded}\"")), "{arguments}");
    }
  }

  #[test]
  fn what_chromium_would_go_past_is_refused() {
    let login = Some(("jdoe", "S3cr3t"));
    for (options, expected) in [
      (options("http://256.256.256.256:3128", None), UNUSABLE),
      (options("socks5://1.2.3.4.5:1080", None), UNUSABLE),
      (options("socks5://127.0.0.1:1080", login), NO_LOGIN),
    ] {
      assert_eq!(Proxy::new(&options).err(), Some(expected));
    }
    assert!(Proxy::new(&options("http://127.0.0.1:3128", login)).is_ok());
  }

  #[test]
  fn a_login_is_given_again_only_after_it_was_accepted() {
    let proxy = Proxy::new(&options("http://127.0.0.1:3128", Some(("jdoe", "S3cr3t")))).unwrap();
    assert!(proxy.arguments().find("jdoe").is_none());
    assert!(proxy.login().is_some());
    assert!(proxy.login().is_none());
    assert!(proxy.login().is_none());
    proxy.passed();
    assert!(proxy.login().is_some());
  }

  #[test]
  fn only_the_proxy_itself_asks_for_its_login() {
    let proxy = |url| Proxy::new(&options(url, None)).unwrap();
    assert!(proxy("http://proxy.example.com:3128").is_at("http://proxy.example.com:3128/"));
    assert!(proxy("http://proxy.example.com:80").is_at("http://proxy.example.com/"));
    assert!(proxy("http://[::1]:3128").is_at("http://[::1]:3128"));
    for target in [
      "http://proxy.example.com/",
      "https://proxy.example.com:3128/",
      "http://idp.example.com:3128/",
      "",
    ] {
      assert!(!proxy("http://proxy.example.com:3128").is_at(target), "{target}");
    }
  }
}
