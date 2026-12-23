//! The check of a proxy and its login. It accepts what the backend accepts, so that the editor, a stored
//! identity and the sign-in helper agree with the tunnel.

use std::fmt;
use std::net::Ipv6Addr;

use gp_protocol::{ProxyOptions, Secret};

/// The longest user name and password of SOCKS5 (RFC 1929), in bytes.
const SOCKS5_LOGIN_MAX: usize = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProxyKind {
  Http,
  Socks5,
}

impl ProxyKind {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Http => "http",
      Self::Socks5 => "socks5",
    }
  }
}

/// Where a proxy listens. Written with `{}` it is the URL without a login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyAddress {
  pub kind: ProxyKind,
  /// An IPv6 address keeps its brackets.
  pub host: String,
  pub port: u16,
}

impl fmt::Display for ProxyAddress {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{}://{}:{}", self.kind.as_str(), self.host, self.port)
  }
}

/// Why a proxy cannot be used. It holds nothing of the address or the login.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProxyError {
  Address,
  /// The address has a user name or password in it.
  LoginInAddress,
  /// A password without a user name.
  NoUsername,
  /// This kind of proxy cannot carry the login: a colon in the user name for HTTP, more than 255 bytes
  /// for SOCKS5, a NUL for both.
  Login(ProxyKind),
}

impl fmt::Display for ProxyError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(match self {
      Self::Address => "the proxy is not http://host:port or socks5://host:port",
      Self::LoginInAddress => "the proxy address holds a user name or password",
      Self::NoUsername => "the proxy has a password but no user name",
      Self::Login(_) => "the proxy cannot take this user name or password",
    })
  }
}

impl std::error::Error for ProxyError {}

impl ProxyAddress {
  pub fn parse(url: &str) -> Result<Self, ProxyError> {
    if url.contains('@') {
      return Err(ProxyError::LoginInAddress);
    }
    let (scheme, address) = url.split_once("://").ok_or(ProxyError::Address)?;
    let kind = match scheme {
      "http" => ProxyKind::Http,
      "socks5" => ProxyKind::Socks5,
      _ => return Err(ProxyError::Address),
    };
    let (host, port) = address.rsplit_once(':').ok_or(ProxyError::Address)?;
    match port.parse() {
      Ok(port) if port != 0 && is_host(host) => Ok(Self {
        kind,
        host: host.to_owned(),
        port,
      }),
      _ => Err(ProxyError::Address),
    }
  }
}

/// A name, an IPv4 address, or an IPv6 address in brackets.
fn is_host(host: &str) -> bool {
  match host.strip_prefix('[').and_then(|host| host.strip_suffix(']')) {
    Some(address) => address.parse::<Ipv6Addr>().is_ok(),
    None => !host.is_empty() && host.bytes().all(|c| c.is_ascii_alphanumeric() || b"-._".contains(&c)),
  }
}

/// The proxy as it goes to the backend and the sign-in helper. An empty user name and password mean that
/// the proxy asks for none.
pub fn options(url: &str, username: &str, password: &str) -> Result<ProxyOptions, ProxyError> {
  let mut options = ProxyOptions {
    url: String::new(),
    username: (!username.is_empty()).then(|| username.to_owned()),
    password: (!password.is_empty()).then(|| Secret::new(password)),
  };
  options.url = checked(url, &options)?.to_string();
  Ok(options)
}

/// Where the proxy of `options` listens, once its address and its login are valid.
pub fn check(options: &ProxyOptions) -> Result<ProxyAddress, ProxyError> {
  checked(&options.url, options)
}

