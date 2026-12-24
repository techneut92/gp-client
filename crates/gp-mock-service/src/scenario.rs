use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::time::{Duration, SystemTime};

use gp_protocol::{
  AuthPrompt, ConnectAuthRequest, Failure, ProbeReply, ProbeRequest, PromptAnswer, SavedSignIn, ServiceState,
  TunnelStatistics, v5,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use zbus::message::{Header, Message};
use zbus::names::{ErrorName, OwnedErrorName};

use crate::json::{self, Context};
use crate::pattern::{Check, check};

const KINDS: [&str; 7] = ["serve", "vars", "property", "expect", "reply", "emit", "restart"];

const V6_ERRORS: [&str; 8] = [
  "NotAuthorized",
  "Busy",
  "NotController",
  "StalePrompt",
  "InvalidRequest",
  "Rejected",
  "NotConnected",
  "NotAllowed",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Interface {
  V5,
  V6,
}

impl Interface {
  pub(crate) fn error_name(self, short: &str) -> String {
    match self {
      Self::V5 => format!("org.freedesktop.DBus.Error.{short}"),
      Self::V6 => format!("io.github.techneut92.GPService2.Error.{short}"),
    }
  }
}

/// Every member a scenario can name, with its reply type: one table for parsing, recording and replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Member {
  V5Connect,
  V5Disconnect,
  V5Probe,
  V5ConnectAuth,
  V5SubmitMfa,
  V5SelectGateway,
  V5ResendMfa,
  V5Status,
  V6ProtocolRange,
  V6Version,
  V6Features,
  V6Probe,
  V6ConnectAuth,
  V6Disconnect,
  V6Answer,
  V6ExtendSession,
  V6TakeIssuedSignIn,
  V6PromptDetails,
  V6State,
  V6Statistics,
  V6VpncScripts,
  ControllerLost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Returns {
  /// Answered by the mock from its state and properties, never scripted.
  Auto,
  /// An event, not a call.
  Nothing,
  Unit,
  Attempt,
  ProbeV5,
  ProbeV6,
  SignIn,
  Prompt,
}

impl Member {
  const ALL: [Self; 22] = [
    Self::V5Connect,
    Self::V5Disconnect,
    Self::V5Probe,
    Self::V5ConnectAuth,
    Self::V5SubmitMfa,
    Self::V5SelectGateway,
    Self::V5ResendMfa,
    Self::V5Status,
    Self::V6ProtocolRange,
    Self::V6Version,
    Self::V6Features,
    Self::V6Probe,
    Self::V6ConnectAuth,
    Self::V6Disconnect,
    Self::V6Answer,
    Self::V6ExtendSession,
    Self::V6TakeIssuedSignIn,
    Self::V6PromptDetails,
    Self::V6State,
    Self::V6Statistics,
    Self::V6VpncScripts,
    Self::ControllerLost,
  ];

  pub(crate) fn name(self) -> &'static str {
    match self {
      Self::V5Connect => "GPService1.Connect",
      Self::V5Disconnect => "GPService1.Disconnect",
      Self::V5Probe => "GPService1.Probe",
      Self::V5ConnectAuth => "GPService1.ConnectAuth",
      Self::V5SubmitMfa => "GPService1.SubmitMfa",
      Self::V5SelectGateway => "GPService1.SelectGateway",
      Self::V5ResendMfa => "GPService1.ResendMfa",
      Self::V5Status => "GPService1.Status",
      Self::V6ProtocolRange => "GPService2.ProtocolRange",
      Self::V6Version => "GPService2.Version",
      Self::V6Features => "GPService2.Features",
      Self::V6Probe => "GPService2.Probe",
      Self::V6ConnectAuth => "GPService2.ConnectAuth",
      Self::V6Disconnect => "GPService2.Disconnect",
      Self::V6Answer => "GPService2.Answer",
      Self::V6ExtendSession => "GPService2.ExtendSession",
      Self::V6TakeIssuedSignIn => "GPService2.TakeIssuedSignIn",
      Self::V6PromptDetails => "GPService2.PromptDetails",
      Self::V6State => "GPService2.State",
      Self::V6Statistics => "GPService2.Statistics",
      Self::V6VpncScripts => "GPService2.VpncScripts",
      Self::ControllerLost => "ControllerLost",
    }
  }

  pub(crate) fn interface(self) -> Option<Interface> {
    match self.name().split_once('.')?.0 {
      "GPService1" => Some(Interface::V5),
      _ => Some(Interface::V6),
    }
  }

  /// The argument names for `args`, each with the check of a pattern against its type.
  pub(crate) fn args(self) -> &'static [(&'static str, Check)] {
    match self {
      Self::V5Connect => &[("request", check::<v5::ConnectRequest>)],
      Self::V5Probe => &[("request", check::<v5::ProbeRequest>)],
      Self::V5ConnectAuth => &[("request", check::<v5::ConnectAuthRequest>)],
      Self::V6Probe => &[("request", check::<ProbeRequest>)],
      Self::V6ConnectAuth => &[("request", check::<ConnectAuthRequest>)],
      Self::V5SubmitMfa => &[("code", check::<String>)],
      Self::V5SelectGateway => &[("gateway", check::<String>)],
      Self::V6Answer => &[("promptId", check::<u64>), ("answer", check::<PromptAnswer>)],
      Self::V6TakeIssuedSignIn => &[("attempt", check::<u64>)],
      Self::V6PromptDetails => &[("promptId", check::<u64>)],
      _ => &[],
    }
  }

  pub(crate) fn returns(self) -> Returns {
    match self {
      Self::V5Status
      | Self::V6ProtocolRange
      | Self::V6Version
      | Self::V6Features
      | Self::V6State
      | Self::V6Statistics
      | Self::V6VpncScripts => Returns::Auto,
      Self::ControllerLost => Returns::Nothing,
      Self::V5Connect
      | Self::V5Disconnect
      | Self::V5ConnectAuth
      | Self::V5SubmitMfa
      | Self::V5SelectGateway
      | Self::V5ResendMfa
      | Self::V6Disconnect
      | Self::V6Answer
      | Self::V6ExtendSession => Returns::Unit,
      Self::V6ConnectAuth => Returns::Attempt,
      Self::V5Probe => Returns::ProbeV5,
      Self::V6Probe => Returns::ProbeV6,
      Self::V6TakeIssuedSignIn => Returns::SignIn,
      Self::V6PromptDetails => Returns::Prompt,
    }
  }

  /// A successful call of this member makes its caller the controller.
  pub(crate) fn takes_control(self) -> bool {
    matches!(self, Self::V5Connect | Self::V5ConnectAuth | Self::V6ConnectAuth)
  }

  fn parse(name: &str) -> Option<Self> {
    Self::ALL.into_iter().find(|member| member.name() == name)
  }
}

