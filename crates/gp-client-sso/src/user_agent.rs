const PAN_GPUI: &str = "PanGPUI Version/10.0";

/// `"{prefix} {default}"`, where `default` is the projected default of the identity's OS, or WebKit's own user agent
/// with its first `Version/<x>` replaced by `PanGPUI Version/10.0`.
pub fn compose(prefix: &str, projected_default: Option<&str>, webkit: &str) -> Result<String, &'static str> {
  let default = match projected_default {
    Some(projected) => projected.trim().to_owned(),
    None => native(webkit.trim()),
  };
  let prefix = prefix.trim();
  if prefix.is_empty() || (!default.is_empty() && default.starts_with(prefix)) {
    return Ok(default);
  }
  if default.is_empty() {
    return Err("no default user agent to add the prefix to");
  }
  Ok(format!("{prefix} {default}"))
}

fn native(webkit: &str) -> String {
  if webkit.contains(PAN_GPUI) {
    return webkit.to_owned();
  }
  let version = webkit
    .match_indices("Version/")
    .map(|(start, _)| start)
    .find(|&start| start == 0 || webkit[..start].ends_with(char::is_whitespace));
  match version {
    Some(start) => {
      let end = webkit[start..]
        .find(char::is_whitespace)
        .map_or(webkit.len(), |len| start + len);
      format!("{}{PAN_GPUI}{}", &webkit[..start], &webkit[end..])
    }
    None => webkit.to_owned(),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  const WEBKIT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
  const WINDOWS: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
                         Chrome/144.0.0.0 Safari/537.36 Edg/144.0.0.0";

  #[test]
  fn native_replaces_the_version_token() {
    assert_eq!(
      compose("PAN GlobalProtect/6.3.3-619 (Linux Ubuntu 24.04.3 LTS)", None, WEBKIT).unwrap(),
      "PAN GlobalProtect/6.3.3-619 (Linux Ubuntu 24.04.3 LTS) Mozilla/5.0 (X11; Linux x86_64) \
       AppleWebKit/605.1.15 (KHTML, like Gecko) PanGPUI Version/10.0 Safari/605.1.15"
    );
  }

  #[test]
  fn native_keeps_a_user_agent_without_version_or_with_pangpui() {
    assert_eq!(native("Mozilla/5.0 Safari/605.1.15"), "Mozilla/5.0 Safari/605.1.15");
    let pan = "Mozilla/5.0 PanGPUI Version/10.0 Safari/602.1";
    assert_eq!(native(pan), pan);
    assert_eq!(
      native("Mozilla/5.0 AppVersion/3 Safari"),
      "Mozilla/5.0 AppVersion/3 Safari"
    );
    assert_eq!(native("Version/1"), PAN_GPUI);
  }

  #[test]
  fn projected_default_is_used_as_it_is() {
    assert_eq!(
      compose(
        "PAN GlobalProtect/6.3.3-650 (Microsoft Windows 11 Pro, 64-bit)",
        Some(WINDOWS),
        WEBKIT
      )
      .unwrap(),
      format!("PAN GlobalProtect/6.3.3-650 (Microsoft Windows 11 Pro, 64-bit) {WINDOWS}")
    );
  }

  #[test]
  fn prefix_rules() {
    assert_eq!(compose("  ", Some(WINDOWS), WEBKIT).unwrap(), WINDOWS);
    assert_eq!(compose("Mozilla/5.0", Some(WINDOWS), WEBKIT).unwrap(), WINDOWS);
    assert_eq!(
      compose(" PAN GlobalProtect ", Some("X"), WEBKIT).unwrap(),
      "PAN GlobalProtect X"
    );
    assert!(compose("PAN GlobalProtect", None, "").is_err());
    assert!(compose("PAN GlobalProtect", Some(""), WEBKIT).is_err());
    assert_eq!(compose("", None, "").unwrap(), "");
  }
}
