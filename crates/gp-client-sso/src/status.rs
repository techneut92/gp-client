//! The status row and what each sign-in event leads to, without GTK.

use std::time::Duration;

use gp_protocol::{CertificateReason, FailureKind};
use gp_sso::ParseError;
use gp_sso::contract::{MAX_RESULT_LEN, RetryReason, SessionCookie, SsoData, SsoResult, SsoStrings};

use crate::end::{failed, note};

/// How long a page without sign-in data may go on to the next one before the window shows it.
pub const SETTLE: Duration = Duration::from_millis(1000);
pub const REVEAL_CAP: Duration = Duration::from_secs(10);
pub const RETRY_DELAY: Duration = Duration::from_secs(1);
pub const FIRST_LOAD_BOUND: Duration = Duration::from_secs(30);
/// How long a completed sign-in waits for its session cookies, which are only a convenience for the next one.
pub const COOKIES_BOUND: Duration = Duration::from_secs(1);

/// Core keeps at most 32 origins per identity, the first of a run being the portal and the identity provider.
const MAX_ORIGINS: usize = 32;
/// What gp-sso leaves of the result line for the origins, encoded as JSON.
const ORIGINS_ROOM: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
  /// No row, or the bypass notice when TLS errors are ignored.
  Idle,
  /// A relaunch, until its first web page commits.
  Starting,
  /// Try Again after a handshake failure, until the page finishes or its first load is overdue.
  Loading,
  /// The automatic retry on the first attempt, about to end the helper.
  Retrying,
  Failed,
  Rejected(String),
  Tls(TlsProblem),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsProblem {
  Certificate(CertificateReason),
  Handshake,
}

/// How complete the page was when it was read: at `Committed` a page may still be loading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
  Partial,
  Complete,
}

#[derive(Debug, PartialEq, Eq)]
#[must_use]
pub enum Action {
  None,
  Render,
  /// Render and present the window at once.
  Show,
  /// Render, and present the window if no load starts within the settle time.
  Settle,
  /// Render, and end with `retry` after the automatic retry delay.
  RetryLater(RetryReason),
  /// Render and load the same request again.
  Reload,
  Finish(Box<SsoResult>),
}

impl Status {
  /// Whether the sign-in still runs in the page: it takes sign-in data, and the page may navigate and ask for
  /// credentials. A decision that blocks the page, or the automatic retry, ends that.
  pub const fn accepts_auth_data(&self) -> bool {
    matches!(self, Self::Idle | Self::Starting | Self::Loading)
  }

  pub const fn blocks_page(&self) -> bool {
    matches!(self, Self::Failed | Self::Rejected(_) | Self::Tls(_))
  }

  pub const fn can_retry(&self) -> bool {
    matches!(
      self,
      Self::Failed | Self::Rejected(_) | Self::Tls(TlsProblem::Handshake)
    )
  }

  pub const fn can_cancel(&self) -> bool {
    self.blocks_page()
  }

  pub const fn is_busy(&self) -> bool {
    matches!(self, Self::Starting | Self::Loading | Self::Retrying)
  }
}

pub struct Machine {
  status: Status,
  relaunch: bool,
  /// Counts loads of the request: the first one, and each one again in place.
  loads: u32,
  /// Whether the latest load of the request still waits for the server's first answer.
  waiting: bool,
  origins: Vec<String>,
  /// The encoded length of `origins`.
  origins_len: usize,
  /// `host[:port]` of the URI the current failure relates to.
  server: Option<String>,
}

impl Machine {
  pub fn new(attempt: u8) -> Self {
    let relaunch = attempt > 1;
    Self {
      status: if relaunch { Status::Starting } else { Status::Idle },
      relaunch,
      loads: 0,
      waiting: false,
      origins: Vec::new(),
      origins_len: 0,
      server: None,
    }
  }

  pub const fn status(&self) -> &Status {
    &self.status
  }

