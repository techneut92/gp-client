use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::rc::Rc;
use std::time::Duration;

use gp_protocol::{CertificateReason, FailureKind, SamlMethod, Secret};
use gp_sso::ParseError;
use gp_sso::contract::{MAX_RESULT_LEN, SameSite, SessionCookie, SsoData, SsoRequest, SsoResult, SsoStrings};
use gtk::{gio, glib, pango};
use gtk4 as gtk;
use webkit6::prelude::*;
use webkit6::{
  AuthenticationRequest, AuthenticationScheme, CookiePersistentStorage, LoadEvent, NavigationPolicyDecision,
  NetworkError, NetworkSession, PolicyDecisionType, PolicyError, TLSErrorsPolicy, URIRequest, WebContext, WebView,
  WebsiteData, WebsiteDataTypes, soup,
};

use crate::end::{self, failed, note};
use crate::proxy::Proxy;
use crate::status::{self, Action, Machine, Stage, Status, TlsProblem};
use crate::tls::{self, Bundles};
use crate::{uri, user_agent};

const APP_ID: &str = "io.github.techneut92.GPClient";
const WIDTH: i32 = 676;
const HEIGHT: i32 = 704;
const SETTLE: Duration = Duration::from_millis(1000);
const REVEAL_CAP: Duration = Duration::from_secs(10);
const RETRY_DELAY: Duration = Duration::from_secs(1);
const FIRST_LOAD_BOUND: Duration = Duration::from_secs(30);
/// How long a completed sign-in waits for its session cookies, which are only a convenience for the next one.
const COOKIES_BOUND: Duration = Duration::from_secs(1);
const PAGE_SCRIPT: &str = "document.documentElement.outerHTML";
const SCRIPT_WORLD: &str = "gp-client-sso";
const OKTA_SCHEME: &str = "com-okta-authenticator";

/// Runs the sign-in window until it ends the process.
pub fn run(request: SsoRequest) -> ! {
  let app = gtk::Application::builder()
    .application_id(APP_ID)
    .flags(gio::ApplicationFlags::NON_UNIQUE)
    .build();
  let request = RefCell::new(Some(request));
  app.connect_activate(move |app| {
    if let Some(request) = request.borrow_mut().take() {
      Flow::start(app, request);
    }
  });
  app.run_with_args::<&str>(&[]);
  end::finish(end::internal("the sign-in window ended without a result"))
}

/// The read-only address: `host[:port]` in a label of its own, so a long path or query never hides the end of the host,
/// where its registrable domain is.
struct Address {
  root: gtk::Box,
  server: gtk::Label,
  path: gtk::Label,
}

struct Row {
  root: gtk::Box,
  spinner: gtk::Spinner,
  message: gtk::Label,
  detail: gtk::Label,
  try_again: gtk::Button,
  cancel: gtk::Button,
}

struct Flow {
  request: SsoRequest,
  window: gtk::ApplicationWindow,
  address: Address,
  row: Row,
  web: WebView,
  session: NetworkSession,
  proxy: Option<Proxy>,
  bundles: Bundles,
  /// Hosts already checked against the CA bundles.
  checked: RefCell<HashSet<String>>,
  machine: RefCell<Machine>,
  /// Counts `Started` loads; a page read from an older load is dropped.
  generation: Cell<u64>,
  /// Counts settle reveals; a pending one runs only while it is the latest.
  settle: Cell<u64>,
  /// The latest main-frame request, redirects included: the load in flight, or the one that brought the page.
  requested: RefCell<Option<String>>,
  /// The completed sign-in while its session cookies are read; whatever ends the helper meanwhile reports it.
  completed: RefCell<Option<SsoResult>>,
}

