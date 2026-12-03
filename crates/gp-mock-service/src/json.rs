use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

/// What `${...}` placeholders resolve against.
pub(crate) struct Context<'a> {
  pub vars: &'a BTreeMap<String, String>,
  pub now: SystemTime,
  /// The clock variables used so far, each with the value it took at its first use.
  pub clocks: &'a mut BTreeMap<String, u64>,
}

impl<'a> Context<'a> {
  /// The number of a clock expression: `now`, `nowMs` or a clock variable, with an optional `+N` or
  /// `-N`. `None` when `expr` names no clock.
  fn clock(&mut self, expr: &str) -> Result<Option<u64>, String> {
    let (base, offset) = expr.split_at(expr.find(['+', '-']).unwrap_or(expr.len()));
    let since_epoch = self.now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let value = match base {
      "nowMs" => u64::try_from(since_epoch.as_millis()).unwrap_or(u64::MAX),
      "now" => since_epoch.as_secs(),
      name => {
        let vars: &'a BTreeMap<String, String> = self.vars;
        let Some(template) = vars.get(name).and_then(|value| clock_template(value)) else {
          return match (offset.is_empty(), vars.contains_key(name)) {
            (true, _) => Ok(None),
            (false, true) => Err(format!("`{name}` is not a clock variable: `${{{expr}}}`")),
            (false, false) => Err(format!("unknown variable `{name}`")),
          };
        };
        match self.clocks.get(name) {
          Some(value) => *value,
          None => {
            let value = self
              .clock(template)?
              .ok_or_else(|| format!("bad clock expression `${{{template}}}`"))?;
            self.clocks.insert(name.to_owned(), value);
            value
          }
        }
      }
    };
    let value = match offset.as_bytes().first() {
      None => Some(value),
      Some(b'+') => offset[1..].parse::<u64>().ok().and_then(|n| value.checked_add(n)),
      _ => offset[1..].parse::<u64>().ok().and_then(|n| value.checked_sub(n)),
    };
    value
      .map(Some)
      .ok_or_else(|| format!("bad clock expression `${{{expr}}}`"))
  }
}

/// The expression of a variable value that is exactly `${now..}` or `${nowMs..}`: the variable is then
/// a clock variable.
fn clock_template(value: &str) -> Option<&str> {
  let expr = value.strip_prefix("${")?.strip_suffix('}')?;
  let base = &expr[..expr.find(['+', '-']).unwrap_or(expr.len())];
  matches!(base, "now" | "nowMs").then_some(expr)
}

/// Replaces placeholders in every string: a string that is exactly a clock expression becomes that
/// number; elsewhere `${NAME}` and clock expressions are spliced in as text.
pub(crate) fn resolve(value: &Value, ctx: &mut Context<'_>) -> Result<Value, String> {
  Ok(match value {
    Value::String(text) => resolve_str(text, ctx)?,
    Value::Array(items) => Value::Array(items.iter().map(|item| resolve(item, ctx)).collect::<Result<_, _>>()?),
    Value::Object(map) => Value::Object(
      map
        .iter()
        .map(|(key, item)| Ok((key.clone(), resolve(item, ctx)?)))
        .collect::<Result<_, String>>()?,
    ),
    other => other.clone(),
  })
}

fn resolve_str(text: &str, ctx: &mut Context<'_>) -> Result<Value, String> {
  if let Some(expr) = text.strip_prefix("${").and_then(|rest| rest.strip_suffix('}'))
    && !expr.contains('}')
    && let Some(number) = ctx.clock(expr)?
  {
    return Ok(Value::from(number));
  }
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find("${") {
    out.push_str(&rest[..start]);
    let after = &rest[start + 2..];
    let end = after
      .find('}')
      .ok_or_else(|| format!("unterminated `${{` in {text:?}"))?;
    let expr = &after[..end];
    match ctx.clock(expr)? {
      Some(number) => out.push_str(&number.to_string()),
      None => out.push_str(ctx.vars.get(expr).ok_or_else(|| format!("unknown variable `{expr}`"))?),
    }
    rest = &after[end + 1..];
  }
  out.push_str(rest);
  Ok(Value::String(out))
}

/// `pattern` matches when every key it names matches in `actual`, arrays element by element with
/// equal length, and every other value is equal.
pub(crate) fn matches(pattern: &Value, actual: &Value) -> bool {
  match (pattern, actual) {
    (Value::Object(pattern), Value::Object(actual)) => pattern
      .iter()
      .all(|(key, item)| actual.get(key).is_some_and(|value| matches(item, value))),
    (Value::Array(pattern), Value::Array(actual)) => {
      pattern.len() == actual.len() && pattern.iter().zip(actual).all(|(item, value)| matches(item, value))
    }
    _ => pattern == actual,
  }
}

