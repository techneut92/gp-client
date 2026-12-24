//! The session actor (design 1.7): one task for the life of the process that owns the backend connection,
//! the current attempt and its job. It is the only writer of [`ConnSnapshot`] and of the backend gate.
//! Calls that change the backend's state are awaited here, one at a time, so a cancel that arrives
//! during `ConnectAuth` is handled after its reply (R2). Beside it, [`inbox`] reads the commands and the
//! backend's events all the time and hands them over in order.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::jobs::{self, Input, JobCtx, JobEnd, JobEvent, Prepared, write_back};
use super::notices::{self, Edge, Edges, Key};
use super::snapshot::{Challenge, ConnSnapshot, CoreEvent, GatewaySignInPrompt, IdentitySummary, Latency, Phase, Step};
use super::{ChallengeAnswer, Notice, ProbeForm, ProbeOutcome, ProxyRefusal, SessionCommand, view};
use crate::backend::{Activation, Backend, BackendEvent, CallError, Events, GateRead, Position, internal};
use crate::identity::{AuthMethod, GatewayModeSetting, Identity, StoredGateway, StoredSignIn};
use crate::protocol::{
  AuthCredential, AuthPrompt, AuthPromptKind, ClientCertificate, ConnectedInfo, DisconnectReason, Extension, Failure,
  FailureKind, Gateway, ProbeReply, ProbeRequest, PromptAnswer, Secret, ServiceState, SignInUse, TunnelStatistics,
  VpnState,
};
use crate::runtime::CoreState;
use crate::sso::helper::OneHelper;
use crate::sso::{Prompt, Tries};
use crate::system::BackendGate;

const STATISTICS_EVERY: Duration = Duration::from_secs(2);
const QUIT_CAP: Duration = Duration::from_secs(3);
/// The longest sleep before the session warning looks at the wall clock again: tokio's clock stops
/// during suspend.
const WARNING_RECHECK: Duration = Duration::from_secs(30);
/// For the log, and the detail of a command that finds no backend, which the footer log shows.
const NO_BACKEND: &str = if cfg!(windows) {
  "no connection to the backend"
} else {
  "no D-Bus connection to the backend"
};
/// For the log, and the detail of an attempt that ends with the backend.
const BACKEND_LEFT: &str = if cfg!(windows) {
  "the backend stopped"
} else {
  "the backend left the bus"
};
const BACKEND_CAME: &str = if cfg!(windows) {
  "connected to the backend as"
} else {
  "the backend is on the bus as"
};
const CONNECTION_LOST: &str = if cfg!(windows) {
  "nothing looks for the backend any more"
} else {
  "the D-Bus connection closed"
};

fn now_secs() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs()
}

#[derive(Default)]
struct Local {
  step: Option<Step>,
  challenge: Option<Challenge>,
}

/// The phase, step and challenge of a snapshot.
type Shown = (Phase, Option<Step>, Option<Challenge>);

/// One GUI attempt, from the connect command to its end; a saved sign-in rejected and replaced by an
/// interactive one stays the same attempt.
struct Attempt {
  /// The copy taken at connect; `None` for an attempt found running at the backend.
  identity: Option<Identity>,
  /// The backend's attempt id, once `ConnectAuth` answered.
  id: Option<u64>,
  /// The backend's unique name then.
  owner: String,
  state: Option<VpnState>,
  local: Local,
  cancelling: bool,
  disconnect_sent: bool,
  /// How the attempt ends when the backend's `Disconnected` arrives, for an end the GUI decided.
  pending_end: Option<DisconnectReason>,
  /// With `pending_end`: why the proxy ended it.
  refused: Option<ProxyRefusal>,
  saved: bool,
  saved_retry_done: bool,
  password_sent: bool,
  retry: Option<Tries>,
  connected_once: bool,
  sign_in_taken: bool,
  gateway_rewritten: bool,
  latencies: Vec<Latency>,
}

impl Attempt {
  fn new(identity: Option<Identity>) -> Self {
    Self {
      identity,
      id: None,
      owner: String::new(),
      state: None,
      local: Local::default(),
      cancelling: false,
      disconnect_sent: false,
      pending_end: None,
      refused: None,
      saved: false,
      saved_retry_done: false,
      password_sent: false,
      retry: None,
      connected_once: false,
      sign_in_taken: false,
      gateway_rewritten: false,
      latencies: Vec::new(),
    }
  }

  fn connected(&self) -> Option<&ConnectedInfo> {
    match self.state.as_ref()? {
      VpnState::Connected { info } | VpnState::Reconnecting { info, .. } => Some(info),
      _ => None,
    }
  }

  /// Found running at the backend: shown, never answered, extended or notified, and stopped only by the
  /// user's disconnect.
  fn adopted(&self) -> bool {
    self.identity.is_none()
  }

  /// What the snapshot shows (design 1.5).
  fn shown(&self) -> Shown {
    if self.cancelling && !matches!(self.state, Some(VpnState::Disconnecting { .. })) {
      let phase = Phase::Disconnecting {
        cancelling: !self.connected_once,
      };
      return (phase, None, None);
    }
    let phase = self.state.as_ref().map_or(Phase::Preparing, view::phase);
    let step = view::step(self.local.step.as_ref(), self.state.as_ref());
    let challenge = if self.adopted() {
      None
    } else {
      self
        .local
        .challenge
        .clone()
        .or_else(|| self.state.as_ref().and_then(|s| view::challenge(s, &self.latencies)))
    };
    (phase, step, challenge)
  }
}

enum JobKind {
  Prepare,
  Gateway,
}

struct Job {
  generation: u64,
  kind: JobKind,
  cancel: CancellationToken,
  inputs: mpsc::UnboundedSender<Input>,
}

struct Ping {
  prompt_id: u64,
  index: usize,
  latency: Latency,
}

struct Warning {
  at: Instant,
  /// Unix seconds.
  due: u64,
  key: Key,
  expires_at: u64,
}

fn warning_wait(due: u64, now: u64) -> Duration {
  Duration::from_secs(due.saturating_sub(now)).min(WARNING_RECHECK)
}

/// Counted from now when the actor was held past the planned time: missed polls are skipped, not sent
/// back to back.
fn next_poll(planned: Instant, now: Instant) -> Instant {
  planned.max(now) + STATISTICS_EVERY
}

/// Whether a sign-in issued to `copy`, the identity as the attempt took it, belongs on `stored`: as
/// [`Identity::reconcile`] keeps one across an edit from `copy` to `stored` (6.3 rule 7), so only while
/// `stored` remembers sign-ins for the same portal, user, method and certificate.
fn keeps_sign_in(stored: &Identity, copy: &Identity) -> bool {
  let mut kept = stored.clone();
  kept.reconcile(Some(&Identity {
    saved_sign_in: Some(StoredSignIn::default()),
    ..copy.clone()
  }));
  kept.saved_sign_in.is_some()
}

/// The last `State()` reply applied: its owner, where it was received and what it said. That owner's
/// signals received before it are older, unless the backend sent one between reading its state and
/// sending the reply (3.7): one that says something else gets a `State()` of its own once the inbox is
/// read.
struct Barrier<P> {
  owner: String,
  at: P,
  state: ServiceState,
}

/// What a state from `owner`, received at `at`, does after the barrier.
#[derive(Debug, PartialEq, Eq)]
enum Received {
  Apply,
  Older,
  /// Older, but not what the reply said: possibly newer than the reply.
  OlderAndDifferent,
}

