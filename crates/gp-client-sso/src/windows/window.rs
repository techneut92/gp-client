//! The sign-in window with WebView2, the browser engine of Windows.

#[path = "frame.rs"]
mod frame;
#[path = "web.rs"]
mod web;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gp_protocol::{CertificateReason, FailureKind, SamlMethod, Secret};
use gp_sso::ParseError;
use gp_sso::contract::{SameSite, SessionCookie, SsoData, SsoRequest, SsoResult};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
  CallDevToolsProtocolMethodCompletedHandler, ClearBrowsingDataCompletedHandler, ExecuteScriptCompletedHandler,
  GetCookiesCompletedHandler,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::core::{HSTRING, Interface, PCWSTR, Result, w};

use self::frame::{Event, Frame, Row};
use self::web::{com, text, value};
use crate::end::{self, failed, note};
use crate::proxy::Proxy;
use crate::status::{
  self, Action, COOKIES_BOUND, FIRST_LOAD_BOUND, Machine, RETRY_DELAY, REVEAL_CAP, SETTLE, Stage, add_session_cookies,
};
use crate::tls::{Bundles, Chain};
use crate::uri::{self, label};
use crate::user_agent;

const PAGE_SCRIPT: &str = "document.documentElement.outerHTML";
/// How long each step may take that removes the data of sites. A sign-in with that data still there would not be a new
/// one, so it fails, and a slow computer needs more than a few seconds.
const FORGET_BOUND: Duration = Duration::from_secs(30);
/// A hidden page keeps its timers at full speed. Chromium runs them once a second there, and the window would show for a
/// sign-in that needs nobody.
const HIDDEN_PAGES: &str = "--disable-background-timer-throttling";
/// Chromium loads a page that failed again after a second, and here the user decides that.
const FAILED_PAGES: &str = "--disable-auto-reload";
/// Every document, for the requests that are held back.
const DOCUMENTS: (PCWSTR, COREWEBVIEW2_WEB_RESOURCE_CONTEXT) = (w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT);
/// How long the reason of a failed load may come after its end.
const REASON_BOUND: Duration = Duration::from_millis(500);

/// Runs the sign-in window until it ends the process.
pub fn run(request: SsoRequest) -> ! {
  note!("{}", toolkits());
  if web::version().is_none() {
    end::finish(failed(FailureKind::SignInCrashed, "WebView2 is not installed", None));
  }
  let proxy = request.proxy.as_ref().map(|options| {
    Proxy::new(options).unwrap_or_else(|detail| end::finish(failed(FailureKind::SignInLoadFailed, detail, None)))
  });
  if let Err(err) = start(request, proxy) {
    let detail = format!("the sign-in window could not start: {err}");
    end::finish(failed(FailureKind::SignInCrashed, detail, None));
  }
  frame::run();
  end::finish(end::internal("the sign-in window ended without a result"))
}

/// The version of WebView2, for `--version` and the log.
pub fn toolkits() -> String {
  format!("WebView2 {}", web::version().as_deref().unwrap_or("not installed"))
}

fn start(request: SsoRequest, proxy: Option<Proxy>) -> Result<()> {
  com!(CoInitializeEx(None, COINIT_APARTMENTTHREADED)).ok()?;
  let frame = Frame::new(&request.strings)?;
  let flow = Rc::new(OnceCell::<Rc<Flow>>::new());
  let started = Rc::clone(&flow);
  frame::handle(move |event| match started.get() {
    Some(flow) => flow.react(event),
    None if event == Event::Close => end::finish(SsoResult::Cancelled),
    None => {}
  });
  let late = Rc::clone(&frame);
  frame::after(REVEAL_CAP, move || late.reveal("the reveal cap passed", false));
  if request.attempt > 1 {
    frame.reveal("a relaunch starts visible", false);
  }
  let view = View::new(&request, &frame, proxy.as_ref())?;
  let started = Flow::new(request, frame, view, proxy);
  let _ = flow.set(Rc::clone(&started));
  started.connect(&started.view())?;
  started.begin();
  Ok(())
}

/// The page, with the store that its cookies come from.
struct View {
  environment: ICoreWebView2Environment,
  controller: ICoreWebView2Controller,
  web: ICoreWebView2,
  /// None for a sign-in that ignores certificate errors, whose cookies neither come from another one nor go to one.
  cookies: Option<ICoreWebView2CookieManager>,
}

impl View {
  /// A sign-in that ignores certificate errors takes any server's answer for any host, so it keeps nothing: its data
  /// lives in memory and never reaches one that checks certificates. Every other one uses the shared data folder.
  fn new(request: &SsoRequest, frame: &Frame, proxy: Option<&Proxy>) -> Result<Self> {
    if let Err(err) = std::fs::create_dir_all(&request.data_dir) {
      note!("{} could not be made: {err}", request.data_dir.display());
    }
    let arguments = [HIDDEN_PAGES, FAILED_PAGES]
      .map(str::to_owned)
      .into_iter()
      .chain(proxy.map(Proxy::arguments))
      .collect::<Vec<_>>()
      .join(" ");
    let private = request.ignore_tls_errors;
    if private {
      note!("certificate errors are ignored: this sign-in keeps no website data");
    }
    let (environment, controller) = web::start(&request.data_dir, &request.lang, &arguments, frame.page(), private)?;
    if private && !request.forget_origins.is_empty() {
      // Earlier sign-ins left the data in the shared folder, so that is where it goes.
      let stored = web::controller(&environment, frame.page(), false)?;
      forget(&com!(stored.CoreWebView2())?, &request.forget_origins)?;
      com!(stored.Close())?;
    }
    let view = Self::with(environment, controller, request)?;
    if let Some(cookies) = &view.cookies {
      restore(cookies, &request.session_cookies);
      forget(&view.web, &request.forget_origins)?;
    }
    Ok(view)
  }