impl Returns {
  /// Whether `value` decodes as this reply with the gp-protocol types.
  pub(crate) fn check(self, value: &Value) -> Result<(), String> {
    match self {
      Self::Unit if value.is_null() => Ok(()),
      Self::Unit => Err("this member returns nothing: reply {\"ok\": null}".to_owned()),
      Self::Attempt => value
        .as_u64()
        .map(drop)
        .ok_or_else(|| "this member returns an attempt id, an unsigned integer".to_owned()),
      Self::ProbeV5 => decode_exact::<v5::ProbeReply>(value, "v5 ProbeReply").map(drop),
      Self::ProbeV6 => decode_exact::<ProbeReply>(value, "ProbeReply").map(drop),
      Self::SignIn => decode_exact::<Option<SavedSignIn>>(value, "SavedSignIn or null").map(drop),
      Self::Prompt => decode_exact::<AuthPrompt>(value, "AuthPrompt").map(drop),
      Self::Auto | Self::Nothing => Err("this member takes no reply line".to_owned()),
    }
  }
}

/// Decodes `value` with its gp-protocol type and refuses a key the type drops, such as a field in the
/// wrong object; a `null` or `[]` the type leaves out is no loss.
pub(crate) fn decode_exact<T: DeserializeOwned + Serialize>(value: &Value, what: &str) -> Result<T, String> {
  let typed = T::deserialize(value).map_err(|err| format!("not a {what}: {err}"))?;
  let again = serde_json::to_value(&typed).map_err(|err| format!("not a {what}: {err}"))?;
  match dropped(value, &again) {
    Some(path) => Err(format!("not a {what}: unknown key `{path}`")),
    None => Ok(typed),
  }
}

/// The path of the first key of `input` that `output` lacks.
fn dropped(input: &Value, output: &Value) -> Option<String> {
  match (input, output) {
    (Value::Object(input), Value::Object(output)) => input.iter().find_map(|(key, item)| match output.get(key) {
      Some(out) => dropped(item, out).map(|path| format!("{key}.{path}")),
      None if item.is_null() || item.as_array().is_some_and(Vec::is_empty) => None,
      None => Some(key.clone()),
    }),
    (Value::Array(input), Value::Array(output)) => input
      .iter()
      .zip(output)
      .enumerate()
      .find_map(|(index, (item, out))| dropped(item, out).map(|path| format!("{index}.{path}"))),
    _ => None,
  }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Serve {
  pub v5: bool,
  pub v6: bool,
}

impl Serve {
  fn serves(self, interface: Interface) -> bool {
    match interface {
      Interface::V5 => self.v5,
      Interface::V6 => self.v6,
    }
  }
}

#[derive(Debug, Clone)]
pub(crate) enum Property {
  ProtocolRange(u32, u32),
  Version(String),
  /// `None`: a backend without the property.
  Features(Option<Vec<String>>),
  Statistics(TunnelStatistics),
  VpncScripts(Vec<String>),
}

#[derive(Debug, Clone)]
pub(crate) enum Outcome {
  Ok(Value),
  /// `body` is the reply without `error`: its `message` or `failure`, templates unresolved.
  Err {
    name: OwnedErrorName,
    body: Value,
  },
}

impl Outcome {
  /// Resolves the templates and checks the result: an `ok` value against `returns`, a `failure` against
  /// `Failure`. The outer `Err` says why the reply does not fit; the inner one is the scripted error.
  pub(crate) fn resolve(&self, returns: Returns, ctx: &mut Context<'_>) -> Result<Result<Value, MockError>, String> {
    match self {
      Self::Ok(value) => {
        let value = json::resolve(value, ctx)?;
        returns.check(&value)?;
        Ok(Ok(value))
      }
      Self::Err { name, body } => {
        let message = error_message(&json::resolve(body, ctx)?)?;
        Ok(Err(MockError {
          name: name.clone(),
          message,
        }))
      }
    }
  }
}

/// A D-Bus error with any name, as a scenario's `reply` gives it.
#[derive(Debug, Clone)]
pub(crate) struct MockError {
  pub name: OwnedErrorName,
  pub message: String,
}

impl MockError {
  pub(crate) fn of(interface: Interface, short: &str, message: impl Into<String>) -> Self {
    let name = OwnedErrorName::try_from(interface.error_name(short))
      .unwrap_or_else(|_| ErrorName::from_static_str_unchecked("org.freedesktop.DBus.Error.Failed").into());
    Self {
      name,
      message: message.into(),
    }
  }

  pub(crate) fn failed(message: impl Into<String>) -> Self {
    Self::of(Interface::V5, "Failed", message)
  }
}

impl zbus::DBusError for MockError {
  fn create_reply(&self, call: &Header<'_>) -> zbus::Result<Message> {
    Message::error(call, self.name.as_ref()).build(&(self.message.as_str(),))
  }

  fn name(&self) -> ErrorName<'_> {
    self.name.as_ref()
  }

  fn description(&self) -> Option<&str> {
    Some(&self.message)
  }
}