impl Flow {
  fn start(app: &gtk::Application, request: SsoRequest) {
    if let Some(settings) = gtk::Settings::default() {
      settings.set_gtk_application_prefer_dark_theme(true);
    }
    let session = network_session(&request);
    let proxy = request.proxy.as_ref().map(|options| {
      Proxy::set(&session, options)
        .unwrap_or_else(|detail| end::finish(failed(FailureKind::SignInLoadFailed, detail, None)))
    });
    let context = WebContext::new();
    context.set_preferred_languages(&[request.lang.as_str()]);
    let web = WebView::builder()
      .web_context(&context)
      .network_session(&session)
      .build();
    web.set_vexpand(true);
    if let Some(settings) = WebViewExt::settings(&web) {
      settings.set_enable_fullscreen(false);
      if proxy.is_some() {
        // WebRTC would send its own packets past the proxy.
        settings.set_enable_webrtc(false);
      }
      let webkit = settings.user_agent().unwrap_or_default();
      let agent = &request.user_agent;
      match user_agent::compose(&agent.prefix, agent.projected_default.as_deref(), &webkit) {
        Ok(composed) => {
          note!("user agent: {composed}");
          settings.set_user_agent(Some(&composed));
        }
        Err(err) => end::finish(end::internal(format!("the user agent could not be set: {err}"))),
      }
    }

    let strings = &request.strings;
    let address = Address::new(&strings.address_loading);
    let header = gtk::HeaderBar::builder().title_widget(&address.root).build();
    let row = Row::new(strings);
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.append(&row.root);
    content.append(&web);
    let window = gtk::ApplicationWindow::builder()
      .application(app)
      .title(&strings.window_title)
      .default_width(WIDTH)
      .default_height(HEIGHT)
      .resizable(true)
      .child(&content)
      .build();
    window.set_titlebar(Some(&header));

    let flow = Rc::new(Self {
      bundles: Bundles::load(&request.ca_files),
      machine: RefCell::new(Machine::new(request.attempt)),
      request,
      window,
      address,
      row,
      web,
      session,
      proxy,
      checked: RefCell::default(),
      generation: Cell::new(0),
      settle: Cell::new(0),
      requested: RefCell::default(),
      completed: RefCell::default(),
    });
    flow.connect();
    flow.render();
    flow.begin();
  }

  fn begin(self: &Rc<Self>) {
    let request = &self.request;
    note!(
      "sign-in at {} for the {}, attempt {}, {:?} binding",
      uri::server(&request.server).unwrap_or_default(),
      if request.gateway { "gateway" } else { "portal" },
      request.attempt,
      request.saml_method
    );
    let flow = Rc::clone(self);
    glib::timeout_add_local_once(REVEAL_CAP, move || flow.present("the reveal cap passed", false));
    if request.attempt > 1 {
      self.present("a relaunch starts visible", false);
    }
    let flow = Rc::clone(self);
    glib::spawn_future_local(async move {
      flow.restore_session_cookies().await;
      if flow.proxy.is_some() {
        flow.block_prefetch().await;
      }
      flow.forget_then_load();
    });
  }

  /// Without this filter nothing loads: a page could then make WebKit go past the proxy.
  async fn block_prefetch(&self) {
    let dir = self.request.cache_dir.join("filters");
    if let Err(err) = Proxy::block_prefetch(&self.web, &dir).await {
      let detail = format!("the page could not be kept to the proxy: {err}");
      end::finish(failed(FailureKind::SignInLoadFailed, detail, None));
    }
  }

  /// Gives the page the session cookies of an earlier sign-in. A run that ignores certificate errors gets none.
  async fn restore_session_cookies(&self) {
    let cookies = &self.request.session_cookies;
    if cookies.is_empty() || self.session.is_ephemeral() {
      return;
    }
    let Some(manager) = self.session.cookie_manager() else {
      return;
    };
    let mut restored = 0;
    for cookie in cookies {
      match manager.add_cookie_future(&soup_cookie(cookie)).await {
        Ok(()) => restored += 1,
        Err(err) => note!("a session cookie could not be restored: {err}"),
      }
    }
    note!("{restored} session cookies restored");
  }

  /// Ends with `result`, a completed sign-in with the session cookies the window holds by now.
  fn complete(self: &Rc<Self>, result: SsoResult) {
    self.completed.replace(Some(result));
    let manager = self.session.cookie_manager().filter(|_| !self.session.is_ephemeral());
    let Some(manager) = manager else {
      self.end(SsoResult::Cancelled)
    };
    let flow = Rc::clone(self);
    glib::timeout_add_local_once(COOKIES_BOUND, move || {
      note!("the session cookies were not read in time");
      flow.end(SsoResult::Cancelled);
    });
    let flow = Rc::clone(self);
    manager.all_cookies(None::<&gio::Cancellable>, move |cookies| {
      match cookies {
        Ok(cookies) => {
          if let Some(result) = flow.completed.borrow_mut().as_mut() {
            add_session_cookies(result, cookies.into_iter().filter_map(session_cookie).collect());
          }
        }
        Err(err) => note!("the session cookies could not be read: {err}"),
      }
      flow.end(SsoResult::Cancelled);
    });
  }