impl<P: PartialOrd> Barrier<P> {
  fn received(barrier: Option<&Self>, owner: &str, at: &P, state: &ServiceState) -> Received {
    match barrier {
      Some(b) if b.owner == owner && *at < b.at => {
        if *state == b.state {
          Received::Older
        } else {
          Received::OlderAndDifferent
        }
      }
      _ => Received::Apply,
    }
  }
}

struct Actor {
  core: Arc<CoreState>,
  backend: Option<Backend>,
  owner: Option<String>,
  gate: Option<BackendGate>,
  seq: u64,
  identity_name: Option<String>,
  has_proxy: bool,
  ended: Option<DisconnectReason>,
  proxy_refused: Option<ProxyRefusal>,
  attempt: Option<Attempt>,
  job: Option<Job>,
  generation: u64,
  job_tx: mpsc::UnboundedSender<(u64, JobEvent)>,
  ping_tx: mpsc::UnboundedSender<Ping>,
  edges: Edges,
  details_open: bool,
  statistics_at: Option<Instant>,
  statistics: Option<TunnelStatistics>,
  warning: Option<Warning>,
  quit: Option<oneshot::Sender<()>>,
  vpnc_key: Option<Vec<IdentitySummary>>,
  barrier: Option<Barrier<Position>>,
  /// An attempt of this app's ended before the backend gave it an id, while it ignored the states of
  /// any other; `State()` shows what runs now.
  resync_due: bool,
  /// On Windows, this app's attempt that ended with its connection. The backend can run on, and then still ends
  /// it: until it is done, that is no attempt of another client. A new backend on the bus never has it.
  left: Option<u64>,
  /// A state older than the last `State()` reply said something else; `State()` follows once the
  /// inbox holds nothing more.
  recheck_due: bool,
  /// Cancelling commands [`inbox`] handed over; more than `cancels_seen` means one waits behind the
  /// current call.
  cancels: Arc<AtomicU64>,
  cancels_seen: u64,
  /// One sign-in helper at a time (2.1), also across jobs.
  one_helper: Arc<OneHelper>,
}

/// What [`inbox`] hands the actor, in the order it arrived.
enum Inbox {
  Command(SessionCommand),
  Backend(BackendEvent),
  /// The connection to the backend is gone for good.
  Lost,
}

enum Wake {
  Inbox(Inbox),
  Job(u64, JobEvent),
  Ping(Ping),
  Statistics,
  Warning,
  App,
}

async fn next(events: &mut Option<Events>) -> Option<BackendEvent> {
  match events {
    Some(events) => events.next().await,
    None => std::future::pending().await,
  }
}

async fn at(instant: Option<Instant>) {
  match instant {
    Some(instant) => tokio::time::sleep_until(instant).await,
    None => std::future::pending().await,
  }
}

/// Reads the commands and the events for the life of the session, also while the actor awaits a call:
/// a queue of events that fills stops the connection's reader, and with it the reply the actor waits
/// for. Starts before the connection, so a quit is bounded to [`QUIT_CAP`] also while the bus does not
/// answer, and reads the events once they arrive. Counts the cancels it hands over.
async fn inbox(
  mut commands: mpsc::UnboundedReceiver<SessionCommand>,
  arriving: oneshot::Receiver<Events>,
  actor: mpsc::UnboundedSender<Inbox>,
  cancels: Arc<AtomicU64>,
) {
  let mut arriving = Some(arriving);
  let mut events = None;
  loop {
    let item = tokio::select! {
      biased;
      arrived = async { arriving.as_mut().expect("guarded").await }, if arriving.is_some() => {
        arriving = None;
        events = arrived.ok();
        continue;
      }
      event = next(&mut events) => match event {
        Some(event) => Inbox::Backend(event),
        None => {
          events = None;
          Inbox::Lost
        }
      },
      command = commands.recv() => {
        let Some(command) = command else { break };
        if command.cancels() {
          cancels.fetch_add(1, Ordering::SeqCst);
        }
        match command {
          SessionCommand::Quit { reply } => Inbox::Command(SessionCommand::Quit { reply: capped(reply) }),
          command => Inbox::Command(command),
        }
      }
    };
    if actor.send(item).is_err() {
      break;
    }
  }
}

/// The reply the actor answers or drops, while `reply` is answered after [`QUIT_CAP`] at the latest.
fn capped(reply: oneshot::Sender<()>) -> oneshot::Sender<()> {
  let (done, answered) = oneshot::channel();
  tokio::spawn(async move {
    if tokio::time::timeout(QUIT_CAP, answered).await.is_err() {
      tracing::info!("quitting before the backend confirmed the disconnect");
    }
    let _ = reply.send(());
  });
  done
}

pub(super) async fn run(core: Arc<CoreState>, commands: mpsc::UnboundedReceiver<SessionCommand>) {
  let (job_tx, mut job_rx) = mpsc::unbounded_channel();
  let (ping_tx, mut ping_rx) = mpsc::unbounded_channel();
  let mut app = core.app.subscribe();
  let (inbox_tx, mut inbox_rx) = mpsc::unbounded_channel();
  let (events_tx, events_rx) = oneshot::channel();
  let cancels = Arc::new(AtomicU64::new(0));
  tokio::spawn(inbox(commands, events_rx, inbox_tx, Arc::clone(&cancels)));
  let backend = Backend::connect(&core.options.bus)
    .await
    .inspect_err(|e| tracing::error!("{NO_BACKEND}: {e}"))
    .ok();
  let owner = match &backend {
    Some(backend) => {
      let (events, owner) = backend.events().await;
      let _ = events_tx.send(events);
      owner
    }
    None => {
      drop(events_tx);
      None
    }
  };
  let mut actor = Actor {
    core,
    backend,
    owner,
    gate: None,
    seq: 0,
    identity_name: None,
    has_proxy: false,
    ended: None,
    proxy_refused: None,
    attempt: None,
    job: None,
    generation: 0,
    job_tx,
    ping_tx,
    edges: Edges::default(),
    details_open: false,
    statistics_at: None,
    statistics: None,
    warning: None,
    quit: None,
    vpnc_key: None,
    barrier: None,
    resync_due: false,
    left: None,
    recheck_due: false,
    cancels,
    cancels_seen: 0,
    one_helper: Arc::new(OneHelper::default()),
  };
  actor.start().await;
  loop {
    let wake = tokio::select! {
      item = inbox_rx.recv() => match item {
        Some(item) => Wake::Inbox(item),
        None => break,
      },
      Some((generation, event)) = job_rx.recv() => Wake::Job(generation, event),
      Some(ping) = ping_rx.recv() => Wake::Ping(ping),
      () = at(actor.statistics_at) => Wake::Statistics,
      () = at(actor.warning.as_ref().map(|w| w.at)) => Wake::Warning,
      Ok(()) = app.changed() => Wake::App,
    };
    actor.wake(wake).await;
    if actor.recheck_due && inbox_rx.is_empty() {
      actor.recheck_due = false;
      actor.resync().await;
    }
  }
}

impl Actor {
  async fn start(&mut self) {
    if self.backend.is_some() {
      self.read_gate(Activation::Allowed).await;
    } else {
      self.set_gate(GateRead {
        gate: BackendGate::Missing,
        info: None,
      });
    }
    self.resync().await;
    self.vpnc_refresh().await;
  }

  /// The gate (3.1). Only the reads a start, a connect and a re-check ask for may start the service; a
  /// new owner is read as it is, so an owner change, a backend that left idle or crashed, starts none.
  /// Besides the gate, only calls this app makes for a reason of its own start it: the script list
  /// after an unlock and after each identity change (1.18), and the calls of an attempt or the editor.
  async fn read_gate(&mut self, activation: Activation) {
    let Some(backend) = self.backend.clone() else { return };
    match backend.gate(activation).await {
      Some(read) => self.set_gate(read),
      None => tracing::debug!("the backend left before its gate was read"),
    }
  }

