use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gp_protocol::{DisconnectReason, ServiceState, TunnelStatistics, VpnState};
use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::json::{self, Context};
use crate::pattern::Shaped;
use crate::project;
use crate::record::{Event, Record};
use crate::scenario::{Action, Expect, Interface, Member, MockError, Property, Scenario, Serve, Step, decode_exact};

#[cfg(unix)]
mod dbus;
#[cfg(windows)]
mod pipe;

#[cfg(unix)]
use dbus::Instance;
#[cfg(windows)]
use pipe::Instance;

#[cfg(unix)]
pub type StartError = zbus::Error;
#[cfg(windows)]
pub type StartError = std::io::Error;

const STATE_CHANGED: &str = "GPService2.StateChanged";
#[cfg(unix)]
const VPN_STATE_CHANGED: &str = "GPService1.VpnStateChanged";

/// The bus the mock claims the name on, or its pipe on Windows.
#[derive(Debug, Clone)]
pub enum Bus {
  /// `DBUS_SESSION_BUS_ADDRESS`.
  #[cfg(unix)]
  Session,
  /// A bus address such as `unix:path=/tmp/bus`.
  #[cfg(unix)]
  Address(String),
  /// The name of the pipe, without the `\\.\pipe\` before it.
  #[cfg(windows)]
  Pipe(String),
}

/// Receives every record in order, for example to print it, on a thread of its own: a sink that blocks,
/// such as a write to a full stdout pipe, holds up neither a call nor the scenario.
pub type Sink = Box<dyn Fn(&Record) + Send + Sync>;

/// A running mock service. Dropping it ends the scenario and leaves the bus in the background;
/// [`Mock::stop`] returns once the bus name is free.
pub struct Mock {
  shared: Arc<Shared>,
  runner: JoinHandle<()>,
  /// Dropped to make the runner leave the bus.
  stop: oneshot::Sender<()>,
}

impl Mock {
  /// Claims the bus name and starts the scenario; leading `property` lines apply before the name is
  /// claimed. Fails while another connection owns the name. Needs a tokio runtime.
  pub async fn start(scenario: Scenario, bus: Bus, sink: Option<Sink>) -> Result<Self, StartError> {
    let Scenario { serve, vars, steps } = scenario;
    let (inbox, inputs) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared::new(bus, serve, sink, inbox));
    let mut steps = steps.into_iter().peekable();
    while let Some(Step {
      action: Action::Property(property),
      ..
    }) = steps.next_if(|step| matches!(step.action, Action::Property(_)))
    {
      shared.set(property);
    }
    let instance = Instance::start(&shared, 1).await?;
    let runner = Runner {
      shared: Arc::clone(&shared),
      vars,
      clocks: BTreeMap::new(),
      inputs,
      instance: Some(instance),
      generation: 1,
      lost_seen: false,
    };
    let (stop, stopped) = oneshot::channel();
    let runner = tokio::spawn(runner.run(steps.collect(), stopped));
    Ok(Self { shared, runner, stop })
  }

  /// Ends the scenario and leaves the bus; when it returns, the next mock can claim the name and the
  /// sink has had every record.
  pub async fn stop(self) {
    let Self { shared, runner, stop } = self;
    drop(stop);
    if let Err(err) = runner.await
      && err.is_panic()
    {
      std::panic::resume_unwind(err.into_panic());
    }
    shared.recorder.drain().await;
  }

  /// Resolves when the service is off the bus for good other than by [`Mock::stop`]: it lost its
  /// connection, for example because the bus went away, or a `restart` line could not claim the name
  /// again. The scenario ends without `finished` when that happens before its last step.
  pub async fn closed(&self) {
    // The sender lives in `shared`, as long as `self`.
    let _ = self.shared.closed.subscribe().wait_for(|closed| *closed).await;
  }

  pub fn records(&self) -> Vec<Record> {
    lock(&self.shared.recorder.records).clone()
  }

  /// The first record, past or future, that satisfies `wanted`, or `None` after `timeout`.
  pub async fn wait_for(&self, timeout: Duration, wanted: impl Fn(&Record) -> bool) -> Option<Record> {
    let mut changes = self.shared.recorder.count.subscribe();
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
      if let Some(found) = lock(&self.shared.recorder.records).iter().find(|r| wanted(r)) {
        return Some(found.clone());
      }
      if !matches!(tokio::time::timeout_at(deadline, changes.changed()).await, Ok(Ok(()))) {
        return None;
      }
    }
  }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn idle() -> ServiceState {
  ServiceState {
    attempt: 0,
    state: VpnState::Disconnected {
      reason: DisconnectReason::Idle,
    },
  }
}