  /// Ends the helper with the completed sign-in if there is one, `otherwise` with the given result.
  fn end(&self, otherwise: SsoResult) -> ! {
    end::finish(self.completed.take().unwrap_or(otherwise))
  }

  fn connect(self: &Rc<Self>) {
    let flow = Rc::clone(self);
    self
      .window
      .connect_close_request(move |_| flow.end(SsoResult::Cancelled));
    let flow = Rc::clone(self);
    self
      .row
      .try_again
      .connect_clicked(move |_| flow.update(Machine::try_again));
    let flow = Rc::clone(self);
    self.row.cancel.connect_clicked(move |_| flow.update(Machine::cancel));

    let flow = Rc::clone(self);
    self.web.connect_uri_notify(move |web| {
      if !web.is_loading() {
        flow.follow_page(web.uri().as_deref());
      }
    });
    let flow = Rc::clone(self);
    self.web.connect_decide_policy(move |web, decision, kind| {
      let new_window = match kind {
        PolicyDecisionType::NavigationAction => false,
        PolicyDecisionType::NewWindowAction => true,
        _ => return false,
      };
      let request = decision
        .downcast_ref::<NavigationPolicyDecision>()
        .and_then(NavigationPolicyDecision::navigation_action)
        .and_then(|action| action.request());
      match request {
        Some(request) if flow.route(web, &request, new_window) => {
          decision.ignore();
          true
        }
        _ => false,
      }
    });
    let flow = Rc::clone(self);
    self.web.connect_create(move |web, action| {
      if let Some(request) = action.request() {
        flow.route(web, &request, true);
      }
      None
    });
    let flow = Rc::clone(self);
    self.web.connect_resource_load_started(move |web, resource, request| {
      if web.main_resource().as_ref() != Some(resource) {
        return;
      }
      flow.record(request.uri().as_deref());
      let flow = Rc::clone(&flow);
      resource.connect_uri_notify(move |resource| flow.record(resource.uri().as_deref()));
    });
    let flow = Rc::clone(self);
    self
      .web
      .connect_load_changed(move |web, event| flow.load_changed(web, event));
    let flow = Rc::clone(self);
    self
      .web
      .connect_load_failed(move |_, _, failing, error| flow.load_failed(failing, error));
    let flow = Rc::clone(self);
    self
      .web
      .connect_load_failed_with_tls_errors(move |_, failing, certificate, errors| {
        flow.tls_failed(failing, certificate, errors)
      });
    let flow = Rc::clone(self);
    self.web.connect_web_process_terminated(move |web, reason| {
      let server = web.uri().and_then(|current| uri::server(&current));
      flow.end(failed(
        FailureKind::SignInCrashed,
        format!("the web process ended: {reason:?}"),
        server,
      ))
    });
    let flow = Rc::clone(self);
    self.web.connect_authenticate(move |_, request| {
      if !flow.page_runs() {
        note!("a request for credentials after the sign-in stopped was refused");
        request.cancel();
        return true;
      }
      flow.authenticate(request)
    });
    let flow = Rc::clone(self);
    self.web.connect_script_dialog(move |_, _| {
      flow.present("the page shows a dialog", false);
      false
    });
    self.web.connect_permission_request(|_, request| {
      note!("a permission request was denied");
      request.deny();
      true
    });
  }

  /// The proxy asks for credentials: it gets the login of the request, or the load fails. A server asks for
  /// credentials: a client certificate request continues without one, as 1.6.1's webview did, and a server that
  /// requires one fails the handshake; a PIN request ends the sign-in; a password prompt is left to the user.
  fn authenticate(self: &Rc<Self>, request: &AuthenticationRequest) -> bool {
    if request.is_for_proxy()
      && let Some(proxy) = &self.proxy
    {
      if !proxy.authenticate(request) {
        self.stopped_by_proxy();
      }
      return true;
    }
    match request.scheme() {
      AuthenticationScheme::ClientCertificateRequested => {
        note!("the server asks for a client certificate, continuing without one");
        request.authenticate(None);
        true
      }
      AuthenticationScheme::ClientCertificatePinRequested => {
        request.cancel();
        let server = request.host().map(|host| match request.port() {
          0 | 443 => host.to_string(),
          port => format!("{host}:{port}"),
        });
        end::finish(failed(
          FailureKind::ClientCertificateRequired,
          "the sign-in page asked for a client certificate",
          server,
        ))
      }
      _ => {
        note!("the server asks for credentials");
        self.update(Machine::answered);
        self.present("the page asks for credentials", false);
        false
      }
    }
  }