#[derive(Debug, Clone)]
pub(crate) struct Reply {
  /// The `reply` line, or the `expect` line for a default reply.
  pub line: usize,
  pub after: Duration,
  pub outcome: Outcome,
}

#[derive(Debug, Clone)]
pub(crate) struct Expect {
  pub member: Member,
  pub args: Value,
  pub timeout: Option<Duration>,
  /// `None` only for `ControllerLost`.
  pub reply: Option<Reply>,
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
  Property(Property),
  Expect(Expect),
  Emit { state: Value, after: Duration },
  Restart { down: Duration, after: Duration },
}

#[derive(Debug, Clone)]
pub(crate) struct Step {
  pub line: usize,
  pub action: Action,
}

/// A parsed and validated scenario file.
#[derive(Debug, Clone)]
pub struct Scenario {
  pub(crate) serve: Serve,
  pub(crate) vars: BTreeMap<String, String>,
  pub(crate) steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
  /// 1-based; 0 when the error is not about one line.
  pub line: usize,
  pub message: String,
}

impl fmt::Display for LoadError {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self.line {
      0 => f.write_str(&self.message),
      line => write!(f, "line {line}: {}", self.message),
    }
  }
}

impl std::error::Error for LoadError {}

impl Scenario {
  /// Reads and validates a scenario; `vars` override the scenario's `vars` line.
  pub fn load(path: impl AsRef<Path>, vars: &[(String, String)]) -> Result<Self, LoadError> {
    let text = std::fs::read_to_string(path.as_ref()).map_err(|err| LoadError {
      line: 0,
      message: format!("{}: {err}", path.as_ref().display()),
    })?;
    Self::parse(&text, vars)
  }

  pub fn parse(text: &str, vars: &[(String, String)]) -> Result<Self, LoadError> {
    let mut parser = Parser::default();
    for (index, raw) in text.lines().enumerate() {
      let line = raw.trim();
      if line.is_empty() || line.starts_with("//") {
        continue;
      }
      parser.line(index + 1, line).map_err(|message| LoadError {
        line: index + 1,
        message,
      })?;
    }
    parser.finish(vars)
  }
}

#[derive(Default)]
struct Parser {
  serve: Option<Serve>,
  vars: Option<BTreeMap<String, String>>,
  steps: Vec<Step>,
  /// The last step is an `expect` that has no `reply` line yet.
  open: bool,
}

impl Parser {
  fn serve(&self) -> Serve {
    self.serve.unwrap_or(Serve { v5: true, v6: true })
  }

  fn line(&mut self, number: usize, text: &str) -> Result<(), String> {
    let object: Map<String, Value> = serde_json::from_str(text).map_err(|err| format!("not a JSON object: {err}"))?;
    let kinds: Vec<&str> = KINDS.into_iter().filter(|kind| object.contains_key(*kind)).collect();
    let [kind] = kinds[..] else {
      return Err(format!("a line has exactly one of {}", KINDS.join(", ")));
    };
    let allowed: &[&str] = match kind {
      "expect" => &["args", "timeoutMs"],
      "property" => &["value"],
      "reply" | "emit" | "restart" => &["afterMs"],
      _ => &[],
    };
    if let Some(key) = object
      .keys()
      .find(|key| *key != kind && !allowed.contains(&key.as_str()))
    {
      return Err(format!("unknown key `{key}` in a `{kind}` line"));
    }
    if kind != "reply" {
      self.close()?;
    }
    let value = &object[kind];
    let after = millis(object.get("afterMs"), "afterMs")?.unwrap_or_default();
    match kind {
      "serve" => self.serve_line(value),
      "vars" => self.vars_line(value),
      "property" => {
        if !self.serve().v6 {
          return Err("properties belong to GPService2, which this scenario does not serve".to_owned());
        }
        let name = value.as_str().ok_or("`property` names a property")?;
        let property = property(name, object.get("value"))?;
        self.push(number, Action::Property(property));
        Ok(())
      }
      "expect" => {
        let expect = self.expect_line(value, object.get("args"), object.get("timeoutMs"))?;
        self.open = expect.member.returns() != Returns::Nothing;
        self.push(number, Action::Expect(expect));
        Ok(())
      }
      "reply" => self.reply_line(number, value, after),
      "emit" => {
        self.push(
          number,
          Action::Emit {
            state: value.clone(),
            after,
          },
        );
        Ok(())
      }
      _ => {
        let down = millis(Some(value), "restart")?.unwrap_or_default();
        self.push(number, Action::Restart { down, after });
        Ok(())
      }
    }
  }