fn now_secs() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .unwrap_or_default()
    .as_secs()
}

fn v5_json(state: &ServiceState) -> String {
  serde_json::to_string(&project::v5_state(state, now_secs())).unwrap_or_default()
}

struct Recorder {
  start: Instant,
  records: Mutex<Vec<Record>>,
  count: watch::Sender<usize>,
  /// The queue to the sink's thread and the thread, until [`Recorder::drain`].
  sink: Mutex<Option<(std::sync::mpsc::Sender<Record>, std::thread::JoinHandle<()>)>>,
}

impl Recorder {
  fn new(sink: Option<Sink>) -> Self {
    let sink = sink.map(|sink| {
      let (queue, records) = std::sync::mpsc::channel::<Record>();
      let thread = std::thread::spawn(move || records.iter().for_each(|record| sink(&record)));
      (queue, thread)
    });
    Self {
      start: Instant::now(),
      records: Mutex::new(Vec::new()),
      count: watch::Sender::new(0),
      sink: Mutex::new(sink),
    }
  }

  fn record(&self, event: Event) {
    let mut records = lock(&self.records);
    let at_ms = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
    let record = Record { at_ms, event };
    if let Some((queue, _)) = &*lock(&self.sink) {
      // Fails only when the sink panicked; `drain` reports that.
      let _ = queue.send(record.clone());
    }
    records.push(record);
    self.count.send_replace(records.len());
  }

  /// Returns once the sink has had every record so far; it gets no later ones.
  async fn drain(&self) {
    let Some((queue, thread)) = lock(&self.sink).take() else {
      return;
    };
    drop(queue);
    if let Ok(Err(panic)) = tokio::task::spawn_blocking(move || thread.join()).await {
      std::panic::resume_unwind(panic);
    }
  }

  fn violation(&self, message: String) {
    self.record(Event::Violation { message });
  }
}

struct Props {
  protocol_range: (u32, u32),
  version: String,
  features: Option<Vec<String>>,
  statistics: TunnelStatistics,
  vpnc_scripts: Vec<String>,
}

impl Default for Props {
  fn default() -> Self {
    Self {
      // A pipe has no protocol 5.
      protocol_range: if cfg!(windows) { (6, 6) } else { (5, 6) },
      version: "1.7.0 (mock)".to_owned(),
      features: None,
      statistics: TunnelStatistics {
        rx_bytes: 0,
        tx_bytes: 0,
        rx_packets: 0,
        tx_packets: 0,
        age_ms: 0,
      },
      vpnc_scripts: Vec::new(),
    }
  }
}

/// What reaches the runner, tagged with the generation of the instance that received it.
enum Input {
  Call {
    generation: u64,
    member: Member,
    sender: Option<String>,
    args: Value,
    reply: oneshot::Sender<Result<Value, MockError>>,
  },
  ControllerLost {
    generation: u64,
  },
}

impl Input {
  fn generation(&self) -> u64 {
    match self {
      Self::Call { generation, .. } | Self::ControllerLost { generation } => *generation,
    }
  }
}