  /// Records the origin of a main-frame navigation; only http(s) origins count, the first ones that fit the result.
  pub fn record(&mut self, origin: Option<String>) {
    let Some(origin) = origin else {
      return;
    };
    if self.origins.len() == MAX_ORIGINS || self.origins.contains(&origin) {
      return;
    }
    let len = serde_json::to_string(&origin).map_or(usize::MAX, |json| json.len() + 1);
    if len <= ORIGINS_ROOM - self.origins_len {
      self.origins_len += len;
      self.origins.push(origin);
    }
  }

  /// The request loads, at the start or again in place. On a relaunch the load is bounded until its server first
  /// answers (design 2.5), and the number returned is the one `first_load_overdue` takes for it. A first attempt waits
  /// for its server however long it takes, with the window shown at the reveal cap.
  pub fn request_loads(&mut self) -> Option<u32> {
    self.loads += 1;
    self.waiting = true;
    self.relaunch.then_some(self.loads)
  }

  /// The server answered: a web page committed (the helper's own POST form page does not count), or the server asks
  /// for credentials, which leaves the load to the user.
  pub fn answered(&mut self) -> Action {
    self.waiting = false;
    if self.status == Status::Starting {
      self.status = Status::Idle;
      return Action::Render;
    }
    Action::None
  }

  /// Load `load` of the request is at the first-load bound; `server` is the host it waits for. Only the latest load
  /// counts, and only while its server has not answered and nothing else decided.
  pub fn first_load_overdue(&mut self, load: u32, server: Option<String>) -> Action {
    if load != self.loads || !self.waiting || !matches!(self.status, Status::Idle | Status::Starting | Status::Loading)
    {
      return Action::None;
    }
    self.temporary(RetryReason::LoadFailed, server)
  }

  /// Sign-in data read from a callback, the response headers or the page.
  pub fn auth_data(&mut self, parsed: Result<SsoData, ParseError>, stage: Stage, server: Option<String>) -> Action {
    if !self.status.accepts_auth_data() {
      return Action::None;
    }
    match parsed {
      Ok(data) => Action::Finish(Box::new(SsoResult::Success {
        data,
        origins: self.origins.clone(),
        session_cookies: Vec::new(),
      })),
      Err(ParseError::NotFound) => match stage {
        Stage::Partial => Action::None,
        Stage::Complete => {
          if self.status == Status::Loading {
            self.status = Status::Idle;
          }
          Action::Settle
        }
      },
      Err(ParseError::Rejected(status)) => {
        self.server = server;
        self.status = Status::Rejected(status);
        Action::Show
      }
      Err(ParseError::TemporarilyUnavailable) => self.temporary(RetryReason::TemporarilyUnavailable, server),
      Err(ParseError::Invalid(reason)) => match stage {
        Stage::Partial => Action::None,
        Stage::Complete => Action::Finish(Box::new(failed(
          FailureKind::Protocol,
          format!("invalid sign-in data: {reason}"),
          server,
        ))),
      },
    }
  }

  pub fn load_failed(&mut self, handshake: bool, server: Option<String>) -> Action {
    if !self.status.accepts_auth_data() {
      return Action::None;
    }
    if handshake {
      self.server = server;
      self.status = Status::Tls(TlsProblem::Handshake);
      return Action::Show;
    }
    self.temporary(RetryReason::LoadFailed, server)
  }

  pub fn certificate_rejected(&mut self, reason: CertificateReason, server: Option<String>) -> Action {
    if !self.status.accepts_auth_data() {
      return Action::None;
    }
    self.server = server;
    self.status = Status::Tls(TlsProblem::Certificate(reason));
    Action::Show
  }

  pub fn retry_due(&self, reason: RetryReason) -> Action {
    Action::Finish(Box::new(SsoResult::Retry {
      reason,
      origins: self.origins.clone(),
    }))
  }

