use std::collections::HashMap;

use base64::Engine;
use base64::engine::GeneralPurpose;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use gp_protocol::Secret;
use gp_sso::contract::{CompletionSource, MAX_RESULT_LEN, SsoData, SsoResult};
use gp_sso::{
  Field, InvalidReason, MAX_CALLBACK_LEN, MAX_STATUS_LEN, MAX_TOKEN_LEN, MAX_VALUE_LEN, ParseError, is_callback_uri,
  parse_callback, parse_headers, parse_html,
};

const USER: &str = "alice@example.com";
const COOKIE: &str = "cookie-ABCDEF";

fn completion(status: &str, prelogin: &str, portal: &str) -> String {
  format!(
    "<html><!-- <saml-auth-status>{status}</saml-auth-status><prelogin-cookie>{prelogin}</prelogin-cookie>\
     <portal-userauthcookie>{portal}</portal-userauthcookie><saml-username>{USER}</saml-username>\
     <saml-slo>no</saml-slo> --></html>"
  )
}

fn encoded(engine: &GeneralPurpose, document: &str) -> String {
  format!("globalprotectcallback:{}", engine.encode(document))
}

fn expose(secret: &Option<Secret>) -> Option<&str> {
  secret.as_ref().map(Secret::expose)
}

fn assert_cookies(data: &SsoData, source: CompletionSource, prelogin: Option<&str>, portal: Option<&str>) {
  assert_eq!(data.username, USER);
  assert_eq!(expose(&data.prelogin_cookie), prelogin);
  assert_eq!(expose(&data.portal_userauthcookie), portal);
  assert_eq!(data.token, None);
  assert_eq!(data.source, source);
}

fn assert_token(data: &SsoData, source: CompletionSource) {
  assert_eq!(data.username, USER);
  assert_eq!(expose(&data.token), Some(COOKIE));
  assert_eq!((&data.prelogin_cookie, &data.portal_userauthcookie), (&None, &None));
  assert_eq!(data.source, source);
}

fn invalid(reason: InvalidReason) -> ParseError {
  ParseError::Invalid(reason)
}

fn too_large(field: Field, len: usize) -> ParseError {
  invalid(InvalidReason::TooLarge { field, len })
}

#[test]
fn callback_base64_in_every_alphabet_and_padding() {
  let document = completion("1", COOKIE, "");
  let standard = STANDARD.encode(&document);
  assert!(
    standard.contains(['+', '/']) && standard.ends_with('='),
    "fixture must exercise both"
  );

  for engine in [STANDARD, URL_SAFE, STANDARD_NO_PAD, URL_SAFE_NO_PAD] {
    let data = parse_callback(&encoded(&engine, &document)).unwrap();
    assert_cookies(&data, CompletionSource::Callback, Some(COOKIE), None);
  }
}

#[test]
fn callback_scheme_prefix_and_leading_slashes() {
  let payload = STANDARD.encode(completion("1", COOKIE, COOKIE));
  for prefix in [
    "globalprotectcallback:",
    "globalprotectcallback:/",
    "globalprotectcallback://",
    "globalprotectcallback:///",
    "GlobalProtectCallback:",
  ] {
    let data = parse_callback(&format!("{prefix}{payload}")).unwrap();
    assert_cookies(&data, CompletionSource::Callback, Some(COOKIE), Some(COOKIE));
  }
}

#[test]
fn callback_1_6_1_base64_xml_with_surrounding_whitespace() {
  let data = parse_callback(&format!(" {}\n", encoded(&STANDARD, &completion("1", "", COOKIE)))).unwrap();
  assert_cookies(&data, CompletionSource::Callback, None, Some(COOKIE));
}

#[test]
fn callback_needs_the_scheme_and_data() {
  let payload = STANDARD.encode(completion("1", COOKIE, ""));
  for uri in [
    "",
    payload.as_str(),
    "https://vpn.example.com/",
    "globalprotectcallback",
    "globalprotectcallback:",
    "globalprotectcallback:///",
    " globalprotectcallback: ",
  ] {
    assert_eq!(
      parse_callback(uri),
      Err(invalid(InvalidReason::NotACallback)),
      "{uri:?}"
    );
  }
}

