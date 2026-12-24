#[cfg(target_os = "linux")]
use gtk4::glib::{Uri, UriFlags};

struct Web {
  scheme: String,
  host: String,
  port: Option<u16>,
  path: String,
  query: Option<String>,
}

impl Web {
  #[cfg(target_os = "linux")]
  fn parse(uri: &str) -> Option<Self> {
    let parsed = Uri::parse(uri, UriFlags::ENCODED | UriFlags::PARSE_RELAXED).ok()?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    let default_port = match scheme.as_str() {
      "http" => 80,
      "https" => 443,
      _ => return None,
    };
    let host = parsed.host()?.to_ascii_lowercase();
    if host.is_empty() {
      return None;
    }
    Some(Self {
      scheme,
      host,
      port: u16::try_from(parsed.port()).ok().filter(|port| *port != default_port),
      path: parsed.path().to_string(),
      query: parsed.query().map(|query| query.to_string()),
    })
  }

  /// As the browser engine of Windows reads an address.
  #[cfg(windows)]
  fn parse(uri: &str) -> Option<Self> {
    let parsed = url::Url::parse(uri).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
      return None;
    }
    let host = match parsed.host()? {
      url::Host::Domain(name) => name.to_owned(),
      url::Host::Ipv4(address) => address.to_string(),
      url::Host::Ipv6(address) => address.to_string(),
    };
    Some(Self {
      scheme: parsed.scheme().to_owned(),
      host,
      port: parsed.port(),
      path: parsed.path().to_owned(),
      query: parsed.query().map(str::to_owned),
    })
  }

  fn authority(&self) -> String {
    let host = if self.host.contains(':') {
      format!("[{}]", self.host)
    } else {
      self.host.clone()
    };
    match self.port {
      Some(port) => format!("{host}:{port}"),
      None => host,
    }
  }
}

/// Schemes a main-frame navigation loads in the window; any other (`mailto:`, `tel:`, an app's) would only fail it.
const PAGE_SCHEMES: [&str; 6] = ["http", "https", "data", "about", "blob", "javascript"];
/// Okta FastPass, the one app a sign-in is handed to.
pub const OKTA_SCHEME: &str = "com-okta-authenticator";

pub fn loads_in_place(uri: &str) -> bool {
  PAGE_SCHEMES.iter().any(|scheme| has_scheme(uri, scheme))
}

/// Whether `uri` is an http or https URL with a host.
pub fn is_web(uri: &str) -> bool {
  Web::parse(uri).is_some()
}

pub fn has_scheme(uri: &str, scheme: &str) -> bool {
  uri
    .split_once(':')
    .is_some_and(|(found, _)| found.eq_ignore_ascii_case(scheme))
}

/// What the address bar shows of an http(s) URL: `host[:port]`, and apart from it the path and query, without
/// userinfo or fragment.
pub fn display_address(uri: &str) -> Option<(String, String)> {
  Web::parse(uri).map(|web| {
    let query = web
      .query
      .as_deref()
      .map(|query| format!("?{query}"))
      .unwrap_or_default();
    (web.authority(), format!("{}{query}", web.path))
  })
}

/// `scheme://host[:port]` of an http(s) URL; a default port is left out.
pub fn origin(uri: &str) -> Option<String> {
  Web::parse(uri).map(|web| format!("{}://{}", web.scheme, web.authority()))
}

/// `host[:port]`, as `Failure.server` carries it.
pub fn server(uri: &str) -> Option<String> {
  Web::parse(uri).map(|web| web.authority())
}

pub fn host(uri: &str) -> Option<String> {
  Web::parse(uri).map(|web| web.host)
}

/// Whether a website data record named `name` (a registrable domain or a host) holds data of `host`.
pub fn record_matches(name: &str, host: &str) -> bool {
  let (name, host) = (name.to_ascii_lowercase(), host.to_ascii_lowercase());
  !name.is_empty() && (host == name || host.ends_with(&format!(".{name}")))
}

/// A URI for the log: its origin, or only its scheme.
pub fn label(uri: &str) -> String {
  origin(uri).unwrap_or_else(|| match uri.split_once(':') {
    Some((scheme, _)) => format!("a {scheme}: URI"),
    None => "an empty URI".to_owned(),
  })
}

