use std::collections::BTreeMap;

use gp_protocol::{
  AuthCredential, ClientCertificate, ClientOs, ClientProfile, ConnectAuthRequest, Gateway, GatewayMode, IpPreference,
  ProbeRequest, PromptAnswer, ProxyOptions, SavedSignIn, Secret, SecretBytes, SsoMode, Target, TunnelOptions, v5,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::json;
use crate::scenario::decode_exact;

/// Checks an `args` pattern against its argument type when the scenario loads.
pub(crate) type Check = fn(&Value) -> Result<(), String>;

/// An argument type with sample values that together hold every variant of every enum in it.
pub(crate) trait Shaped: DeserializeOwned + Serialize {
  const NAME: &'static str;

  fn samples() -> Vec<Self>;
}

/// `pattern` can match an argument of type `T`: laid over the closest sample at every key, it decodes
/// as `T` without a dropped key, and that value encoded again still matches it.
pub(crate) fn check<T: Shaped>(pattern: &Value) -> Result<(), String> {
  let mut shapes = BTreeMap::new();
  for sample in T::samples() {
    let sample = serde_json::to_value(&sample).map_err(|err| err.to_string())?;
    collect(String::new(), &sample, &mut shapes);
  }
  let typed: T = decode_exact(&overlay(&shapes, "", pattern), T::NAME)?;
  let again = serde_json::to_value(&typed).map_err(|err| err.to_string())?;
  if json::matches(pattern, &again) {
    Ok(())
  } else {
    Err(format!("never matches: a {} encodes it as {again}", T::NAME))
  }
}

/// Every value of the samples by its path, with `[]` for an array element.
fn collect(path: String, value: &Value, shapes: &mut BTreeMap<String, Vec<Value>>) {
  match value {
    Value::Object(map) => {
      for (key, item) in map {
        collect(format!("{path}.{key}"), item, shapes);
      }
    }
    Value::Array(items) => {
      for item in items {
        collect(format!("{path}[]"), item, shapes);
      }
    }
    _ => {}
  }
  let known = shapes.entry(path).or_default();
  if !known.contains(value) {
    known.push(value.clone());
  }
}

fn overlay(shapes: &BTreeMap<String, Vec<Value>>, path: &str, pattern: &Value) -> Value {
  match pattern {
    Value::Object(pattern) => {
      let mut out = shapes
        .get(path)
        .and_then(|samples| closest(samples, pattern))
        .cloned()
        .unwrap_or_default();
      for (key, item) in pattern {
        out.insert(key.clone(), overlay(shapes, &format!("{path}.{key}"), item));
      }
      Value::Object(out)
    }
    Value::Array(items) => Value::Array(
      items
        .iter()
        .map(|item| overlay(shapes, &format!("{path}[]"), item))
        .collect(),
    ),
    other => other.clone(),
  }
}

/// The first sample object that agrees most with `pattern`: a key it has counts once, an equal value,
/// such as a variant tag, twice.
fn closest<'a>(samples: &'a [Value], pattern: &Map<String, Value>) -> Option<&'a Map<String, Value>> {
  let score = |sample: &Map<String, Value>| -> usize {
    pattern
      .iter()
      .map(|(key, value)| match sample.get(key) {
        Some(item) if item == value => 2,
        Some(_) => 1,
        None => 0,
      })
      .sum()
  };
  let mut best: Option<(&Map<String, Value>, usize)> = None;
  for sample in samples.iter().filter_map(Value::as_object) {
    let points = score(sample);
    if best.is_none_or(|(_, most)| points > most) {
      best = Some((sample, points));
    }
  }
  best.map(|(sample, _)| sample)
}

impl Shaped for u64 {
  const NAME: &'static str = "number";

  fn samples() -> Vec<Self> {
    vec![0]
  }
}

impl Shaped for String {
  const NAME: &'static str = "string";

  fn samples() -> Vec<Self> {
    vec![Self::new()]
  }
}

fn targets() -> Vec<Target> {
  let certificates = [
    None,
    Some(ClientCertificate::Pkcs11 {
      uri: String::new(),
      pin: None,
    }),
    Some(ClientCertificate::SmartCard {
      container: String::new(),
      chain: vec![SecretBytes::default()],
      pin: None,
    }),
    Some(ClientCertificate::File {
      certificate: SecretBytes::default(),
      key: None,
      key_password: None,
    }),
  ];
  certificates
    .into_iter()
    .map(|client_certificate| Target {
      server: String::new(),
      as_gateway: false,
      client_certificate,
      ignore_tls_errors: false,
      profile: ClientProfile {
        os: ClientOs::Linux,
        os_version: None,
        user_agent: None,
        client_version: None,
      },
      sso: SsoMode::Embedded,
      proxy: Some(ProxyOptions {
        url: String::new(),
        username: Some(String::new()),
        password: Some(Secret::default()),
      }),
    })
    .collect()
}