  fn push(&mut self, line: usize, action: Action) {
    self.steps.push(Step { line, action });
  }

  fn header_allowed(&self, kind: &str) -> Result<(), String> {
    if self.steps.is_empty() {
      Ok(())
    } else {
      Err(format!("`{kind}` comes before every step"))
    }
  }

  fn serve_line(&mut self, value: &Value) -> Result<(), String> {
    self.header_allowed("serve")?;
    if self.serve.is_some() {
      return Err("only one `serve` line".to_owned());
    }
    let names: Vec<String> = serde_json::from_value(value.clone())
      .map_err(|_| "`serve` lists interfaces: [\"GPService1\", \"GPService2\"]".to_owned())?;
    let mut serve = Serve { v5: false, v6: false };
    for name in &names {
      let flag = match name.as_str() {
        "GPService1" => &mut serve.v5,
        "GPService2" => &mut serve.v6,
        other => return Err(format!("unknown interface `{other}`")),
      };
      if std::mem::replace(flag, true) {
        return Err(format!("`{name}` is listed twice"));
      }
    }
    if names.is_empty() {
      return Err("`serve` needs at least one interface".to_owned());
    }
    self.serve = Some(serve);
    Ok(())
  }

  fn vars_line(&mut self, value: &Value) -> Result<(), String> {
    self.header_allowed("vars")?;
    if self.vars.is_some() {
      return Err("only one `vars` line".to_owned());
    }
    let vars: BTreeMap<String, String> =
      serde_json::from_value(value.clone()).map_err(|_| "`vars` maps names to strings".to_owned())?;
    if let Some(name) = vars.keys().find(|name| !json::is_variable(name)) {
      return Err(format!("`{name}` is not a variable name"));
    }
    self.vars = Some(vars);
    Ok(())
  }

  fn expect_line(&self, value: &Value, args: Option<&Value>, timeout: Option<&Value>) -> Result<Expect, String> {
    let name = value
      .as_str()
      .ok_or("`expect` names a member, such as \"GPService2.ConnectAuth\"")?;
    let member = Member::parse(name).ok_or_else(|| format!("unknown member `{name}`"))?;
    match member.returns() {
      Returns::Auto if matches!(member, Member::V5Status | Member::V6State) => {
        return Err(format!(
          "`{name}` answers with the last emitted state and is never scripted"
        ));
      }
      Returns::Auto => {
        return Err(format!(
          "`{name}` is answered from a `property` line and is never scripted"
        ));
      }
      _ => {}
    }
    if let Some(interface) = member.interface()
      && !self.serve().serves(interface)
    {
      return Err(format!("`{name}` belongs to an interface this scenario does not serve"));
    }
    let args = match args {
      None => Value::Object(Map::new()),
      Some(Value::Object(map)) => {
        if let Some(key) = map.keys().find(|key| !member.args().iter().any(|(arg, _)| arg == key)) {
          let names: Vec<&str> = member.args().iter().map(|(arg, _)| *arg).collect();
          return Err(format!(
            "`{name}` has no argument `{key}`; its arguments: {}",
            names.join(", ")
          ));
        }
        Value::Object(map.clone())
      }
      Some(_) => return Err("`args` is an object of argument patterns by name".to_owned()),
    };
    Ok(Expect {
      member,
      args,
      timeout: millis(timeout, "timeoutMs")?,
      reply: None,
    })
  }

  fn reply_line(&mut self, line: usize, value: &Value, after: Duration) -> Result<(), String> {
    let Some(Step {
      action: Action::Expect(expect),
      ..
    }) = self.steps.last_mut().filter(|_| self.open)
    else {
      return Err("a `reply` line follows the `expect` line it answers".to_owned());
    };
    self.open = false;
    let object = value
      .as_object()
      .ok_or("`reply` is {\"ok\": value} or {\"error\": name}")?;
    let outcome = if let Some(ok) = object.get("ok") {
      if object.len() != 1 {
        return Err("an `ok` reply has no other keys".to_owned());
      }
      Outcome::Ok(ok.clone())
    } else {
      let interface = expect.member.interface().ok_or("`ControllerLost` takes no reply")?;
      error_outcome(interface, object)?
    };
    expect.reply = Some(Reply { line, after, outcome });
    Ok(())
  }

