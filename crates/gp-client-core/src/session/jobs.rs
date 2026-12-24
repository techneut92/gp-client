//! The GUI-side steps that take time (design 1.7): `Preparing` (PIN prompt, certificate files, probe,
//! sign-in) and a gateway's SAML sign-in. A job runs beside the actor, reports its step and challenge,
//! takes the user's input, stops at its cancel token, and ends with one [`JobEnd`]. Calls that change the
//! backend's state stay with the actor, so they are never two at a time.

use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use gp_sso::contract::SsoResult;
use gp_sso::proxy::ProxyError;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use super::snapshot::{Challenge, CoreEvent, GatewaySignInPrompt, Step};
use super::{Notice, ProxyRefusal};
use crate::backend::{Backend, CallError};
use crate::config::SsoGraphics;
use crate::identity::{AuthMethod, Identity, LastCert};
use crate::paths;
use crate::pkcs11::{self, CertInfo};
use crate::protocol::{
  AuthCredential, AuthPrompt, ClientCertificate, ConnectAuthRequest, DisconnectReason, Failure, FailureKind, FileField,
  Gateway, ProbeReply, ProbeRequest, PromptAnswer, Secret, SecretBytes, SsoMode, Target,
};
use crate::runtime::CoreState;
use crate::sso::browser::{self, Loopback, Page};
use crate::sso::handler::{self, HandlerEnv};
use crate::sso::helper::{self, Ended, OneHelper};
use crate::sso::{self, Launch, Next, Prompt, Tries, failed, failure};

/// How long one certificate or key file may take to read: a file on a mount that hangs is unreadable.
const FILE_READ_LIMIT: Duration = Duration::from_secs(10);

/// What the user hands a running job.
pub(super) enum Input {
  Pin { pin: Zeroizing<String>, cert_uri: String },
  Paste(String),
  Callback { url: String, reply: oneshot::Sender<bool> },
}

pub(super) enum JobEvent {
  Local {
    step: Option<Step>,
    challenge: Option<Challenge>,
  },
  Done(JobEnd),
}

pub(super) enum JobEnd {
  /// `ConnectAuth` can go out.
  Ready(Box<Prepared>),
  /// An answer to a gateway prompt; `retry` carries the sign-in to the prompt a `RefreshPrelogin`
  /// brings.
  Answer {
    prompt_id: u64,
    answer: PromptAnswer,
    retry: Option<Tries>,
    forgot: bool,
  },
  Ended(DisconnectReason),
  ProxyRefused(ProxyRefusal),
}

/// An end without a request or an answer for the backend.
enum Stopped {
  Ended(DisconnectReason),
  ProxyRefused(ProxyRefusal),
}

impl From<Stopped> for JobEnd {
  fn from(stopped: Stopped) -> Self {
    match stopped {
      Stopped::Ended(reason) => Self::Ended(reason),
      Stopped::ProxyRefused(refusal) => Self::ProxyRefused(refusal),
    }
  }
}

impl From<DisconnectReason> for Stopped {
  fn from(reason: DisconnectReason) -> Self {
    Self::Ended(reason)
  }
}

impl From<CallError> for Stopped {
  fn from(error: CallError) -> Self {
    match error {
      CallError::NoProxy => Self::ProxyRefused(ProxyRefusal::Backend),
      error => Self::Ended(DisconnectReason::Failed {
        failure: error.into_failure(),
      }),
    }
  }
}

pub(super) struct Prepared {
  pub request: ConnectAuthRequest,
  /// The credential is the saved sign-in.
  pub saved: bool,
  /// The SSO origins pending to be forgotten were sent, and cleared in the vault.
  pub forgot: bool,
}

pub(super) struct JobCtx {
  pub core: Arc<CoreState>,
  pub backend: Backend,
  pub generation: u64,
  pub events: mpsc::UnboundedSender<(u64, JobEvent)>,
  pub inputs: mpsc::UnboundedReceiver<Input>,
  pub cancel: CancellationToken,
  pub one_helper: Arc<OneHelper>,
}

enum Run {
  /// A result, and the helper's last stderr lines; none from the browser.
  Result(SsoResult, Vec<String>),
  Abnormal(Vec<String>),
  Cancelled,
}