struct Shared {
  bus: Bus,
  serve: Serve,
  recorder: Recorder,
  inbox: mpsc::UnboundedSender<Input>,
  state: Mutex<ServiceState>,
  /// The last `VpnStateChanged` body: a protocol 5 signal goes out only when it changes.
  v5_sent: Mutex<String>,
  props: Mutex<Props>,
  controller: Mutex<Option<String>>,
  /// The generation of the instance that owns the bus name; 0 while none does.
  live: AtomicU64,
  /// Set when the service is off the bus for good, see [`Mock::closed`].
  closed: watch::Sender<bool>,
}

impl Shared {
  fn new(bus: Bus, serve: Serve, sink: Option<Sink>, inbox: mpsc::UnboundedSender<Input>) -> Self {
    Self {
      bus,
      serve,
      recorder: Recorder::new(sink),
      inbox,
      state: Mutex::new(idle()),
      v5_sent: Mutex::new(v5_json(&idle())),
      props: Mutex::new(Props::default()),
      controller: Mutex::new(None),
      live: AtomicU64::new(0),
      closed: watch::Sender::new(false),
    }
  }

  fn set(&self, property: Property) {
    let mut props = lock(&self.props);
    match property {
      Property::ProtocolRange(min, max) => props.protocol_range = (min, max),
      Property::Version(version) => props.version = version,
      Property::Features(features) => props.features = features,
      Property::Statistics(statistics) => props.statistics = statistics,
      Property::VpncScripts(scripts) => props.vpnc_scripts = scripts,
    }
  }

  fn read(&self, member: Member, sender: Option<String>) {
    self.recorder.record(Event::Call {
      member: member.name().to_owned(),
      sender,
      args: Value::Object(Map::new()),
    });
  }

  /// Records a scripted call and waits for the scenario's reply. `invalid` is the decode error of an
  /// argument that does not fit its gp-protocol type.
  async fn call(
    &self,
    generation: u64,
    member: Member,
    sender: Option<String>,
    args: Vec<(&str, Value)>,
    invalid: Option<String>,
  ) -> Result<Value, MockError> {
    let args = Value::Object(args.into_iter().map(|(name, value)| (name.to_owned(), value)).collect());
    self.recorder.record(Event::Call {
      member: member.name().to_owned(),
      sender: sender.clone(),
      args: args.clone(),
    });
    if let Some(message) = invalid {
      self.recorder.violation(format!("{}: {message}", member.name()));
      let interface = member.interface().unwrap_or(Interface::V6);
      let short = match interface {
        Interface::V5 => "InvalidArgs",
        Interface::V6 => "InvalidRequest",
      };
      return Err(MockError::of(interface, short, message));
    }
    let (reply, answer) = oneshot::channel();
    let input = Input::Call {
      generation,
      member,
      sender,
      args,
      reply,
    };
    if self.inbox.send(input).is_err() {
      return Err(MockError::failed("gp-mock-service is shutting down"));
    }
    answer
      .await
      .unwrap_or_else(|_| Err(MockError::failed("gp-mock-service dropped the call")))
  }

  fn statistics(&self) -> Option<TunnelStatistics> {
    let active = matches!(
      lock(&self.state).state,
      VpnState::Connected { .. } | VpnState::Reconnecting { .. }
    );
    active.then(|| lock(&self.props).statistics)
  }

  fn signal(&self, member: &str, body: &str) {
    self.recorder.record(Event::Signal {
      member: member.to_owned(),
      body: body.to_owned(),
    });
  }

  /// The instance of `generation` lost its connection while it owned the name.
  fn lost(&self, generation: u64) {
    if self
      .live
      .compare_exchange(generation, 0, Ordering::SeqCst, Ordering::SeqCst)
      .is_ok()
    {
      self.closed.send_replace(true);
    }
  }