  fn set_gate(&mut self, GateRead { gate, info }: GateRead) {
    if self.gate != Some(gate) {
      tracing::info!("backend gate: {gate:?}, {info:?}");
      self.vpnc_key = None;
    }
    self.gate = Some(gate);
    self.core.app.send_if_modified(|s| {
      let changed = s.system.gate != Some(gate) || s.system.backend != info;
      s.system.gate = Some(gate);
      s.system.backend = info;
      changed
    });
  }

  /// Re-check (3.1, 6.5): after an install nothing else reads the gate, since `gpservice --stop-idle`
  /// starts no new owner.
  async fn check_backend(&mut self) -> BackendGate {
    self.read_gate(Activation::Allowed).await;
    self.resync().await;
    self.vpnc_refresh().await;
    self.gate.unwrap_or(BackendGate::Missing)
  }

  fn cancel_queued(&self) -> bool {
    self.cancels.load(Ordering::SeqCst) > self.cancels_seen
  }

  async fn wake(&mut self, wake: Wake) {
    match wake {
      Wake::Inbox(Inbox::Command(command)) => self.command(command).await,
      Wake::Inbox(Inbox::Backend(BackendEvent::Owner { old, new })) => self.on_owner(old, new).await,
      Wake::Inbox(Inbox::Backend(BackendEvent::State { owner, at, state })) => {
        match Barrier::received(self.barrier.as_ref(), &owner, &at, &state) {
          Received::Apply => self.on_state(&owner, state.attempt, state.state).await,
          Received::Older => tracing::trace!("a state older than the last State() reply: skipped"),
          Received::OlderAndDifferent => {
            tracing::debug!("a state received before the last State() reply differs from it; reading it again");
            self.recheck_due = true;
          }
        }
      }
      #[cfg(windows)]
      Wake::Inbox(Inbox::Backend(BackendEvent::Gate(read))) => self.set_gate(read),
      Wake::Inbox(Inbox::Lost) => self.on_lost(),
      Wake::Job(generation, event) => self.on_job(generation, event).await,
      Wake::Ping(ping) => self.on_ping(ping),
      Wake::Statistics => self.poll_statistics().await,
      Wake::Warning => self.warning_due(),
      Wake::App => self.vpnc_refresh().await,
    }
    if std::mem::take(&mut self.resync_due) {
      self.resync().await;
    }
  }

  async fn command(&mut self, command: SessionCommand) {
    if command.cancels() {
      self.cancels_seen += 1;
    }
    match command {
      SessionCommand::Connect { name } => self.connect(name).await,
      SessionCommand::Disconnect => self.disconnect().await,
      SessionCommand::Answer(answer) => self.answer(answer).await,
      SessionCommand::ExtendSession => self.extend().await,
      SessionCommand::SetDetailsOpen(open) => {
        self.details_open = open;
        self.schedule_statistics();
        self.publish();
      }
      SessionCommand::Probe { form, reply } => self.editor_probe(*form, reply),
      SessionCommand::VpncScripts { reply } => {
        let scripts = self.vpnc_scripts().await;
        let _ = reply.send(scripts);
      }
      SessionCommand::CheckBackend { reply } => {
        let gate = self.check_backend().await;
        let _ = reply.send(gate);
      }
      SessionCommand::Callback { url, reply } => {
        let waiting = self
          .attempt
          .as_ref()
          .is_some_and(|a| matches!(a.local.challenge, Some(Challenge::BrowserWait { .. })));
        match self.job.as_ref().filter(|_| waiting) {
          Some(job) => {
            if let Err(mpsc::error::SendError(Input::Callback { reply, .. })) =
              job.inputs.send(Input::Callback { url, reply })
            {
              let _ = reply.send(false);
            }
          }
          None => {
            tracing::info!("sign-in link arrived while no browser sign-in waits");
            let _ = reply.send(false);
          }
        }
      }
      SessionCommand::Quit { reply } => {
        if self.attempt.as_ref().is_some_and(|a| !a.adopted()) {
          self.quit = Some(reply);
          self.disconnect().await;
        } else {
          let _ = reply.send(());
        }
      }
    }
  }

  // ---- snapshot

  fn publish(&self) {
    let ((phase, step, challenge), connected) = match &self.attempt {
      None => ((Phase::Idle, None, None), None),
      Some(a) => (a.shown(), a.connected().map(|info| Arc::new(info.clone()))),
    };
    let snapshot = ConnSnapshot {
      seq: self.seq,
      identity: self.identity_name.clone(),
      has_proxy: self.has_proxy,
      phase,
      step,
      challenge,
      connected,
      statistics: self.statistics,
      ended: self.ended.clone(),
      proxy_refused: self.proxy_refused,
    };
    self.core.conn.send_if_modified(|s| {
      let changed = *s != snapshot;
      if changed {
        tracing::trace!("snapshot {snapshot:?}");
        *s = snapshot;
      }
      changed
    });
  }

  fn notify(&self, notice: Notice) {
    tracing::trace!("notice {notice:?}");
    let _ = self.core.events.send(CoreEvent::Notify(notice));
  }

  fn key(&self) -> Key {
    match &self.attempt {
      Some(Attempt {
        id: Some(id), owner, ..
      }) => Key::Backend(owner.clone(), *id),
      _ => Key::Local(self.seq),
    }
  }

  // ---- connect and jobs

  async fn connect(&mut self, name: String) {
    if self.attempt.is_some() {
      tracing::info!("connect ignored: an attempt is running");
      return;
    }
    if self.gate != Some(BackendGate::Ok) {
      self.read_gate(Activation::Allowed).await;
    }
    let identity = self.core.identity(&name).await;
    self.seq += 1;
    self.identity_name = Some(name);
    self.has_proxy = identity.as_ref().is_ok_and(Identity::has_proxy);
    self.ended = None;
    self.proxy_refused = None;
    let refused = match (&self.backend, self.gate, identity) {
      (None, ..) => Err(internal(NO_BACKEND)),
      (_, Some(BackendGate::Ok), Ok(identity)) => Ok(identity),
      (_, Some(BackendGate::Ok), Err(e)) => Err(internal(format!("identity not read: {e:?}"))),
      (_, gate, _) => Err(internal(format!("backend not usable: {gate:?}"))),
    };
    match refused {
      Ok(identity) => {
        self.attempt = Some(Attempt::new(Some(identity.clone())));
        self.start_prepare(identity, true);
        self.publish();
      }
      Err(failure) => {
        tracing::warn!("connect refused: {}", failure.detail);
        self.end_attempt(DisconnectReason::Failed { failure });
      }
    }
  }

  /// One job at a time: a new one stops the one before (2.1).
  fn spawn_job(&mut self, kind: JobKind) -> Option<JobCtx> {
    let backend = self.backend.clone()?;
    self.discard_job();
    self.generation += 1;
    let (inputs, inputs_rx) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    self.job = Some(Job {
      generation: self.generation,
      kind,
      cancel: cancel.clone(),
      inputs,
    });
    Some(JobCtx {
      core: Arc::clone(&self.core),
      backend,
      generation: self.generation,
      events: self.job_tx.clone(),
      inputs: inputs_rx,
      cancel,
      one_helper: Arc::clone(&self.one_helper),
    })
  }