enum Signed {
  Credential(AuthCredential),
  /// The next launch needs a fresh SAML request.
  Fresh,
}

impl JobCtx {
  fn send(&self, event: JobEvent) {
    let _ = self.events.send((self.generation, event));
  }

  fn local(&self, step: Option<Step>, challenge: Option<Challenge>) {
    self.send(JobEvent::Local { step, challenge });
  }

  fn notify(&self, notice: Notice) {
    let _ = self.core.events.send(CoreEvent::Notify(notice));
  }

  pub(super) async fn prepare(mut self, identity: Identity, use_saved: bool) {
    let end = self.prepared(identity, use_saved).await.unwrap_or_else(JobEnd::from);
    self.send(JobEvent::Done(end));
  }

  async fn prepared(&mut self, mut identity: Identity, use_saved: bool) -> Result<JobEnd, Stopped> {
    let mut target = target(&identity).map_err(|e| Stopped::ProxyRefused(ProxyRefusal::Stored(e)))?;
    if target.proxy.is_some() {
      let backend = self.call(self.backend.takes_proxy()).await?;
      if backend.takes_engine && identity.engine_refuses_proxy() {
        return Err(Stopped::ProxyRefused(ProxyRefusal::Engine));
      }
    }
    target.client_certificate = self.client_certificate(&identity).await?;
    if use_saved
      && identity.remember_sign_in
      && let Some(saved) = &identity.saved_sign_in
    {
      let credential = AuthCredential::SavedSignIn {
        sign_in: saved.to_wire(),
      };
      return Ok(ready(&identity, target, credential, true, false));
    }
    let pending = identity.sso_forget_pending;
    let mut tries = Tries::default();
    let mut reply = self.probe(&target).await?;
    loop {
      let prompt = match reply {
        ProbeReply::Error { failure } => return Err(DisconnectReason::Failed { failure }.into()),
        ProbeReply::Prompt {
          prompt: AuthPrompt::Password { .. },
        } => {
          let credential = AuthCredential::Password {
            username: identity.username.clone(),
            password: identity.password.clone(),
          };
          return Ok(ready(&identity, target, credential, false, false));
        }
        ProbeReply::Prompt {
          prompt:
            AuthPrompt::Saml {
              saml_request,
              saml_method,
              supports_browser,
            },
        } => Prompt {
          saml_request,
          saml_method,
          supports_browser,
        },
      };
      let portal = identity.portal.clone();
      match self.sign_in(&mut identity, &portal, None, prompt, &mut tries).await? {
        Signed::Credential(credential) => {
          let forgot = pending && !identity.sso_forget_pending;
          return Ok(ready(&identity, target, credential, false, forgot));
        }
        Signed::Fresh => reply = self.probe(&target).await?,
      }
    }
  }

  pub(super) async fn gateway(
    mut self,
    mut identity: Identity,
    prompt_id: u64,
    gateway: Gateway,
    prompt: Prompt,
    mut tries: Tries,
  ) {
    let pending = identity.sso_forget_pending;
    let signed = self
      .sign_in(
        &mut identity,
        &gateway.address.clone(),
        Some((prompt_id, gateway)),
        prompt,
        &mut tries,
      )
      .await;
    let forgot = pending && !identity.sso_forget_pending;
    let end = match signed {
      Ok(Signed::Credential(credential)) => JobEnd::Answer {
        prompt_id,
        answer: PromptAnswer::Credential { credential },
        retry: None,
        forgot,
      },
      Ok(Signed::Fresh) => JobEnd::Answer {
        prompt_id,
        answer: PromptAnswer::RefreshPrelogin,
        retry: Some(tries),
        forgot,
      },
      Err(stopped) => stopped.into(),
    };
    self.send(JobEvent::Done(end));
  }

  async fn probe(&self, target: &Target) -> Result<ProbeReply, Stopped> {
    self.local(Some(Step::CheckingPortal), None);
    let request = ProbeRequest { target: target.clone() };
    self.call(self.backend.probe(&request)).await
  }

  async fn call<T>(&self, call: impl Future<Output = Result<T, CallError>>) -> Result<T, Stopped> {
    tokio::select! {
      biased;
      () = self.cancel.cancelled() => Err(DisconnectReason::User.into()),
      reply = call => Ok(reply?),
    }
  }