  /// Ends an open `expect`: a member that returns nothing replies `{"ok": null}` by default.
  fn close(&mut self) -> Result<(), String> {
    if !std::mem::take(&mut self.open) {
      return Ok(());
    }
    let Some(Step {
      line,
      action: Action::Expect(expect),
    }) = self.steps.last_mut()
    else {
      return Ok(());
    };
    if expect.member.returns() != Returns::Unit {
      return Err(format!(
        "the `expect` on line {line} needs a `reply` line: {} returns a value",
        expect.member.name()
      ));
    }
    expect.reply = Some(Reply {
      line: *line,
      after: Duration::ZERO,
      outcome: Outcome::Ok(Value::Null),
    });
    Ok(())
  }

  fn finish(mut self, overrides: &[(String, String)]) -> Result<Scenario, LoadError> {
    self.close().map_err(|message| LoadError { line: 0, message })?;
    let serve = self.serve();
    let mut vars = self.vars.unwrap_or_default();
    for (name, value) in overrides {
      let Some(declared) = vars.get_mut(name) else {
        let names = vars.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
        let names = if names.is_empty() { "none" } else { &names };
        return Err(LoadError {
          line: 0,
          message: format!("`{name}` is not a variable of this scenario; its variables: {names}"),
        });
      };
      value.clone_into(declared);
    }
    let mut clocks = BTreeMap::new();
    let mut ctx = Context {
      vars: &vars,
      now: SystemTime::now(),
      clocks: &mut clocks,
    };
    for step in &self.steps {
      validate(step, &mut ctx)?;
    }
    Ok(Scenario {
      serve,
      vars,
      steps: self.steps,
    })
  }
}

fn validate(step: &Step, ctx: &mut Context<'_>) -> Result<(), LoadError> {
  let at = |line: usize| move |message: String| LoadError { line, message };
  match &step.action {
    Action::Emit { state, .. } => {
      json::resolve(state, ctx)
        .and_then(|state| decode_exact::<ServiceState>(&state, "ServiceState"))
        .map_err(at(step.line))?;
    }
    Action::Expect(expect) => {
      let args = json::resolve(&expect.args, ctx).map_err(at(step.line))?;
      for (name, check) in expect.member.args() {
        if let Some(pattern) = args.get(name) {
          check(pattern).map_err(|err| at(step.line)(format!("`args.{name}`: {err}")))?;
        }
      }
      if let Some(Reply { line, outcome, .. }) = &expect.reply {
        outcome
          .resolve(expect.member.returns(), ctx)
          .map(drop)
          .map_err(|message| at(*line)(format!("reply: {message}")))?;
      }
    }
    Action::Property(_) | Action::Restart { .. } => {}
  }
  Ok(())
}

fn error_outcome(interface: Interface, object: &Map<String, Value>) -> Result<Outcome, String> {
  if let Some(key) = object
    .keys()
    .find(|key| !["error", "message", "failure"].contains(&key.as_str()))
  {
    return Err(format!("unknown key `{key}` in an error reply"));
  }
  let short = object
    .get("error")
    .and_then(Value::as_str)
    .ok_or("`reply` is {\"ok\": value} or {\"error\": name}")?;
  let full = if short.contains('.') {
    short.to_owned()
  } else if interface == Interface::V6 && !V6_ERRORS.contains(&short) {
    return Err(format!(
      "GPService2 has no error `{short}`; its errors: {}",
      V6_ERRORS.join(", ")
    ));
  } else {
    interface.error_name(short)
  };
  let name = OwnedErrorName::try_from(full.clone()).map_err(|err| format!("`{full}` is no error name: {err}"))?;
  if object.contains_key("message") && object.contains_key("failure") {
    return Err("an error reply has a `message` or a `failure`, not both".to_owned());
  }
  if object.get("message").is_some_and(|message| !message.is_string()) {
    return Err("`message` is a string".to_owned());
  }
  let body = object
    .iter()
    .filter(|(key, _)| *key != "error")
    .map(|(key, value)| (key.clone(), value.clone()))
    .collect();
  Ok(Outcome::Err {
    name,
    body: Value::Object(body),
  })
}

/// The message of an error reply from its resolved body: the `message`, or the `failure` as JSON.
fn error_message(body: &Value) -> Result<String, String> {
  if let Some(failure) = body.get("failure") {
    let failure = decode_exact::<Failure>(failure, "Failure").map_err(|err| format!("`failure` is {err}"))?;
    return serde_json::to_string(&failure).map_err(|err| err.to_string());
  }
  Ok(match body.get("message") {
    None => String::new(),
    Some(Value::String(text)) => text.clone(),
    // A message that is only a clock template resolves to a number.
    Some(number) => number.to_string(),
  })
}

fn property(name: &str, value: Option<&Value>) -> Result<Property, String> {
  let value = value.ok_or("a `property` line has a `value`")?.clone();
  let bad = |err: serde_json::Error| format!("bad value for `{name}`: {err}");
  Ok(match name {
    "ProtocolRange" => {
      let (min, max) = serde_json::from_value(value).map_err(bad)?;
      Property::ProtocolRange(min, max)
    }
    "Version" => Property::Version(serde_json::from_value(value).map_err(bad)?),
    "Features" => Property::Features(serde_json::from_value(value).map_err(bad)?),
    "Statistics" => Property::Statistics(
      decode_exact(&value, "TunnelStatistics").map_err(|err| format!("bad value for `{name}`: {err}"))?,
    ),
    "VpncScripts" => Property::VpncScripts(serde_json::from_value(value).map_err(bad)?),
    other => {
      return Err(format!(
        "unknown property `{other}`; properties: ProtocolRange, Version, Features, Statistics, VpncScripts"
      ));
    }
  })
}