  fn start_prepare(&mut self, identity: Identity, use_saved: bool) {
    if let Some(ctx) = self.spawn_job(JobKind::Prepare) {
      tokio::spawn(ctx.prepare(identity, use_saved));
    }
  }

  /// Stops a job whose step the backend has left; its end is ignored. A helper it ran is reaped on the
  /// job's own task, and the next launch waits for that ([`OneHelper`]).
  fn discard_job(&mut self) {
    if let Some(job) = self.job.take() {
      job.cancel.cancel();
    }
  }

  async fn on_job(&mut self, generation: u64, event: JobEvent) {
    if self.job.as_ref().is_none_or(|job| job.generation != generation) {
      return;
    }
    match event {
      JobEvent::Local { step, challenge } => {
        if let Some(a) = &mut self.attempt {
          a.local = Local { step, challenge };
          self.publish();
        }
      }
      JobEvent::Done(end) => {
        self.job = None;
        self.job_done(end).await;
      }
    }
  }

  /// A cancel still in the inbox counts as given: the step it would have stopped ends as the cancel.
  async fn job_done(&mut self, end: JobEnd) {
    let queued = self.cancel_queued();
    let Some(a) = &mut self.attempt else { return };
    a.local = Local::default();
    let cancelled = a.cancelling || queued;
    match end {
      JobEnd::Ready(prepared) => {
        if cancelled {
          self.end_attempt(DisconnectReason::User);
        } else {
          self.connect_auth(*prepared).await;
        }
      }
      JobEnd::Answer {
        prompt_id,
        answer,
        retry,
        forgot,
      } => {
        if forgot && let Some(identity) = &mut a.identity {
          identity.sso_forget_pending = false;
          identity.sso_origins.clear();
        }
        if cancelled {
          self.disconnect_backend().await;
        } else {
          a.retry = retry;
          self.publish();
          self.send_answer(prompt_id, &answer).await;
        }
      }
      JobEnd::ProxyRefused(refusal) => {
        if !cancelled {
          tracing::warn!("an identity with a proxy goes no further: {refusal}");
          a.refused = Some(refusal);
        }
        self
          .job_ended(
            cancelled,
            DisconnectReason::Failed {
              failure: internal(refusal.to_string()),
            },
          )
          .await;
      }
      JobEnd::Ended(reason) => self.job_ended(cancelled, reason).await,
    }
    self.publish();
  }

  /// The attempt ends, once the backend let go of it when it has it.
  async fn job_ended(&mut self, cancelled: bool, reason: DisconnectReason) {
    let Some(a) = &mut self.attempt else { return };
    let reason = if cancelled { DisconnectReason::User } else { reason };
    if a.id.is_some() {
      if !a.cancelling {
        a.pending_end = Some(reason);
      }
      a.cancelling = true;
      self.disconnect_backend().await;
    } else {
      self.end_attempt(reason);
    }
  }

  async fn connect_auth(&mut self, prepared: Prepared) {
    let (Some(a), Some(backend)) = (&mut self.attempt, self.backend.clone()) else {
      return;
    };
    a.saved = prepared.saved;
    if prepared.forgot
      && let Some(identity) = &mut a.identity
    {
      identity.sso_forget_pending = false;
      identity.sso_origins.clear();
    }
    a.local.step = Some(Step::ContactingService);
    self.publish();
    let result = backend.connect_auth(&prepared.request).await;
    drop(prepared);
    let Some(a) = &mut self.attempt else { return };
    match result {
      Ok((id, owner)) => {
        a.id = Some(id);
        a.owner = owner.or_else(|| self.owner.clone()).unwrap_or_default();
        tracing::info!("attempt {id} started");
        if a.cancelling {
          self.disconnect_backend().await;
        }
      }
      Err(CallError::NoProxy) if !self.cancel_queued() => self.refuse_proxy(ProxyRefusal::Backend),
      Err(e) => {
        let failure = e.into_failure();
        tracing::warn!("ConnectAuth refused: {:?} ({})", failure.kind, failure.detail);
        let reason = if self.cancel_queued() {
          DisconnectReason::User
        } else {
          DisconnectReason::Failed { failure }
        };
        self.end_attempt(reason);
      }
    }
  }

  /// The attempt ends before the backend took a connection of it.
  fn refuse_proxy(&mut self, refusal: ProxyRefusal) {
    tracing::warn!("an identity with a proxy goes no further: {refusal}");
    let failure = internal(refusal.to_string());
    self.end(DisconnectReason::Failed { failure }, Some(refusal));
  }

  fn end_attempt(&mut self, reason: DisconnectReason) {
    let refusal = self.attempt.as_ref().and_then(|a| a.refused);
    self.end(reason, refusal);
  }

  /// An adopted attempt ends without a notice and leaves no `ended`, which would reveal the window.
  fn end(&mut self, reason: DisconnectReason, refusal: Option<ProxyRefusal>) {
    let key = self.key();
    let ended = self.attempt.take();
    let adopted = ended.as_ref().is_some_and(Attempt::adopted);
    #[cfg(windows)]
    self.forget_refused_pin(ended.as_ref().and_then(|a| a.identity.as_ref()), &reason);
    self.resync_due |= ended.is_some_and(|a| !a.adopted() && a.id.is_none());
    self.discard_job();
    self.warning = None;
    self.schedule_statistics();
    if !adopted
      && let Some(notice) = refusal.map(Notice::ProxyRefused).or_else(|| notices::ended(&reason))
      && self.edges.once(&key, Edge::Ended)
    {
      self.notify(notice);
    }
    self.ended = (!adopted).then_some(reason);
    self.proxy_refused = refusal;
    if let Some(reply) = self.quit.take() {
      let _ = reply.send(());
    }
    self.publish();
  }

  /// A remembered PIN that the card refused is removed, so that the next attempt asks for it.
  #[cfg(windows)]
  fn forget_refused_pin(&self, identity: Option<&Identity>, reason: &DisconnectReason) {
    let failure = match reason {
      DisconnectReason::Failed { failure } => Some(failure),
      DisconnectReason::Dropped { failure, .. } => failure.as_ref(),
      _ => None,
    };
    let refused = self.core.card_pins().ended(failure.map(|failure| &failure.kind));
    let (Some(refused), Some(identity)) = (refused, identity.cloned()) else {
      return;
    };
    let core = Arc::clone(&self.core);
    tokio::spawn(async move {
      write_back(&core, &identity, move |stored| stored.forget_pin(&refused)).await;
    });
  }

  /// The backend is gone while the attempt ran (R7): the end the GUI decided, else `backendStopped`.
  fn backend_gone(&mut self) {
    let Some(a) = &mut self.attempt else { return };
    tracing::warn!("{BACKEND_LEFT} during attempt {:?}", a.id);
    self.left = a.id.filter(|_| cfg!(windows) && !a.adopted());
    let reason = if a.cancelling {
      a.pending_end.take().unwrap_or(DisconnectReason::User)
    } else {
      let failure = Failure {
        kind: FailureKind::BackendStopped,
        detail: BACKEND_LEFT.into(),
        server: None,
        unsupported: None,
      };
      if a.connected_once {
        DisconnectReason::Dropped {
          retries: 0,
          failure: Some(failure),
        }
      } else {
        DisconnectReason::Failed { failure }
      }
    };
    self.end_attempt(reason);
  }