  async fn client_certificate(&mut self, identity: &Identity) -> Result<Option<ClientCertificate>, DisconnectReason> {
    match identity.auth_method() {
      AuthMethod::SmartCard => {
        let (uri, pin) = if identity.pin.expose().is_empty() || identity.ask_pin || identity.ask_cert {
          self.pin(identity).await?
        } else {
          let uri = identity
            .cert_uri()
            .ok_or_else(|| failed(FailureKind::Internal, "no smart-card certificate stored"))?;
          (uri, Zeroizing::new(identity.pin.expose().to_owned()))
        };
        Ok(Some(ClientCertificate::Pkcs11 {
          uri,
          pin: (!pin.is_empty()).then(|| Secret::new(pin.as_str())),
        }))
      }
      AuthMethod::CertFile => tokio::select! {
        biased;
        () = self.cancel.cancelled() => Err(DisconnectReason::User),
        read = certificate_files(identity) => read.map(Some).map_err(|failure| DisconnectReason::Failed { failure }),
      },
      AuthMethod::Auto | AuthMethod::Saml | AuthMethod::Password => Ok(None),
    }
  }

  /// The PIN prompt; the certificate scan fills it while it waits.
  async fn pin(&mut self, identity: &Identity) -> Result<(String, Zeroizing<String>), DisconnectReason> {
    let stored = identity.cert_uri();
    let card = stored
      .as_deref()
      .and_then(|uri| uri_attribute(uri, "manufacturer"))
      .unwrap_or_else(|| identity.cert_manufacturer.clone());
    let module = identity.module_path.rsplit('/').next().unwrap_or_default().to_owned();
    let mut certs: Vec<CertInfo> = Vec::new();
    let module_path = identity.module_path.clone();
    let mut scan =
      (!module_path.is_empty()).then(|| tokio::task::spawn_blocking(move || pkcs11::enumerate(&module_path)));
    let show = |certs: &[CertInfo]| Challenge::Pin {
      card: card.clone(),
      module: module.clone(),
      certs: certs.to_vec(),
      preselect: preselect(stored.as_deref(), identity.last_cert.as_ref(), certs),
      missing: false,
    };
    self.local(None, Some(show(&certs)));
    loop {
      tokio::select! {
        biased;
        () = self.cancel.cancelled() => return Err(DisconnectReason::User),
        scanned = async { scan.as_mut().expect("guarded").await }, if scan.is_some() => {
          scan = None;
          certs = scanned
            .ok()
            .and_then(|r| r.inspect_err(|e| tracing::warn!("pkcs11-tool not run: {e}")).ok())
            .unwrap_or_default();
          self.local(None, Some(show(&certs)));
        }
        input = self.inputs.recv() => match input {
          None => return Err(DisconnectReason::User),
          Some(Input::Pin { pin, cert_uri }) => {
            let uri = if cert_uri.is_empty() { stored.clone() } else { Some(cert_uri) };
            let uri = uri.ok_or_else(|| failed(FailureKind::Internal, "no smart-card certificate chosen"))?;
            if identity.ask_cert {
              let last = last_cert(&uri, &certs);
              write_back(&self.core, identity, move |stored| {
                let changed = stored.last_cert.as_ref() != Some(&last);
                stored.last_cert = Some(last);
                changed
              })
              .await;
            }
            self.local(None, None);
            return Ok((uri, pin));
          }
          Some(Input::Callback { reply, .. }) => {
            let _ = reply.send(false);
          }
          Some(Input::Paste(_)) => {}
        },
      }
    }
  }