fn millis(value: Option<&Value>, key: &str) -> Result<Option<Duration>, String> {
  value
    .map(|value| {
      value
        .as_u64()
        .map(Duration::from_millis)
        .ok_or_else(|| format!("`{key}` is a number of milliseconds"))
    })
    .transpose()
}

#[cfg(test)]
mod tests {
  use super::*;

  fn error(text: &str) -> LoadError {
    Scenario::parse(text, &[]).expect_err("the scenario must not load")
  }

  #[test]
  fn defaults_fill_unit_replies_and_both_interfaces() {
    let scenario = Scenario::parse(
      "// comment\n\n{\"expect\":\"GPService2.Disconnect\"}\n{\"expect\":\"ControllerLost\"}\n",
      &[],
    )
    .unwrap();
    assert_eq!(scenario.serve, Serve { v5: true, v6: true });
    let [first, second] = &scenario.steps[..] else {
      panic!("two steps expected");
    };
    assert_eq!(first.line, 3);
    assert!(matches!(
      &first.action,
      Action::Expect(Expect {
        reply: Some(Reply {
          outcome: Outcome::Ok(Value::Null),
          ..
        }),
        ..
      })
    ));
    assert!(matches!(&second.action, Action::Expect(Expect { reply: None, .. })));
  }

  #[test]
  fn value_members_need_a_reply() {
    let err = error(
      "{\"expect\":\"GPService2.ConnectAuth\"}\n{\"emit\":{\"attempt\":1,\"state\":{\"kind\":\"disconnecting\",\"cancelling\":true}}}",
    );
    assert_eq!(err.line, 2);
    assert!(err.message.contains("needs a `reply`"), "{err}");
    assert!(
      error("{\"expect\":\"GPService2.ConnectAuth\"}")
        .message
        .contains("needs a `reply`")
    );
  }

  #[test]
  fn replies_are_checked_against_the_member_at_the_reply_line() {
    let err = error("{\"expect\":\"GPService2.ConnectAuth\"}\n{\"reply\":{\"ok\":\"one\"}}");
    assert_eq!(err.line, 2);
    assert!(
      err.message.starts_with("reply: ") && err.message.contains("attempt id"),
      "{err}"
    );
    let err = error("{\"expect\":\"GPService2.Probe\"}\n// the reply\n{\"reply\":{\"ok\":{\"kind\":\"saml\"}}}");
    assert_eq!(err.line, 3);
    assert!(err.message.starts_with("reply: not a ProbeReply"), "{err}");
    let err = error("{\"expect\":\"GPService2.Probe\",\"args\":{\"request\":\"${A}\"}}\n{\"reply\":{\"ok\":\"${B}\"}}");
    assert_eq!((err.line, err.message.as_str()), (1, "unknown variable `A`"));
    let err = error(
      "{\"vars\":{\"A\":\"a\"}}\n{\"expect\":\"GPService2.Probe\",\"args\":{\"request\":{\"target\":{\"server\":\"${A}\"}}}}\n{\"reply\":{\"ok\":\"${B}\"}}",
    );
    assert_eq!((err.line, err.message.as_str()), (3, "reply: unknown variable `B`"));
    assert!(
      error("{\"reply\":{\"ok\":null}}")
        .message
        .contains("follows the `expect`")
    );
    assert!(
      error("{\"expect\":\"ControllerLost\"}\n{\"reply\":{\"ok\":null}}")
        .message
        .contains("follows the `expect`")
    );
    assert!(
      error("{\"expect\":\"GPService2.Answer\"}\n{\"reply\":{\"error\":\"Stale\"}}")
        .message
        .contains("no error `Stale`")
    );
  }

  /// The error replies of a scenario as the mock sends them.
  fn sent_errors(scenario: &Scenario) -> Vec<(String, String)> {
    let mut clocks = BTreeMap::new();
    let mut ctx = Context {
      vars: &scenario.vars,
      now: SystemTime::now(),
      clocks: &mut clocks,
    };
    scenario
      .steps
      .iter()
      .filter_map(|step| match &step.action {
        Action::Expect(Expect {
          member,
          reply: Some(Reply { outcome, .. }),
          ..
        }) => outcome.resolve(member.returns(), &mut ctx).unwrap().err(),
        _ => None,
      })
      .map(|err| (err.name.to_string(), err.message))
      .collect()
  }