fn credentials() -> Vec<AuthCredential> {
  vec![
    AuthCredential::Password {
      username: String::new(),
      password: Secret::default(),
    },
    AuthCredential::Saml {
      username: String::new(),
      prelogin_cookie: None,
      portal_userauthcookie: None,
      token: None,
    },
    AuthCredential::SavedSignIn {
      sign_in: SavedSignIn {
        server: String::new(),
        username: String::new(),
        host_id: String::new(),
        last_gateway: Gateway {
          name: String::new(),
          address: String::new(),
        },
        user_auth_cookie: Secret::default(),
        prelogon_user_auth_cookie: None,
      },
    },
  ]
}

fn gateway_modes() -> Vec<GatewayMode> {
  vec![
    GatewayMode::Ask,
    GatewayMode::Auto,
    GatewayMode::Fixed { address: String::new() },
  ]
}

impl Shaped for ProbeRequest {
  const NAME: &'static str = "ProbeRequest";

  fn samples() -> Vec<Self> {
    targets().into_iter().map(|target| Self { target }).collect()
  }
}

impl Shaped for ConnectAuthRequest {
  const NAME: &'static str = "ConnectAuthRequest";

  fn samples() -> Vec<Self> {
    let (targets, credentials, modes) = (targets(), credentials(), gateway_modes());
    let count = targets.len().max(credentials.len()).max(modes.len());
    (0..count)
      .map(|index| Self {
        target: targets[index % targets.len()].clone(),
        credential: credentials[index % credentials.len()].clone(),
        gateway: modes[index % modes.len()].clone(),
        remember_sign_in: false,
        tunnel: TunnelOptions {
          mtu: 0,
          reconnect_timeout_secs: 0,
          force_dpd_secs: 0,
          disable_ipv6: false,
          no_dtls: false,
          no_xmlpost: false,
          local_hostname: None,
          vpnc_script: None,
          dns_domains: Vec::new(),
          hip: false,
          gateway_ip: IpPreference::Auto,
          auto_extend_session: false,
          engine: None,
          rekey: None,
        },
      })
      .collect()
  }
}

impl Shaped for PromptAnswer {
  const NAME: &'static str = "PromptAnswer";

  fn samples() -> Vec<Self> {
    let mut answers = vec![
      Self::Mfa {
        response: Secret::default(),
      },
      Self::Gateway { address: String::new() },
      Self::GatewayAuto,
      Self::RefreshPrelogin,
    ];
    answers.extend(
      credentials()
        .into_iter()
        .map(|credential| Self::Credential { credential }),
    );
    answers
  }
}

impl Shaped for v5::ProbeRequest {
  const NAME: &'static str = "ProbeRequest";

  fn samples() -> Vec<Self> {
    vec![Self {
      server: String::new(),
      as_gateway: false,
      certificate: None,
      sslkey: None,
      key_password: None,
      ignore_tls_errors: false,
      os: None,
      os_version: None,
      user_agent: None,
    }]
  }
}

impl Shaped for v5::ConnectAuthRequest {
  const NAME: &'static str = "ConnectAuthRequest";

  fn samples() -> Vec<Self> {
    let credentials = [
      v5::AuthCredential::Password {
        username: String::new(),
        password: String::new(),
      },
      v5::AuthCredential::Saml {
        username: String::new(),
        prelogin_cookie: None,
        portal_userauthcookie: None,
      },
      v5::AuthCredential::CertOnly,
    ];
    credentials
      .into_iter()
      .map(|credential| Self {
        server: String::new(),
        credential,
        as_gateway: false,
        certificate: None,
        sslkey: None,
        key_password: None,
        ignore_tls_errors: false,
        os: None,
        os_version: None,
        user_agent: None,
        args: v5::ConnectArgs::new(String::new()),
      })
      .collect()
  }
}

impl Shaped for v5::ConnectRequest {
  const NAME: &'static str = "ConnectRequest";

