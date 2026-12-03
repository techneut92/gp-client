//! What the snapshot shows for a backend state (design 1.5): the phase, the footer step and the
//! backend's own challenges. The GUI-side step, when one runs, wins over the backend's.

use super::snapshot::{Challenge, GatewayRow, Latency, Phase, Step};
use crate::protocol::{AuthStep, Gateway, GatewayTry, VpnState};

pub(super) fn phase(state: &VpnState) -> Phase {
  match state {
    VpnState::Disconnected { .. } => Phase::Idle,
    VpnState::Authenticating { .. }
    | VpnState::MfaChallenge { .. }
    | VpnState::GatewaySelect { .. }
    | VpnState::AuthRequired { .. } => Phase::Authenticating,
    VpnState::Connecting { .. } => Phase::Connecting,
    VpnState::Connected { .. } => Phase::Connected,
    VpnState::Reconnecting { retry, gives_up_at, .. } => Phase::Reconnecting {
      retry: *retry,
      gives_up_at: *gives_up_at,
    },
    VpnState::Disconnecting { cancelling } => Phase::Disconnecting {
      cancelling: *cancelling,
    },
  }
}

fn trying(gateway: Option<&Gateway>, trying: GatewayTry) -> Step {
  Step::TryingGateway {
    name: gateway.map(|g| g.name.clone()).unwrap_or_default(),
    index: trying.index,
    total: trying.total,
  }
}

/// The one step function of the 1.5 table.
pub(super) fn step(local: Option<&Step>, state: Option<&VpnState>) -> Option<Step> {
  if let Some(local) = local {
    return Some(local.clone());
  }
  match state? {
    VpnState::Authenticating {
      gateway,
      trying: Some(t),
      ..
    } => Some(trying(gateway.as_ref(), *t)),
    VpnState::Connecting {
      gateway,
      trying: Some(t),
      ..
    } => Some(trying(Some(gateway), *t)),
    VpnState::Authenticating { step, .. } => Some(match step {
      AuthStep::Prelogin => Step::CheckingPortal,
      AuthStep::PortalConfig => Step::GettingGateways,
      AuthStep::GatewayLogin => Step::SigningInToGateway,
      AuthStep::SavedSignIn => Step::UsingSavedSignIn,
    }),
    VpnState::Connecting { trying: None, .. } => Some(Step::BringingUpTunnel),
    _ => None,
  }
}

/// The challenges the backend asks for itself; `latencies` fill the gateway rows.
pub(super) fn challenge(state: &VpnState, latencies: &[Latency]) -> Option<Challenge> {
  match state {
    VpnState::MfaChallenge { prompt_id, message, .. } => Some(Challenge::Mfa {
      prompt_id: *prompt_id,
      message: message.clone(),
    }),
    VpnState::GatewaySelect {
      prompt_id,
      preferred,
      gateways,
      ..
    } => Some(Challenge::Gateway {
      prompt_id: *prompt_id,
      preferred: preferred.clone(),
      gateways: gateways
        .iter()
        .enumerate()
        .map(|(i, gateway)| GatewayRow {
          gateway: gateway.clone(),
          latency: latencies.get(i).copied().unwrap_or(Latency::Pending),
        })
        .collect(),
    }),
    _ => None,
  }
}

/// The prompt id of a state that asks something, for telling a new prompt from a repeated state.
pub(super) fn prompt_id(state: &VpnState) -> Option<u64> {
  match state {
    VpnState::MfaChallenge { prompt_id, .. }
    | VpnState::GatewaySelect { prompt_id, .. }
    | VpnState::AuthRequired { prompt_id, .. } => Some(*prompt_id),
    _ => None,
  }
}

/// Whether `next` is the same step as `previous`, so GUI-side work for it stays.
pub(super) fn same_step(previous: Option<&VpnState>, next: &VpnState) -> bool {
  previous.is_some_and(|p| std::mem::discriminant(p) == std::mem::discriminant(next) && prompt_id(p) == prompt_id(next))
}

pub(super) fn is_active(state: &VpnState) -> bool {
  !matches!(state, VpnState::Disconnected { .. })
}

#[cfg(test)]
mod tests {
  use super::*;

  fn gateway(name: &str) -> Gateway {
    Gateway {
      name: name.into(),
      address: format!("{}.example.com", name.to_ascii_lowercase()),
    }
  }

  fn auth(step: AuthStep, trying: Option<GatewayTry>) -> VpnState {
    VpnState::Authenticating {
      portal: "vpn.example.com".into(),
      step,
      gateway: Some(gateway("EU-West")),
      trying,
    }
  }

  #[test]
  fn steps_follow_the_table() {
    let t = GatewayTry { index: 2, total: 3 };
    let cases = [
      (auth(AuthStep::Prelogin, None), Some(Step::CheckingPortal)),
      (auth(AuthStep::PortalConfig, None), Some(Step::GettingGateways)),
      (auth(AuthStep::GatewayLogin, None), Some(Step::SigningInToGateway)),
      (auth(AuthStep::SavedSignIn, None), Some(Step::UsingSavedSignIn)),
      (
        auth(AuthStep::GatewayLogin, Some(t)),
        Some(Step::TryingGateway {
          name: "EU-West".into(),
          index: 2,
          total: 3,
        }),
      ),
      (
        VpnState::Connecting {
          portal: "vpn.example.com".into(),
          gateway: gateway("US-East"),
          trying: Some(t),
        },
        Some(Step::TryingGateway {
          name: "US-East".into(),
          index: 2,
          total: 3,
        }),
      ),
      (
        VpnState::Connecting {
          portal: "vpn.example.com".into(),
          gateway: gateway("US-East"),
          trying: None,
        },
        Some(Step::BringingUpTunnel),
      ),
      (
        VpnState::MfaChallenge {
          prompt_id: 1,
          portal: "vpn.example.com".into(),
          gateway: None,
          message: String::new(),
        },
        None,
      ),
    ];
    for (state, expected) in cases {
      assert_eq!(step(None, Some(&state)), expected, "{state:?}");
    }
    assert_eq!(
      step(Some(&Step::SigningIn), Some(&auth(AuthStep::GatewayLogin, None))),
      Some(Step::SigningIn)
    );
    assert_eq!(step(None, None), None);
  }

  #[test]
  fn gateway_rows_carry_latencies() {
    let state = VpnState::GatewaySelect {
      prompt_id: 4,
      portal: "vpn.example.com".into(),
      preferred: "eu-west.example.com".into(),
      gateways: vec![gateway("EU-West"), gateway("US-East")],
    };
    let Some(Challenge::Gateway { gateways, .. }) = challenge(&state, &[Latency::Millis(12)]) else {
      panic!("no gateway challenge");
    };
    assert_eq!(gateways[0].latency, Latency::Millis(12));
    assert_eq!(gateways[1].latency, Latency::Pending);
  }
}