  /// One sign-in launch, helper or browser, through [`sso::finish`].
  async fn sign_in(
    &mut self,
    identity: &mut Identity,
    server: &str,
    gateway: Option<(u64, Gateway)>,
    prompt: Prompt,
    tries: &mut Tries,
  ) -> Result<Signed, Stopped> {
    let browser = identity.browser_sign_in() && prompt.supports_browser;
    if !browser && identity.sign_in_window_refuses_proxy() {
      return Err(Stopped::ProxyRefused(if prompt.supports_browser {
        ProxyRefusal::SignInWindow
      } else {
        ProxyRefusal::SignInWindowOnly
      }));
    }
    if identity.browser_sign_in() && !prompt.supports_browser && !tries.browser_unsupported_shown {
      tries.browser_unsupported_shown = true;
      self.notify(Notice::BrowserSignInUnsupported);
    }
    let run = if browser {
      self.browser(&prompt).await
    } else {
      self.helper(identity, server, gateway, &prompt, tries).await?
    };
    if let Some(graphics) = self.recovery(&run, tries) {
      tracing::info!(
        "the sign-in window failed to render; relaunching with {}",
        graphics.as_str()
      );
      tries.recovery = Some(graphics);
      tries.relaunched = true;
      return Ok(Signed::Fresh);
    }
    if let Some(stderr) = crash(&run) {
      for line in sso::last_lines(stderr) {
        tracing::warn!("sign-in helper: {line}");
      }
      if !tries.crash_retried {
        tracing::info!("the sign-in window crashed; opening it once more");
        tries.crash_retried = true;
        tries.relaunched = true;
        return Ok(Signed::Fresh);
      }
      if self.core.env.flatpak && paths::flatpak_updated() {
        tracing::warn!("the Flatpak or its runtime was updated since GP Client started");
        self
          .core
          .app
          .send_if_modified(|s| !std::mem::replace(&mut s.system.updated_while_running, true));
      }
    }
    match run {
      Run::Cancelled => Err(DisconnectReason::User.into()),
      Run::Abnormal(_) => Err(failed(FailureKind::SignInCrashed, "the sign-in helper ended abnormally").into()),
      Run::Result(result, _) => match sso::finish(result) {
        Next::Continue { credential, origins } => {
          self.record_origins(identity, origins).await;
          if let Some(graphics) = tries.recovery {
            let core = Arc::clone(&self.core);
            let saved = tokio::task::spawn_blocking(move || core.update_config(|c| c.sso_graphics = graphics)).await;
            if !matches!(saved, Ok(Ok(_))) {
              tracing::warn!("compatibility graphics setting not saved");
            }
          }
          Ok(Signed::Credential(credential))
        }
        Next::Relaunch { reason, origins } => {
          if reason == gp_sso::contract::RetryReason::UserRequested {
            tries.forget = origins;
          } else if tries.auto_retried {
            return Err(failed(FailureKind::SignInLoadFailed, "the sign-in page failed again").into());
          } else {
            tries.auto_retried = true;
          }
          tries.relaunched = true;
          Ok(Signed::Fresh)
        }
        Next::End { reason, origins } => {
          self.record_origins(identity, origins).await;
          Err(reason.into())
        }
      },
    }
  }

  /// The compatibility graphics of the one render recovery of a sign-in, while the setting is still the
  /// default (design 2.5).
  fn recovery(&self, run: &Run, tries: &Tries) -> Option<SsoGraphics> {
    let (result, stderr) = match run {
      Run::Result(result, stderr) => (Some(result), stderr),
      Run::Abnormal(stderr) => (None, stderr),
      Run::Cancelled => return None,
    };
    if tries.recovery.is_some() || self.core.config().sso_graphics != SsoGraphics::Default {
      return None;
    }
    sso::recovery(result, stderr)
  }

  async fn record_origins(&self, identity: &Identity, origins: Vec<String>) {
    if origins.is_empty() {
      return;
    }
    write_back(&self.core, identity, move |stored| {
      let before = stored.sso_origins.clone();
      stored.record_sso_origins(&origins);
      stored.sso_origins != before
    })
    .await;
  }