#[test]
fn callback_scheme_check() {
  assert!(is_callback_uri("globalprotectcallback:abc"));
  assert!(is_callback_uri("GLOBALPROTECTCALLBACK:"));
  assert!(!is_callback_uri("globalprotectcallbac"));
  assert!(!is_callback_uri("https://globalprotectcallback:443/"));
  assert!(!is_callback_uri("com-okta-authenticator:/x"));
  assert!(!is_callback_uri("globalprotectcallback\u{e9}:x"));
}

#[test]
fn cas_form_plain_encoded_and_after_a_slash() {
  for uri in [
    "globalprotectcallback:cas-as=1&un=alice@example.com&token=cookie-ABCDEF",
    "globalprotectcallback:cas-as%3D1%26un%3Dalice%40example.com%26token%3Dcookie-ABCDEF",
    "globalprotectcallback:/cas-as=1&un=alice%40example.com&token=cookie-ABCDEF",
    "globalprotectcallback:cas-as%3D1%26un%3Dalice%2540example.com%26token%3Dcookie-ABCDEF",
    "globalprotectcallback:cas-as=1%26un%3Dalice%40example.com%26token%3Dcookie-ABCDEF",
    "globalprotectcallback:cas-as=1&token=cookie-ABCDEF&un=alice@example.com&un=mallory",
  ] {
    assert_token(&parse_callback(uri).unwrap(), CompletionSource::Callback);
  }
}

#[test]
fn cas_form_is_form_urlencoded() {
  for (payload, username, token) in [
    (
      "cas-as=1&un=Sean+O%27Brien&token=a%26b%3Dc+d%2Be",
      "Sean O'Brien",
      "a&b=c d+e",
    ),
    (
      "cas-as=1&un=alice%2Bvpn%40example.com&token=tok%2B%2F%3D",
      "alice+vpn@example.com",
      "tok+/=",
    ),
    (
      "cas-as%3D1%26un%3DSean+O%2527Brien%26token%3Dc+d",
      "Sean O'Brien",
      "c d",
    ),
    (
      "cas-as%3D1%26un%3DSean%2BO%2527Brien%26token%3Dalice%252Bvpn",
      "Sean O'Brien",
      "alice+vpn",
    ),
  ] {
    let data = parse_callback(&format!("globalprotectcallback:{payload}")).unwrap();
    assert_eq!(
      (data.username.as_str(), expose(&data.token)),
      (username, Some(token)),
      "{payload}"
    );
  }
}

#[test]
fn query_form_values_stay_raw_as_in_1_6_1() {
  for (username, cookie) in [
    ("alice+vpn@example.com", "cookie+ABCDEF"),
    ("Sean+O%27Brien", "Zm9v%2Bbar"),
    ("alice%40example.com", "cookie%0AABCDEF"),
  ] {
    let data = parse_callback(&format!("globalprotectcallback:un={username}&prelogin-cookie={cookie}")).unwrap();
    assert_eq!(
      (data.username.as_str(), expose(&data.prelogin_cookie)),
      (username, Some(cookie))
    );
  }
}

#[test]
fn query_form_last_pair_wins_as_in_1_6_1() {
  for (payload, prelogin, portal) in [
    (
      "un=mallory&un=alice@example.com&prelogin-cookie=cookie-ABCDEF",
      Some(COOKIE),
      None,
    ),
    (
      "un=mallory&saml-username=alice@example.com&prelogin-cookie=other-cookie&prelogin-cookie=cookie-ABCDEF",
      Some(COOKIE),
      None,
    ),
    (
      "saml-username=mallory&un=alice@example.com&portal-userauthcookie=other-cookie&\
       portal-userauthcookie=cookie-ABCDEF",
      None,
      Some(COOKIE),
    ),
  ] {
    let data = parse_callback(&format!("globalprotectcallback:{payload}")).unwrap();
    assert_cookies(&data, CompletionSource::Callback, prelogin, portal);
  }
}

#[test]
fn cas_form_needs_username_and_token_but_no_cookie() {
  let cases = [
    (
      "cas-as=1&un=alice@example.com",
      Err(invalid(InvalidReason::MissingToken)),
    ),
    (
      "cas-as=1&un=alice@example.com&token=",
      Err(invalid(InvalidReason::MissingToken)),
    ),
    (
      "cas-as=1&token=cookie-ABCDEF",
      Err(invalid(InvalidReason::MissingUsername)),
    ),
    (
      "cas-as=1&un=%20&token=cookie-ABCDEF",
      Err(invalid(InvalidReason::MissingUsername)),
    ),
    ("cas-as=1&un=alice@example.com&token=t", Ok("t")),
  ];
  for (payload, expected) in cases {
    let result = parse_callback(&format!("globalprotectcallback:{payload}"));
    assert_eq!(
      result.as_ref().map(|data| expose(&data.token).unwrap()),
      expected.as_ref().copied(),
      "{payload}"
    );
  }
}