  /// A call about the attempt was refused: it ends with `failure` through `Disconnect`, or at once when
  /// the backend is gone; as the cancel when one waits in the inbox.
  async fn refused(&mut self, failure: Failure) {
    let queued = self.cancel_queued();
    let stopped = failure.kind == FailureKind::BackendStopped;
    if let Some(a) = &mut self.attempt {
      if queued {
        a.cancelling = true;
        a.pending_end = Some(DisconnectReason::User);
      } else if !stopped {
        a.pending_end = Some(DisconnectReason::Failed { failure });
      }
    }
    if stopped {
      self.backend_gone();
    } else {
      self.disconnect_backend().await;
    }
  }

  // ---- cancel

  async fn disconnect(&mut self) {
    let Some(a) = &mut self.attempt else {
      tracing::debug!("disconnect while idle: nothing to cancel");
      return;
    };
    a.cancelling = true;
    if let Some(job) = &self.job {
      job.cancel.cancel();
      self.publish();
      return;
    }
    if a.id.is_some() {
      self.disconnect_backend().await;
    } else {
      self.end_attempt(DisconnectReason::User);
    }
  }

  async fn disconnect_backend(&mut self) {
    let (Some(a), Some(backend)) = (&mut self.attempt, self.backend.clone()) else {
      return;
    };
    if a.disconnect_sent {
      return;
    }
    a.disconnect_sent = true;
    a.cancelling = true;
    self.publish();
    let Err(e) = backend.disconnect().await else { return };
    let failure = e.into_failure();
    tracing::warn!("Disconnect refused: {:?} ({})", failure.kind, failure.detail);
    if failure.kind == FailureKind::BackendStopped || self.owner.is_none() {
      self.backend_gone();
      return;
    }
    let stopping = self.job.as_ref().is_some_and(|job| job.cancel.is_cancelled());
    let Some(a) = &mut self.attempt else { return };
    a.disconnect_sent = false;
    a.cancelling = stopping;
    a.pending_end = None;
    a.refused = None;
    if let Some(reply) = self.quit.take() {
      let _ = reply.send(());
    }
    self.notify(Notice::DisconnectFailed(failure));
    self.publish();
  }

  // ---- answers

  async fn answer(&mut self, answer: ChallengeAnswer) {
    match answer {
      ChallengeAnswer::Cancel => self.disconnect().await,
      ChallengeAnswer::Pin { pin, cert_uri } => self.to_job(Input::Pin { pin, cert_uri }),
      ChallengeAnswer::PastedCallback(url) => self.to_job(Input::Paste(url)),
      ChallengeAnswer::Mfa { prompt_id, response } => {
        let answer = PromptAnswer::Mfa {
          response: Secret::new(response.as_str()),
        };
        self.send_answer(prompt_id, &answer).await;
      }
      ChallengeAnswer::Gateway {
        prompt_id,
        address,
        always,
      } => {
        let offered = match self.attempt.as_ref().and_then(|a| a.state.as_ref()) {
          Some(VpnState::GatewaySelect { gateways, .. }) => gateways.iter().find(|g| g.address == address).cloned(),
          _ => None,
        };
        let answer = PromptAnswer::Gateway { address };
        if self.send_answer(prompt_id, &answer).await
          && always
          && let Some(gateway) = offered
        {
          self
            .write_back(move |stored| {
              let fixed = StoredGateway::from(gateway);
              let changed =
                stored.gateway_fixed.as_ref() != Some(&fixed) || stored.gateway_mode() != GatewayModeSetting::Fixed;
              stored.gateway_fixed = Some(fixed);
              stored.set_gateway_mode(GatewayModeSetting::Fixed);
              changed
            })
            .await;
        }
      }
      ChallengeAnswer::GatewayAuto { prompt_id } => {
        self.send_answer(prompt_id, &PromptAnswer::GatewayAuto).await;
      }
      ChallengeAnswer::GatewayPassword {
        prompt_id,
        username,
        password,
      } => {
        if let Some(a) = &mut self.attempt {
          a.local = Local {
            step: Some(Step::SigningInToGateway),
            challenge: None,
          };
          self.publish();
        }
        let answer = PromptAnswer::Credential {
          credential: AuthCredential::Password {
            username,
            password: Secret::new(password.as_str()),
          },
        };
        self.send_answer(prompt_id, &answer).await;
      }
    }
  }

  fn to_job(&self, input: Input) {
    match &self.job {
      Some(job) => {
        let _ = job.inputs.send(input);
      }
      None => tracing::debug!("answer ignored: no prompt of the GUI is open"),
    }
  }

  /// True when the backend took the answer. A stale prompt ends nothing; any other refusal ends the
  /// attempt with its failure.
  async fn send_answer(&mut self, prompt_id: u64, answer: &PromptAnswer) -> bool {
    let (Some(a), Some(backend)) = (&self.attempt, self.backend.clone()) else {
      return false;
    };
    if a.id.is_none() || a.cancelling || a.adopted() {
      return false;
    }
    match backend.answer(prompt_id, answer).await {
      Ok(()) => true,
      Err(CallError::Stale) => {
        tracing::info!("the answer to prompt {prompt_id} was stale");
        false
      }
      Err(e) => {
        let failure = e.into_failure();
        tracing::warn!("Answer refused: {:?} ({})", failure.kind, failure.detail);
        self.refused(failure).await;
        false
      }
    }
  }

  async fn extend(&mut self) {
    let (Some(a), Some(backend)) = (&self.attempt, self.backend.clone()) else {
      return;
    };
    if a.connected().is_none() || a.adopted() {
      return;
    }
    if let Err(e) = backend.extend_session().await {
      let failure = e.into_failure();
      tracing::info!("ExtendSession refused: {}", failure.detail);
    }
  }

  async fn write_back(&self, change: impl FnOnce(&mut Identity) -> bool + Send + 'static) {
    if let Some(identity) = self.attempt.as_ref().and_then(|a| a.identity.as_ref()) {
      write_back(&self.core, identity, change).await;
    }
  }

  // ---- backend states

  async fn on_state(&mut self, owner: &str, attempt_id: u64, state: VpnState) {
    let active = view::is_active(&state);
    self.left = self.left.filter(|&left| left == attempt_id && active);
    if self.attempt.is_none() && active {
      if self.left.is_some() {
        tracing::debug!("the backend still ends attempt {attempt_id}, which ended with its connection");
        return;
      }
      tracing::info!("attempt {attempt_id} runs at the backend without this app; shown read-only");
      let mut adopted = Attempt::new(None);
      adopted.id = Some(attempt_id);
      adopted.owner = owner.to_owned();
      self.attempt = Some(adopted);
      self.identity_name = None;
      self.has_proxy = false;
      self.ended = None;
      self.proxy_refused = None;
    }
    let Some(a) = &mut self.attempt else { return };
    if a.id != Some(attempt_id) {
      return;
    }
    let previous = a.state.replace(state.clone());
    let adopted = a.adopted();
    let same = view::same_step(previous.as_ref(), &state);
    if !same {
      a.local = Local::default();
      let gateway_job = matches!(
        self.job,
        Some(Job {
          kind: JobKind::Gateway,
          ..
        })
      );
      if gateway_job {
        self.discard_job();
      }
    }
    if !adopted && let Some((edge, notice)) = notices::extension(&state) {
      let key = self.key();
      if self.edges.once(&key, edge) {
        self.notify(notice);
      }
    }
    match state {
      VpnState::Disconnected { reason } => {
        self.on_disconnected(reason).await;
        return;
      }
      VpnState::GatewaySelect {
        prompt_id, gateways, ..
      } if !same => self.start_pings(prompt_id, &gateways),
      VpnState::AuthRequired {
        prompt_id,
        gateway,
        prompt_kind,
        rejected,
        ..
      } if !same => {
        self.publish();
        self.on_auth_required(prompt_id, gateway, prompt_kind, rejected).await;
      }
      VpnState::Connected { info } => self.on_connected(&info).await,
      _ => {}
    }
    self.schedule_statistics();
    self.schedule_warning();
    self.publish();
  }