  /// Try again on a rejected sign-in reports the run's origins, which GP Client forgets before the relaunch (design
  /// 2.3). On a page that could not be loaded it reports none: the identity provider rejected nothing, so its session
  /// stays.
  pub fn try_again(&mut self) -> Action {
    match self.status {
      Status::Failed => Action::Finish(Box::new(SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins: Vec::new(),
      })),
      Status::Rejected(_) => self.retry_due(RetryReason::UserRequested),
      Status::Tls(TlsProblem::Handshake) => {
        self.status = Status::Loading;
        Action::Reload
      }
      _ => Action::None,
    }
  }

  pub fn cancel(&mut self) -> Action {
    let server = self.server.clone();
    let result = match &self.status {
      Status::Failed => failed(
        FailureKind::SignInLoadFailed,
        "the sign-in page could not be loaded",
        server,
      ),
      Status::Rejected(status) => SsoResult::Rejected {
        status: status.clone(),
        origins: self.origins.clone(),
      },
      Status::Tls(TlsProblem::Certificate(reason)) => failed(
        FailureKind::ServerCertificate { reason: *reason },
        format!("the server certificate was not accepted: {reason:?}"),
        server,
      ),
      Status::Tls(TlsProblem::Handshake) => failed(FailureKind::TlsHandshake, "the TLS handshake failed", server),
      _ => return Action::None,
    };
    Action::Finish(Box::new(result))
  }

  fn temporary(&mut self, reason: RetryReason, server: Option<String>) -> Action {
    self.server = server;
    if self.relaunch {
      self.status = Status::Failed;
      Action::Show
    } else {
      self.status = Status::Retrying;
      Action::RetryLater(reason)
    }
  }
}

/// A complete page read when the response headers announced a sign-in without valid data (`headers`): the page
/// decides, and the headers' error stands only when the page holds nothing.
pub fn page_or_headers(page: Result<SsoData, ParseError>, headers: Option<ParseError>) -> Result<SsoData, ParseError> {
  match (page, headers) {
    (Err(ParseError::NotFound), Some(headers)) => Err(headers),
    (page, _) => page,
  }
}

/// The message of the status row, and the reason below it.
pub fn texts<'a>(
  status: &Status,
  strings: &'a SsoStrings,
  ignore_tls_errors: bool,
) -> (Option<&'a str>, Option<&'a str>) {
  let (message, reason) = match status {
    Status::Idle if ignore_tls_errors => (&strings.status_cert_bypassed, None),
    Status::Idle => return (None, None),
    Status::Starting | Status::Retrying => (&strings.status_restarting, None),
    Status::Loading => (&strings.status_loading, None),
    Status::Failed => (&strings.status_failed, None),
    Status::Rejected(_) => (&strings.status_rejected, None),
    Status::Tls(TlsProblem::Handshake) => (&strings.status_tls_handshake, Some(&strings.tls_reason_handshake)),
    Status::Tls(TlsProblem::Certificate(reason)) => (
      &strings.status_tls_identity,
      Some(match reason {
        CertificateReason::Expired => &strings.tls_reason_expired,
        CertificateReason::NotYetValid => &strings.tls_reason_not_yet_valid,
        CertificateReason::Untrusted => &strings.tls_reason_untrusted,
        CertificateReason::HostnameMismatch => &strings.tls_reason_hostname,
        CertificateReason::Invalid => &strings.tls_reason_invalid,
      }),
    ),
  };
  (Some(message), reason.map(String::as_str))
}

/// Adds the cookies to a success, unless its line would then be longer than the GUI reads.
pub fn add_session_cookies(result: &mut SsoResult, cookies: Vec<SessionCookie>) {
  let SsoResult::Success { session_cookies, .. } = result else {
    return;
  };
  *session_cookies = cookies;
  let fits = serde_json::to_vec(result).is_ok_and(|line| line.len() < MAX_RESULT_LEN);
  if let SsoResult::Success { session_cookies, .. } = result
    && !fits
  {
    note!(
      "{} session cookies are too long to keep for the next sign-in",
      session_cookies.len()
    );
    session_cookies.clear();
  }
}

#[cfg(test)]
mod tests {
  use gp_protocol::Secret;
  use gp_sso::contract::{CompletionSource, SameSite};
  use gp_sso::{InvalidReason, MAX_TOKEN_LEN, MAX_VALUE_LEN};

  use super::*;

  fn data() -> SsoData {
    SsoData {
      username: "user".into(),
      prelogin_cookie: Some(Secret::from("cookie-ABCDEF")),
      portal_userauthcookie: None,
      token: None,
      source: CompletionSource::Body,
    }
  }

