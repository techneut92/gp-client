use std::borrow::Cow;
use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD_PAD_INDIFFERENT, URL_SAFE_PAD_INDIFFERENT};
use gp_protocol::Secret;
use percent_encoding::percent_decode_str;

use crate::contract::{CompletionSource, SsoData};

const CALLBACK_PREFIX: &str = "globalprotectcallback:";
const TEMPORARILY_UNAVAILABLE: &str = "Temporarily Unavailable";
const MIN_COOKIE_LEN: usize = 6;

/// The largest callback URI accepted, prefix included.
pub const MAX_CALLBACK_LEN: usize = 1024 * 1024;

/// The longest username or cookie accepted.
pub const MAX_VALUE_LEN: usize = 8 * 1024;

/// The longest CAS token accepted.
pub const MAX_TOKEN_LEN: usize = 64 * 1024;

/// The longest `saml-auth-status` accepted.
pub const MAX_STATUS_LEN: usize = 32;

/// A part of the sign-in data that a size or content rule applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
  Callback,
  Status,
  Username,
  PreloginCookie,
  PortalUserauthcookie,
  Token,
}

impl Field {
  /// The most bytes accepted. Values hold no control characters, so JSON at most doubles them and the largest
  /// helper result stays within [`MAX_RESULT_LEN`](crate::contract::MAX_RESULT_LEN).
  pub const fn max_len(self) -> usize {
    match self {
      Self::Callback => MAX_CALLBACK_LEN,
      Self::Status => MAX_STATUS_LEN,
      Self::Username | Self::PreloginCookie | Self::PortalUserauthcookie => MAX_VALUE_LEN,
      Self::Token => MAX_TOKEN_LEN,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseError {
  /// The page holds no sign-in data yet.
  NotFound,
  /// `saml-auth-status` is present and not 1.
  Rejected(String),
  TemporarilyUnavailable,
  Invalid(InvalidReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvalidReason {
  /// `len` bytes, over [`Field::max_len`].
  TooLarge {
    field: Field,
    len: usize,
  },
  ControlCharacter(Field),
  NotACallback,
  Undecodable,
  MissingStatus,
  MissingUsername,
  MissingCookie,
  MissingToken,
}

impl fmt::Display for ParseError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::NotFound => f.write_str("no sign-in data found"),
      Self::Rejected(status) => write!(f, "sign-in rejected with saml-auth-status {status:?}"),
      Self::TemporarilyUnavailable => f.write_str("the sign-in service is temporarily unavailable"),
      Self::Invalid(reason) => write!(f, "invalid sign-in data: {reason}"),
    }
  }
}

impl fmt::Display for Field {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(match self {
      Self::Callback => "callback",
      Self::Status => "saml-auth-status",
      Self::Username => "username",
      Self::PreloginCookie => "prelogin-cookie",
      Self::PortalUserauthcookie => "portal-userauthcookie",
      Self::Token => "token",
    })
  }
}

impl fmt::Display for InvalidReason {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Self::TooLarge { field, len } => write!(f, "the {field} is {len} bytes, over the {}-byte limit", field.max_len()),
      Self::ControlCharacter(field) => write!(f, "the {field} contains a control character"),
      Self::NotACallback => f.write_str("not a globalprotectcallback URI with data"),
      Self::Undecodable => f.write_str("the callback is neither base64 nor a query string"),
      Self::MissingStatus => f.write_str("the callback has no saml-auth-status"),
      Self::MissingUsername => f.write_str("no username"),
      Self::MissingCookie => f.write_str("no cookie longer than 5 characters"),
      Self::MissingToken => f.write_str("the CAS callback has no token"),
    }
  }
}

impl std::error::Error for ParseError {}

/// Whether `uri` uses the `globalprotectcallback:` scheme, in any case.
pub fn is_callback_uri(uri: &str) -> bool {
  uri
    .get(..CALLBACK_PREFIX.len())
    .is_some_and(|scheme| scheme.eq_ignore_ascii_case(CALLBACK_PREFIX))
}