  fn with(
    environment: ICoreWebView2Environment,
    controller: ICoreWebView2Controller,
    request: &SsoRequest,
  ) -> Result<Self> {
    let web = com!(controller.CoreWebView2())?;
    configure(&web, request)?;
    let cookies = com!(web.cast::<ICoreWebView2_2>()?.CookieManager())?;
    Ok(Self {
      environment,
      controller,
      web,
      cookies: (!request.ignore_tls_errors).then_some(cookies),
    })
  }
}

/// Turns off what a sign-in page has no use for, and sets the user agent.
fn configure(web: &ICoreWebView2, request: &SsoRequest) -> Result<()> {
  let settings: ICoreWebView2Settings9 = com!(web.Settings())?.cast()?;
  com!(settings.SetAreDevToolsEnabled(false))?;
  com!(settings.SetAreHostObjectsAllowed(false))?;
  com!(settings.SetIsWebMessageEnabled(false))?;
  com!(settings.SetIsStatusBarEnabled(false))?;
  com!(settings.SetIsBuiltInErrorPageEnabled(false))?;
  com!(settings.SetAreBrowserAcceleratorKeysEnabled(false))?;
  com!(settings.SetIsSwipeNavigationEnabled(false))?;
  com!(settings.SetIsPasswordAutosaveEnabled(false))?;
  com!(settings.SetIsGeneralAutofillEnabled(false))?;
  // A dialog of the page would open in a window that may still be hidden.
  com!(settings.SetAreDefaultScriptDialogsEnabled(false))?;
  let own = com!(text(|out| settings.UserAgent(out)));
  let agent = &request.user_agent;
  match user_agent::compose(&agent.prefix, agent.projected_default.as_deref(), &own) {
    Ok(composed) => {
      note!("user agent: {composed}");
      com!(settings.SetUserAgent(&HSTRING::from(composed)))
    }
    Err(err) => end::finish(end::internal(format!("the user agent could not be set: {err}"))),
  }
}

/// Gives the page the session cookies of an earlier sign-in.
fn restore(manager: &ICoreWebView2CookieManager, cookies: &[SessionCookie]) {
  if cookies.is_empty() {
    return;
  }
  let mut restored = 0;
  for cookie in cookies {
    match add_cookie(manager, cookie) {
      Ok(()) => restored += 1,
      Err(err) => note!("a session cookie could not be restored: {err}"),
    }
  }
  note!("{restored} session cookies restored");
}

/// Removes what the sites at `origins` keep, and the cache and the history of all sites. The history has whole addresses,
/// with what a sign-in put in them.
fn forget(web: &ICoreWebView2, origins: &[String]) -> Result<()> {
  let hosts: Vec<String> = origins.iter().filter_map(|origin| uri::host(origin)).collect();
  if hosts.is_empty() {
    return Ok(());
  }
  let web: ICoreWebView2_13 = web.cast()?;
  let manager = com!(web.CookieManager())?;
  let kept = web::wait(FORGET_BOUND, |done| {
    let handler = GetCookiesCompletedHandler::create(Box::new(move |result: Result<()>, list| {
      done(result.map(|()| list));
      Ok(())
    }));
    com!(manager.GetCookies(&HSTRING::new(), &handler))
  })??;
  for cookie in listed(kept) {
    let domain = com!(text(|out| cookie.Domain(out)));
    if hosts
      .iter()
      .any(|host| uri::record_matches(domain.trim_start_matches('.'), host))
    {
      com!(manager.DeleteCookie(&cookie))?;
    }
  }
  for origin in origins.iter().filter_map(|origin| uri::origin(origin)) {
    let wanted = serde_json::json!({ "origin": origin, "storageTypes": "all" }).to_string();
    web::wait(FORGET_BOUND, |done| {
      let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
        done(result);
        Ok(())
      }));
      com!(web.CallDevToolsProtocolMethod(
        &HSTRING::from("Storage.clearDataForOrigin"),
        &HSTRING::from(wanted),
        &handler
      ))
    })??;
  }
  let profile: ICoreWebView2Profile2 = com!(web.Profile())?.cast()?;
  let kinds = COREWEBVIEW2_BROWSING_DATA_KINDS(
    COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0 | COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY.0,
  );
  web::wait(FORGET_BOUND, |done| {
    let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
      done(result);
      Ok(())
    }));
    com!(profile.ClearBrowsingData(kinds, &handler))
  })??;
  note!("forgot the website data of {}", hosts.join(", "));
  Ok(())
}