/// A variable name: ASCII letters, digits and `_`, not starting with a digit or with `now`.
pub(crate) fn is_variable(name: &str) -> bool {
  name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    && !name.starts_with("now")
}

#[cfg(test)]
mod tests {
  use std::time::Duration;

  use serde_json::json;

  use super::*;

  const NOW_MS: u64 = 1_700_000_000_250;

  fn resolve_at(
    value: &Value,
    vars: &BTreeMap<String, String>,
    clocks: &mut BTreeMap<String, u64>,
    ms: u64,
  ) -> Result<Value, String> {
    let now = UNIX_EPOCH + Duration::from_millis(ms);
    resolve(value, &mut Context { vars, now, clocks })
  }

  fn resolve_now(value: &Value, vars: &BTreeMap<String, String>) -> Result<Value, String> {
    resolve_at(value, vars, &mut BTreeMap::new(), NOW_MS)
  }

  #[test]
  fn clock_expressions_become_numbers() {
    let vars = BTreeMap::new();
    let value = json!({"a": "${now}", "b": "${now+600}", "c": "${nowMs-250}", "d": ["${now-0}"]});
    assert_eq!(
      resolve_now(&value, &vars).unwrap(),
      json!({"a": 1_700_000_000u64, "b": 1_700_000_600u64, "c": 1_700_000_000_000u64, "d": [1_700_000_000u64]})
    );
  }

  #[test]
  fn clock_variables_keep_the_value_of_their_first_use() {
    let vars = BTreeMap::from([
      ("UP".to_owned(), "${nowMs}".to_owned()),
      ("ENDS".to_owned(), "${now+600}".to_owned()),
      ("GW".to_owned(), "gw".to_owned()),
    ]);
    let mut clocks = BTreeMap::new();
    let first = json!({"a": "${UP}", "b": "${UP-2000}"});
    assert_eq!(
      resolve_at(&first, &vars, &mut clocks, NOW_MS).unwrap(),
      json!({"a": 1_700_000_000_250u64, "b": 1_699_999_998_250u64})
    );
    let later = json!({"a": "${UP}", "c": "${ENDS}", "d": "at ${UP+1}"});
    assert_eq!(
      resolve_at(&later, &vars, &mut clocks, NOW_MS + 5_000).unwrap(),
      json!({"a": 1_700_000_000_250u64, "c": 1_700_000_605u64, "d": "at 1700000000251"})
    );
    assert_eq!(
      resolve_at(&json!("${ENDS}"), &vars, &mut clocks, NOW_MS + 60_000).unwrap(),
      json!(1_700_000_605u64)
    );
    assert_eq!(resolve_now(&json!("${GW}"), &vars).unwrap(), json!("gw"));
    assert!(
      resolve_now(&json!("${GW+1}"), &vars)
        .unwrap_err()
        .contains("not a clock variable")
    );
    assert!(
      resolve_now(&json!("${NOPE-1}"), &vars)
        .unwrap_err()
        .contains("unknown variable `NOPE`")
    );
  }

  #[test]
  fn variables_are_spliced_into_text() {
    let vars = BTreeMap::from([("GW".to_owned(), "127.0.0.1:4443".to_owned())]);
    let value = json!({"address": "${GW}", "url": "https://${GW}/at/${now}"});
    assert_eq!(
      resolve_now(&value, &vars).unwrap(),
      json!({"address": "127.0.0.1:4443", "url": "https://127.0.0.1:4443/at/1700000000"})
    );
  }

  #[test]
  fn unknown_variables_and_bad_clocks_fail() {
    let vars = BTreeMap::from([("BAD".to_owned(), "${now+x}".to_owned())]);
    assert!(resolve_now(&json!("${MISSING}"), &vars).is_err());
    assert!(resolve_now(&json!("${now+x}"), &vars).is_err());
    assert!(resolve_now(&json!("${BAD}"), &vars).is_err());
    assert!(resolve_now(&json!("${unterminated"), &vars).is_err());
  }

  #[test]
  fn patterns_match_subsets() {
    let actual = json!({"target": {"server": "vpn", "asGateway": false}, "list": [1, 2], "none": null});
    assert!(matches(&json!({}), &actual));
    assert!(matches(&json!({"target": {"server": "vpn"}}), &actual));
    assert!(matches(&json!({"list": [1, 2], "none": null}), &actual));
    assert!(!matches(&json!({"target": {"server": "other"}}), &actual));
    assert!(!matches(&json!({"list": [1]}), &actual));
    assert!(!matches(&json!({"missing": null}), &actual));
  }

  #[test]
  fn variable_names() {
    assert!(is_variable("GW1"));
    assert!(is_variable("_cert"));
    assert!(!is_variable("1GW"));
    assert!(!is_variable("nowhere"));
    assert!(!is_variable("a-b"));
  }
}