  async fn helper(
    &mut self,
    identity: &mut Identity,
    server: &str,
    gateway: Option<(u64, Gateway)>,
    prompt: &Prompt,
    tries: &mut Tries,
  ) -> Result<Run, DisconnectReason> {
    let texts = sso::texts().ok_or_else(|| failed(FailureKind::Internal, "sign-in texts not set"))?;
    let data_dir = paths::sso_data_dir().ok_or_else(|| failed(FailureKind::Internal, "no data directory"))?;
    let proxy = identity
      .proxy_options()
      .map_err(|e| failed(FailureKind::Internal, &e.to_string()))?;
    let mut forget = tries.forget.clone();
    if identity.sso_forget_pending {
      forget.extend(identity.sso_origins.iter().cloned());
    }
    if !forget.is_empty() {
      self.core.drop_session_cookies(&identity.name);
    }
    // A sign-in that ignores certificate errors keeps nothing and gets nothing of one that checks them.
    let keeps_cookies = !identity.ignore_tls_errors;
    let session_cookies = if keeps_cookies {
      self.core.session_cookies(&identity.name)
    } else {
      Vec::new()
    };
    let request = sso::request(Launch {
      identity,
      server,
      gateway: gateway.is_some(),
      prompt,
      attempt: tries.attempt(),
      forget_origins: forget,
      session_cookies,
      proxy,
      data_dir: &data_dir,
      flatpak: self.core.env.flatpak,
      texts,
    });
    let challenge = gateway.map(|(prompt_id, gateway)| Challenge::GatewaySignIn {
      prompt_id,
      gateway,
      prompt: GatewaySignInPrompt::Saml,
    });
    self.local(Some(Step::SigningIn), challenge);
    let graphics = tries.recovery.unwrap_or(self.core.config().sso_graphics);
    let command = helper::command(&self.core.options.helper, graphics);
    let recoverable = graphics == SsoGraphics::Default;
    let (ended, exit) = helper::run(command, &request, &self.cancel, &self.one_helper, recoverable).await;
    if let Some(code) = exit {
      self
        .core
        .app
        .send_if_modified(|s| s.system.sso_helper_exit.replace(code) != Some(code));
    }
    Ok(match ended {
      Ended::Result(mut result, stderr) => {
        self.forgotten(identity, &result, tries).await;
        match &mut result {
          SsoResult::Success { session_cookies, .. } if keeps_cookies => {
            self
              .core
              .keep_session_cookies(&identity.name, std::mem::take(session_cookies));
          }
          // The next sign-in must be able to use another account.
          SsoResult::Rejected { .. } => self.core.drop_session_cookies(&identity.name),
          _ => {}
        }
        Run::Result(result, stderr)
      }
      Ended::Abnormal(stderr) => Run::Abnormal(stderr),
      Ended::Cancelled => Run::Cancelled,
      Ended::NotStarted(detail) => {
        tracing::error!("{detail}");
        Run::Result(
          SsoResult::Failed {
            failure: failure(FailureKind::Internal, &detail),
          },
          Vec::new(),
        )
      }
    })
  }

  /// The origins to forget stay pending until a launch got past its start, which is where the helper
  /// forgets them; a crashed, cancelled or unstarted launch hands them to the next one.
  async fn forgotten(&self, identity: &mut Identity, result: &SsoResult, tries: &mut Tries) {
    if !matches!(
      result,
      SsoResult::Success { .. } | SsoResult::Rejected { .. } | SsoResult::Retry { .. }
    ) {
      return;
    }
    tries.forget.clear();
    if !identity.sso_forget_pending {
      return;
    }
    identity.sso_forget_pending = false;
    identity.sso_origins.clear();
    write_back(&self.core, identity, |stored| {
      let changed = stored.sso_forget_pending || !stored.sso_origins.is_empty();
      stored.sso_forget_pending = false;
      stored.sso_origins.clear();
      changed
    })
    .await;
  }