  fn samples() -> Vec<Self> {
    let gateway = v5::Gateway {
      name: String::new(),
      address: String::new(),
      priority: 0,
      priority_rules: vec![v5::PriorityRule {
        name: String::new(),
        priority: 0,
      }],
    };
    let info = v5::ConnectInfo::new(String::new(), gateway.clone(), vec![gateway]);
    vec![Self::new(info, String::new())]
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  /// The samples hold every variant: the `let` stops compiling when gp-protocol adds one, and a
  /// variant without a sample fails.
  macro_rules! every_variant {
    ($values:expr, [$($pat:pat),+ $(,)?]) => {{
      let values = $values;
      for value in &values {
        let ($($pat)|+) = value;
      }
      $(assert!(values.iter().any(|value| matches!(value, $pat)), "no sample for {}", stringify!($pat));)+
    }};
  }

  #[test]
  fn the_samples_hold_every_variant() {
    let certificates: Vec<_> = targets()
      .into_iter()
      .filter_map(|target| target.client_certificate)
      .collect();
    every_variant!(
      certificates,
      [
        ClientCertificate::Pkcs11 { .. },
        ClientCertificate::SmartCard { .. },
        ClientCertificate::File { .. }
      ]
    );
    every_variant!(
      credentials(),
      [
        AuthCredential::Password { .. },
        AuthCredential::Saml { .. },
        AuthCredential::SavedSignIn { .. }
      ]
    );
    every_variant!(
      gateway_modes(),
      [GatewayMode::Ask, GatewayMode::Auto, GatewayMode::Fixed { .. }]
    );
    every_variant!(
      PromptAnswer::samples(),
      [
        PromptAnswer::Mfa { .. },
        PromptAnswer::Gateway { .. },
        PromptAnswer::GatewayAuto,
        PromptAnswer::Credential { .. },
        PromptAnswer::RefreshPrelogin
      ]
    );
    every_variant!(
      v5::ConnectAuthRequest::samples()
        .into_iter()
        .map(|request| request.credential)
        .collect::<Vec<_>>(),
      [
        v5::AuthCredential::Password { .. },
        v5::AuthCredential::Saml { .. },
        v5::AuthCredential::CertOnly
      ]
    );
  }

  #[test]
  fn patterns_that_fit_their_type_pass() {
    check::<ConnectAuthRequest>(&json!({})).unwrap();
    check::<ConnectAuthRequest>(&json!({
      "target": {"server": "vpn", "clientCertificate": {"kind": "pkcs11", "uri": "pkcs11:x", "pin": "1234"}},
      "credential": {"kind": "savedSignIn", "signIn": {"lastGateway": {"name": "EU", "address": "gw1"}}},
      "gateway": {"mode": "fixed", "address": "gw2"},
      "tunnel": {"gatewayIp": "ipv6", "dnsDomains": ["corp"]},
    }))
    .unwrap();
    check::<PromptAnswer>(&json!({"kind": "credential", "credential": {"kind": "saml", "username": "alice"}})).unwrap();
    check::<u64>(&json!(4)).unwrap();
    check::<v5::ConnectRequest>(&json!({"info": {"gateways": [{"name": "EU", "priorityRules": [{"priority": 1}]}]}}))
      .unwrap();
    check::<v5::ConnectAuthRequest>(&json!({"credential": {"kind": "certOnly"}, "args": {"dns_domains": ["corp"]}}))
      .unwrap();
  }

  #[test]
  fn patterns_that_can_never_match_fail() {
    let fails = |result: Result<(), String>, wanted: &str| {
      let err = result.expect_err("the pattern must not pass");
      assert!(err.contains(wanted), "{err}");
    };
    fails(
      check::<ConnectAuthRequest>(&json!({"tunnel": {"gatewayIP": "ipv4"}})),
      "unknown key `tunnel.gatewayIP`",
    );
    fails(
      check::<ConnectAuthRequest>(&json!({"tunnel": {"gatewayIp": "IPv4"}})),
      "unknown variant `IPv4`",
    );
    fails(check::<u64>(&json!("1")), "not a number");
    fails(
      check::<PromptAnswer>(&json!({"kind": "mfa", "address": "gw1"})),
      "unknown key `address`",
    );
    fails(
      check::<ProbeRequest>(&json!({"target": {"clientCertificate": {"kind": "file", "certificate": "Zg"}}})),
      "never matches",
    );
    fails(
      check::<v5::ConnectRequest>(&json!({"args": {"dns_domains": []}})),
      "never matches",
    );
    fails(
      check::<v5::ConnectAuthRequest>(&json!({"args": {"dnsDomains": ["corp"]}})),
      "unknown key `args.dnsDomains`",
    );
  }
}