  /// Clears the controller and records its loss if `name` is the controller; `false` when it is not,
  /// also when its loss was seen already.
  fn controller_left(&self, name: &str) -> bool {
    {
      let mut controller = lock(&self.controller);
      if controller.as_deref() != Some(name) {
        return false;
      }
      *controller = None;
    }
    self.recorder.record(Event::ControllerLost { name: name.to_owned() });
    true
  }

  /// A restarted service starts without an attempt or a controller.
  fn reset(&self) {
    *lock(&self.state) = idle();
    *lock(&self.v5_sent) = v5_json(&idle());
    *lock(&self.controller) = None;
  }
}

/// Decodes a JSON argument with its gp-protocol type; the recorded value is the type's own encoding,
/// or the raw string with the decode error.
fn decode<T: Shaped>(raw: &str) -> (Value, Option<String>) {
  match serde_json::from_str::<T>(raw).and_then(|typed| serde_json::to_value(&typed)) {
    Ok(value) => (value, None),
    Err(err) => (
      Value::String(raw.to_owned()),
      Some(format!("invalid {}: {err}", T::NAME)),
    ),
  }
}

struct Runner {
  shared: Arc<Shared>,
  vars: BTreeMap<String, String>,
  /// The clock variables used so far, kept for the whole run.
  clocks: BTreeMap<String, u64>,
  inputs: mpsc::UnboundedReceiver<Input>,
  /// `None` only after a failed restart, which ends the scenario.
  instance: Option<Instance>,
  /// The generation of the last instance started.
  generation: u64,
  /// The controller left before an `expect` of `ControllerLost` was reached.
  lost_seen: bool,
}

impl Runner {
  async fn run(mut self, steps: Vec<Step>, stop: oneshot::Receiver<()>) {
    let shared = Arc::clone(&self.shared);
    tokio::select! {
      () = self.play(steps) => {}
      () = async {
        let _ = stop.await;
        // Before the calls that wait are dropped, so that the pipe answers none of them.
        shared.live.store(0, Ordering::SeqCst);
      } => {}
    }
    self.leave().await;
  }

  async fn play(&mut self, steps: Vec<Step>) {
    for step in steps {
      if !self.step(step).await {
        break;
      }
    }
    if self.instance.is_none() {
      return;
    }
    self.shared.recorder.record(Event::Finished);
    while let Some(input) = self.next_input().await {
      if let Input::Call { member, reply, .. } = input {
        let message = format!("{} after the end of the scenario", member.name());
        self.shared.recorder.violation(message.clone());
        // The caller may have gone; nothing waits for the reply then.
        let _ = reply.send(Err(MockError::failed(format!("gp-mock-service: unexpected {message}"))));
      }
    }
  }

  /// The next input of the instance that owns the name. A call that reached an instance that has left
  /// fails as a call to a service that went away, without a violation.
  async fn next_input(&mut self) -> Option<Input> {
    loop {
      let input = self.inputs.recv().await?;
      if input.generation() == self.shared.live.load(Ordering::SeqCst) {
        return Some(input);
      }
      if let Input::Call { reply, .. } = input {
        let _ = reply.send(Err(MockError::failed("gp-mock-service left the bus")));
      }
    }
  }