  async fn on_connected(&mut self, info: &ConnectedInfo) {
    let key = self.key();
    let Some(a) = &mut self.attempt else { return };
    if !a.connected_once {
      a.connected_once = true;
      if !a.adopted() && self.edges.once(&key, Edge::Connected) {
        self.notify(Notice::Connected {
          portal: info.portal.clone(),
        });
      }
    }
    let Some(a) = &mut self.attempt else { return };
    if a.saved && !a.gateway_rewritten {
      a.gateway_rewritten = true;
      let gateway = StoredGateway::from(info.gateway.clone());
      self
        .write_back(move |stored| match &mut stored.saved_sign_in {
          Some(saved) if saved.last_gateway != gateway => {
            saved.last_gateway = gateway;
            true
          }
          _ => false,
        })
        .await;
    }
    let Some(a) = &mut self.attempt else { return };
    if info.sign_in == SignInUse::Issued && !a.sign_in_taken {
      a.sign_in_taken = true;
      self.take_sign_in().await;
    }
  }

  /// Takes the issued portal cookies while the stored identity still remembers sign-ins (R19).
  async fn take_sign_in(&mut self) {
    let Some(a) = &self.attempt else { return };
    let (Some(copy), Some(id), Some(backend)) = (a.identity.clone(), a.id, self.backend.clone()) else {
      return;
    };
    let remembers = self
      .core
      .identity(&copy.name)
      .await
      .is_ok_and(|stored| keeps_sign_in(&stored, &copy));
    if !remembers {
      return;
    }
    match backend.take_issued_sign_in(id).await {
      Ok(Some(sign_in)) => {
        let stored = StoredSignIn::from_wire(sign_in, now_secs());
        self
          .write_back(move |identity| {
            if !keeps_sign_in(identity, &copy) {
              return false;
            }
            identity.saved_sign_in = Some(stored);
            true
          })
          .await;
        tracing::info!("saved sign-in stored");
      }
      Ok(None) => tracing::info!("no issued sign-in to take"),
      Err(e) => tracing::warn!("TakeIssuedSignIn failed: {}", e.into_failure().detail),
    }
  }

  async fn on_disconnected(&mut self, reason: DisconnectReason) {
    let Some(a) = &mut self.attempt else { return };
    let rejected = matches!(
      &reason,
      DisconnectReason::Failed {
        failure: Failure {
          kind: FailureKind::SavedSignInRejected,
          ..
        }
      }
    );
    if rejected && a.saved {
      if let Some(identity) = &mut a.identity {
        identity.saved_sign_in = None;
      }
      self.write_back(|stored| stored.saved_sign_in.take().is_some()).await;
      tracing::info!("the saved sign-in was rejected and is forgotten");
      let Some(a) = &mut self.attempt else { return };
      if !a.saved_retry_done
        && !a.cancelling
        && let Some(identity) = a.identity.clone()
      {
        let retry = Attempt {
          saved_retry_done: true,
          ..Attempt::new(Some(identity.clone()))
        };
        *a = retry;
        self.start_prepare(identity, false);
        self.publish();
        return;
      }
    }
    let reason = self
      .attempt
      .as_mut()
      .and_then(|a| a.pending_end.take())
      .unwrap_or(reason);
    self.end_attempt(reason);
  }

  /// A cancel given, or one still in the inbox, ends the attempt instead: no stored password goes out
  /// and no helper starts after it.
  fn answering(&self) -> bool {
    self.attempt.as_ref().is_some_and(|a| !a.adopted() && !a.cancelling) && !self.cancel_queued()
  }

  async fn on_auth_required(&mut self, prompt_id: u64, gateway: Gateway, kind: AuthPromptKind, rejected: bool) {
    let Some(backend) = self.backend.clone() else { return };
    if !self.answering() {
      return;
    }
    tracing::info!("the gateway asks for its own sign-in ({kind:?}, prompt {prompt_id})");
    let details = match backend.prompt_details(prompt_id).await {
      Ok(details) => details,
      Err(CallError::Stale) => {
        tracing::info!("prompt {prompt_id} went stale before its details were read");
        return;
      }
      Err(e) => {
        self.refused(e.into_failure()).await;
        return;
      }
    };
    let current = self
      .attempt
      .as_ref()
      .and_then(|a| a.state.as_ref())
      .and_then(view::prompt_id);
    if current != Some(prompt_id) || !self.answering() {
      return;
    }
    let Some(a) = &mut self.attempt else { return };
    let Some(identity) = a.identity.clone() else { return };
    match details {
      AuthPrompt::Saml {
        saml_request,
        saml_method,
        supports_browser,
      } => {
        let tries = a.retry.take().unwrap_or_default();
        let prompt = Prompt {
          saml_request,
          saml_method,
          supports_browser,
        };
        if let Some(ctx) = self.spawn_job(JobKind::Gateway) {
          tokio::spawn(ctx.gateway(identity, prompt_id, gateway, prompt, tries));
        }
      }
      AuthPrompt::Password {
        username_label,
        password_label,
      } => {
        if !rejected && !a.password_sent && !identity.password.expose().is_empty() {
          a.password_sent = true;
          a.local.step = Some(Step::SigningInToGateway);
          self.publish();
          let answer = PromptAnswer::Credential {
            credential: AuthCredential::Password {
              username: identity.username.clone(),
              password: identity.password.clone(),
            },
          };
          self.send_answer(prompt_id, &answer).await;
        } else {
          a.local.challenge = Some(Challenge::GatewaySignIn {
            prompt_id,
            gateway,
            prompt: GatewaySignInPrompt::Password {
              username_label,
              password_label,
              rejected,
            },
          });
        }
      }
    }
  }

  /// A ping goes straight to the gateway, so an identity with a proxy gets none, and neither does an
  /// adopted attempt, whose proxy is unknown and whose gateways are not shown.
  fn start_pings(&mut self, prompt_id: u64, gateways: &[Gateway]) {
    let Some(a) = &mut self.attempt else { return };
    if a.identity.as_ref().is_none_or(Identity::has_proxy) {
      a.latencies = vec![Latency::Unreachable; gateways.len()];
      return;
    }
    a.latencies = vec![Latency::Pending; gateways.len()];
    for (index, gateway) in gateways.iter().enumerate() {
      let address = gateway.address.clone();
      let pings = self.ping_tx.clone();
      tokio::spawn(async move {
        let latency = crate::ping::ping(&address).await;
        let _ = pings.send(Ping {
          prompt_id,
          index,
          latency,
        });
      });
    }
  }

  fn on_ping(&mut self, ping: Ping) {
    let Some(a) = &mut self.attempt else { return };
    let current = matches!(&a.state, Some(VpnState::GatewaySelect { prompt_id, .. }) if *prompt_id == ping.prompt_id);
    if current && let Some(slot) = a.latencies.get_mut(ping.index) {
      *slot = ping.latency;
      self.publish();
    }
  }

  // ---- owner changes, the bus