  /// Takes over a navigation the helper handles itself; `false` leaves it to WebKit. A new window's request loads in
  /// this view as it was made, so a form posted to a new window is posted here. Once a decision blocks the page, or
  /// the automatic retry is due, the page starts nothing: no late answer or script moves it or ends the sign-in.
  fn route(self: &Rc<Self>, web: &WebView, request: &URIRequest, new_window: bool) -> bool {
    let Some(target) = request.uri() else {
      return false;
    };
    let target = target.as_str();
    if !self.page_runs() {
      note!(
        "a navigation to {} after the sign-in stopped was refused",
        label(target)
      );
      return true;
    }
    if gp_sso::is_callback_uri(target) {
      note!("callback received ({} bytes)", target.len());
      let server = self.current_server();
      self.update(|machine| machine.auth_data(gp_sso::parse_callback(target), Stage::Complete, server));
      return true;
    }
    if uri::has_scheme(target, OKTA_SCHEME) {
      note!("handing the sign-in to Okta FastPass");
      gtk::UriLauncher::new(target).launch(Some(&self.window), None::<&gio::Cancellable>, |launched| {
        if let Err(err) = launched {
          note!("Okta FastPass could not be started: {err}");
        }
      });
      return true;
    }
    if !new_window {
      if uri::loads_in_place(target) {
        return false;
      }
      note!("a navigation to {} was refused", label(target));
      return true;
    }
    if uri::is_web(target) {
      note!("a new window for {} opens in this one", label(target));
      web.load_request(request);
    } else {
      note!("a new window for {} was refused", label(target));
    }
    true
  }

  fn load_changed(self: &Rc<Self>, web: &WebView, event: LoadEvent) {
    let current = web.uri().map(String::from).unwrap_or_default();
    match event {
      LoadEvent::Started => {
        self.generation.set(self.generation.get() + 1);
        self.settle.set(self.settle.get() + 1);
        note!("load started at {}", label(&current));
      }
      LoadEvent::Redirected => {
        note!("redirected to {}", label(&current));
      }
      LoadEvent::Committed => {
        note!("committed {}", label(&current));
        if self.answered_by_proxy(&current) {
          return self.stopped_by_proxy();
        }
        self.follow_page(Some(&current));
        if uri::is_web(&current) {
          self.update(Machine::answered);
        }
        self.read_page(Stage::Partial, None);
      }
      LoadEvent::Finished => {
        note!("finished {}", label(&current));
        self.follow_page(Some(&current));
        match self.response_headers() {
          Some(Ok(data)) => {
            let server = uri::server(&current);
            self.update(|machine| machine.auth_data(Ok(data), Stage::Complete, server));
          }
          headers => self.read_page(Stage::Complete, headers.and_then(Result::err)),
        }
      }
      _ => {}
    }
  }

  fn response_headers(&self) -> Option<Result<SsoData, ParseError>> {
    let headers = self.web.main_resource()?.response()?.http_headers()?;
    gp_sso::parse_headers(|name| headers.one(name).map(String::from))
  }

  /// Reads the page; `headers` is what response headers without valid data held, which stands if the page holds none.
  fn read_page(self: &Rc<Self>, stage: Stage, headers: Option<ParseError>) {
    let generation = self.generation.get();
    let server = self.current_server();
    let flow = Rc::clone(self);
    self.web.evaluate_javascript(
      PAGE_SCRIPT,
      Some(SCRIPT_WORLD),
      None,
      None::<&gio::Cancellable>,
      move |value| {
        if flow.generation.get() != generation {
          return;
        }
        let page = match value {
          Ok(value) => gp_sso::parse_html(&value.to_str()),
          Err(err) => {
            note!("the page could not be read: {err}");
            Err(ParseError::NotFound)
          }
        };
        let parsed = status::page_or_headers(page, headers);
        flow.update(|machine| machine.auth_data(parsed, stage, server));
      },
    );
  }