  async fn browser(&mut self, prompt: &Prompt) -> Run {
    #[cfg(windows)]
    let _links = handler::WhileWaiting(self.core.env.links.as_ref());
    let env = HandlerEnv {
      flatpak: self.core.env.flatpak,
      current_desktop: &self.core.env.current_desktop,
      config_dir: self.core.env.host_config_dir.as_deref(),
      #[cfg(windows)]
      links: self.core.env.links.as_ref(),
    };
    let handler = tokio::select! {
      biased;
      () = self.cancel.cancelled() => return Run::Cancelled,
      handler = handler::register(&env) => handler,
    };
    let page = Page::new(prompt.saml_method, prompt.saml_request.clone());
    let server = match Loopback::start(page, browser::WAIT).await {
      Ok(server) => server,
      Err(e) => {
        return Run::Result(
          SsoResult::Failed {
            failure: failure(FailureKind::Protocol, &format!("sign-in page not served: {e}")),
          },
          Vec::new(),
        );
      }
    };
    let mut paste_error = false;
    let wait = |paste_error| Challenge::BrowserWait {
      paste_error,
      handler: handler.clone(),
    };
    self.local(Some(Step::SigningIn), Some(wait(paste_error)));
    let _ = self.core.events.send(CoreEvent::OpenUrl(server.url.clone()));
    let deadline = tokio::time::sleep(browser::WAIT);
    tokio::pin!(deadline);
    loop {
      tokio::select! {
        biased;
        () = self.cancel.cancelled() => return Run::Cancelled,
        () = &mut deadline => {
          return Run::Result(
            SsoResult::Failed {
              failure: failure(FailureKind::SignInTimedOut, "no sign-in from the browser within 10 minutes"),
            },
            Vec::new(),
          );
        }
        input = self.inputs.recv() => match input {
          None => return Run::Cancelled,
          Some(Input::Paste(url)) => match browser::outcome(&url) {
            Some(result) => return Run::Result(result, Vec::new()),
            None if !paste_error => {
              paste_error = true;
              self.local(Some(Step::SigningIn), Some(wait(paste_error)));
            }
            None => {}
          },
          Some(Input::Callback { url, reply }) => match browser::outcome(&url) {
            Some(result) => {
              let _ = reply.send(true);
              return Run::Result(result, Vec::new());
            }
            None => {
              let _ = reply.send(false);
              let _ = self.core.events.send(CoreEvent::CallbackRejected);
            }
          },
          Some(Input::Pin { .. }) => {}
        },
      }
    }
  }
}

/// The helper's last stderr lines when the sign-in window crashed: the helper ended without a result, or its web
/// process did.
fn crash(run: &Run) -> Option<&[String]> {
  match run {
    Run::Abnormal(stderr) => Some(stderr),
    Run::Result(SsoResult::Failed { failure }, stderr) if failure.kind == FailureKind::SignInCrashed => Some(stderr),
    _ => None,
  }
}

fn ready(identity: &Identity, target: Target, credential: AuthCredential, saved: bool, forgot: bool) -> JobEnd {
  JobEnd::Ready(Box::new(Prepared {
    request: ConnectAuthRequest {
      target,
      credential,
      gateway: identity.gateway_mode_wire(),
      remember_sign_in: identity.remember_sign_in && !identity.as_gateway,
      tunnel: identity.tunnel_options(),
    },
    saved,
    forgot,
  }))
}

/// The target without its certificate; an error for a proxy that cannot be used.
pub(super) fn target(identity: &Identity) -> Result<Target, ProxyError> {
  Ok(Target {
    server: identity.portal.trim().to_owned(),
    as_gateway: identity.as_gateway,
    client_certificate: None,
    ignore_tls_errors: identity.ignore_tls_errors,
    profile: identity.client_profile(),
    sso: if identity.browser_sign_in() {
      SsoMode::External
    } else {
      SsoMode::Embedded
    },
    proxy: identity.proxy_options()?,
  })
}

/// The certificate and key files as data, read before any call (design 3.6).
pub(super) async fn certificate_files(identity: &Identity) -> Result<ClientCertificate, Failure> {
  let certificate = read_file(identity.cert_file.clone(), FileField::Certificate).await?;
  let key = if identity.key_file.is_empty() {
    None
  } else {
    Some(read_file(identity.key_file.clone(), FileField::Key).await?)
  };
  Ok(ClientCertificate::File {
    certificate,
    key,
    key_password: (!identity.key_password.expose().is_empty()).then(|| identity.key_password.clone()),
  })
}

/// A read that hangs is left to finish on its blocking thread.
async fn read_file(path: String, field: FileField) -> Result<SecretBytes, Failure> {
  let read = tokio::task::spawn_blocking(move || read_capped(&path));
  match tokio::time::timeout(FILE_READ_LIMIT, read).await {
    Ok(Ok(Some(bytes))) => Ok(bytes),
    _ => Err(failure(
      FailureKind::FileUnreadable { field },
      "file missing, unreadable, over 64 KiB or not read within 10 s",
    )),
  }
}