  /// The backend leaving ends the attempt it ran (R7); while idle it is the idle exit and changes
  /// nothing (1.7). A new owner is a restart, an update or a start by another client: its gate is read
  /// without starting anything, then its state (R5).
  async fn on_owner(&mut self, old: String, new: String) {
    if !old.is_empty() && self.owner.as_deref() == Some(old.as_str()) {
      self.owner = None;
      let ran = self
        .attempt
        .as_ref()
        .is_some_and(|a| a.id.is_some() && (a.owner == old || a.owner.is_empty()));
      if ran {
        self.backend_gone();
      }
    }
    if !new.is_empty() {
      tracing::info!("{BACKEND_CAME} {new}");
      self.owner = Some(new);
      self.read_gate(Activation::Never).await;
      self.resync().await;
    }
  }

  /// `State()` after subscribing, on every new owner (R5) and after an attempt of this app's that the
  /// backend never took; never wakes an idle service.
  async fn resync(&mut self) {
    let (Some(backend), Some(owner)) = (self.backend.clone(), self.owner.clone()) else {
      return;
    };
    if self.gate != Some(BackendGate::Ok) {
      return;
    }
    match backend.state(&owner).await {
      Ok((state, at)) => {
        self.barrier = Some(Barrier {
          owner: owner.clone(),
          at,
          state: state.clone(),
        });
        self.on_state(&owner, state.attempt, state.state).await;
      }
      Err(e) => tracing::warn!("State() failed: {}", e.into_failure().detail),
    }
  }

  /// The one connection of the process (R25) is gone, and the backend with it: the attempt ends as if
  /// the backend had left, and every later call is refused.
  fn on_lost(&mut self) {
    tracing::error!("{CONNECTION_LOST}; the backend is out of reach");
    self.backend_gone();
    self.backend = None;
    self.owner = None;
    self.set_gate(GateRead {
      gate: BackendGate::Missing,
      info: None,
    });
  }

  // ---- statistics, session warning

  fn schedule_statistics(&mut self) {
    let connected = matches!(
      self.attempt.as_ref().and_then(|a| a.state.as_ref()),
      Some(VpnState::Connected { .. })
    );
    match (self.details_open && connected, self.statistics_at) {
      (true, None) => self.statistics_at = Some(Instant::now()),
      (false, Some(_)) => {
        self.statistics_at = None;
        self.statistics = None;
      }
      _ => {}
    }
  }

  async fn poll_statistics(&mut self) {
    let Some(planned) = self.statistics_at else { return };
    self.statistics_at = Some(next_poll(planned, Instant::now()));
    let Some(backend) = self.backend.clone() else { return };
    match backend.statistics().await {
      Ok(statistics) => {
        if self.statistics_at.is_some() {
          self.statistics = statistics;
          self.publish();
        }
      }
      Err(e) => tracing::debug!("Statistics() failed: {}", e.into_failure().detail),
    }
  }

  fn schedule_warning(&mut self) {
    let key = self.key();
    let Some(info) = self
      .attempt
      .as_ref()
      .filter(|a| !a.adopted())
      .and_then(Attempt::connected)
    else {
      self.warning = None;
      return;
    };
    let Some((expires_at, prior)) = info
      .session
      .as_ref()
      .and_then(|s| Some((s.expires_at?, s.lifetime_warning.as_ref()?.prior_secs)))
    else {
      self.warning = None;
      return;
    };
    if self
      .warning
      .as_ref()
      .is_some_and(|w| w.key == key && w.expires_at == expires_at)
      || self.edges.seen(&key, &Edge::Expiring(expires_at))
    {
      return;
    }
    let due = expires_at.saturating_sub(u64::from(prior));
    self.warning = Some(Warning {
      at: Instant::now() + warning_wait(due, now_secs()),
      due,
      key,
      expires_at,
    });
  }

  fn warning_due(&mut self) {
    let Some(mut warning) = self.warning.take() else { return };
    let now = now_secs();
    if now < warning.due {
      warning.at = Instant::now() + warning_wait(warning.due, now);
      self.warning = Some(warning);
      return;
    }
    let Some(a) = &self.attempt else { return };
    let Some(VpnState::Connected { info }) = &a.state else {
      return;
    };
    let Some(session) = &info.session else { return };
    if self.key() != warning.key || session.expires_at != Some(warning.expires_at) || warning.expires_at <= now {
      return;
    }
    let auto = a.identity.as_ref().is_some_and(|i| i.auto_extend_session) && session.can_extend;
    if auto || session.extension == Extension::InProgress {
      tracing::info!("session warning due; the backend extends it");
      self.edges.once(&warning.key, Edge::Expiring(warning.expires_at));
      return;
    }
    if self.edges.once(&warning.key, Edge::Expiring(warning.expires_at)) {
      let message = session
        .lifetime_warning
        .as_ref()
        .map(|w| w.message.clone())
        .unwrap_or_default();
      self.notify(Notice::SessionExpiring {
        expires_at: warning.expires_at,
        message,
        can_extend: session.can_extend,
      });
    }
  }

  // ---- VPNC scripts, editor probe

  async fn vpnc_scripts(&mut self) -> Result<Vec<String>, Failure> {
    let backend = self.backend.clone().ok_or_else(|| internal(NO_BACKEND))?;
    let scripts = backend.vpnc_scripts().await.map_err(CallError::into_failure)?;
    self.core.set_allowed_vpnc_scripts(Some(scripts.clone())).await;
    Ok(scripts)
  }

  /// One `VpncScripts()` read after an unlock and after each change of the identities (1.18); the
  /// flags it sets change only `vpnc_script_rejected`, which the comparison leaves out.
  async fn vpnc_refresh(&mut self) {
    let (unlocked, key) = {
      let app = self.core.app.borrow();
      let key: Vec<IdentitySummary> = app
        .identities
        .iter()
        .map(|s| IdentitySummary {
          vpnc_script_rejected: false,
          ..s.clone()
        })
        .collect();
      (app.vault.unlocked, key)
    };
    if !unlocked {
      self.vpnc_key = None;
      return;
    }
    if self.gate != Some(BackendGate::Ok) || self.vpnc_key.as_ref() == Some(&key) {
      return;
    }
    self.vpnc_key = Some(key);
    if let Err(failure) = self.vpnc_scripts().await {
      tracing::info!("VPNC scripts not read: {}", failure.detail);
    }
  }

  fn editor_probe(&self, form: ProbeForm, reply: oneshot::Sender<ProbeOutcome>) {
    let Some(backend) = self.backend.clone() else {
      let _ = reply.send(ProbeOutcome::Failed(internal(NO_BACKEND)));
      return;
    };
    let core = Arc::clone(&self.core);
    tokio::spawn(async move {
      let _ = reply.send(editor_probe(&core, &backend, form.draft).await);
    });
  }
}