  fn load_failed(self: &Rc<Self>, failing: &str, error: &glib::Error) -> bool {
    if error.matches(PolicyError::FrameLoadInterruptedByPolicyChange) && self.answered_by_proxy(failing) {
      self.stopped_by_proxy();
      return true;
    }
    if gp_sso::is_callback_uri(failing)
      || error.matches(NetworkError::Cancelled)
      || error.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
    {
      return false;
    }
    note!(
      "load failed at {}: {} ({})",
      label(failing),
      error.message(),
      error.domain().as_str()
    );
    let handshake = error.is::<gio::TlsError>();
    self.failed_at(Some(failing), |machine, server| machine.load_failed(handshake, server));
    true
  }

  /// Whether the proxy answered instead of the server of `target`. WebKit takes a tunnel the proxy refused for an answer
  /// of that server, with the proxy's status and no header at all.
  fn answered_by_proxy(&self, target: &str) -> bool {
    if self.proxy.is_none() {
      return false;
    }
    let answer = self.web.main_resource().and_then(|resource| resource.response());
    answer.is_some_and(|answer| match answer.status_code() {
      407 => true,
      200..300 => false,
      _ => {
        let mut headers = 0;
        if let Some(answered) = answer.http_headers() {
          answered.foreach(|_, _| headers += 1);
        }
        headers == 0 && uri::has_scheme(target, "https")
      }
    })
  }

  /// The proxy did not let the load through, which fails it as an unreachable server does.
  fn stopped_by_proxy(self: &Rc<Self>) {
    note!("the proxy stopped the load");
    let requested = self.requested.borrow().clone();
    self.failed_at(requested.as_deref(), |machine, server| {
      machine.load_failed(false, server)
    });
    self.web.stop_loading();
  }

  fn tls_failed(
    self: &Rc<Self>,
    failing: &str,
    certificate: &gio::TlsCertificate,
    errors: gio::TlsCertificateFlags,
  ) -> bool {
    if let Some(host) = uri::host(failing)
      && self.trusted_by_bundles(certificate, &host)
    {
      note!("the certificate of {host} is trusted by a CA bundle; loading the request again");
      self.load_request();
      return true;
    }
    note!("the certificate of {} is not accepted: {errors:?}", label(failing));
    let reason = tls::reason(errors);
    self.failed_at(Some(failing), |machine, server| {
      machine.certificate_rejected(reason, server)
    });
    true
  }

  /// A load that failed at `failing`, or never answered. One that needs a decision blocks the page and names the
  /// failing server in the address, which keeps it while the page stays blocked.
  fn failed_at(self: &Rc<Self>, failing: Option<&str>, event: impl FnOnce(&mut Machine, Option<String>) -> Action) {
    let action = event(&mut self.machine.borrow_mut(), failing.and_then(uri::server));
    if action == Action::Show {
      self.show_address(failing);
    }
    self.apply(action);
  }

  /// Checks a rejected chain against the CA bundles once per host and allows it for that host when it verifies.
  fn trusted_by_bundles(&self, certificate: &gio::TlsCertificate, host: &str) -> bool {
    if self.bundles.is_empty() || !self.checked.borrow_mut().insert(host.to_owned()) {
      return false;
    }
    if !self.bundles.trust(certificate, host) {
      return false;
    }
    self.session.allow_tls_certificate_for_host(certificate, host);
    true
  }