fn read_capped(path: &str) -> Option<SecretBytes> {
  if path.is_empty() {
    return None;
  }
  let file = std::fs::File::open(path).ok()?;
  let mut bytes = Zeroizing::new(Vec::with_capacity(SecretBytes::MAX_LEN + 1));
  let limit = u64::try_from(SecretBytes::MAX_LEN).unwrap_or(u64::MAX) + 1;
  file.take(limit).read_to_end(&mut bytes).ok()?;
  SecretBytes::new(std::mem::take(&mut *bytes)).ok()
}

fn uri_attribute(uri: &str, name: &str) -> Option<String> {
  uri
    .strip_prefix("pkcs11:")?
    .split(';')
    .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    .map(str::to_owned)
}

/// The stored certificate, else the last pick when the scan has it, else the first one scanned.
fn preselect(stored: Option<&str>, last: Option<&LastCert>, certs: &[CertInfo]) -> Option<String> {
  stored
    .map(str::to_owned)
    .or_else(|| {
      last
        .map(|l| pkcs11::cert_uri(&l.manufacturer, &l.id))
        .filter(|uri| certs.iter().any(|c| c.uri() == *uri))
    })
    .or_else(|| certs.first().map(CertInfo::uri))
}

fn last_cert(uri: &str, certs: &[CertInfo]) -> LastCert {
  certs.iter().find(|c| c.uri() == uri).map_or_else(
    || LastCert {
      id: uri_attribute(uri, "id").unwrap_or_default().replace('%', ""),
      manufacturer: uri_attribute(uri, "manufacturer").unwrap_or_default(),
    },
    |c| LastCert {
      id: c.id.clone(),
      manufacturer: c.manufacturer.clone(),
    },
  )
}

/// A write-back to the stored identity (design 1.7): skipped when it is gone, or when its portal or
/// username changed since the attempt copied it.
pub(super) async fn write_back(
  core: &Arc<CoreState>,
  copy: &Identity,
  change: impl FnOnce(&mut Identity) -> bool + Send + 'static,
) {
  let (name, portal, username) = (copy.name.clone(), copy.portal.clone(), copy.username.clone());
  let written = core
    .vault_op(move |vault, _| {
      vault.modify(&name, |stored| {
        stored.portal == portal && stored.username == username && change(stored)
      })
    })
    .await;
  if let Err(e) = written {
    tracing::warn!("identity write-back not saved: {e:?}");
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn cert(manufacturer: &str, id: &str) -> CertInfo {
    CertInfo {
      manufacturer: manufacturer.into(),
      id: id.into(),
      ..CertInfo::default()
    }
  }

  #[test]
  fn preselect_order() {
    let certs = [cert("piv_II", "01"), cert("piv_II", "03")];
    let last = LastCert {
      id: "03".into(),
      manufacturer: "piv_II".into(),
    };
    assert_eq!(
      preselect(Some("pkcs11:stored"), Some(&last), &certs).as_deref(),
      Some("pkcs11:stored")
    );
    assert_eq!(preselect(None, Some(&last), &certs), Some(certs[1].uri()));
    let gone = LastCert {
      id: "09".into(),
      manufacturer: "piv_II".into(),
    };
    assert_eq!(preselect(None, Some(&gone), &certs), Some(certs[0].uri()));
    assert_eq!(preselect(None, None, &[]), None);
  }

  #[test]
  fn last_cert_from_a_uri() {
    let uri = pkcs11::cert_uri("piv_II", "03");
    assert_eq!(
      last_cert(&uri, &[]),
      LastCert {
        id: "03".into(),
        manufacturer: "piv_II".into()
      }
    );
    assert_eq!(uri_attribute(&uri, "manufacturer").as_deref(), Some("piv_II"));
  }

  #[test]
  fn certificate_files_are_capped() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.pem");
    std::fs::write(&big, vec![b'a'; SecretBytes::MAX_LEN + 1]).unwrap();
    let ok = dir.path().join("cert.pem");
    std::fs::write(&ok, b"certificate").unwrap();
    assert!(read_capped(&big.display().to_string()).is_none());
    assert!(read_capped(&dir.path().join("missing").display().to_string()).is_none());
    assert_eq!(read_capped(&ok.display().to_string()).unwrap().expose(), b"certificate");
  }
}