  #[test]
  fn error_replies_resolve_names_per_interface_and_templates_when_sent() {
    let scenario = Scenario::parse(
      concat!(
        "{\"vars\":{\"GW\":\"gw2.example.com\",\"PROMPT\":\"1\"}}\n",
        "{\"expect\":\"GPService2.Answer\"}\n{\"reply\":{\"error\":\"StalePrompt\"}}\n",
        "{\"expect\":\"GPService1.Connect\"}\n{\"reply\":{\"error\":\"AccessDenied\",\"message\":\"no\"}}\n",
        "{\"expect\":\"GPService2.ConnectAuth\"}\n",
        "{\"reply\":{\"error\":\"Rejected\",\"failure\":{\"kind\":{\"code\":\"requestRejected\",\"field\":\"vpncScript\"},\"detail\":\"d\",\"server\":\"${GW}\"}}}\n",
        "{\"expect\":\"GPService2.Answer\"}\n{\"reply\":{\"error\":\"StalePrompt\",\"message\":\"prompt ${PROMPT} at ${GW}\"}}\n",
        "{\"expect\":\"GPService2.Disconnect\"}\n{\"reply\":{\"error\":\"NotConnected\",\"message\":\"${now}\"}}\n",
      ),
      &[("GW".to_owned(), "127.0.0.1:4443".to_owned())],
    )
    .unwrap();
    let errors = sent_errors(&scenario);
    assert_eq!(
      errors[0],
      (
        "io.github.techneut92.GPService2.Error.StalePrompt".to_owned(),
        String::new()
      )
    );
    assert_eq!(
      errors[1],
      ("org.freedesktop.DBus.Error.AccessDenied".to_owned(), "no".to_owned())
    );
    assert_eq!(errors[2].0, "io.github.techneut92.GPService2.Error.Rejected");
    let failure: Failure = serde_json::from_str(&errors[2].1).unwrap();
    assert_eq!(failure.server.as_deref(), Some("127.0.0.1:4443"));
    assert!(errors[2].1.contains("\"vpncScript\""), "{errors:?}");
    assert_eq!(errors[3].1, "prompt 1 at 127.0.0.1:4443");
    assert!(errors[4].1.parse::<u64>().is_ok(), "{errors:?}");
  }