  /// Removes the website data of the listed origins from the shared data dir, then loads. A run that keeps nothing
  /// forgets there all the same: that is where earlier runs left the data.
  fn forget_then_load(self: &Rc<Self>) {
    let hosts: Vec<String> = self
      .request
      .forget_origins
      .iter()
      .filter_map(|origin| uri::host(origin))
      .collect();
    if hosts.is_empty() {
      return self.load_request();
    }
    let store = if self.session.is_ephemeral() {
      stored_session(&self.request)
    } else {
      self.session.clone()
    };
    let Some(manager) = store.website_data_manager() else {
      return self.load_request();
    };
    let flow = Rc::clone(self);
    manager
      .clone()
      .fetch(WebsiteDataTypes::ALL, None::<&gio::Cancellable>, move |fetched| {
        let records = match fetched {
          Ok(records) => records,
          Err(err) => {
            note!("website data could not be listed: {err}");
            return flow.load_request();
          }
        };
        let matching: Vec<WebsiteData> = records
          .into_iter()
          .filter(|record| {
            record
              .name()
              .is_some_and(|name| hosts.iter().any(|host| uri::record_matches(&name, host)))
          })
          .collect();
        if matching.is_empty() {
          note!("no website data to forget");
          return flow.load_request();
        }
        let names: Vec<String> = matching
          .iter()
          .filter_map(|record| record.name().map(String::from))
          .collect();
        let records: Vec<&WebsiteData> = matching.iter().collect();
        let held = glib::thread_guard::ThreadGuard::new((flow, store));
        manager.remove(
          WebsiteDataTypes::ALL,
          &records,
          None::<&gio::Cancellable>,
          move |removed| {
            match removed {
              Ok(()) => note!("forgot the website data of {}", names.join(", ")),
              Err(err) => note!("website data could not be removed: {err}"),
            }
            let (flow, _store) = held.into_inner();
            flow.load_request();
          },
        );
      });
  }

  /// Loads the supplied request, on a relaunch bounded until the server first answers. Retries in place (a certificate
  /// a CA bundle trusts, Try again after a handshake failure) load it again instead of the failing URI, so a form post
  /// is never repeated as a GET.
  fn load_request(self: &Rc<Self>) {
    let bounded = self.machine.borrow_mut().request_loads();
    if let Some(load) = bounded {
      let flow = Rc::clone(self);
      glib::timeout_add_local_once(FIRST_LOAD_BOUND, move || flow.overdue(load));
    }
    match self.request.saml_method {
      SamlMethod::Redirect => self.web.load_uri(&self.request.saml_request),
      SamlMethod::Post => self.web.load_uri(&format!(
        "data:text/html;base64,{}",
        glib::base64_encode(self.request.saml_request.as_bytes())
      )),
    }
  }

  /// Load `load` of the request is at the bound. When it still waits for its server it fails, and it stops: a late
  /// answer never loads behind the failure.
  fn overdue(self: &Rc<Self>, load: u32) {
    let requested = self.requested.borrow().clone();
    let mut failed = false;
    self.failed_at(requested.as_deref(), |machine, server| {
      let action = machine.first_load_overdue(load, server);
      failed = action != Action::None;
      action
    });
    if failed {
      note!("the load that did not answer is stopped");
      self.web.stop_loading();
    }
  }

  fn update(self: &Rc<Self>, event: impl FnOnce(&mut Machine) -> Action) {
    let action = event(&mut self.machine.borrow_mut());
    self.apply(action);
  }

  fn apply(self: &Rc<Self>, action: Action) {
    if self.completed.borrow().is_some() {
      return;
    }
    match action {
      Action::None => {}
      Action::Render => self.render(),
      Action::Show => {
        self.render();
        self.present("the sign-in needs a decision", true);
      }
      Action::Settle => {
        self.render();
        let token = self.settle.get() + 1;
        self.settle.set(token);
        let flow = Rc::clone(self);
        glib::timeout_add_local_once(SETTLE, move || {
          if flow.settle.get() == token {
            flow.present("the page settled without sign-in data", false);
          }
        });
      }
      Action::RetryLater(reason) => {
        self.render();
        let flow = Rc::clone(self);
        glib::timeout_add_local_once(RETRY_DELAY, move || {
          let action = flow.machine.borrow().retry_due(reason);
          flow.apply(action);
        });
      }
      Action::Reload => {
        self.render();
        self.load_request();
      }
      Action::Finish(result) if matches!(*result, SsoResult::Success { .. }) => self.complete(*result),
      Action::Finish(result) => self.end(*result),
    }
  }