struct Flow {
  request: SsoRequest,
  frame: Rc<Frame>,
  view: RefCell<Rc<View>>,
  /// The page that asked for a new window, until the load of that one starts.
  left: RefCell<Option<Rc<View>>>,
  proxy: Option<Proxy>,
  bundles: Bundles,
  machine: RefCell<Machine>,
  /// Counts loads; a page read from an older load is dropped.
  generation: Cell<u64>,
  /// The page may ask no server for a document.
  held: Cell<bool>,
  /// Counts settle reveals; a pending one runs only while it is the latest.
  settle: Cell<u64>,
  load: RefCell<Load>,
  /// The completed sign-in while its session cookies are read; whatever ends the helper meanwhile reports it.
  completed: RefCell<Option<SsoResult>>,
}

/// The latest load of the page: the one in flight, or the one that brought the page.
#[derive(Default)]
struct Load {
  id: u64,
  /// The latest address it asked for, redirects included.
  requested: Option<String>,
  /// The server of `requested` answered, with this in its headers.
  answer: Option<Option<std::result::Result<SsoData, ParseError>>>,
  finished: bool,
  /// It ended without an answer, and what follows from that waits for the reason.
  failed: bool,
  /// Why it failed, as Chromium calls it.
  reason: Option<String>,
  /// The proxy asked for a login. It can also want one in a way that WebView2 does not know, without this.
  asked: bool,
}

/// Registers a handler for as long as the process lives. With `shown` it reacts only while that view is the one shown.
macro_rules! on {
  ($this:ident, shown $view:ident, $source:expr, $add:ident, $handler:ident, |$flow:ident, $args:ident| $react:expr) => {{
    let view = Weak::clone(&$view);
    on!($this, $source, $add, $handler, |$flow, $args| {
      if !$flow.shows(&view) {
        return Ok(());
      }
      $react
    });
  }};
  ($this:ident, $source:expr, $add:ident, $handler:ident, |$flow:ident, $args:ident| $react:expr) => {{
    let $flow = Rc::clone($this);
    let handler = webview2_com::$handler::create(Box::new(move |_, args| match args {
      Some($args) => $react,
      None => Ok(()),
    }));
    let mut token = 0;
    com!($source.$add(&handler, &raw mut token))?;
  }};
}

impl Flow {
  fn new(request: SsoRequest, frame: Rc<Frame>, view: View, proxy: Option<Proxy>) -> Rc<Self> {
    Rc::new(Self {
      bundles: Bundles::load(&request.ca_files),
      machine: RefCell::new(Machine::new(request.attempt)),
      request,
      frame,
      view: RefCell::new(Rc::new(view)),
      left: RefCell::default(),
      proxy,
      generation: Cell::new(0),
      held: Cell::new(false),
      settle: Cell::new(0),
      load: RefCell::default(),
      completed: RefCell::default(),
    })
  }

  fn view(&self) -> Rc<View> {
    Rc::clone(&self.view.borrow())
  }

  /// Whether `view` holds the page of the sign-in, and no other page took its place.
  fn shows(&self, view: &Weak<View>) -> bool {
    std::ptr::eq(view.as_ptr(), Rc::as_ptr(&self.view.borrow()))
  }