  #[test]
  fn error_replies_are_checked_after_their_templates_resolve() {
    let err =
      error("{\"expect\":\"GPService2.Answer\"}\n{\"reply\":{\"error\":\"StalePrompt\",\"message\":\"prompt ${ID}\"}}");
    assert_eq!((err.line, err.message.as_str()), (2, "reply: unknown variable `ID`"));
    let rejected = |failure: &str| {
      format!(
        "{{\"expect\":\"GPService2.ConnectAuth\"}}\n{{\"reply\":{{\"error\":\"Rejected\",\"failure\":{failure}}}}}"
      )
    };
    let err = error(&rejected(
      r#"{"kind":{"code":"network"},"detail":"d","server":"${GW}"}"#,
    ));
    assert_eq!((err.line, err.message.as_str()), (2, "reply: unknown variable `GW`"));
    let err = error(&rejected(r#"{"kind":{"code":"network"},"detail":"${now}"}"#));
    assert_eq!(err.line, 2);
    assert!(
      err
        .message
        .starts_with("reply: `failure` is not a Failure: invalid type: integer"),
      "{err}"
    );
    assert!(
      error("{\"expect\":\"GPService2.Answer\"}\n{\"reply\":{\"error\":\"StalePrompt\",\"message\":1}}")
        .message
        .contains("`message` is a string")
    );
  }

  #[test]
  fn lines_are_checked() {
    assert!(error("{\"emit\":{},\"expect\":\"x\"}").message.contains("exactly one"));
    assert!(
      error("{\"emit\":{},\"afterMS\":1}")
        .message
        .contains("unknown key `afterMS`")
    );
    assert!(
      error("{\"expect\":\"GPService2.State\"}")
        .message
        .contains("never scripted")
    );
    assert!(
      error("{\"expect\":\"GPService2.Statistics\"}")
        .message
        .contains("property")
    );
    assert!(
      error("{\"expect\":\"GPService2.Answer\",\"args\":{\"prompt_id\":1}}")
        .message
        .contains("no argument")
    );
    assert!(
      error("{\"emit\":{\"attempt\":1,\"state\":{\"kind\":\"bogus\"}}}")
        .message
        .contains("ServiceState")
    );
    assert!(
      error("{\"emit\":{\"attempt\":\"${MISSING}\"}}")
        .message
        .contains("unknown variable")
    );
    assert!(
      error("{\"property\":\"ProtocolRange\",\"value\":[5]}")
        .message
        .contains("ProtocolRange")
    );
    assert!(
      error("{\"property\":\"Features\",\"value\":\"tunnelEngine\"}")
        .message
        .contains("Features")
    );
    assert!(
      error("{\"serve\":[\"GPService1\"]}\n{\"expect\":\"GPService2.Disconnect\"}")
        .message
        .contains("does not serve")
    );
    assert!(
      error("{\"serve\":[\"GPService1\"]}\n{\"property\":\"Version\",\"value\":\"1\"}")
        .message
        .contains("does not serve")
    );
    assert!(error("{\"emit\":{\"attempt\":0,\"state\":{\"kind\":\"disconnecting\",\"cancelling\":false}}}\n{\"serve\":[\"GPService1\"]}").message.contains("before every step"));
    assert!(
      error("{\"vars\":{\"now2\":\"x\"}}")
        .message
        .contains("not a variable name")
    );
  }

  #[test]
  fn protocol_bodies_refuse_keys_their_type_drops() {
    let err = error(concat!(
      "{\"emit\":{\"attempt\":1,\"state\":{\"kind\":\"disconnected\",\"reason\":{\"kind\":\"failed\",",
      "\"failure\":{\"kind\":{\"code\":\"network\",\"server\":\"gw1\"},\"detail\":\"d\"}}}}}",
    ));
    assert_eq!(err.line, 1);
    assert!(
      err.message.contains("unknown key `state.reason.failure.kind.server`"),
      "{err}"
    );
    Scenario::parse(
      concat!(
        "{\"emit\":{\"attempt\":1,\"state\":{\"kind\":\"disconnected\",\"reason\":{\"kind\":\"failed\",",
        "\"failure\":{\"kind\":{\"code\":\"network\"},\"detail\":\"d\",\"server\":\"gw1\"}}}}}",
      ),
      &[],
    )
    .unwrap();
    let err = error(
      "{\"expect\":\"GPService2.PromptDetails\"}\n{\"reply\":{\"ok\":{\"kind\":\"saml\",\"samlRequest\":\"r\",\"samlMethod\":\"POST\",\"supportsBrowser\":false,\"extra\":1}}}",
    );
    assert_eq!(err.line, 2);
    assert!(err.message.contains("unknown key `extra`"), "{err}");
    assert!(
      error("{\"expect\":\"GPService2.ConnectAuth\"}\n{\"reply\":{\"error\":\"Rejected\",\"failure\":{\"kind\":{\"code\":\"internal\",\"server\":\"x\"},\"detail\":\"d\"}}}")
        .message
        .contains("unknown key `kind.server`")
    );
    assert!(
      error("{\"property\":\"Statistics\",\"value\":{\"rxBytes\":0,\"txBytes\":0,\"rxPackets\":0,\"txPackets\":0,\"ageMs\":0,\"rx\":1}}")
        .message
        .contains("unknown key `rx`")
    );
  }

  #[test]
  fn clock_variables_resolve_to_numbers_when_loading() {
    let emit = "{\"emit\":{\"attempt\":\"${UP}\",\"state\":{\"kind\":\"disconnecting\",\"cancelling\":false}}}";
    Scenario::parse(&format!("{{\"vars\":{{\"UP\":\"${{nowMs}}\"}}}}\n{emit}"), &[]).unwrap();
    let err = error(&format!("{{\"vars\":{{\"UP\":\"12\"}}}}\n{emit}"));
    assert_eq!(err.line, 2);
    assert!(err.message.contains("not a ServiceState"), "{err}");
  }

  #[test]
  fn overrides_replace_declared_vars_only() {
    let text = "{\"vars\":{\"GW\":\"a\"}}\n{\"expect\":\"GPService2.Answer\",\"args\":{\"answer\":{\"kind\":\"gateway\",\"address\":\"${GW}\"}}}";
    let set = |name: &str| [(name.to_owned(), "b".to_owned())];
    let scenario = Scenario::parse(text, &set("GW")).unwrap();
    assert_eq!(scenario.vars["GW"], "b");
    for name in ["GW_2", "now", "", "A-B"] {
      let err = Scenario::parse(text, &set(name)).expect_err(name);
      assert_eq!(
        (err.line, err.message),
        (
          0,
          format!("`{name}` is not a variable of this scenario; its variables: GW")
        )
      );
    }
    let err = Scenario::parse("{\"expect\":\"GPService2.Disconnect\"}", &set("GW")).unwrap_err();
    assert!(err.message.ends_with("its variables: none"), "{err}");
  }

  #[test]
  fn args_patterns_are_checked_against_their_types() {
    let err = error(
      "{\"vars\":{\"FAMILY\":\"IPv4\"}}\n// patterns\n{\"expect\":\"GPService2.ConnectAuth\",\"args\":{\"request\":{\"tunnel\":{\"gatewayIp\":\"${FAMILY}\"}}}}\n{\"reply\":{\"ok\":1}}",
    );
    assert_eq!(err.line, 3);
    assert!(
      err
        .message
        .starts_with("`args.request`: not a ConnectAuthRequest: unknown variant `IPv4`"),
      "{err}"
    );
    let err = error(
      "{\"expect\":\"GPService2.ConnectAuth\",\"args\":{\"request\":{\"tunnel\":{\"gatewayIP\":\"ipv4\"}}}}\n{\"reply\":{\"ok\":1}}",
    );
    assert!(err.message.contains("unknown key `tunnel.gatewayIP`"), "{err}");
    let err = error("{\"expect\":\"GPService2.Answer\",\"args\":{\"promptId\":\"1\"}}");
    assert!(err.message.starts_with("`args.promptId`: not a number"), "{err}");
    let err = error("{\"serve\":[\"GPService1\"]}\n{\"expect\":\"GPService1.SubmitMfa\",\"args\":{\"code\":123456}}");
    assert!(err.message.starts_with("`args.code`: not a string"), "{err}");
    Scenario::parse(
      "{\"vars\":{\"GW\":\"gw2\"}}\n{\"expect\":\"GPService2.Answer\",\"args\":{\"promptId\":1,\"answer\":{\"kind\":\"gateway\",\"address\":\"${GW}\"}}}",
      &[],
    )
    .unwrap();
  }
}