fn checked(url: &str, login: &ProxyOptions) -> Result<ProxyAddress, ProxyError> {
  let address = ProxyAddress::parse(url)?;
  let password = login.password.as_ref().map_or("", Secret::expose);
  let Some(username) = &login.username else {
    return if login.password.is_none() {
      Ok(address)
    } else {
      Err(ProxyError::NoUsername)
    };
  };
  if username.is_empty() {
    return Err(ProxyError::NoUsername);
  }
  let carried = match address.kind {
    ProxyKind::Http => !username.contains(':'),
    ProxyKind::Socks5 => username.len() <= SOCKS5_LOGIN_MAX && password.len() <= SOCKS5_LOGIN_MAX,
  };
  if carried && !username.contains('\0') && !password.contains('\0') {
    Ok(address)
  } else {
    Err(ProxyError::Login(address.kind))
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_accepted_addresses_keep_their_parts() {
    let table = [
      (
        "http://proxy.example.com:3128",
        ProxyKind::Http,
        "proxy.example.com",
        3128,
      ),
      ("socks5://127.0.0.2:1080", ProxyKind::Socks5, "127.0.0.2", 1080),
      ("http://[::1]:65535", ProxyKind::Http, "[::1]", 65535),
      ("socks5://proxy_1:1", ProxyKind::Socks5, "proxy_1", 1),
    ];
    for (url, kind, host, port) in table {
      let address = ProxyAddress::parse(url).unwrap();
      assert_eq!((address.kind, address.host.as_str(), address.port), (kind, host, port));
      assert_eq!(address.to_string(), url);
    }
  }

  #[test]
  fn every_other_address_is_refused() {
    for url in [
      "",
      "proxy.example.com:3128",
      "http://proxy.example.com",
      "http://proxy.example.com:",
      "http://proxy.example.com:0",
      "http://proxy.example.com:65536",
      "http://proxy.example.com:3128/",
      "http://proxy.example.com:3128/path:80",
      "http://proxy.example.com:3128?a:80",
      "http://:3128",
      "https://proxy.example.com:3128",
      "socks4://proxy.example.com:1080",
      "socks5h://proxy.example.com:1080",
      "HTTP://proxy.example.com:3128",
      "http://proxy.example.com\r\nX: y:3128",
      "http://proxy .example.com:3128",
      "http://proxy\0:3128",
      "http://::1:3128",
      "http://[::1:3128",
      "http://[example]:3128",
      "http://[127.0.0.1]:3128",
      "http://pr\u{f6}xy.example.com:3128",
    ] {
      assert_eq!(ProxyAddress::parse(url), Err(ProxyError::Address), "{url:?}");
    }
    for url in [
      "http://jdoe:battery-staple@proxy.example.com:3128",
      "http://jdoe@proxy.example.com:3128",
      "jdoe:battery-staple@proxy.example.com",
    ] {
      let error = ProxyAddress::parse(url).unwrap_err();
      assert_eq!(error, ProxyError::LoginInAddress, "{url:?}");
      let text = format!("{error} {error:?}");
      assert!(!text.contains("jdoe") && !text.contains("battery-staple"), "{text}");
    }
  }

  #[test]
  fn a_login_is_checked_against_the_kind_of_proxy() {
    let (http, socks5) = ("http://proxy.example.com:3128", "socks5://127.0.0.2:1080");
    let (longest, too_long) = ("x".repeat(255), "x".repeat(256));
    for (url, username, password) in [
      (http, "", ""),
      (http, "jdoe", ""),
      (http, "jdoe", "p@ss:w/rd%41"),
      (http, "jdoe", &too_long),
      (socks5, "EXAMPLE\\j:doe", "\u{e9} #?\r\n"),
      (socks5, &longest, &longest),
    ] {
      let options = options(url, username, password).unwrap();
      assert_eq!(options.url, url);
      assert_eq!(options.username.as_deref().unwrap_or(""), username);
      assert_eq!(options.password.as_ref().map_or("", Secret::expose), password);
      assert_eq!(check(&options).unwrap().to_string(), url);
    }
    for (url, username, password, error) in [
      (http, "", "battery-staple", ProxyError::NoUsername),
      (http, "j:doe", "battery-staple", ProxyError::Login(ProxyKind::Http)),
      (http, "j\0doe", "battery-staple", ProxyError::Login(ProxyKind::Http)),
      (http, "jdoe", "battery\0staple", ProxyError::Login(ProxyKind::Http)),
      (
        socks5,
        &too_long,
        "battery-staple",
        ProxyError::Login(ProxyKind::Socks5),
      ),
      (socks5, "jdoe", &too_long, ProxyError::Login(ProxyKind::Socks5)),
      ("proxy.example.com:3128", "jdoe", "battery-staple", ProxyError::Address),
    ] {
      assert_eq!(options(url, username, password), Err(error), "{url} {username:?}");
    }
    let no_name = ProxyOptions {
      url: http.into(),
      username: Some(String::new()),
      password: None,
    };
    assert_eq!(check(&no_name), Err(ProxyError::NoUsername));
  }
}