/// Detect in the editor: a read-only `Probe` beside any attempt (R18).
#[cfg_attr(unix, expect(unused_variables, reason = "Linux reads no certificate here"))]
async fn editor_probe(core: &Arc<CoreState>, backend: &Backend, draft: Identity) -> ProbeOutcome {
  let mut target = match jobs::target(&draft) {
    Ok(target) => target,
    Err(error) => return ProbeOutcome::ProxyRefused(ProxyRefusal::Stored(error)),
  };
  if draft.engine_refuses_proxy() {
    match backend.takes_proxy().await {
      Ok(backend) if backend.takes_engine => return ProbeOutcome::ProxyRefused(ProxyRefusal::Engine),
      Ok(_) => {}
      Err(error) => return probe_refused(error),
    }
  }
  target.client_certificate = match draft.auth_method() {
    #[cfg(windows)]
    AuthMethod::SmartCard => match draft.cert_uri() {
      Some(container) => match probe_card(core, &container, &draft.pin).await {
        Ok(certificate) => Some(certificate),
        Err(failure) => return ProbeOutcome::Failed(failure),
      },
      None => None,
    },
    #[cfg(unix)]
    AuthMethod::SmartCard => draft.cert_uri().map(|uri| ClientCertificate::Pkcs11 {
      uri,
      pin: (!draft.pin.expose().is_empty()).then(|| draft.pin.clone()),
    }),
    AuthMethod::CertFile => match jobs::certificate_files(&draft).await {
      Ok(certificate) => Some(certificate),
      Err(failure) => return ProbeOutcome::Failed(failure),
    },
    AuthMethod::Auto | AuthMethod::Saml | AuthMethod::Password => None,
  };
  match backend.probe(&ProbeRequest { target }).await {
    Ok(ProbeReply::Prompt {
      prompt: AuthPrompt::Saml { supports_browser, .. },
    }) => ProbeOutcome::Saml { supports_browser },
    Ok(ProbeReply::Prompt {
      prompt: AuthPrompt::Password {
        username_label,
        password_label,
      },
    }) => ProbeOutcome::Password {
      username_label,
      password_label,
    },
    Ok(ProbeReply::Error { failure }) => {
      #[cfg(windows)]
      if draft.auth_method() == AuthMethod::SmartCard {
        core.card_pins().refuse(&draft.pin, &failure.kind);
      }
      ProbeOutcome::Failed(failure)
    }
    Err(error) => probe_refused(error),
  }
}

#[cfg(windows)]
async fn probe_card(core: &Arc<CoreState>, container: &str, pin: &Secret) -> Result<ClientCertificate, Failure> {
  match jobs::find_card(core, container).await {
    Some(card) => jobs::card_request(core, card, pin),
    None => Err(crate::sso::failure(
      FailureKind::TokenRemoved,
      "Windows does not list the certificate of this identity",
    )),
  }
}

fn probe_refused(error: CallError) -> ProbeOutcome {
  match error {
    CallError::NoProxy => ProbeOutcome::ProxyRefused(ProxyRefusal::Backend),
    error => ProbeOutcome::Failed(error.into_failure()),
  }
}

#[cfg(test)]
mod tests {
  use serde_json::json;

  use super::*;

  fn state(value: serde_json::Value) -> VpnState {
    serde_json::from_value(value).unwrap()
  }

  fn mfa() -> VpnState {
    state(json!({
      "kind": "mfaChallenge", "promptId": 1, "portal": "vpn.example.com",
      "gateway": {"name": "EU-West", "address": "gw1.example.com"}, "message": "code"
    }))
  }

  fn connected() -> VpnState {
    state(json!({"kind": "connected", "info": {
      "portal": "vpn.example.com", "gateway": {"name": "EU-West", "address": "gw1.example.com"},
      "gateways": [{"name": "EU-West", "address": "gw1.example.com"}], "establishedAt": 1,
      "session": null,
      "tunnel": {"interface": "tun0", "ipv4": {"address": "10.8.0.12", "prefixLength": 32}, "gatewayIp": "192.0.2.10",
        "dns": [], "searchDomains": [], "splitDns": [], "includedRoutes": [], "excludedRoutes": [], "mtu": 1400,
        "truncated": false},
      "transport": "esp", "skipped": [], "signIn": "interactive"
    }}))
  }

  fn ours(state: Option<VpnState>) -> Attempt {
    Attempt {
      state,
      ..Attempt::new(Some(Identity::default()))
    }
  }

  /// The snapshot rows of design 1.5 for an attempt: Q1 and Q6 (a cancel shows `Disconnecting`, with
  /// `cancelling` only before the first `Connected`, and drops the challenge), the GUI's own step and
  /// challenge winning over the backend's, and an adopted attempt that asks nothing.
  #[test]
  fn what_an_attempt_shows() {
    let mfa_challenge = Challenge::Mfa {
      prompt_id: 1,
      message: "code".into(),
    };
    let pin = Challenge::Pin {
      missing: false,
      card: "piv_II".into(),
      module: String::new(),
      certs: Vec::new(),
      preselect: None,
    };
    let local = Attempt {
      local: Local {
        step: Some(Step::SigningIn),
        challenge: Some(pin.clone()),
      },
      ..ours(None)
    };
    let cancelled_early = Attempt {
      cancelling: true,
      ..ours(Some(mfa()))
    };
    let cancelled_connected = Attempt {
      cancelling: true,
      connected_once: true,
      ..ours(Some(connected()))
    };
    let backend_disconnecting = Attempt {
      cancelling: true,
      ..ours(Some(state(json!({"kind": "disconnecting", "cancelling": false}))))
    };
    let adopted = Attempt {
      state: Some(mfa()),
      ..Attempt::new(None)
    };
    let rows: [(&str, Attempt, Shown); 7] = [
      ("new", ours(None), (Phase::Preparing, None, None)),
      ("local", local, (Phase::Preparing, Some(Step::SigningIn), Some(pin))),
      (
        "mfa",
        ours(Some(mfa())),
        (Phase::Authenticating, None, Some(mfa_challenge)),
      ),
      (
        "cancel before connected",
        cancelled_early,
        (Phase::Disconnecting { cancelling: true }, None, None),
      ),
      (
        "cancel after connected",
        cancelled_connected,
        (Phase::Disconnecting { cancelling: false }, None, None),
      ),
      (
        "backend disconnecting",
        backend_disconnecting,
        (Phase::Disconnecting { cancelling: false }, None, None),
      ),
      ("adopted", adopted, (Phase::Authenticating, None, None)),
    ];
    for (what, attempt, shown) in rows {
      assert_eq!(attempt.shown(), shown, "{what}");
    }
  }

  #[test]
  fn a_late_poll_skips_the_polls_it_missed() {
    let planned = Instant::now();
    assert_eq!(next_poll(planned, planned), planned + STATISTICS_EVERY);
    let late = planned + Duration::from_secs(20);
    assert_eq!(next_poll(planned, late), late + STATISTICS_EVERY);
  }

  #[test]
  fn a_sign_in_stays_with_its_target() {
    let copy = Identity {
      name: "work".into(),
      portal: "vpn.example.com".into(),
      username: "alice".into(),
      remember_sign_in: true,
      ..Identity::default()
    };
    assert!(keeps_sign_in(&copy, &copy));
    type Change = fn(&mut Identity);
    let changes: [(&str, Change); 7] = [
      ("remember off", |i| i.remember_sign_in = false),
      ("portal", |i| i.portal = "other.example.com".into()),
      ("username", |i| i.username = "bob".into()),
      ("method", |i| i.set_auth_method(AuthMethod::Saml)),
      ("certificate", |i| i.cert_id = "02".into()),
      ("certificate file", |i| i.cert_file = "/other.pem".into()),
      ("key file", |i| i.key_file = "/other.key".into()),
    ];
    for (what, change) in changes {
      let mut stored = copy.clone();
      change(&mut stored);
      assert!(!keeps_sign_in(&stored, &copy), "{what}");
    }
    let unrelated = Identity {
      hip: true,
      ..copy.clone()
    };
    assert!(keeps_sign_in(&unrelated, &copy), "a change outside the sign-in target");
  }

  #[test]
  fn the_warning_looks_at_the_clock_again() {
    assert_eq!(warning_wait(1_000, 1_000), Duration::ZERO);
    assert_eq!(warning_wait(1_000, 2_000), Duration::ZERO);
    assert_eq!(warning_wait(1_010, 1_000), Duration::from_secs(10));
    assert_eq!(warning_wait(1_000_000, 1_000), WARNING_RECHECK);
  }
}