  fn finished(action: Action) -> SsoResult {
    match action {
      Action::Finish(result) => *result,
      other => panic!("expected a result, got {other:?}"),
    }
  }

  fn idp() -> Option<String> {
    Some("idp.example.com".into())
  }

  #[test]
  fn data_finishes_with_the_origins() {
    let mut machine = Machine::new(1);
    machine.record(Some("https://vpn.example.com".into()));
    machine.record(Some("https://idp.example.com".into()));
    machine.record(Some("https://vpn.example.com".into()));
    machine.record(None);
    let SsoResult::Success { origins, .. } = finished(machine.auth_data(Ok(data()), Stage::Partial, None)) else {
      panic!("not a success");
    };
    assert_eq!(origins, ["https://vpn.example.com", "https://idp.example.com"]);
  }

  #[test]
  fn origins_keep_the_first_ones_that_fit_the_result_line() {
    let mut short = Machine::new(1);
    for n in 0..40 {
      short.record(Some(format!("https://host{n}.example.com")));
    }
    assert_eq!(short.origins.len(), MAX_ORIGINS);
    assert_eq!(short.origins[MAX_ORIGINS - 1], "https://host31.example.com");

    let mut long = Machine::new(1);
    long.record(Some("https://vpn.example.com".into()));
    for n in 0..MAX_ORIGINS {
      long.record(Some(format!("https://{}{n}.example.com", "a".repeat(4000))));
    }
    assert!(long.origins.len() < MAX_ORIGINS, "{}", long.origins.len());
    let quotes = "\"".repeat(MAX_VALUE_LEN);
    let largest = SsoData {
      username: quotes.clone(),
      prelogin_cookie: Some(Secret::from(quotes.as_str())),
      portal_userauthcookie: Some(Secret::from(quotes.as_str())),
      token: Some(Secret::from("\"".repeat(MAX_TOKEN_LEN).as_str())),
      source: CompletionSource::Headers,
    };
    let result = finished(long.auth_data(Ok(largest), Stage::Complete, None));
    let SsoResult::Success { origins, .. } = &result else {
      panic!("not a success");
    };
    assert_eq!(origins[0], "https://vpn.example.com");
    let line = serde_json::to_string(&result).unwrap();
    assert!(line.len() < MAX_RESULT_LEN, "{} bytes", line.len());
  }

  #[test]
  fn session_cookies_that_make_the_line_too_long_are_left_out() {
    let cookie = |value: String| SessionCookie {
      name: "session".into(),
      value: Secret::new(value),
      domain: "idp.example.com".into(),
      path: "/".into(),
      secure: true,
      http_only: true,
      same_site: SameSite::Lax,
    };
    for (length, kept) in [(10, 1), (MAX_RESULT_LEN, 0)] {
      let mut result = finished(Machine::new(1).auth_data(Ok(data()), Stage::Complete, None));
      add_session_cookies(&mut result, vec![cookie("x".repeat(length))]);
      let SsoResult::Success { session_cookies, .. } = result else {
        panic!("not a success");
      };
      assert_eq!(session_cookies.len(), kept);
    }
  }

  #[test]
  fn a_page_without_data_settles_only_when_complete() {
    let mut machine = Machine::new(1);
    assert_eq!(
      machine.auth_data(Err(ParseError::NotFound), Stage::Partial, None),
      Action::None
    );
    assert_eq!(
      machine.auth_data(Err(ParseError::NotFound), Stage::Complete, None),
      Action::Settle
    );
    assert_eq!(machine.status(), &Status::Idle);
  }

  #[test]
  fn invalid_data_waits_for_the_complete_page() {
    let mut machine = Machine::new(1);
    let invalid = || Err(ParseError::Invalid(InvalidReason::MissingCookie));
    assert_eq!(machine.auth_data(invalid(), Stage::Partial, idp()), Action::None);
    let SsoResult::Failed { failure } = finished(machine.auth_data(invalid(), Stage::Complete, idp())) else {
      panic!("not a failure");
    };
    assert_eq!(failure.kind, FailureKind::Protocol);
    assert_eq!(failure.server, idp());
  }