/// Parses a `globalprotectcallback:` URI. A callback is the completion itself, so it never yields
/// [`ParseError::NotFound`]: data it does not carry makes it [`ParseError::Invalid`].
pub fn parse_callback(uri: &str) -> Result<SsoData, ParseError> {
  callback(uri, CompletionSource::Callback)
}

/// Parses the outer HTML of a loaded page.
pub fn parse_html(html: &str) -> Result<SsoData, ParseError> {
  if html.contains(TEMPORARILY_UNAVAILABLE) {
    return Err(ParseError::TemporarilyUnavailable);
  }
  match status_document(html, CompletionSource::Body) {
    Err(ParseError::NotFound) => match embedded_callback(html) {
      Some(uri) => callback(&html_escape::decode_html_entities(uri), CompletionSource::Body),
      None => Err(ParseError::NotFound),
    },
    result => result,
  }
}

/// Parses the main resource's response headers through `get`, a case-insensitive lookup. `None` unless
/// `saml-auth-status` is 1: another status leaves the decision to the page body.
pub fn parse_headers(get: impl Fn(&str) -> Option<String>) -> Option<Result<SsoData, ParseError>> {
  let status = get("saml-auth-status")?;
  if status.trim() != "1" {
    return None;
  }
  Some(credentials(
    get("saml-username").as_deref(),
    get("prelogin-cookie").as_deref(),
    get("portal-userauthcookie").as_deref(),
    CompletionSource::Headers,
  ))
}

fn callback(uri: &str, source: CompletionSource) -> Result<SsoData, ParseError> {
  within(Field::Callback, uri.len())?;
  let uri = uri.trim();
  if !is_callback_uri(uri) {
    return Err(invalid(InvalidReason::NotACallback));
  }
  let payload = uri[CALLBACK_PREFIX.len()..].trim_start_matches('/');
  if payload.is_empty() {
    return Err(invalid(InvalidReason::NotACallback));
  }
  if payload.starts_with("cas-as") {
    return cas(payload, source);
  }
  match decode_base64(payload) {
    Some(document) => match status_document(&document, source) {
      Err(ParseError::NotFound) => Err(invalid(InvalidReason::MissingStatus)),
      result => result,
    },
    None => query(payload, source),
  }
}

fn cas(payload: &str, source: CompletionSource) -> Result<SsoData, ParseError> {
  let form = if payload.contains('&') {
    Cow::Borrowed(payload)
  } else {
    percent_decoded(payload)
  };
  let username = pairs(&form, &["un"]).next().map(form_decoded);
  let username = value(username.as_deref(), Field::Username)?.ok_or(invalid(InvalidReason::MissingUsername))?;
  let token = pairs(&form, &["token"]).next().map(form_decoded);
  let token = value(token.as_deref(), Field::Token)?.ok_or(invalid(InvalidReason::MissingToken))?;
  Ok(SsoData {
    username: username.to_owned(),
    prelogin_cookie: None,
    portal_userauthcookie: None,
    token: Some(Secret::from(token)),
    source,
  })
}

/// The 1.6.1 query form: raw values, the last pair of a key wins.
fn query(payload: &str, source: CompletionSource) -> Result<SsoData, ParseError> {
  let get = |keys: &[&str]| pairs(payload, keys).last();
  let username = get(&["un", "saml-username"]);
  let prelogin = get(&["prelogin-cookie"]);
  let portal = get(&["portal-userauthcookie"]);
  if username.is_none() && prelogin.is_none() && portal.is_none() {
    return Err(invalid(InvalidReason::Undecodable));
  }
  credentials(username, prelogin, portal, source)
}

fn status_document(document: &str, source: CompletionSource) -> Result<SsoData, ParseError> {
  let status = tag(document, "saml-auth-status").ok_or(ParseError::NotFound)?;
  within(Field::Status, status.len())?;
  if status != "1" {
    return Err(ParseError::Rejected(status.to_owned()));
  }
  credentials(
    tag(document, "saml-username"),
    tag(document, "prelogin-cookie"),
    tag(document, "portal-userauthcookie"),
    source,
  )
}