  fn render(&self) {
    let machine = self.machine.borrow();
    let status = machine.status();
    let strings = &self.request.strings;
    let (message, detail) = match status {
      Status::Idle if self.request.ignore_tls_errors => (Some(&strings.status_cert_bypassed), None),
      Status::Idle => (None, None),
      Status::Starting | Status::Retrying => (Some(&strings.status_restarting), None),
      Status::Loading => (Some(&strings.status_loading), None),
      Status::Failed => (Some(&strings.status_failed), None),
      Status::Rejected(_) => (Some(&strings.status_rejected), None),
      Status::Tls(TlsProblem::Handshake) => (Some(&strings.status_tls_handshake), Some(&strings.tls_reason_handshake)),
      Status::Tls(TlsProblem::Certificate(reason)) => {
        (Some(&strings.status_tls_identity), Some(reason_text(strings, *reason)))
      }
    };
    let row = &self.row;
    row.root.set_visible(message.is_some());
    row.message.set_text(message.map_or("", String::as_str));
    row.detail.set_text(detail.map_or("", String::as_str));
    row.detail.set_visible(detail.is_some());
    row.spinner.set_visible(status.is_busy());
    row.spinner.set_spinning(status.is_busy());
    row.try_again.set_visible(status.can_retry());
    row.cancel.set_visible(status.can_cancel());
    self.web.set_sensitive(!status.blocks_page());
    if status.can_retry() {
      row.try_again.grab_focus();
    } else if status.can_cancel() {
      row.cancel.grab_focus();
    }
    note!(
      "status {status:?}, row {}",
      if message.is_some() { "shown" } else { "hidden" }
    );
  }

  /// Shows the hidden window. A shown one is raised again only for a decision (`raise`), not for a settled page.
  fn present(&self, why: &str, raise: bool) {
    let shown = self.window.is_visible();
    if self.completed.borrow().is_some() || shown && !raise {
      return;
    }
    if !shown {
      note!("showing the window: {why}");
    }
    self.window.present();
  }

  /// Whether the sign-in still runs in the page (`Status::accepts_auth_data`).
  fn page_runs(&self) -> bool {
    self.machine.borrow().status().accepts_auth_data()
  }

  /// `host[:port]` of the page shown.
  fn current_server(&self) -> Option<String> {
    self.web.uri().and_then(|current| uri::server(&current))
  }

  /// Follows the page shown, unless a decision blocks it: the address then keeps naming the server that failed.
  fn follow_page(&self, current: Option<&str>) {
    if !self.machine.borrow().status().blocks_page() {
      self.show_address(current);
    }
  }

  /// Shows the committed page or the failing server: never a load still in flight, whose page is not shown yet.
  fn show_address(&self, current: Option<&str>) {
    let shown = current.and_then(uri::display_address);
    let (server, path) = match &shown {
      Some((server, path)) => (server.as_str(), path.as_str()),
      None => (self.request.strings.address_loading.as_str(), ""),
    };
    if self.address.server.text() != server {
      match shown {
        Some(_) => note!("the address shows {server}"),
        None => note!("the address shows the placeholder"),
      }
    }
    self.address.show(server, path);
  }

  /// Notes each request of a main-frame navigation, redirects included, and its origin.
  fn record(&self, target: Option<&str>) {
    self.requested.replace(target.map(String::from));
    self.machine.borrow_mut().record(target.and_then(uri::origin));
  }
}

impl Address {
  fn new(loading: &str) -> Self {
    let label = |ellipsize| {
      gtk::Label::builder()
        .ellipsize(ellipsize)
        .single_line_mode(true)
        .max_width_chars(72)
        .build()
    };
    let (server, path) = (label(pango::EllipsizeMode::Start), label(pango::EllipsizeMode::End));
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.append(&server);
    root.append(&path);
    let address = Self { root, server, path };
    address.show(loading, "");
    address
  }

  fn show(&self, server: &str, path: &str) {
    self.server.set_text(server);
    self.path.set_text(path);
  }
}

impl Row {
  fn new(strings: &SsoStrings) -> Self {
    let spinner = gtk::Spinner::new();
    let message = gtk::Label::builder().xalign(0.0).wrap(true).build();
    let detail = gtk::Label::builder()
      .xalign(0.0)
      .wrap(true)
      .css_classes(["dim-label"])
      .build();
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_hexpand(true);
    text.set_valign(gtk::Align::Center);
    text.append(&message);
    text.append(&detail);
    let try_again = gtk::Button::with_label(&strings.try_again);
    let cancel = gtk::Button::with_label(&strings.cancel);
    let root = gtk::Box::builder()
      .orientation(gtk::Orientation::Horizontal)
      .spacing(8)
      .margin_start(7)
      .margin_end(7)
      .margin_top(6)
      .margin_bottom(6)
      .build();
    root.append(&spinner);
    root.append(&text);
    root.append(&try_again);
    root.append(&cancel);
    Self {
      root,
      spinner,
      message,
      detail,
      try_again,
      cancel,
    }
  }
}