#[test]
fn query_form_fallback_of_1_6_1() {
  let data = parse_callback("globalprotectcallback:un=alice@example.com&prelogin-cookie=cookie-ABCDEF").unwrap();
  assert_cookies(&data, CompletionSource::Callback, Some(COOKIE), None);

  let data =
    parse_callback("globalprotectcallback:saml-username=alice@example.com&portal-userauthcookie=cookie-ABCDEF")
      .unwrap();
  assert_cookies(&data, CompletionSource::Callback, None, Some(COOKIE));

  let data = parse_callback(
    "globalprotectcallback:/un=alice@example.com&prelogin-cookie=cookie-ABCDEF&portal-userauthcookie=cookie-ABCDEF",
  )
  .unwrap();
  assert_cookies(&data, CompletionSource::Callback, Some(COOKIE), Some(COOKIE));
}

#[test]
fn query_form_is_validated() {
  let cases = [
    ("prelogin-cookie=cookie-ABCDEF", InvalidReason::MissingUsername),
    ("un=alice@example.com", InvalidReason::MissingCookie),
    (
      "un=alice@example.com&prelogin-cookie=12345",
      InvalidReason::MissingCookie,
    ),
    ("not base64, not a form", InvalidReason::Undecodable),
    ("a=1&b=2", InvalidReason::Undecodable),
  ];
  for (payload, reason) in cases {
    assert_eq!(
      parse_callback(&format!("globalprotectcallback:{payload}")),
      Err(invalid(reason)),
      "{payload}"
    );
  }
}

#[test]
fn callback_status_rules() {
  for status in ["0", "-1", ""] {
    let uri = encoded(&STANDARD, &completion(status, COOKIE, COOKIE));
    assert_eq!(
      parse_callback(&uri),
      Err(ParseError::Rejected(status.to_owned())),
      "{status:?}"
    );
  }
  let uri = encoded(
    &STANDARD,
    "<html><prelogin-cookie>cookie-ABCDEF</prelogin-cookie></html>",
  );
  assert_eq!(parse_callback(&uri), Err(invalid(InvalidReason::MissingStatus)));
}

#[test]
fn callback_is_capped_at_1_mib() {
  let head = "globalprotectcallback:un=alice@example.com&prelogin-cookie=cookie-ABCDEF&pad=";
  let at_cap = format!("{head}{}", "x".repeat(MAX_CALLBACK_LEN - head.len()));
  assert_eq!(at_cap.len(), MAX_CALLBACK_LEN);
  assert_cookies(
    &parse_callback(&at_cap).unwrap(),
    CompletionSource::Callback,
    Some(COOKIE),
    None,
  );

  let over_cap = format!("{at_cap}x");
  let over_cap_error = too_large(Field::Callback, MAX_CALLBACK_LEN + 1);
  assert_eq!(parse_callback(&over_cap), Err(over_cap_error.clone()));
  let embedded = format!("<meta http-equiv=\"refresh\" content=\"0; URL={over_cap}\">");
  assert_eq!(parse_html(&embedded), Err(over_cap_error));
}

#[test]
fn html_status_inside_a_comment() {
  let data = parse_html(&completion("1", COOKIE, "")).unwrap();
  assert_cookies(&data, CompletionSource::Body, Some(COOKIE), None);
}

#[test]
fn html_status_other_than_1_is_rejected() {
  for status in ["0", "-1", "", "unknown"] {
    assert_eq!(
      parse_html(&completion(status, COOKIE, COOKIE)),
      Err(ParseError::Rejected(status.to_owned()))
    );
  }
}

#[test]
fn html_tags_close_on_the_same_line_and_the_first_match_wins() {
  let split = "<saml-auth-status>1\n</saml-auth-status>";
  assert_eq!(parse_html(split), Err(ParseError::NotFound));

  let document = "<saml-auth-status>\n<saml-auth-status> 1 </saml-auth-status>\n\
     <saml-username>alice@example.com</saml-username><saml-username>mallory</saml-username>\n\
     <prelogin-cookie>cookie-ABCDEF</prelogin-cookie> <prelogin-cookie>other-cookie</prelogin-cookie>";
  assert_cookies(
    &parse_html(document).unwrap(),
    CompletionSource::Body,
    Some(COOKIE),
    None,
  );
}