  #[test]
  fn the_page_decides_over_invalid_headers() {
    let invalid = || Some(ParseError::Invalid(InvalidReason::MissingCookie));
    assert_eq!(page_or_headers(Ok(data()), invalid()), Ok(data()));
    assert_eq!(
      page_or_headers(Err(ParseError::Rejected("-1".into())), invalid()),
      Err(ParseError::Rejected("-1".into()))
    );
    assert_eq!(
      page_or_headers(Err(ParseError::NotFound), invalid()),
      Err(invalid().unwrap())
    );
    assert_eq!(
      page_or_headers(Err(ParseError::NotFound), None),
      Err(ParseError::NotFound)
    );
  }

  #[test]
  fn temporary_failures_retry_once_automatically() {
    let mut first = Machine::new(1);
    assert_eq!(
      first.auth_data(Err(ParseError::TemporarilyUnavailable), Stage::Partial, idp()),
      Action::RetryLater(RetryReason::TemporarilyUnavailable)
    );
    assert!(!first.status().accepts_auth_data());
    assert_eq!(first.auth_data(Ok(data()), Stage::Complete, None), Action::None);
    assert_eq!(
      finished(first.retry_due(RetryReason::TemporarilyUnavailable)),
      SsoResult::Retry {
        reason: RetryReason::TemporarilyUnavailable,
        origins: vec![]
      }
    );

    let mut first = Machine::new(1);
    assert_eq!(
      first.load_failed(false, idp()),
      Action::RetryLater(RetryReason::LoadFailed)
    );
  }

