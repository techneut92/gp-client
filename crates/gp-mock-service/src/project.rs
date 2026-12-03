//! The protocol 5 view of a protocol 6 state, as backend 1.7.0 serves it to GUI 1.6.1 (design 3.9).

use gp_protocol::{ConnectedInfo, DisconnectReason, Gateway, ServiceState, SessionInfo, SessionWarning, VpnState, v5};

pub(crate) fn v5_state(state: &ServiceState, now_secs: u64) -> v5::VpnState {
  match &state.state {
    VpnState::Disconnected {
      reason: DisconnectReason::SmartCardRemoved,
    } => v5::VpnState::Disconnected(v5::DisconnectReason::SmartCardUnavailable),
    VpnState::Disconnected { .. } => v5::VpnState::Disconnected(v5::DisconnectReason::User),
    VpnState::Authenticating { portal, gateway, .. } => connecting(portal, gateway.as_ref()),
    VpnState::AuthRequired { portal, gateway, .. } | VpnState::Connecting { portal, gateway, .. } => {
      connecting(portal, Some(gateway))
    }
    VpnState::MfaChallenge { message, .. } => v5::VpnState::MfaChallenge(Box::new(v5::MfaChallengeInfo::new(message))),
    VpnState::GatewaySelect {
      portal,
      preferred,
      gateways,
      ..
    } => {
      let preferred = gateways
        .iter()
        .find(|gateway| &gateway.address == preferred)
        .map_or_else(|| v5::Gateway::new(preferred.clone(), preferred.clone()), gateway);
      v5::VpnState::GatewaySelect(Box::new(v5::ConnectInfo::new(
        portal.clone(),
        preferred,
        gateways.iter().map(gateway).collect(),
      )))
    }
    VpnState::Connected { info } => v5::VpnState::Connected(Box::new(connected(info, now_secs))),
    VpnState::Reconnecting { info, .. } => v5::VpnState::Reconnecting(Box::new(connected(info, now_secs))),
    VpnState::Disconnecting { .. } => v5::VpnState::Disconnecting,
  }
}

fn gateway(gateway: &Gateway) -> v5::Gateway {
  v5::Gateway::new(gateway.name.clone(), gateway.address.clone())
}

fn connecting(portal: &str, current: Option<&Gateway>) -> v5::VpnState {
  let current = current.map_or_else(|| v5::Gateway::new(String::new(), String::new()), gateway);
  v5::VpnState::Connecting(Box::new(v5::ConnectInfo::new(portal.to_owned(), current, Vec::new())))
}

fn connected(info: &ConnectedInfo, now_secs: u64) -> v5::ConnectedInfo {
  let connect = v5::ConnectInfo::new(
    info.portal.clone(),
    gateway(&info.gateway),
    info.gateways.iter().map(gateway).collect(),
  );
  let address = |address: &Option<gp_protocol::TunnelAddress>| address.as_ref().map(|a| a.address.clone());
  v5::ConnectedInfo::new(
    connect,
    info.session.as_ref().map(|session| session_info(session, now_secs)),
  )
  .with_tunnel(
    Some(info.tunnel.interface.clone()),
    address(&info.tunnel.ipv4),
    address(&info.tunnel.ipv6),
  )
}

fn session_info(session: &SessionInfo, now_secs: u64) -> v5::SessionInfo {
  let secs = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
  let warning = |warning: &SessionWarning| v5::SessionWarning {
    prior_secs: warning.prior_secs,
    message: warning.message.clone(),
  };
  v5::SessionInfo {
    lifetime_secs: None,
    user_expires: session.expires_at.map(secs),
    expires_in_human: session
      .expires_at
      .map(|at| v5::format_duration_secs(secs(at.saturating_sub(now_secs)))),
    lifetime_warning: session.lifetime_warning.as_ref().map(warning),
    inactivity_warning: session.inactivity_warning.as_ref().map(warning),
    admin_logout_message: session.admin_logout_message.clone(),
    allow_extend_session: session.can_extend,
  }
}

#[cfg(test)]
mod tests {
  use serde_json::{Value, json};

  use super::*;

  fn project(state: Value) -> Value {
    let state: ServiceState = serde_json::from_value(json!({"attempt": 3, "state": state})).unwrap();
    serde_json::to_value(v5_state(&state, 1_000)).unwrap()
  }

  #[test]
  fn disconnected_keeps_only_the_smart_card_reason() {
    assert_eq!(
      project(json!({"kind": "disconnected", "reason": {"kind": "smartCardRemoved"}})),
      json!({"disconnected": "smartCardUnavailable"})
    );
    let failed = json!({"kind": "disconnected", "reason": {"kind": "failed", "failure": {"kind": {"code": "network"}, "detail": ""}}});
    assert_eq!(project(failed), json!({"disconnected": "user"}));
  }

  #[test]
  fn sign_in_states_become_connecting() {
    let expected = json!({"connecting": {"portal": "vpn", "gateway": {"name": "", "address": "", "priority": 0, "priorityRules": []}, "gateways": []}});
    assert_eq!(
      project(json!({"kind": "authenticating", "portal": "vpn", "step": "prelogin"})),
      expected
    );
    let gw = json!({"name": "EU", "address": "gw1"});
    let projected = project(
      json!({"kind": "authRequired", "promptId": 4, "portal": "vpn", "gateway": gw, "promptKind": "saml", "rejected": false}),
    );
    assert_eq!(projected["connecting"]["gateway"]["address"], "gw1");
  }

  #[test]
  fn gateway_select_preselects_the_preferred_gateway() {
    let projected = project(
      json!({"kind": "gatewaySelect", "promptId": 1, "portal": "vpn", "preferred": "gw2",
      "gateways": [{"name": "EU", "address": "gw1"}, {"name": "US", "address": "gw2"}]}),
    );
    assert_eq!(projected["gatewaySelect"]["gateway"]["name"], "US");
    assert_eq!(projected["gatewaySelect"]["gateways"].as_array().unwrap().len(), 2);
  }

  #[test]
  fn connected_carries_tunnel_and_session() {
    let info = json!({"portal": "vpn", "gateway": {"name": "EU", "address": "gw1"}, "gateways": [], "establishedAt": 5,
      "session": {"expiresAt": 1_600, "lifetimeWarning": {"priorSecs": 600, "message": "soon"}, "canExtend": true, "extension": {"kind": "none"}},
      "tunnel": {"interface": "tun0", "ipv4": {"address": "10.8.0.12", "prefixLength": 32}, "gatewayIp": "192.0.2.10", "dns": [],
        "searchDomains": [], "splitDns": [], "includedRoutes": [], "excludedRoutes": [], "mtu": 1400, "truncated": false},
      "transport": "esp", "skipped": [], "signIn": "interactive"});
    let projected = project(json!({"kind": "reconnecting", "info": info, "retry": 1, "givesUpAt": 2_000}));
    let reconnecting = &projected["reconnecting"];
    assert_eq!(reconnecting["tunIface"], "tun0");
    assert_eq!(reconnecting["ipv4"], "10.8.0.12");
    assert_eq!(reconnecting["sessionInfo"]["userExpires"], 1_600);
    assert_eq!(reconnecting["sessionInfo"]["expiresInHuman"], "10m");
    assert_eq!(reconnecting["sessionInfo"]["allowExtendSession"], true);
    let decoded: v5::VpnState = serde_json::from_value(projected).unwrap();
    assert!(matches!(decoded, v5::VpnState::Reconnecting(_)));
  }
}