#[test]
fn html_temporarily_unavailable_comes_first() {
  assert_eq!(
    parse_html("<html><h1>Temporarily Unavailable</h1></html>"),
    Err(ParseError::TemporarilyUnavailable)
  );
  let both = format!("{}<p>Temporarily Unavailable</p>", completion("1", COOKIE, ""));
  assert_eq!(parse_html(&both), Err(ParseError::TemporarilyUnavailable));
}

#[test]
fn html_without_data_is_not_found() {
  for html in [
    "",
    "<html><h1>Sign in</h1></html>",
    "<script>const s = \"globalprotectcallback:\";</script>",
    "<script>u.startsWith('globalprotectcallback://')</script>",
    "<p>globalprotectcallback: </p>",
  ] {
    assert_eq!(parse_html(html), Err(ParseError::NotFound), "{html:?}");
  }
}

#[test]
fn html_embedded_cas_callback_is_entity_decoded() {
  let html = "<meta http-equiv=\"refresh\" \
     content=\"0; URL=globalprotectcallback:cas-as=1&amp;un=alice@example.com&amp;token=cookie-ABCDEF\">";
  assert_token(&parse_html(html).unwrap(), CompletionSource::Body);
}

#[test]
fn html_embedded_base64_callback() {
  let uri = encoded(&STANDARD, &completion("1", COOKIE, ""));
  for html in [
    format!("<html><meta http-equiv=\"refresh\" content=\"0; URL={uri}\"></html>"),
    format!("<meta http-equiv=\"refresh\" content=\"0; URL='{uri}'\">"),
    format!("<body onload=\"location.href=&quot;{uri}&quot;\">"),
    format!("<p>\n{uri}\n</p>"),
    format!(
      "<script>if (u.startsWith(\"globalprotectcallback:\") || u.startsWith('globalprotectcallback://')) {{ }}\n\
       window.location.href = '{uri}';</script>"
    ),
  ] {
    assert_cookies(&parse_html(&html).unwrap(), CompletionSource::Body, Some(COOKIE), None);
  }
}

#[test]
fn html_embedded_callback_keeps_apostrophes_and_spaces_inside_its_quotes() {
  for username in ["sean.o'brien@example.com", "Sean O'Brien"] {
    let cas = format!("globalprotectcallback:cas-as=1&amp;un={username}&amp;token={COOKIE}");
    for html in [
      format!("<meta http-equiv=\"refresh\" content=\"0; URL={cas}\">"),
      format!("<a href=\"{cas}\">"),
      format!("<body onload=\"location.href=&quot;{cas}&quot;\">"),
    ] {
      let data = parse_html(&html).unwrap();
      assert_eq!(
        (data.username.as_str(), expose(&data.token)),
        (username, Some(COOKIE)),
        "{html}"
      );
    }

    let query = format!("<a href=\"globalprotectcallback:un={username}&amp;prelogin-cookie={COOKIE}\">");
    let data = parse_html(&query).unwrap();
    assert_eq!(
      (data.username.as_str(), expose(&data.prelogin_cookie)),
      (username, Some(COOKIE))
    );
  }
}

#[test]
fn html_embedded_callback_status_and_validation() {
  let rejected = format!("<a href=\"{}\">", encoded(&STANDARD, &completion("0", COOKIE, "")));
  assert_eq!(parse_html(&rejected), Err(ParseError::Rejected("0".to_owned())));

  let garbage = "<a href=\"globalprotectcallback:%%%\">";
  assert_eq!(parse_html(garbage), Err(invalid(InvalidReason::Undecodable)));
}

#[test]
fn html_status_wins_over_an_embedded_callback() {
  let html = format!(
    "{}<a href=\"globalprotectcallback:cas-as=1&amp;un=alice@example.com&amp;token=cookie-ABCDEF\">",
    completion("-1", COOKIE, "")
  );
  assert_eq!(parse_html(&html), Err(ParseError::Rejected("-1".to_owned())));
}

