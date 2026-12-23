//! The backend on Windows, over a named pipe. There is no service for Windows yet, so no value of these
//! types exists: `connect` fails, and the rest is what the session needs of the pipe.

use std::convert::Infallible;
use std::io::{Error, ErrorKind};

use super::{Activation, BackendEvent, CallError, GateRead, ProxyBackend};
use crate::protocol::{
  AuthPrompt, ConnectAuthRequest, ProbeReply, ProbeRequest, PromptAnswer, SavedSignIn, ServiceState, TunnelStatistics,
};
use crate::runtime::Bus;

/// A place in what this connection received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Position(u64);

pub(crate) struct Events(Infallible);

impl Events {
  pub(crate) async fn next(&mut self) -> Option<BackendEvent> {
    match self.0 {}
  }
}

#[derive(Clone)]
pub(crate) struct Backend(Infallible);

impl Backend {
  pub(crate) async fn connect(_bus: &Bus) -> std::io::Result<Self> {
    Err(Error::new(
      ErrorKind::Unsupported,
      "there is no service for Windows yet",
    ))
  }

  pub(crate) async fn events(&self) -> (Events, Option<String>) {
    match self.0 {}
  }

  pub(crate) async fn gate(&self, _activation: Activation) -> Option<GateRead> {
    match self.0 {}
  }

  pub(crate) async fn takes_proxy(&self) -> Result<ProxyBackend, CallError> {
    match self.0 {}
  }

  pub(crate) async fn probe(&self, _request: &ProbeRequest) -> Result<ProbeReply, CallError> {
    match self.0 {}
  }

  pub(crate) async fn connect_auth(&self, _request: &ConnectAuthRequest) -> Result<(u64, Option<String>), CallError> {
    match self.0 {}
  }

  pub(crate) async fn disconnect(&self) -> Result<(), CallError> {
    match self.0 {}
  }

  pub(crate) async fn answer(&self, _prompt_id: u64, _answer: &PromptAnswer) -> Result<(), CallError> {
    match self.0 {}
  }

  pub(crate) async fn extend_session(&self) -> Result<(), CallError> {
    match self.0 {}
  }

  pub(crate) async fn take_issued_sign_in(&self, _attempt: u64) -> Result<Option<SavedSignIn>, CallError> {
    match self.0 {}
  }

  pub(crate) async fn prompt_details(&self, _prompt_id: u64) -> Result<AuthPrompt, CallError> {
    match self.0 {}
  }

  pub(crate) async fn state(&self, _owner: &str) -> Result<(ServiceState, Position), CallError> {
    match self.0 {}
  }

  pub(crate) async fn statistics(&self) -> Result<Option<TunnelStatistics>, CallError> {
    match self.0 {}
  }

  pub(crate) async fn vpnc_scripts(&self) -> Result<Vec<String>, CallError> {
    match self.0 {}
  }
}