fn credentials(
  username: Option<&str>,
  prelogin: Option<&str>,
  portal: Option<&str>,
  source: CompletionSource,
) -> Result<SsoData, ParseError> {
  let username = value(username, Field::Username)?.ok_or(invalid(InvalidReason::MissingUsername))?;
  let (prelogin, portal) = (
    value(prelogin, Field::PreloginCookie)?,
    value(portal, Field::PortalUserauthcookie)?,
  );
  if !prelogin
    .into_iter()
    .chain(portal)
    .any(|cookie| cookie.len() >= MIN_COOKIE_LEN)
  {
    return Err(invalid(InvalidReason::MissingCookie));
  }
  Ok(SsoData {
    username: username.to_owned(),
    prelogin_cookie: prelogin.map(Secret::from),
    portal_userauthcookie: portal.map(Secret::from),
    token: None,
    source,
  })
}

/// The value of the first `<name>` whose closing tag is on the same line, trimmed.
fn tag<'a>(document: &'a str, name: &str) -> Option<&'a str> {
  let (open, close) = (format!("<{name}>"), format!("</{name}>"));
  let mut rest = document;
  while let Some(start) = rest.find(&open) {
    let after = &rest[start + open.len()..];
    let (line, next) = after.split_once('\n').unwrap_or((after, ""));
    if let Some(end) = line.find(&close) {
      return Some(line[..end].trim());
    }
    rest = next;
  }
  None
}

/// The first `globalprotectcallback:` URI in a page with data after the scheme, still entity-encoded. It ends at the
/// quote that opens it (`"`, `'` or `&quot;`), otherwise at a `"` or `<`.
fn embedded_callback(html: &str) -> Option<&str> {
  html.match_indices(CALLBACK_PREFIX).find_map(|(start, _)| {
    let data = &html[start + CALLBACK_PREFIX.len()..];
    let opener = ["\"", "'", "&quot;"]
      .into_iter()
      .find(|quote| html[..start].ends_with(quote));
    let end = match opener {
      Some(quote) => data.find(quote),
      None => data.find(['"', '<']),
    };
    let data = &data[..end.unwrap_or(data.len())];
    let has_data = !data.trim().trim_start_matches('/').is_empty();
    has_data.then(|| &html[start..start + CALLBACK_PREFIX.len() + data.len()])
  })
}

fn decode_base64(payload: &str) -> Option<String> {
  [STANDARD_PAD_INDIFFERENT, URL_SAFE_PAD_INDIFFERENT]
    .iter()
    .find_map(|engine| engine.decode(payload).ok())
    .and_then(|bytes| String::from_utf8(bytes).ok())
}

/// The raw values of the pairs whose key is one of `keys`, in order.
fn pairs<'a>(form: &'a str, keys: &[&str]) -> impl Iterator<Item = &'a str> {
  form.split('&').filter_map(move |pair| {
    let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
    keys.contains(&key).then_some(value)
  })
}

/// Percent-decoded, or as it is when that is not UTF-8. `+` stays a plus.
fn percent_decoded(text: &str) -> Cow<'_, str> {
  percent_decode_str(text).decode_utf8().unwrap_or(Cow::Borrowed(text))
}

/// Decoded as `application/x-www-form-urlencoded`: `+` is a space, `%2B` a plus.
fn form_decoded(text: &str) -> Cow<'_, str> {
  if text.contains('+') {
    Cow::Owned(percent_decoded(&text.replace('+', " ")).into_owned())
  } else {
    percent_decoded(text)
  }
}

/// `value` trimmed, `None` when empty; refused past its field's limit or with a control character.
fn value(value: Option<&str>, field: Field) -> Result<Option<&str>, ParseError> {
  let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
    return Ok(None);
  };
  within(field, value.len())?;
  if value.bytes().any(|byte| byte.is_ascii_control()) {
    return Err(invalid(InvalidReason::ControlCharacter(field)));
  }
  Ok(Some(value))
}

fn within(field: Field, len: usize) -> Result<(), ParseError> {
  if len > field.max_len() {
    return Err(invalid(InvalidReason::TooLarge { field, len }));
  }
  Ok(())
}

const fn invalid(reason: InvalidReason) -> ParseError {
  ParseError::Invalid(reason)
}