/// The view's session. A run that ignores certificate errors takes any server's answer for any host, so it keeps
/// nothing: its cookies, cache, service workers and site data live in memory and end with it, and never reach a run
/// that checks certificates. Every other run uses the shared data dir (design 2.3).
fn network_session(request: &SsoRequest) -> NetworkSession {
  for dir in [&request.data_dir, &request.cache_dir] {
    let private = std::fs::DirBuilder::new()
      .recursive(true)
      .mode(0o700)
      .create(dir)
      .and_then(|()| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)));
    if let Err(err) = private {
      note!("{} could not be made private: {err}", dir.display());
    }
  }
  let session = if request.ignore_tls_errors {
    note!("certificate errors are ignored: this sign-in keeps no website data");
    let session = NetworkSession::new_ephemeral();
    session.set_tls_errors_policy(TLSErrorsPolicy::Ignore);
    session
  } else {
    stored_session(request)
  };
  session.connect_download_started(|_, download| {
    note!("a download was refused");
    download.cancel();
  });
  session.set_persistent_credential_storage_enabled(false);
  session
}

/// A session on the shared data dir, with its cookies in the file 1.6.1 used.
fn stored_session(request: &SsoRequest) -> NetworkSession {
  let data_dir = request.data_dir.to_str().unwrap_or_default();
  let cache_dir = request.cache_dir.to_str().unwrap_or_default();
  let session = NetworkSession::new(Some(data_dir), Some(cache_dir));
  if let Some(cookies) = session.cookie_manager() {
    let jar = request.data_dir.join("cookies");
    cookies.set_persistent_storage(jar.to_str().unwrap_or_default(), CookiePersistentStorage::Text);
  }
  session
}

/// The cookie for the GUI when it has no expiry date; the cookie file keeps the others.
fn session_cookie(mut cookie: soup::Cookie) -> Option<SessionCookie> {
  if cookie.expires().is_some() {
    return None;
  }
  Some(SessionCookie {
    name: cookie.name()?.into(),
    value: Secret::new(cookie.value()?),
    domain: cookie.domain()?.into(),
    path: cookie.path()?.into(),
    secure: cookie.is_secure(),
    http_only: cookie.is_http_only(),
    same_site: match cookie.same_site_policy() {
      soup::SameSitePolicy::Strict => SameSite::Strict,
      soup::SameSitePolicy::Lax => SameSite::Lax,
      _ => SameSite::None,
    },
  })
}

fn soup_cookie(cookie: &SessionCookie) -> soup::Cookie {
  let mut restored = soup::Cookie::new(&cookie.name, cookie.value.expose(), &cookie.domain, &cookie.path, -1);
  restored.set_secure(cookie.secure);
  restored.set_http_only(cookie.http_only);
  restored.set_same_site_policy(match cookie.same_site {
    SameSite::Strict => soup::SameSitePolicy::Strict,
    SameSite::Lax => soup::SameSitePolicy::Lax,
    SameSite::None => soup::SameSitePolicy::None,
  });
  restored
}

/// Adds the cookies to a success, unless its line would then be longer than the GUI reads.
fn add_session_cookies(result: &mut SsoResult, cookies: Vec<SessionCookie>) {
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

const fn reason_text(strings: &SsoStrings, reason: CertificateReason) -> &String {
  match reason {
    CertificateReason::Expired => &strings.tls_reason_expired,
    CertificateReason::NotYetValid => &strings.tls_reason_not_yet_valid,
    CertificateReason::Untrusted => &strings.tls_reason_untrusted,
    CertificateReason::HostnameMismatch => &strings.tls_reason_hostname,
    CertificateReason::Invalid => &strings.tls_reason_invalid,
  }
}

/// A URI for the log: its origin, or only its scheme.
fn label(uri: &str) -> String {
  uri::origin(uri).unwrap_or_else(|| match uri.split_once(':') {
    Some((scheme, _)) => format!("a {scheme}: URI"),
    None => "an empty URI".to_owned(),
  })
}