fn headers(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> + use<> {
  let map: HashMap<String, String> = pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect();
  move |name: &str| map.get(name).cloned()
}

#[test]
fn headers_complete_with_status_1() {
  let get = headers(&[
    ("saml-auth-status", "1"),
    ("saml-username", USER),
    ("prelogin-cookie", COOKIE),
    ("portal-userauthcookie", ""),
  ]);
  let data = parse_headers(get).unwrap().unwrap();
  assert_cookies(&data, CompletionSource::Headers, Some(COOKIE), None);
}

#[test]
fn headers_without_status_1_leave_it_to_the_body() {
  assert_eq!(
    parse_headers(headers(&[("saml-username", USER), ("prelogin-cookie", COOKIE)])),
    None
  );
  for status in ["0", "-1", ""] {
    let get = headers(&[
      ("saml-auth-status", status),
      ("saml-username", USER),
      ("prelogin-cookie", COOKIE),
    ]);
    assert_eq!(parse_headers(get), None, "{status:?}");
  }
}

#[test]
fn validation_table() {
  let cases = [
    ("", COOKIE, COOKIE, Err(InvalidReason::MissingUsername)),
    ("  ", COOKIE, COOKIE, Err(InvalidReason::MissingUsername)),
    (USER, "", "", Err(InvalidReason::MissingCookie)),
    (USER, "12345", "12345", Err(InvalidReason::MissingCookie)),
    (USER, " 12345 ", "", Err(InvalidReason::MissingCookie)),
    (USER, "123456", "", Ok((Some("123456"), None))),
    (USER, "12345", "123456", Ok((Some("12345"), Some("123456")))),
    (USER, "", "123456", Ok((None, Some("123456")))),
  ];
  for (username, prelogin, portal, expected) in cases {
    let get = headers(&[
      ("saml-auth-status", "1"),
      ("saml-username", username),
      ("prelogin-cookie", prelogin),
      ("portal-userauthcookie", portal),
    ]);
    let result = parse_headers(get).unwrap();
    let cookies = result
      .as_ref()
      .map(|data| (expose(&data.prelogin_cookie), expose(&data.portal_userauthcookie)))
      .map_err(ParseError::clone);
    assert_eq!(
      cookies,
      expected.map_err(invalid),
      "{username:?} {prelogin:?} {portal:?}"
    );

    let body = format!(
      "<saml-auth-status>1</saml-auth-status><saml-username>{username}</saml-username>\
       <prelogin-cookie>{prelogin}</prelogin-cookie><portal-userauthcookie>{portal}</portal-userauthcookie>"
    );
    assert_eq!(
      parse_html(&body).map(|data| data.prelogin_cookie),
      result.map(|data| data.prelogin_cookie)
    );
  }
}

#[test]
fn values_and_status_are_capped() {
  let value = |len: usize| "v".repeat(len);
  let (at_cap, over_cap) = (value(MAX_VALUE_LEN), value(MAX_VALUE_LEN + 1));
  let cases = [
    (at_cap.as_str(), at_cap.as_str(), at_cap.as_str(), None),
    (over_cap.as_str(), COOKIE, "", Some(Field::Username)),
    (USER, over_cap.as_str(), "", Some(Field::PreloginCookie)),
    (USER, COOKIE, over_cap.as_str(), Some(Field::PortalUserauthcookie)),
  ];
  for (username, prelogin, portal, expected) in cases {
    let get = headers(&[
      ("saml-auth-status", "1"),
      ("saml-username", username),
      ("prelogin-cookie", prelogin),
      ("portal-userauthcookie", portal),
    ]);
    assert_eq!(
      parse_headers(get).unwrap().err(),
      expected.map(|field| too_large(field, MAX_VALUE_LEN + 1))
    );
  }

  for (username, token, expected) in [
    (MAX_VALUE_LEN, MAX_TOKEN_LEN, None),
    (MAX_VALUE_LEN, MAX_VALUE_LEN + 1, None),
    (
      MAX_VALUE_LEN + 1,
      1,
      Some(too_large(Field::Username, MAX_VALUE_LEN + 1)),
    ),
    (1, MAX_TOKEN_LEN + 1, Some(too_large(Field::Token, MAX_TOKEN_LEN + 1))),
  ] {
    let uri = format!(
      "globalprotectcallback:cas-as=1&un={}&token={}",
      value(username),
      value(token)
    );
    assert_eq!(parse_callback(&uri).err(), expected, "{username} {token}");
  }

  let status = "s".repeat(MAX_STATUS_LEN);
  let page = |status: &str| format!("<saml-auth-status>{status}</saml-auth-status>");
  assert_eq!(parse_html(&page(&status)), Err(ParseError::Rejected(status.clone())));
  assert_eq!(
    parse_html(&page(&format!("{status}s"))),
    Err(too_large(Field::Status, MAX_STATUS_LEN + 1))
  );
}

#[test]
fn values_with_control_characters_are_refused() {
  let control = invalid(InvalidReason::ControlCharacter(Field::PreloginCookie));
  for cookie in ["cookie\u{1}ABCDEF", "cookie\tABCDEF", "cookie\u{7f}ABCDEF"] {
    let get = headers(&[
      ("saml-auth-status", "1"),
      ("saml-username", USER),
      ("prelogin-cookie", cookie),
    ]);
    assert_eq!(parse_headers(get).unwrap(), Err(control.clone()), "{cookie:?}");
  }
  assert_eq!(parse_html(&completion("1", "cookie\u{1b}ABCDEF", "")), Err(control));

  for (payload, field) in [
    ("cas-as=1&un=alice%00@example.com&token=cookie-ABCDEF", Field::Username),
    ("cas-as=1&un=alice@example.com&token=cookie%0AABCDEF", Field::Token),
    (
      "un=alice@example.com&portal-userauthcookie=cookie\u{1f}ABCDEF",
      Field::PortalUserauthcookie,
    ),
  ] {
    assert_eq!(
      parse_callback(&format!("globalprotectcallback:{payload}")),
      Err(invalid(InvalidReason::ControlCharacter(field))),
      "{payload}"
    );
  }

  let trimmed = "globalprotectcallback:cas-as=1&un=%09alice%40example.com%0D%0A&token=cookie-ABCDEF%20";
  assert_token(&parse_callback(trimmed).unwrap(), CompletionSource::Callback);
}

#[test]
fn largest_accepted_result_fits_the_result_line() {
  const ORIGINS_ROOM: usize = 64 * 1024;
  for byte in (0..=0x7f_u8).filter(|byte| !byte.is_ascii_control()) {
    let text = char::from(byte).to_string();
    assert!(serde_json::to_string(&text).unwrap().len() - 2 <= 2, "{text:?}");
  }
  for text in ["\u{80}", "\u{9f}", "\u{2028}", "\u{feff}", "\u{10ffff}"] {
    assert_eq!(serde_json::to_string(text).unwrap().len() - 2, text.len(), "{text:?}");
  }

  let quotes = |len: usize| "\"".repeat(len);
  let value = quotes(MAX_VALUE_LEN);
  let get = headers(&[
    ("saml-auth-status", "1"),
    ("saml-username", value.as_str()),
    ("prelogin-cookie", value.as_str()),
    ("portal-userauthcookie", value.as_str()),
  ]);
  let header_data = parse_headers(get).unwrap().unwrap();
  let cas = parse_callback(&format!(
    "globalprotectcallback:cas-as=1&un={value}&token={}",
    quotes(MAX_TOKEN_LEN)
  ))
  .unwrap();
  assert_eq!(
    cas.token.as_ref().map(|token| token.expose().len()),
    Some(MAX_TOKEN_LEN)
  );
  let status = "\u{1}".repeat(MAX_STATUS_LEN);
  let page = format!("<saml-auth-status>{status}</saml-auth-status>");
  assert_eq!(parse_html(&page), Err(ParseError::Rejected(status.clone())));

  for result in [
    SsoResult::Success {
      data: header_data,
      origins: Vec::new(),
      session_cookies: Vec::new(),
    },
    SsoResult::Success {
      data: cas,
      origins: Vec::new(),
      session_cookies: Vec::new(),
    },
    SsoResult::Rejected {
      status,
      origins: Vec::new(),
    },
  ] {
    let line = serde_json::to_string(&result).unwrap();
    assert!(line.len() + ORIGINS_ROOM <= MAX_RESULT_LEN, "{}", line.len());
  }
}

#[test]
fn errors_name_the_limit_and_the_length() {
  let token = "t".repeat(MAX_TOKEN_LEN + 1);
  let error = parse_callback(&format!("globalprotectcallback:cas-as=1&un={USER}&token={token}")).unwrap_err();
  assert_eq!(
    error.to_string(),
    format!(
      "invalid sign-in data: the token is {} bytes, over the {MAX_TOKEN_LEN}-byte limit",
      MAX_TOKEN_LEN + 1
    )
  );

  let fields = [
    (Field::Callback, "callback", MAX_CALLBACK_LEN),
    (Field::Status, "saml-auth-status", MAX_STATUS_LEN),
    (Field::Username, "username", MAX_VALUE_LEN),
    (Field::PreloginCookie, "prelogin-cookie", MAX_VALUE_LEN),
    (Field::PortalUserauthcookie, "portal-userauthcookie", MAX_VALUE_LEN),
    (Field::Token, "token", MAX_TOKEN_LEN),
  ];
  for (field, name, max_len) in fields {
    assert_eq!((field.to_string().as_str(), field.max_len()), (name, max_len));
    assert_eq!(
      InvalidReason::ControlCharacter(field).to_string(),
      format!("the {name} contains a control character")
    );
  }
}

fn assert_hidden(result: Result<SsoData, ParseError>, reason: InvalidReason, values: &[&str]) {
  let error = result.unwrap_err();
  assert_eq!(error, invalid(reason));
  let text = format!("{error} {error:?}");
  assert!(values.iter().all(|value| !text.contains(value)), "{text}");
}

#[test]
fn errors_and_debug_never_show_values() {
  let data = parse_callback("globalprotectcallback:un=alice@example.com&prelogin-cookie=cookie-ABCDEF").unwrap();
  let debug = format!("{data:?}");
  assert!(!debug.contains(COOKIE) && !debug.contains(USER), "{debug}");

  const TOKEN: &str = "token-0123456789";
  let cas = parse_callback(&format!("globalprotectcallback:cas-as=1&un={USER}&token={TOKEN}")).unwrap();
  assert_eq!(
    format!("{cas:?}"),
    "SsoData { username_len: 17, prelogin_cookie: None, portal_userauthcookie: None, token: Some(Secret(16)), \
     source: Callback }"
  );
  let debug = format!(
    "{:?}",
    SsoResult::Success {
      data: cas,
      origins: vec![],
      session_cookies: vec![],
    }
  );
  assert!(
    !debug.contains(TOKEN) && !debug.contains(USER) && debug.contains("Secret(16)"),
    "{debug}"
  );

  const SHORT: &str = "c-AB1";
  assert_hidden(
    parse_callback(&format!("globalprotectcallback:un={USER}&prelogin-cookie={SHORT}")),
    InvalidReason::MissingCookie,
    &[USER, SHORT],
  );
  assert_hidden(
    parse_callback(&format!("globalprotectcallback:prelogin-cookie={COOKIE}")),
    InvalidReason::MissingUsername,
    &[COOKIE],
  );
  assert_hidden(
    parse_callback(&format!("globalprotectcallback:cas-as=1&un={USER}")),
    InvalidReason::MissingToken,
    &[USER],
  );
  assert_hidden(
    parse_callback(&format!("globalprotectcallback:cas-as=1&token={COOKIE}")),
    InvalidReason::MissingUsername,
    &[COOKIE],
  );
  assert_hidden(
    parse_html(&format!(
      "<saml-auth-status>1</saml-auth-status><saml-username>{USER}</saml-username>\
       <prelogin-cookie>{SHORT}</prelogin-cookie>"
    )),
    InvalidReason::MissingCookie,
    &[USER, SHORT],
  );
  assert_hidden(
    parse_headers(headers(&[("saml-auth-status", "1"), ("prelogin-cookie", COOKIE)])).unwrap(),
    InvalidReason::MissingUsername,
    &[COOKIE],
  );
  let oversize = format!("{COOKIE}{}", "x".repeat(MAX_VALUE_LEN));
  assert_hidden(
    parse_headers(headers(&[
      ("saml-auth-status", "1"),
      ("saml-username", USER),
      ("prelogin-cookie", oversize.as_str()),
    ]))
    .unwrap(),
    InvalidReason::TooLarge {
      field: Field::PreloginCookie,
      len: oversize.len(),
    },
    &[USER, COOKIE],
  );
  assert_hidden(
    parse_callback(&format!("globalprotectcallback:cas-as=1&un={USER}&token={COOKIE}%07")),
    InvalidReason::ControlCharacter(Field::Token),
    &[USER, COOKIE],
  );
}