  #[test]
  fn a_relaunch_shows_failed_with_its_choices() {
    let mut second = Machine::new(2);
    assert_eq!(second.status(), &Status::Starting);
    assert!(second.status().accepts_auth_data());
    assert_eq!(second.load_failed(false, idp()), Action::Show);
    assert_eq!(second.status(), &Status::Failed);
    assert!(second.status().can_retry() && second.status().can_cancel() && second.status().blocks_page());
    let mut retried = Machine::new(2);
    retried.record(Some("https://vpn.example.com".into()));
    retried.record(Some("https://idp.example.com".into()));
    let _ = retried.auth_data(Err(ParseError::TemporarilyUnavailable), Stage::Partial, idp());
    assert_eq!(
      finished(retried.try_again()),
      SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins: vec![]
      }
    );
    let SsoResult::Failed { failure } = finished(second.cancel()) else {
      panic!("not a failure");
    };
    assert_eq!(failure.kind, FailureKind::SignInLoadFailed);
    assert_eq!(failure.server, idp());
  }

  #[test]
  fn a_relaunch_commits_into_idle_or_fails_when_overdue() {
    let mut second = Machine::new(2);
    let load = second.request_loads().unwrap();
    assert_eq!(second.answered(), Action::Render);
    assert_eq!(second.status(), &Status::Idle);
    assert_eq!(second.first_load_overdue(load, None), Action::None);
    let mut stalled = Machine::new(2);
    let load = stalled.request_loads().unwrap();
    assert_eq!(stalled.first_load_overdue(load, idp()), Action::Show);
    assert_eq!(stalled.status(), &Status::Failed);
    let mut deciding = Machine::new(2);
    let load = deciding.request_loads().unwrap();
    let _ = deciding.certificate_rejected(CertificateReason::Expired, idp());
    assert_eq!(deciding.first_load_overdue(load, idp()), Action::None);
  }

  /// Design 2.5 bounds only a relaunch: a first attempt waits for a slow server, its first load and a load again
  /// after a handshake failure alike.
  #[test]
  fn a_first_attempt_waits_for_its_server() {
    let mut first = Machine::new(1);
    assert_eq!(first.request_loads(), None);
    assert_eq!(first.load_failed(true, idp()), Action::Show);
    assert_eq!(first.try_again(), Action::Reload);
    assert_eq!(first.request_loads(), None);
    assert_eq!(first.status(), &Status::Loading);
  }

  /// A credentials prompt holds the load for the user, however long they take.
  #[test]
  fn a_credentials_prompt_answers_the_first_load() {
    let mut prompted = Machine::new(2);
    let load = prompted.request_loads().unwrap();
    let _ = prompted.answered();
    assert_eq!(prompted.status(), &Status::Idle);
    assert_eq!(prompted.first_load_overdue(load, idp()), Action::None);
  }

  /// On a relaunch, Try again after a handshake failure loads the request again under a bound of its own: the first
  /// load's bound no longer counts, and an overdue reload ends as an overdue first load does.
  #[test]
  fn try_again_after_a_handshake_failure_is_bounded_again() {
    let mut machine = Machine::new(2);
    let first = machine.request_loads().unwrap();
    assert_eq!(machine.load_failed(true, idp()), Action::Show);
    assert_eq!(machine.first_load_overdue(first, idp()), Action::None);
    assert_eq!(machine.try_again(), Action::Reload);
    let again = machine.request_loads().unwrap();
    assert_eq!(machine.first_load_overdue(first, idp()), Action::None);
    assert_eq!(machine.status(), &Status::Loading);
    assert_eq!(machine.first_load_overdue(again, idp()), Action::Show);
    assert_eq!(machine.status(), &Status::Failed);
    let mut answered = Machine::new(2);
    let _ = answered.load_failed(true, idp());
    let _ = answered.try_again();
    let again = answered.request_loads().unwrap();
    let _ = answered.answered();
    assert_eq!(answered.first_load_overdue(again, idp()), Action::None);
  }

  #[test]
  fn rejected_offers_try_again_and_cancel() {
    let mut machine = Machine::new(1);
    machine.record(Some("https://idp.example.com".into()));
    assert_eq!(
      machine.auth_data(Err(ParseError::Rejected("-1".into())), Stage::Partial, idp()),
      Action::Show
    );
    assert_eq!(machine.auth_data(Ok(data()), Stage::Complete, None), Action::None);
    assert_eq!(
      finished(machine.cancel()),
      SsoResult::Rejected {
        status: "-1".into(),
        origins: vec!["https://idp.example.com".into()]
      }
    );
    assert_eq!(
      finished(machine.try_again()),
      SsoResult::Retry {
        reason: RetryReason::UserRequested,
        origins: vec!["https://idp.example.com".into()]
      }
    );
  }

  #[test]
  fn tls_states() {
    let mut machine = Machine::new(1);
    assert_eq!(
      machine.certificate_rejected(CertificateReason::Expired, idp()),
      Action::Show
    );
    assert!(!machine.status().can_retry() && machine.status().can_cancel());
    assert_eq!(machine.try_again(), Action::None);
    let SsoResult::Failed { failure } = finished(machine.cancel()) else {
      panic!("not a failure");
    };
    assert_eq!(
      failure.kind,
      FailureKind::ServerCertificate {
        reason: CertificateReason::Expired
      }
    );

    let mut handshake = Machine::new(1);
    assert_eq!(handshake.load_failed(true, idp()), Action::Show);
    assert_eq!(handshake.try_again(), Action::Reload);
    assert_eq!(handshake.status(), &Status::Loading);
    assert_eq!(
      handshake.auth_data(Err(ParseError::NotFound), Stage::Complete, None),
      Action::Settle
    );
    assert_eq!(handshake.status(), &Status::Idle);
    let _ = handshake.load_failed(true, idp());
    let SsoResult::Failed { failure } = finished(handshake.cancel()) else {
      panic!("not a failure");
    };
    assert_eq!(failure.kind, FailureKind::TlsHandshake);
  }

  #[test]
  fn idle_states_offer_no_buttons() {
    for status in [Status::Idle, Status::Starting, Status::Loading, Status::Retrying] {
      assert!(
        !status.can_retry() && !status.can_cancel() && !status.blocks_page(),
        "{status:?}"
      );
    }
    let mut machine = Machine::new(1);
    assert_eq!(machine.cancel(), Action::None);
    assert_eq!(machine.try_again(), Action::None);
  }
}