  fn context(&mut self) -> Context<'_> {
    Context {
      vars: &self.vars,
      now: SystemTime::now(),
      clocks: &mut self.clocks,
    }
  }

  fn resolve(&mut self, value: &Value) -> Result<Value, String> {
    json::resolve(value, &mut self.context())
  }

  /// Runs one step; `false` ends the scenario.
  async fn step(&mut self, step: Step) -> bool {
    let line = step.line;
    match step.action {
      Action::Property(property) => self.shared.set(property),
      Action::Emit { state, after } => {
        tokio::time::sleep(after).await;
        let state = self
          .resolve(&state)
          .and_then(|state| decode_exact::<ServiceState>(&state, "ServiceState"));
        let emitted = match (state, &self.instance) {
          (Ok(state), Some(instance)) => instance.emit(&self.shared, state).await,
          (Ok(_), None) => Err("the service is off the bus".to_owned()),
          (Err(err), _) => Err(err),
        };
        if let Err(err) = emitted {
          self
            .shared
            .recorder
            .violation(format!("line {line}: emit failed: {err}"));
        }
      }
      Action::Restart { down, after } => {
        tokio::time::sleep(after).await;
        return self.restart(line, down).await;
      }
      Action::Expect(expect) => return self.expect(line, expect).await,
    }
    true
  }

  /// Leaves the bus; calls that reached the instance fail from now on.
  async fn leave(&mut self) {
    self.shared.live.store(0, Ordering::SeqCst);
    if let Some(instance) = self.instance.take() {
      instance.stop().await;
    }
  }

  /// Leaves the bus, stays away for `down`, and claims the name again with a fresh state.
  async fn restart(&mut self, line: usize, down: Duration) -> bool {
    self.leave().await;
    self.shared.recorder.record(Event::Stopped);
    tokio::time::sleep(down).await;
    self.shared.reset();
    self.generation += 1;
    match Instance::start(&self.shared, self.generation).await {
      Ok(instance) => {
        self.instance = Some(instance);
        true
      }
      Err(err) => {
        self
          .shared
          .recorder
          .violation(format!("line {line}: restart failed: {err}"));
        self.shared.closed.send_replace(true);
        false
      }
    }
  }

  async fn expect(&mut self, line: usize, expect: Expect) -> bool {
    if expect.member == Member::ControllerLost && std::mem::take(&mut self.lost_seen) {
      return true;
    }
    let deadline = expect
      .timeout
      .map(|timeout| (tokio::time::Instant::now() + timeout, timeout));
    loop {
      let input = match deadline {
        None => self.next_input().await,
        Some((deadline, timeout)) => match tokio::time::timeout_at(deadline, self.next_input()).await {
          Ok(input) => input,
          Err(_) => {
            self.shared.recorder.violation(format!(
              "line {line}: no {} within {} ms",
              expect.member.name(),
              timeout.as_millis()
            ));
            return false;
          }
        },
      };
      let Some(input) = input else { return false };
      let (member, sender, args, reply) = match input {
        Input::ControllerLost { .. } if expect.member == Member::ControllerLost => return true,
        Input::ControllerLost { .. } => {
          self.lost_seen = true;
          continue;
        }
        Input::Call {
          member,
          sender,
          args,
          reply,
          ..
        } => (member, sender, args, reply),
      };
      let pattern = self.resolve(&expect.args);
      if member != expect.member || !pattern.as_ref().is_ok_and(|pattern| json::matches(pattern, &args)) {
        let message = format!(
          "line {line}: expected {} matching {}, got {} with {}",
          expect.member.name(),
          pattern.unwrap_or_else(Value::String),
          member.name(),
          args
        );
        self.shared.recorder.violation(message.clone());
        let _ = reply.send(Err(MockError::failed(format!("gp-mock-service: {message}"))));
        continue;
      }
      let Some(scripted) = expect.reply else { return true };
      tokio::time::sleep(scripted.after).await;
      let resolved = scripted.outcome.resolve(member.returns(), &mut self.context());
      let outcome = resolved.unwrap_or_else(|err| {
        let message = format!("line {}: bad reply: {err}", scripted.line);
        self.shared.recorder.violation(message.clone());
        Err(MockError::failed(format!("gp-mock-service: {message}")))
      });
      if outcome.is_ok() && member.takes_control() {
        lock(&self.shared.controller).clone_from(&sender);
        self.lost_seen = false;
        if let Some(name) = sender {
          self.check_controller(&name).await;
        }
      }
      let _ = reply.send(outcome);
      return true;
    }
  }

  /// A caller that left the bus while its call waited for the reply became the controller only after
  /// its `NameOwnerChanged`, so the watch did not report it; it is lost at once.
  async fn check_controller(&mut self, name: &str) {
    let Some(instance) = &self.instance else { return };
    if !instance.has(name).await && self.shared.controller_left(name) {
      self.lost_seen = true;
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::scenario::{Outcome, Reply};

  fn call(generation: u64) -> (Input, oneshot::Receiver<Result<Value, MockError>>) {
    let (reply, answer) = oneshot::channel();
    let input = Input::Call {
      generation,
      member: Member::V6Disconnect,
      sender: None,
      args: Value::Object(Map::new()),
      reply,
    };
    (input, answer)
  }

  /// A call or controller loss that reached an instance before a restart may enter the inbox after the
  /// runner left that instance; it must not meet an `expect` of the next instance.
  #[tokio::test]
  async fn inputs_of_an_instance_that_left_fail_without_a_violation() {
    let (inbox, inputs) = mpsc::unbounded_channel();
    let serve = Serve { v5: true, v6: true };
    #[cfg(unix)]
    let bus = Bus::Session;
    #[cfg(windows)]
    let bus = Bus::Pipe(String::new());
    let shared = Arc::new(Shared::new(bus, serve, None, inbox));
    shared.live.store(2, Ordering::SeqCst);
    let mut runner = Runner {
      shared: Arc::clone(&shared),
      vars: BTreeMap::new(),
      clocks: BTreeMap::new(),
      inputs,
      instance: None,
      generation: 2,
      lost_seen: false,
    };
    let (stale, stale_answer) = call(1);
    let (fresh, fresh_answer) = call(2);
    shared.inbox.send(stale).unwrap();
    shared.inbox.send(Input::ControllerLost { generation: 1 }).unwrap();
    shared.inbox.send(fresh).unwrap();
    let expect = Expect {
      member: Member::V6Disconnect,
      args: Value::Object(Map::new()),
      timeout: Some(Duration::from_secs(1)),
      reply: Some(Reply {
        line: 2,
        after: Duration::ZERO,
        outcome: Outcome::Ok(Value::Null),
      }),
    };
    assert!(runner.expect(1, expect).await);
    let stale = stale_answer.await.unwrap().unwrap_err();
    assert!(stale.message.contains("left the bus"), "{stale:?}");
    assert_eq!(fresh_answer.await.unwrap().unwrap(), Value::Null);
    assert!(!runner.lost_seen);
    let records = lock(&shared.recorder.records).clone();
    assert!(!records.iter().any(|record| record.event.is_violation()), "{records:?}");
  }

  /// A sink that blocks, as a write to a stdout pipe nobody reads does, must not hold up the D-Bus
  /// thread that records a call; `drain` still hands it every record in order.
  #[tokio::test]
  async fn a_blocked_sink_holds_up_no_record() {
    let (open, gate) = std::sync::mpsc::channel::<()>();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink: Sink = {
      let (seen, gate) = (Arc::clone(&seen), Mutex::new(gate));
      Box::new(move |record: &Record| {
        let _ = lock(&gate).recv();
        lock(&seen).push(record.clone());
      })
    };
    let recorder = Arc::new(Recorder::new(Some(sink)));
    let (done, recorded) = std::sync::mpsc::channel();
    let recording = Arc::clone(&recorder);
    std::thread::spawn(move || {
      for message in ["a", "b", "c"] {
        recording.violation(message.to_owned());
      }
      let _ = done.send(());
    });
    recorded
      .recv_timeout(Duration::from_secs(5))
      .expect("a blocked sink held up the records");
    assert_eq!(lock(&recorder.records).len(), 3);
    assert!(lock(&seen).is_empty());
    for _ in 0..3 {
      open.send(()).unwrap();
    }
    recorder.drain().await;
    assert_eq!(*lock(&seen), *lock(&recorder.records));
    recorder.violation("late".to_owned());
    assert_eq!(lock(&seen).len(), 3, "the sink got a record after drain");
  }
}