  fn react(self: &Rc<Self>, event: Event) {
    let controller = &self.view().controller;
    match event {
      Event::Close => self.end(SsoResult::Cancelled),
      Event::TryAgain => self.update(Machine::try_again),
      Event::Cancel => self.update(Machine::cancel),
      Event::Resized => {
        let _ = com!(controller.SetBounds(self.frame.page_bounds()));
      }
      // WebView2 does not follow the window by itself: without this the place of the page stays empty.
      Event::Shown => {
        let _ = com!(controller.SetIsVisible(true));
      }
      Event::Moved => {
        let _ = com!(controller.NotifyParentWindowPositionChanged());
      }
      Event::Focused => {
        let _ = com!(controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC));
      }
    }
  }

  /// Gives the page of `view` its place, and this flow everything that happens in it.
  fn connect(self: &Rc<Self>, view: &Rc<View>) -> Result<()> {
    com!(view.controller.SetBounds(self.frame.page_bounds()))?;
    com!(view.controller.SetIsVisible(self.frame.is_visible()))?;
    let web: ICoreWebView2_18 = view.web.cast()?;
    let page = Rc::downgrade(view);
    let [starting, opening, asking] = [(); 3].map(|()| Weak::clone(&page));
    on!(
      self,
      web,
      add_NavigationStarting,
      NavigationStartingEventHandler,
      |flow, args| {
        if flow.shows(&starting) {
          flow.navigates(&args)
        } else {
          com!(args.SetCancel(true))
        }
      }
    );
    on!(
      self,
      shown page,
      web,
      add_FrameNavigationStarting,
      NavigationStartingEventHandler,
      |flow, args| {
        let target = com!(text(|out| args.Uri(out)));
        let refused = flow.route(&target, false);
        if !refused {
          // The site in a frame can keep a sign-in too, and Forget sign-in has to know it.
          flow.machine.borrow_mut().record(uri::origin(&target));
        }
        com!(args.SetCancel(refused))
      }
    );
    on!(
      self,
      web,
      add_NewWindowRequested,
      NewWindowRequestedEventHandler,
      |flow, args| {
        com!(args.SetHandled(true))?;
        if flow.shows(&opening) { flow.opens(args) } else { Ok(()) }
      }
    );
    on!(
      self,
      web,
      add_LaunchingExternalUriScheme,
      LaunchingExternalUriSchemeEventHandler,
      |_flow, args| com!(args.SetCancel(true))
    );
    on!(
      self,
      web,
      add_WebResourceRequested,
      WebResourceRequestedEventHandler,
      |flow, args| {
        let answer = com!(
          flow
            .view()
            .environment
            .CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))
        )?;
        com!(args.SetResponse(&answer))
      }
    );
    on!(
      self,
      shown page,
      web,
      add_WebResourceResponseReceived,
      WebResourceResponseReceivedEventHandler,
      |flow, args| flow.answers(&args)
    );
    on!(
      self,
      shown page,
      web,
      add_ContentLoading,
      ContentLoadingEventHandler,
      |flow, args| {
        if !com!(value(|out| args.IsErrorPage(out))).as_bool() {
          flow.commits();
        }
        Ok(())
      }
    );
    on!(self, shown page, web, add_SourceChanged, SourceChangedEventHandler, |flow, args| {
      if !com!(value(|out| args.IsNewDocument(out))).as_bool() {
        flow.follow_page(&flow.source());
      }
      Ok(())
    });
    on!(
      self,
      shown page,
      web,
      add_DOMContentLoaded,
      DOMContentLoadedEventHandler,
      |flow, _args| {
        flow.read_page(Stage::Partial, None);
        Ok(())
      }
    );
    on!(
      self,
      shown page,
      web,
      add_NavigationCompleted,
      NavigationCompletedEventHandler,
      |flow, args| {
        flow.completes(&args.cast()?);
        Ok(())
      }
    );
    on!(
      self,
      shown page,
      web,
      add_ServerCertificateErrorDetected,
      ServerCertificateErrorDetectedEventHandler,
      |flow, args| flow.judges(&args)
    );
    on!(
      self,
      web,
      add_BasicAuthenticationRequested,
      BasicAuthenticationRequestedEventHandler,
      |flow, args| {
        if flow.shows(&asking) {
          flow.authenticates(&args)
        } else {
          com!(args.SetCancel(true))
        }
      }
    );
    on!(
      self,
      web,
      add_ClientCertificateRequested,
      ClientCertificateRequestedEventHandler,
      |_flow, args| {
        note!("the server asks for a client certificate, continuing without one");
        com!(args.SetHandled(true))
      }
    );
    on!(
      self,
      shown page,
      web,
      add_ScriptDialogOpening,
      ScriptDialogOpeningEventHandler,
      |flow, args| flow.shows_dialog(args)
    );
    on!(
      self,
      web,
      add_PermissionRequested,
      PermissionRequestedEventHandler,
      |_flow, args| {
        let kind = com!(value(|out| args.PermissionKind(out)));
        note!("a permission request was denied: kind {}", kind.0);
        com!(args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))
      }
    );
    on!(
      self,
      web,
      add_DownloadStarting,
      DownloadStartingEventHandler,
      |_flow, args| {
        note!("a download was refused");
        com!(args.SetCancel(true))?;
        com!(args.SetHandled(true))
      }
    );
    on!(self, shown page, web, add_ProcessFailed, ProcessFailedEventHandler, |flow, args| {
      let kind = com!(value(|out| args.ProcessFailedKind(out)));
      note!("a process of WebView2 ended: kind {}", kind.0);
      if [
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
      ]
      .contains(&kind)
      {
        let detail = format!("the web process ended: kind {}", kind.0);
        flow.end(failed(FailureKind::SignInCrashed, detail, flow.current_server()));
      }
      Ok(())
    });
    let failures = com!(web.GetDevToolsProtocolEventReceiver(&HSTRING::from("Network.loadingFailed")))?;
    on!(
      self,
      shown page,
      failures,
      add_DevToolsProtocolEventReceived,
      DevToolsProtocolEventReceivedEventHandler,
      |flow, args| {
        flow.explains(&com!(text(|out| args.ParameterObjectAsJson(out))));
        Ok(())
      }
    );
    let enabled = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|result, _| {
      if let Err(err) = result {
        note!("failed loads come without a reason: {err}");
      }
      Ok(())
    }));
    com!(web.CallDevToolsProtocolMethod(&HSTRING::from("Network.enable"), &HSTRING::from("{}"), &enabled))?;
    let controller = &view.controller;
    on!(
      self,
      shown page,
      controller,
      add_MoveFocusRequested,
      MoveFocusRequestedEventHandler,
      |flow, args| {
        // Nothing else in the window takes the keyboard while the page may have it.
        let reason = com!(value(|out| args.Reason(out)));
        com!(flow.view().controller.MoveFocus(reason))?;
        com!(args.SetHandled(true))
      }
    );
    Ok(())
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
    self.show_address(None);
    self.render();
    self.load_request();
  }

  /// The address of the page shown.
  fn source(&self) -> String {
    com!(text(|out| self.view().web.Source(out)))
  }

  /// The page asks for a new window. It opens in the place of this page, with the body of a form that is posted to it.
  fn opens(self: &Rc<Self>, args: ICoreWebView2NewWindowRequestedEventArgs) -> Result<()> {
    let target = com!(text(|out| args.Uri(out)));
    if !com!(value(|out| args.IsUserInitiated(out))).as_bool() {
      note!("a new window for {} without a click was refused", label(&target));
      return Ok(());
    }
    if self.route(&target, true) {
      return Ok(());
    }
    let deferral = com!(args.GetDeferral())?;
    let flow = Rc::clone(self);
    // Another page needs the message loop, which stands still during this call.
    frame::after(Duration::ZERO, move || {
      let opened = flow.replace(&args);
      let _ = com!(deferral.Complete());
      if let Err(err) = opened {
        note!("the new window could not open: {err}");
      }
    });
    Ok(())
  }

  fn replace(self: &Rc<Self>, args: &ICoreWebView2NewWindowRequestedEventArgs) -> Result<()> {
    let environment = self.view().environment.clone();
    let controller = web::controller(&environment, self.frame.page(), self.request.ignore_tls_errors)?;
    let view = Rc::new(View::with(environment, controller, &self.request)?);
    self.connect(&view)?;
    com!(args.SetNewWindow(&view.web))?;
    self.left.replace(Some(self.view.replace(view)));
    Ok(())
  }

  /// Closes the page that the one shown came from. That page posts a form into its new window itself, so without it the
  /// window stays empty.
  fn close_left(&self) {
    if let Some(left) = self.left.take() {
      frame::after(Duration::ZERO, move || {
        let _ = com!(left.controller.Close());
      });
    }
  }

  /// The page asks to go on to another address, or a server sends it there.
  fn navigates(self: &Rc<Self>, args: &ICoreWebView2NavigationStartingEventArgs) -> Result<()> {
    self.close_left();
    let target = com!(text(|out| args.Uri(out)));
    if self.route(&target, false) {
      return com!(args.SetCancel(true));
    }
    if com!(value(|out| args.IsRedirected(out))).as_bool() {
      note!("redirected to {}", label(&target));
    } else {
      self.generation.set(self.generation.get() + 1);
      self.settle.set(self.settle.get() + 1);
      note!("load started at {}", label(&target));
    }
    self.machine.borrow_mut().record(uri::origin(&target));
    self.load.replace(Load {
      id: com!(value(|out| args.NavigationId(out))),
      requested: Some(target),
      ..Load::default()
    });
    Ok(())
  }

  /// Takes over a navigation the helper handles itself; `false` leaves it to WebView2. Once a decision blocks the page,
  /// or the automatic retry is due, the page starts nothing: no late answer or script moves it or ends the sign-in.
  fn route(self: &Rc<Self>, target: &str, new_window: bool) -> bool {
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
    if uri::has_scheme(target, uri::OKTA_SCHEME) {
      note!("handing the sign-in to Okta FastPass");
      if !self.frame.launch(target) {
        note!("Okta FastPass could not be started");
      }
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
      return false;
    }
    note!("a new window for {} was refused", label(target));
    true
  }

  /// Lets no document through while the sign-in does not run in the page. A navigation that is refused is not enough:
  /// WebView2 asks the server for it meanwhile.
  fn hold(&self) {
    let hold = !self.page_runs();
    if self.held.replace(hold) == hold {
      return;
    }
    let web = &self.view().web;
    let (all, kind) = DOCUMENTS;
    let held = if hold {
      com!(web.AddWebResourceRequestedFilter(all, kind))
    } else {
      com!(web.RemoveWebResourceRequestedFilter(all, kind))
    };
    if let Err(err) = held {
      note!("the requests of the page go on as before: {err}");
    }
  }

  /// The answer of a server, for the page or for something in it. It can come after the page that it brought.
  fn answers(self: &Rc<Self>, args: &ICoreWebView2WebResourceResponseReceivedEventArgs) -> Result<()> {
    let request = com!(args.Request())?;
    let target = com!(text(|out| request.Uri(out)));
    let response = com!(args.Response())?;
    let code = com!(value(|out| response.StatusCode(out)));
    if code != 407
      && let Some(proxy) = &self.proxy
    {
      proxy.passed();
    }
    let mut load = self.load.borrow_mut();
    let requested = load.requested.as_deref().map(without_fragment);
    if load.answer.is_some() || (300..400).contains(&code) || requested != Some(without_fragment(&target)) {
      return Ok(());
    }
    let headers = com!(response.Headers())?;
    let parsed = gp_sso::parse_headers(|name| {
      let value = com!(text(|out| headers.GetHeader(&HSTRING::from(name), out)));
      (!value.is_empty()).then_some(value)
    });
    let found = parsed.is_some();
    load.answer = Some(parsed);
    let finished = load.finished;
    drop(load);
    if finished && found {
      note!("the headers came after their page");
      self.decide();
    }
    Ok(())
  }

  fn commits(self: &Rc<Self>) {
    let current = self.source();
    note!("committed {}", label(&current));
    self.follow_page(&current);
    if uri::is_web(&current) {
      self.update(Machine::answered);
    }
  }

  fn completes(self: &Rc<Self>, args: &ICoreWebView2NavigationCompletedEventArgs2) {
    let success = com!(value(|out| args.IsSuccess(out))).as_bool();
    let error = com!(value(|out| args.WebErrorStatus(out)));
    let code = com!(value(|out| args.HttpStatusCode(out)));
    let id = com!(value(|out| args.NavigationId(out)));
    let current = self.source();
    note!(
      "finished {}: load {id}, success {success}, error {}, code {code}",
      label(&current),
      error.0
    );
    let mut load = self.load.borrow_mut();
    if id != load.id {
      return;
    }
    if code == 407 && self.proxy.is_some() {
      drop(load);
      let flow = Rc::clone(self);
      return frame::after(REASON_BOUND, move || {
        let load = flow.load.borrow();
        let stopped = load.id == id && !load.asked;
        drop(load);
        if stopped {
          flow.stopped_by_proxy();
        }
      });
    }
    if !success && code == 0 {
      load.failed = ![
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED,
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
      ]
      .contains(&error);
      let known = load.reason.is_some();
      drop(load);
      if known {
        return self.load_failed(id);
      }
      let flow = Rc::clone(self);
      return frame::after(REASON_BOUND, move || flow.load_failed(id));
    }
    load.finished = true;
    drop(load);
    self.follow_page(&current);
    self.decide();
  }

  /// Takes the sign-in data of a page that is complete: from its headers, or else from its text.
  fn decide(self: &Rc<Self>) {
    let answer = self.load.borrow_mut().answer.as_mut().and_then(Option::take);
    match answer {
      Some(Ok(data)) => {
        let server = self.current_server();
        self.update(|machine| machine.auth_data(Ok(data), Stage::Complete, server));
      }
      headers => self.read_page(Stage::Complete, headers.and_then(std::result::Result::err)),
    }
  }

  /// Reads the page; `headers` is what response headers without valid data held, which stands if the page holds none.
  fn read_page(self: &Rc<Self>, stage: Stage, headers: Option<ParseError>) {
    let generation = self.generation.get();
    let server = self.current_server();
    let flow = Rc::clone(self);
    let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, page| {
      if flow.generation.get() != generation {
        return Ok(());
      }
      let page = match result.map(|()| serde_json::from_str::<Option<String>>(&page)) {
        Ok(Ok(Some(page))) => gp_sso::parse_html(&page),
        Ok(_) => Err(ParseError::NotFound),
        Err(err) => {
          note!("the page could not be read: {err}");
          Err(ParseError::NotFound)
        }
      };
      let parsed = status::page_or_headers(page, headers);
      flow.update(|machine| machine.auth_data(parsed, stage, server));
      Ok(())
    }));
    if let Err(err) = com!(self.view().web.ExecuteScript(&HSTRING::from(PAGE_SCRIPT), &handler)) {
      note!("the page could not be read: {err}");
    }
  }

  /// A load of a document failed, for a reason that the end of the load does not tell. It comes just before or after it.
  /// A request that was aborted is another one, and says nothing about this load.
  fn explains(self: &Rc<Self>, failure: &str) {
    let failure: serde_json::Value = serde_json::from_str(failure).unwrap_or_default();
    if failure["type"] == "Document" && failure["errorText"] != "net::ERR_ABORTED" {
      let mut load = self.load.borrow_mut();
      load.reason = failure["errorText"].as_str().map(str::to_owned);
      let id = load.id;
      drop(load);
      self.load_failed(id);
    }
  }

  /// Says that load `id` failed, unless that is said, or another load took its place.
  fn load_failed(self: &Rc<Self>, id: u64) {
    let mut load = self.load.borrow_mut();
    if load.id != id || !std::mem::take(&mut load.failed) {
      return;
    }
    let requested = load.requested.clone().unwrap_or_default();
    let reason = load.reason.clone().unwrap_or_default();
    drop(load);
    note!("load failed at {}: {reason}", label(&requested));
    let handshake = reason.starts_with("net::ERR_SSL_");
    self.failed_at(Some(&requested), |machine, server| {
      machine.load_failed(handshake, server)
    });
  }

  /// The proxy did not let the load through, which fails it as an unreachable server does.
  fn stopped_by_proxy(self: &Rc<Self>) {
    note!("the proxy stopped the load");
    let requested = self.load.borrow().requested.clone();
    self.failed_at(requested.as_deref(), |machine, server| {
      machine.load_failed(false, server)
    });
    let _ = com!(self.view().web.Stop());
  }

  /// The certificate of a server is not one that Windows accepts.
  fn judges(self: &Rc<Self>, args: &ICoreWebView2ServerCertificateErrorDetectedEventArgs) -> Result<()> {
    if self.request.ignore_tls_errors {
      return com!(args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW));
    }
    let target = com!(text(|out| args.RequestUri(out)));
    let host = uri::host(&target).unwrap_or_default();
    let certificate = com!(args.ServerCertificate())?;
    let issuers = com!(certificate.PemEncodedIssuerCertificateChain())?;
    let issuers: Vec<String> = (0..com!(value(|out| issuers.Count(out))))
      .map(|index| com!(text(|out| issuers.GetValueAtIndex(index, out))))
      .collect();
    let chain = Chain::new(&com!(text(|out| certificate.ToPemEncoding(out))), &issuers);
    if chain.as_ref().is_some_and(|chain| self.bundles.trust(chain, &host)) {
      note!("the certificate of {host} is trusted by a CA bundle");
      return com!(args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_ALWAYS_ALLOW));
    }
    com!(args.SetAction(COREWEBVIEW2_SERVER_CERTIFICATE_ERROR_ACTION_CANCEL))?;
    let reason = chain
      .and_then(|chain| chain.reason(&host))
      .unwrap_or(CertificateReason::Invalid);
    note!("the certificate of {} is not accepted: {reason:?}", label(&target));
    let load = self.load.borrow();
    let of_page = !load.finished && load.requested.as_deref().map(without_fragment) == Some(without_fragment(&target));
    drop(load);
    if of_page {
      self.failed_at(Some(&target), |machine, server| {
        machine.certificate_rejected(reason, server)
      });
    }
    Ok(())
  }

  /// The proxy asks for credentials: it gets the login of the request, or the load fails. The request of a server is
  /// left to the user, when it is one for a password.
  fn authenticates(self: &Rc<Self>, args: &ICoreWebView2BasicAuthenticationRequestedEventArgs) -> Result<()> {
    if !self.page_runs() {
      note!("a request for credentials after the sign-in stopped was refused");
      return com!(args.SetCancel(true));
    }
    let target = com!(text(|out| args.Uri(out)));
    let Some(proxy) = self.proxy.as_ref().filter(|proxy| proxy.is_at(&target)) else {
      if !web::wants_a_password(&com!(text(|out| args.Challenge(out)))) {
        note!("the server asks for the account of Windows, which it does not get");
        return com!(args.SetCancel(true));
      }
      note!("the server asks for credentials");
      self.update(Machine::answered);
      self.present("the page asks for credentials", false);
      return Ok(());
    };
    self.load.borrow_mut().asked = true;
    let Some((username, password)) = proxy.login() else {
      note!(
        "the proxy {}",
        if proxy.has_login() {
          "refused the login"
        } else {
          "asks for a login and none is set"
        }
      );
      com!(args.SetCancel(true))?;
      self.stopped_by_proxy();
      return Ok(());
    };
    let response = com!(args.Response())?;
    com!(response.SetUserName(&HSTRING::from(username)))?;
    com!(response.SetPassword(&HSTRING::from(password.expose())))
  }

  /// A dialog of the page, over the window. The page waits for it, and WebView2 for this call, so it opens after.
  fn shows_dialog(self: &Rc<Self>, args: ICoreWebView2ScriptDialogOpeningEventArgs) -> Result<()> {
    let kind = com!(value(|out| args.Kind(out)));
    if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD {
      return com!(args.Accept());
    }
    self.present("the page shows a dialog", false);
    if kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT {
      return Ok(());
    }
    let message = com!(text(|out| args.Message(out)));
    let server = self.current_server().unwrap_or_default();
    let deferral = com!(args.GetDeferral())?;
    let frame = Rc::clone(&self.frame);
    frame::after(Duration::ZERO, move || {
      if frame.ask(&server, &message, kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM) {
        let _ = com!(args.Accept());
      }
      let _ = com!(deferral.Complete());
    });
    Ok(())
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

  /// Loads the supplied request, on a relaunch bounded until the server first answers. Try again after a handshake
  /// failure loads it again instead of the failing address, so a form post is never repeated as a GET.
  fn load_request(self: &Rc<Self>) {
    let bounded = self.machine.borrow_mut().request_loads();
    if let Some(load) = bounded {
      let flow = Rc::clone(self);
      frame::after(FIRST_LOAD_BOUND, move || flow.overdue(load));
    }
    match self.request.saml_method {
      SamlMethod::Redirect => self.navigate(&self.request.saml_request),
      SamlMethod::Post => self.navigate(&format!(
        "data:text/html;base64,{}",
        STANDARD.encode(&self.request.saml_request)
      )),
    }
  }

  fn navigate(self: &Rc<Self>, target: &str) {
    if let Err(err) = com!(self.view().web.Navigate(&HSTRING::from(target))) {
      note!("load failed at {}: {err}", label(target));
      self.failed_at(Some(target), |machine, server| machine.load_failed(false, server));
    }
  }

  /// Load `load` of the request is at the bound. When it still waits for its server it fails, and it stops: a late
  /// answer never loads behind the failure.
  fn overdue(self: &Rc<Self>, load: u32) {
    let requested = self.load.borrow().requested.clone();
    let mut failed = false;
    self.failed_at(requested.as_deref(), |machine, server| {
      let action = machine.first_load_overdue(load, server);
      failed = action != Action::None;
      action
    });
    if failed {
      note!("the load that did not answer is stopped");
      let _ = com!(self.view().web.Stop());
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
        frame::after(SETTLE, move || {
          if flow.settle.get() == token {
            flow.present("the page settled without sign-in data", false);
          }
        });
      }
      Action::RetryLater(reason) => {
        self.render();
        let flow = Rc::clone(self);
        frame::after(RETRY_DELAY, move || {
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

  /// Ends with `result`, a completed sign-in with the session cookies the window holds by now.
  fn complete(self: &Rc<Self>, result: SsoResult) {
    self.completed.replace(Some(result));
    let view = self.view();
    let Some(manager) = &view.cookies else {
      self.end(SsoResult::Cancelled)
    };
    let flow = Rc::clone(self);
    frame::after(COOKIES_BOUND, move || {
      note!("the session cookies were not read in time");
      flow.end(SsoResult::Cancelled);
    });
    let flow = Rc::clone(self);
    let handler = GetCookiesCompletedHandler::create(Box::new(move |read, list| {
      match read {
        Ok(()) => {
          if let Some(result) = flow.completed.borrow_mut().as_mut() {
            add_session_cookies(result, listed(list).iter().filter_map(session_cookie).collect());
          }
        }
        Err(err) => note!("the session cookies could not be read: {err}"),
      }
      flow.end(SsoResult::Cancelled)
    }));
    if let Err(err) = com!(manager.GetCookies(&HSTRING::new(), &handler)) {
      note!("the session cookies could not be read: {err}");
      self.end(SsoResult::Cancelled);
    }
  }

  /// Ends the helper with the completed sign-in if there is one, `otherwise` with the given result.
  fn end(&self, otherwise: SsoResult) -> ! {
    end::finish(self.completed.take().unwrap_or(otherwise))
  }

  fn render(&self) {
    let machine = self.machine.borrow();
    let status = machine.status();
    let (message, detail) = status::texts(status, &self.request.strings, self.request.ignore_tls_errors);
    note!(
      "status {status:?}, row {}",
      if message.is_some() { "shown" } else { "hidden" }
    );
    let row = Row {
      message: message.map(str::to_owned),
      detail: detail.map(str::to_owned),
      busy: status.is_busy(),
      try_again: status.can_retry(),
      cancel: status.can_cancel(),
    };
    let blocks = status.blocks_page();
    drop(machine);
    self.frame.set_row(row);
    self.frame.enable_page(!blocks);
    self.hold();
  }

  /// Shows the hidden window. A shown one is raised again only for a decision (`raise`), not for a settled page.
  fn present(&self, why: &str, raise: bool) {
    if self.completed.borrow().is_none() {
      self.frame.reveal(why, raise);
    }
  }

  /// Whether the sign-in still runs in the page (`Status::accepts_auth_data`).
  fn page_runs(&self) -> bool {
    self.machine.borrow().status().accepts_auth_data()
  }

  /// `host[:port]` of the page shown.
  fn current_server(&self) -> Option<String> {
    uri::server(&self.source())
  }

  /// Follows the page shown, unless a decision blocks it: the address then keeps naming the server that failed.
  fn follow_page(&self, current: &str) {
    if !self.machine.borrow().status().blocks_page() {
      self.show_address(Some(current));
    }
  }

  /// Shows the committed page or the failing server: never a load still in flight, whose page is not shown yet.
  fn show_address(&self, current: Option<&str>) {
    let shown = current.and_then(uri::display_address);
    let (server, path) = match &shown {
      Some((server, path)) => (server.as_str(), path.as_str()),
      None => (self.request.strings.address_loading.as_str(), ""),
    };
    if self.frame.server() != server {
      match shown {
        Some(_) => note!("the address shows {server}"),
        None => note!("the address shows the placeholder"),
      }
    }
    self.frame.set_address(server, path);
  }
}

fn without_fragment(target: &str) -> &str {
  target.split_once('#').map_or(target, |(address, _)| address)
}

fn listed(list: Option<ICoreWebView2CookieList>) -> Vec<ICoreWebView2Cookie> {
  let Some(list) = list else {
    return Vec::new();
  };
  (0..com!(value(|out| list.Count(out))))
    .filter_map(|index| com!(list.GetValueAtIndex(index)).ok())
    .collect()
}

/// The cookie for the GUI when it has no expiry date; the data folder keeps the others.
fn session_cookie(cookie: &ICoreWebView2Cookie) -> Option<SessionCookie> {
  if !com!(value(|out| cookie.IsSession(out))).as_bool() {
    return None;
  }
  Some(SessionCookie {
    name: com!(text(|out| cookie.Name(out))),
    value: Secret::new(com!(text(|out| cookie.Value(out)))),
    domain: com!(text(|out| cookie.Domain(out))),
    path: com!(text(|out| cookie.Path(out))),
    secure: com!(value(|out| cookie.IsSecure(out))).as_bool(),
    http_only: com!(value(|out| cookie.IsHttpOnly(out))).as_bool(),
    same_site: match com!(value(|out| cookie.SameSite(out))) {
      COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT => SameSite::Strict,
      COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX => SameSite::Lax,
      _ => SameSite::None,
    },
  })
}

fn add_cookie(manager: &ICoreWebView2CookieManager, cookie: &SessionCookie) -> Result<()> {
  let restored = com!(manager.CreateCookie(
    &HSTRING::from(&cookie.name),
    &HSTRING::from(cookie.value.expose()),
    &HSTRING::from(&cookie.domain),
    &HSTRING::from(&cookie.path)
  ))?;
  com!(restored.SetIsSecure(cookie.secure))?;
  com!(restored.SetIsHttpOnly(cookie.http_only))?;
  com!(restored.SetSameSite(match cookie.same_site {
    SameSite::Strict => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT,
    SameSite::Lax => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_LAX,
    SameSite::None => COREWEBVIEW2_COOKIE_SAME_SITE_KIND_NONE,
  }))?;
  com!(manager.AddOrUpdateCookie(&restored))
}