#[cfg(test)]
mod tests {
  use super::*;

  fn shown(server: &str, path: &str) -> Option<(String, String)> {
    Some((server.to_owned(), path.to_owned()))
  }

  #[test]
  fn display_address_drops_userinfo_and_fragment() {
    assert_eq!(
      display_address("https://user:pw@IdP.Example.com:8443/sso/saml?SAMLRequest=abc#frag"),
      shown("idp.example.com:8443", "/sso/saml?SAMLRequest=abc")
    );
    let root = if cfg!(windows) { "/" } else { "" };
    assert_eq!(
      display_address("https://idp.example.com"),
      shown("idp.example.com", root)
    );
    assert_eq!(
      display_address("https://[2001:db8::1]:443/x"),
      shown("[2001:db8::1]", "/x")
    );
  }

  #[test]
  fn a_long_query_never_shares_its_space_with_the_host() {
    let host = "login.microsoftonline.com.sso-verify.attacker.example";
    let query = format!("client_id={}&state={}", "c".repeat(40), "s".repeat(200));
    assert_eq!(
      display_address(&format!("https://{host}/common/oauth2/authorize?{query}")),
      shown(host, &format!("/common/oauth2/authorize?{query}"))
    );
  }

  #[test]
  fn no_address_outside_http() {
    for uri in [
      "about:blank",
      "data:text/html;base64,PGh0bWw+",
      "globalprotectcallback:abc",
      "file:///etc/passwd",
      "not a url",
      "https://",
    ] {
      assert_eq!(display_address(uri), None, "{uri}");
      assert_eq!(origin(uri), None, "{uri}");
    }
  }

  #[test]
  fn origins_and_servers() {
    assert_eq!(
      origin("HTTPS://Login.Example.com:443/a?b").as_deref(),
      Some("https://login.example.com")
    );
    assert_eq!(
      origin("http://127.0.0.1:8080/x").as_deref(),
      Some("http://127.0.0.1:8080")
    );
    assert_eq!(
      server("https://vpn.example.com:4443/x").as_deref(),
      Some("vpn.example.com:4443")
    );
    assert_eq!(server("https://vpn.example.com/x").as_deref(), Some("vpn.example.com"));
    assert_eq!(host("https://u@[2001:db8::1]:8443/").as_deref(), Some("2001:db8::1"));
  }

  #[test]
  fn schemes() {
    assert!(has_scheme("com-okta-authenticator:/x", "com-okta-authenticator"));
    assert!(has_scheme("COM-OKTA-AUTHENTICATOR:/x", "com-okta-authenticator"));
    assert!(!has_scheme("https://com-okta-authenticator/", "com-okta-authenticator"));
    assert!(is_web("http://127.0.0.1:1/"));
    assert!(!is_web("javascript:alert(1)"));
    for uri in [
      "https://idp.example.com/",
      "HTTP://x/",
      "data:text/html,x",
      "about:blank",
      "blob:https://x/1",
    ] {
      assert!(loads_in_place(uri), "{uri}");
    }
    for uri in [
      "mailto:help@example.com",
      "tel:+31000",
      "msauth://probe",
      "file:///etc/passwd",
      "no scheme",
    ] {
      assert!(!loads_in_place(uri), "{uri}");
    }
  }

  #[test]
  fn labels_hold_no_more_than_the_origin() {
    assert_eq!(
      label("https://user:pw@idp.example.com/sso?SAMLRequest=abc"),
      "https://idp.example.com"
    );
    assert_eq!(label("globalprotectcallback:token"), "a globalprotectcallback: URI");
    assert_eq!(label(""), "an empty URI");
  }

  #[test]
  fn records_match_the_host_or_its_domain() {
    assert!(record_matches("example.com", "login.example.com"));
    assert!(record_matches("example.com", "example.com"));
    assert!(record_matches("127.0.0.1", "127.0.0.1"));
    assert!(!record_matches("ample.com", "login.example.com"));
    assert!(!record_matches("example.org", "example.com"));
    assert!(!record_matches("127.0.0.2", "127.0.0.1"));
    assert!(!record_matches("", "example.com"));
  }
}
