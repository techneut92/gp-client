//! The window around the sign-in page: the address, the row that says what went wrong with its buttons, and the place
//! of the page. With it the message loop and its timers. The process has one such window, on one thread.

#![expect(unsafe_code, reason = "windows, fonts and messages are functions of the system")]

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::fmt::Write;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gp_sso::contract::SsoStrings;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
  CreateFontIndirectW, CreateSolidBrush, DT_CALCRECT, DT_NOPREFIX, DT_WORDBREAK, DeleteObject, DrawTextW, GetDC,
  GetMonitorInfoW, HBRUSH, HDC, HFONT, HGDIOBJ, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow, ReleaseDC,
  SelectObject, SetBkColor, SetTextColor,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetStartupInfoW, STARTF_USEPOSITION, STARTF_USESHOWWINDOW, STARTUPINFOW};
use windows::Win32::UI::Controls::{
  PBM_SETMARQUEE, PBS_MARQUEE, PROGRESS_CLASSW, SetWindowTheme, TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDCBF_OK_BUTTON,
  TDF_ALLOW_DIALOG_CANCELLATION, TDF_POSITION_RELATIVE_TO_WINDOW, TDF_SIZE_TO_CONTENT, TaskDialogIndirect,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetActiveWindow, SetFocus};
use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID, AssocQueryStringW, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::{
  BM_SETSTYLE, BN_CLICKED, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CreateWindowExW, DefWindowProcW, DispatchMessageW,
  GetClientRect, GetForegroundWindow, GetMessageW, HMENU, IDC_ARROW, IsDialogMessageW, IsIconic, IsWindowVisible,
  KillTimer, LoadCursorW, LoadIconW, MINMAXINFO, MSG, MsgWaitForMultipleObjects, NONCLIENTMETRICSW, PM_REMOVE,
  PeekMessageW, QS_ALLINPUT, RegisterClassExW, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_RESTORE, SW_SHOW,
  SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetTimer,
  SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ACTIVATE, WM_CLOSE,
  WM_COMMAND, WM_CTLCOLORBTN, WM_CTLCOLORSTATIC, WM_DPICHANGED, WM_GETMINMAXINFO, WM_MOVE, WM_SETFOCUS, WM_SETFONT,
  WM_SIZE, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPEDWINDOW, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, Result, w};

use crate::end::note;

/// The size of the page with its address on Linux, in units of 1/96 inch.
const WIDTH: i32 = 676;
const HEIGHT: i32 = 704;
const MIN_WIDTH: i32 = 360;
const MIN_HEIGHT: i32 = 320;
const MARGIN: i32 = 12;
const GAP: i32 = 8;
const BUTTON_WIDTH: i32 = 88;
const BUTTON_HEIGHT: i32 = 28;
const PROGRESS_HEIGHT: i32 = 3;

/// The colours of the app: its panels, its text and its second text.
const BACKGROUND: COLORREF = rgb(0x13, 0x18, 0x26);
const TEXT: COLORREF = rgb(0xee, 0xf1, 0xf8);
const TEXT_SUBTLE: COLORREF = rgb(0xa8, 0xaf, 0xc2);

const CLASS: PCWSTR = w!("GPClientSignIn");
/// `SS_LEFT | SS_NOPREFIX`, and with `SS_ENDELLIPSIS`: windows-rs keeps these behind a feature of its own.
const WRAPPED: u32 = 0x80;
const ONE_LINE: u32 = 0x4080;

const fn rgb(red: u8, green: u8, blue: u8) -> COLORREF {
  COLORREF(u32::from_le_bytes([red, green, blue, 0]))
}

/// What the user or the system does with the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
  Close,
  TryAgain,
  Cancel,
  /// The place of the page has another size.
  Resized,
  Moved,
  /// The window is on the screen for the first time.
  Shown,
  /// The page may take the keyboard.
  Focused,
}

/// What the row shows.
#[derive(Debug, Default, Clone)]
pub struct Row {
  pub message: Option<String>,
  pub detail: Option<String>,
  pub busy: bool,
  pub try_again: bool,
  pub cancel: bool,
}

struct Look {
  dpi: i32,
  font: HFONT,
}

pub struct Frame {
  window: HWND,
  server: HWND,
  path: HWND,
  message: HWND,
  detail: HWND,
  progress: HWND,
  try_again: HWND,
  cancel: HWND,
  page: HWND,
  background: HBRUSH,
  /// Whether the window may take the focus, which the program that started this one can say.
  in_front: bool,
  look: RefCell<Look>,
  address: RefCell<(String, String)>,
  row: RefCell<Row>,
}

type Handler = Box<dyn Fn(Event)>;

thread_local! {
  static FRAME: OnceCell<Rc<Frame>> = const { OnceCell::new() };
  static HANDLER: OnceCell<Handler> = const { OnceCell::new() };
  static TIMERS: RefCell<HashMap<usize, Box<dyn FnOnce()>>> = RefCell::default();
}

fn emit(event: Event) {
  HANDLER.with(|handler| {
    if let Some(handler) = handler.get() {
      handler(event);
    }
  });
}

/// Hands every later event of the window to `handler`.
pub fn handle(handler: impl Fn(Event) + 'static) {
  HANDLER.with(|slot| {
    let _ = slot.set(Box::new(handler));
  });
}

/// Runs `action` from the message loop, once `delay` has passed.
pub fn after(delay: Duration, action: impl FnOnce() + 'static) {
  let delay = u32::try_from(delay.as_millis()).unwrap_or(u32::MAX);
  // SAFETY: a timer without a window belongs to this thread, and `timer` is a function that lives as long as the program.
  let id = unsafe { SetTimer(None, 0, delay, Some(timer)) };
  TIMERS.with_borrow_mut(|timers| timers.insert(id, Box::new(action)));
}

unsafe extern "system" fn timer(_window: HWND, _message: u32, id: usize, _time: u32) {
  // SAFETY: the id is that of a timer of this thread.
  let _ = unsafe { KillTimer(None, id) };
  let action = TIMERS.with_borrow_mut(|timers| timers.remove(&id));
  if let Some(action) = action {
    action();
  }
}

fn dispatch(message: &MSG) {
  let window = FRAME.with(|frame| frame.get().map(|frame| frame.window));
  // SAFETY: `message` came out of the queue of this thread, and the window lives as long as the process.
  unsafe {
    if !window.is_some_and(|window| IsDialogMessageW(window, message).as_bool()) {
      let _ = TranslateMessage(message);
      DispatchMessageW(message);
    }
  }
}

/// Runs the message loop until the process ends.
pub fn run() {
  let mut message = MSG::default();
  // SAFETY: `message` is a local that the call fills.
  while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.0 > 0 {
    dispatch(&message);
  }
}

/// Runs the message loop until `ready` has something or `limit` has passed.
pub fn pump_until<T>(limit: Duration, mut ready: impl FnMut() -> Option<T>) -> Option<T> {
  let end = Instant::now() + limit;
  loop {
    let mut message = MSG::default();
    // SAFETY: `message` is a local that the call fills.
    while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
      dispatch(&message);
      if let Some(ready) = ready() {
        return Some(ready);
      }
    }
    if let Some(ready) = ready() {
      return Some(ready);
    }
    let left = end.checked_duration_since(Instant::now())?;
    let left = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).saturating_add(1);
    // SAFETY: the call waits for this thread's messages only and takes no handle.
    unsafe { MsgWaitForMultipleObjects(None, false, left, QS_ALLINPUT) };
  }
}

fn size(rect: &RECT) -> (i32, i32) {
  (rect.right - rect.left, rect.bottom - rect.top)
}

fn set_text(control: HWND, text: &str) {
  // SAFETY: the control is a child of this thread's window, and the text lives until the call returns.
  let _ = unsafe { SetWindowTextW(control, &HSTRING::from(text)) };
}

fn show(control: HWND, visible: bool) {
  // SAFETY: the control is a child of this thread's window.
  let _ = unsafe { ShowWindow(control, if visible { SW_SHOW } else { SW_HIDE }) };
}

fn place(control: HWND, x: i32, y: i32, width: i32, height: i32) {
  // SAFETY: the control is a child of this thread's window.
  let _ = unsafe {
    SetWindowPos(
      control,
      None,
      x,
      y,
      width.max(0),
      height.max(0),
      SWP_NOZORDER | SWP_NOACTIVATE,
    )
  };
}

/// The font of messages, in the size of a screen with `dpi`.
fn look(dpi: u32) -> Look {
  let mut metrics = NONCLIENTMETRICSW {
    cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
    ..Default::default()
  };
  // SAFETY: the structure is a local that names its own size. A font that is not found becomes the font of the system.
  let font = unsafe {
    let _ = SystemParametersInfoForDpi(
      SPI_GETNONCLIENTMETRICS.0,
      metrics.cbSize,
      Some((&raw mut metrics).cast()),
      0,
      dpi,
    );
    CreateFontIndirectW(&raw const metrics.lfMessageFont)
  };
  Look { dpi: dpi as i32, font }
}

impl Frame {
  /// The hidden window. Its events go to [`handle`].
  pub fn new(strings: &SsoStrings) -> Result<Rc<Self>> {
    let mut startup = STARTUPINFOW::default();
    // SAFETY: the structure is a local that the call fills.
    unsafe { GetStartupInfoW(&raw mut startup) };
    // SAFETY: the class names a function and resources that live as long as the program. Each control gets a parent of this
    // thread, and texts live until the call returns.
    let frame = unsafe {
      let instance = GetModuleHandleW(None)?.into();
      let background = CreateSolidBrush(BACKGROUND);
      let icon = LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1))).unwrap_or_default();
      let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(window_procedure),
        hInstance: instance,
        hIcon: icon,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hbrBackground: background,
        lpszClassName: CLASS,
        ..Default::default()
      };
      if RegisterClassExW(&raw const class) == 0 {
        return Err(windows::core::Error::from_thread());
      }
      let window = CreateWindowExW(
        WINDOW_EX_STYLE::default(),
        CLASS,
        &HSTRING::from(&strings.window_title),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        0,
        0,
        WIDTH,
        HEIGHT,
        None,
        None,
        Some(instance),
        None,
      )?;
      let dark = windows::core::BOOL(1);
      let _ = DwmSetWindowAttribute(
        window,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
        (&raw const dark).cast(),
        size_of_val(&dark) as u32,
      );
      let child = |class: PCWSTR, text: &str, style: WINDOW_STYLE| {
        CreateWindowExW(
          WINDOW_EX_STYLE::default(),
          class,
          &HSTRING::from(text),
          WS_CHILD | style,
          0,
          0,
          0,
          0,
          Some(window),
          None::<HMENU>,
          Some(instance),
          None,
        )
      };
      let button = |text: &str, style: i32| {
        let button = child(w!("BUTTON"), text, WS_TABSTOP | WINDOW_STYLE(style as u32))?;
        let _ = SetWindowTheme(button, w!("DarkMode_Explorer"), None);
        Ok::<_, windows::core::Error>(button)
      };
      Self {
        window,
        server: child(w!("STATIC"), "", WS_VISIBLE | WINDOW_STYLE(WRAPPED))?,
        path: child(w!("STATIC"), "", WS_VISIBLE | WINDOW_STYLE(ONE_LINE))?,
        message: child(w!("STATIC"), "", WINDOW_STYLE(WRAPPED))?,
        detail: child(w!("STATIC"), "", WINDOW_STYLE(WRAPPED))?,
        progress: child(PROGRESS_CLASSW, "", WINDOW_STYLE(PBS_MARQUEE))?,
        try_again: button(&strings.try_again, BS_DEFPUSHBUTTON)?,
        cancel: button(&strings.cancel, BS_PUSHBUTTON)?,
        page: child(w!("STATIC"), "", WS_VISIBLE | WS_CLIPCHILDREN)?,
        background,
        in_front: !startup.dwFlags.contains(STARTF_USESHOWWINDOW) || startup.wShowWindow != SW_SHOWNOACTIVATE.0 as u16,
        look: RefCell::new(look(GetDpiForWindow(window))),
        address: RefCell::default(),
        row: RefCell::default(),
      }
    };
    let frame = Rc::new(frame);
    FRAME.with(|slot| {
      let _ = slot.set(Rc::clone(&frame));
    });
    frame.start_size(&startup);
    frame.apply_font();
    frame.layout();
    Ok(frame)
  }

  /// The size of the design, or what of it the screen has room for: in the middle of the screen of the app, unless the
  /// program that started this one says where.
  fn start_size(&self, startup: &STARTUPINFOW) {
    let mut wanted = RECT {
      right: self.scaled(WIDTH),
      bottom: self.scaled(HEIGHT),
      ..RECT::default()
    };
    let mut screen = MONITORINFO {
      cbSize: size_of::<MONITORINFO>() as u32,
      ..Default::default()
    };
    // SAFETY: both structures are locals, and the second names its own size. No window in the foreground gives the first
    // screen.
    unsafe {
      let dpi = self.look.borrow().dpi.cast_unsigned();
      let _ = AdjustWindowRectExForDpi(
        &raw mut wanted,
        WS_OVERLAPPEDWINDOW,
        false,
        WINDOW_EX_STYLE::default(),
        dpi,
      );
      let _ = GetMonitorInfoW(
        MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY),
        &raw mut screen,
      );
    }
    let (room, wanted) = (size(&screen.rcWork), size(&wanted));
    let (width, height) = (wanted.0.min(room.0), wanted.1.min(room.1));
    let (x, y) = (
      screen.rcWork.left + (room.0 - width) / 2,
      screen.rcWork.top + (room.1 - height) / 2,
    );
    let (x, y) = if startup.dwFlags.contains(STARTF_USEPOSITION) {
      (startup.dwX.cast_signed(), startup.dwY.cast_signed())
    } else {
      (x, y)
    };
    place(self.window, x, y, width, height);
  }

  /// The parent of the page.
  pub fn page(&self) -> HWND {
    self.page
  }

  /// The place of the page within its parent.
  pub fn page_bounds(&self) -> RECT {
    self.client(self.page)
  }

  pub fn is_visible(&self) -> bool {
    // SAFETY: the window lives as long as the process.
    unsafe { IsWindowVisible(self.window) }.as_bool()
  }

  /// Shows the hidden window in front of the others, as far as Windows lets a program do that. A shown one comes to the
  /// front again only with `raise`.
  pub fn reveal(&self, why: &str, raise: bool) {
    let shown = self.is_visible();
    if shown && !raise {
      return;
    }
    // SAFETY: the window lives as long as the process and belongs to this thread.
    unsafe {
      let how = if !self.in_front {
        SW_SHOWNOACTIVATE
      } else if IsIconic(self.window).as_bool() {
        SW_RESTORE
      } else {
        SW_SHOW
      };
      let _ = ShowWindow(self.window, how);
      if self.in_front {
        let _ = SetForegroundWindow(self.window);
      }
    }
    if !shown {
      note!("showing the window: {why}");
      emit(Event::Shown);
    }
  }

  /// The address: the server in a text of its own, so a long path never hides its end, where its registrable domain is.
  pub fn set_address(&self, server: &str, path: &str) {
    self.address.replace((server.to_owned(), path.to_owned()));
    self.layout();
  }

  pub fn server(&self) -> String {
    self.address.borrow().0.clone()
  }

  pub fn set_row(&self, row: Row) {
    set_text(self.message, row.message.as_deref().unwrap_or_default());
    set_text(self.detail, row.detail.as_deref().unwrap_or_default());
    show(self.message, row.message.is_some());
    show(self.detail, row.detail.is_some());
    show(self.progress, row.busy);
    // SAFETY: the message of a progress bar takes two numbers.
    unsafe {
      SendMessageW(
        self.progress,
        PBM_SETMARQUEE,
        Some(WPARAM(row.busy.into())),
        Some(LPARAM(0)),
      )
    };
    show(self.try_again, row.try_again);
    show(self.cancel, row.cancel);
    self.row.replace(row);
    self.layout();
  }

  /// Lets the page take the mouse and the keyboard, or gives the keyboard to the first button of the row. Only while the
  /// user works in this window: a focus that is set would take the keyboard from another one, even for a hidden window.
  pub fn enable_page(&self, enabled: bool) {
    // SAFETY: the window lives as long as the process and belongs to this thread.
    let active = unsafe {
      let _ = EnableWindow(self.page, enabled);
      GetActiveWindow() == self.window
    };
    if active {
      self.focus();
    }
  }

  /// Opens `target` with the app of its scheme; `false` when there is none.
  pub fn launch(&self, target: &str) -> bool {
    /// Up to this value the result is an error.
    const LAST_ERROR: usize = 32;
    let scheme = target.split_once(':').map_or(target, |(scheme, _)| scheme);
    let mut length = 0;
    // SAFETY: the text lives until the call returns, and without a buffer it only gives the length.
    let known = unsafe {
      AssocQueryStringW(
        ASSOCF_IS_PROTOCOL,
        ASSOCSTR_PROGID,
        &HSTRING::from(scheme),
        None,
        None,
        &raw mut length,
      )
    };
    // Windows would offer to look for an app in its store.
    if known.is_err() {
      return false;
    }
    // SAFETY: the window belongs to this thread, and the texts live until the call returns.
    let result = unsafe {
      ShellExecuteW(
        Some(self.window),
        w!("open"),
        &HSTRING::from(escaped(target)),
        None,
        None,
        SW_SHOWNORMAL,
      )
    };
    result.0.addr() > LAST_ERROR
  }

  fn focus(&self) {
    let row = self.row.borrow();
    let button = match (row.try_again, row.cancel) {
      (true, _) => self.try_again,
      (false, true) => self.cancel,
      (false, false) => {
        drop(row);
        return emit(Event::Focused);
      }
    };
    drop(row);
    for other in [self.try_again, self.cancel] {
      // Return presses the default button, which is not the one with the focus by itself.
      let style = if other == button {
        BS_DEFPUSHBUTTON
      } else {
        BS_PUSHBUTTON
      };
      // SAFETY: the message carries a style, and that the button is drawn again.
      unsafe { SendMessageW(other, BM_SETSTYLE, Some(WPARAM(style as usize)), Some(LPARAM(1))) };
    }
    // SAFETY: the button is a child of this thread's window.
    let _ = unsafe { SetFocus(Some(button)) };
  }

  /// A dialog of the page over the window; `false` when the user chose Cancel.
  pub fn ask(&self, title: &str, message: &str, can_cancel: bool) -> bool {
    /// `IDOK`.
    const OK: i32 = 1;
    let (title, message) = (HSTRING::from(title), HSTRING::from(message));
    let dialog = TASKDIALOGCONFIG {
      cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
      hwndParent: self.window,
      dwFlags: TDF_POSITION_RELATIVE_TO_WINDOW | TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT,
      dwCommonButtons: if can_cancel {
        TDCBF_OK_BUTTON | TDCBF_CANCEL_BUTTON
      } else {
        TDCBF_OK_BUTTON
      },
      pszWindowTitle: PCWSTR(title.as_ptr()),
      pszContent: PCWSTR(message.as_ptr()),
      ..Default::default()
    };
    let mut answer = 0;
    // SAFETY: the window belongs to this thread, the structure names its own size, and the texts outlive the call.
    let shown = unsafe { TaskDialogIndirect(&raw const dialog, Some(&raw mut answer), None, None) };
    if let Err(err) = shown {
      note!("the dialog could not be shown: {err}");
    }
    answer == OK
  }

  fn scaled(&self, units: i32) -> i32 {
    units * self.look.borrow().dpi / 96
  }

  fn client(&self, window: HWND) -> RECT {
    let mut rect = RECT::default();
    // SAFETY: the window belongs to this thread, and `rect` is a local that the call fills.
    let _ = unsafe { GetClientRect(window, &raw mut rect) };
    rect
  }

  fn apply_font(&self) {
    let font = self.look.borrow().font;
    for control in [
      self.server,
      self.path,
      self.message,
      self.detail,
      self.try_again,
      self.cancel,
    ] {
      // SAFETY: the font lives until the next one is set, and the controls are children of this thread's window.
      unsafe { SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0.addr())), Some(LPARAM(1))) };
    }
  }

  /// The width and height of `text` in lines of at most `width`.
  fn measure(&self, text: &str, width: i32) -> (i32, i32) {
    if text.is_empty() {
      return (0, 0);
    }
    let mut text: Vec<u16> = text.encode_utf16().collect();
    let mut rect = RECT {
      right: width.max(1),
      ..RECT::default()
    };
    // SAFETY: the device context is given back before the block ends, with the font it had. `DT_CALCRECT` draws nothing and
    // leaves the text as it is.
    unsafe {
      let context = GetDC(Some(self.window));
      let before = SelectObject(context, HGDIOBJ::from(self.look.borrow().font));
      DrawTextW(
        context,
        &mut text,
        &raw mut rect,
        DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX,
      );
      SelectObject(context, before);
      ReleaseDC(Some(self.window), context);
    }
    size(&rect)
  }

  /// The end of `server` that fits in `width`, after a sign that there is more.
  fn end_of(&self, server: &str, width: i32) -> String {
    let fits = |text: &str| self.measure(text, i32::MAX).0 <= width;
    if fits(server) {
      return server.to_owned();
    }
    server
      .char_indices()
      .skip(1)
      .map(|(at, _)| format!("\u{2026}{}", &server[at..]))
      .find(|text| fits(text))
      .unwrap_or_default()
  }

  fn layout(&self) {
    let (width, height) = size(&self.client(self.window));
    let (margin, gap) = (self.scaled(MARGIN), self.scaled(GAP));
    let inner = width - 2 * margin;
    let line = self.measure("X", i32::MAX).1;

    let (server, path) = self.address.borrow().clone();
    let server = self.end_of(&server, inner);
    let server_width = self.measure(&server, i32::MAX).0;
    set_text(self.server, &server);
    set_text(self.path, &path);
    place(self.server, margin, gap, server_width, line);
    place(self.path, margin + server_width, gap, inner - server_width, line);
    let mut top = line + 2 * gap;

    let row = self.row.borrow().clone();
    if let Some(message) = &row.message {
      let mut right = width - margin;
      for (button, visible) in [(self.cancel, row.cancel), (self.try_again, row.try_again)] {
        if visible {
          let label = self.measure(&self.label(button), i32::MAX).0;
          let button_width = self.scaled(BUTTON_WIDTH).max(label + 2 * margin);
          right -= button_width;
          place(button, right, top, button_width, self.scaled(BUTTON_HEIGHT));
          right -= gap;
        }
      }
      let text_width = right - margin;
      let message = self.measure(message, text_width).1;
      let detail = self.measure(row.detail.as_deref().unwrap_or_default(), text_width).1;
      let buttons = if row.cancel || row.try_again {
        self.scaled(BUTTON_HEIGHT)
      } else {
        0
      };
      let height = buttons.max(message + detail);
      let first = top + (height - message - detail) / 2;
      place(self.message, margin, first, text_width, message);
      place(self.detail, margin, first + message, text_width, detail);
      top += height + gap;
    }
    if row.busy {
      place(self.progress, 0, top, width, self.scaled(PROGRESS_HEIGHT));
      top += self.scaled(PROGRESS_HEIGHT);
    }
    place(self.page, 0, top, width, height - top);
    emit(Event::Resized);
  }

  fn label(&self, button: HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;
    let mut text = [0; 128];
    // SAFETY: the buffer is a local, and the call takes its length with it.
    let length = unsafe { GetWindowTextW(button, &mut text) };
    String::from_utf16_lossy(&text[..usize::try_from(length).unwrap_or_default()])
  }

  /// The window came to a screen with another scale, on which it takes `place`.
  fn rescale(&self, dpi: u32, rect: &RECT) {
    let before = self.look.replace(look(dpi));
    self.apply_font();
    // SAFETY: every control has the new font by now.
    let _ = unsafe { DeleteObject(HGDIOBJ::from(before.font)) };
    let (width, height) = size(rect);
    place(self.window, rect.left, rect.top, width, height);
    self.layout();
  }

  fn message(&self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let low = (wparam.0 & 0xffff) as u32;
    match message {
      WM_SIZE => self.layout(),
      WM_MOVE => emit(Event::Moved),
      WM_CLOSE => emit(Event::Close),
      WM_COMMAND if (wparam.0 >> 16) as u32 == BN_CLICKED => {
        let from = HWND(std::ptr::with_exposed_provenance_mut(lparam.0.cast_unsigned()));
        if from == self.try_again {
          emit(Event::TryAgain);
        } else if from == self.cancel {
          emit(Event::Cancel);
        }
      }
      WM_SETFOCUS => self.focus(),
      WM_ACTIVATE if low != 0 => {
        self.focus();
      }
      WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
        let context = HDC(std::ptr::with_exposed_provenance_mut(wparam.0));
        let control = HWND(std::ptr::with_exposed_provenance_mut(lparam.0.cast_unsigned()));
        let text = if control == self.path || control == self.detail {
          TEXT_SUBTLE
        } else {
          TEXT
        };
        // SAFETY: the device context is that of the control which asks, for as long as this message.
        unsafe {
          SetTextColor(context, text);
          SetBkColor(context, BACKGROUND);
        }
        return Some(LRESULT(self.background.0.addr().cast_signed()));
      }
      WM_DPICHANGED => {
        // SAFETY: this message carries a pointer to a rectangle that lives until the message is handled.
        let rect = unsafe { *std::ptr::with_exposed_provenance::<RECT>(lparam.0.cast_unsigned()) };
        self.rescale(low, &rect);
      }
      WM_GETMINMAXINFO => {
        // SAFETY: this message carries a pointer to a structure of its own that lives until the message is handled.
        let limits = unsafe { &mut *std::ptr::with_exposed_provenance_mut::<MINMAXINFO>(lparam.0.cast_unsigned()) };
        limits.ptMinTrackSize = POINT {
          x: self.scaled(MIN_WIDTH),
          y: self.scaled(MIN_HEIGHT),
        };
      }
      _ => return None,
    }
    Some(LRESULT(0))
  }
}

/// `link` as one argument of the app that opens it, whose command has it in quotation marks. What no address may hold,
/// such as a quotation mark or a space, becomes `%XX`, as a browser does it.
fn escaped(link: &str) -> String {
  const ALLOWED: &[u8] = b"-._~:/?#[]@!$&'()*+,;=";
  let link = link.as_bytes();
  let mut escaped = String::with_capacity(link.len());
  for (at, byte) in link.iter().enumerate() {
    let code = link.get(at + 1..at + 3).unwrap_or_default();
    let is_escape = *byte == b'%' && code.len() == 2 && code.iter().all(u8::is_ascii_hexdigit);
    if is_escape || byte.is_ascii_alphanumeric() || ALLOWED.contains(byte) {
      escaped.push(char::from(*byte));
    } else {
      let _ = write!(escaped, "%{byte:02X}");
    }
  }
  escaped
}

unsafe extern "system" fn window_procedure(window: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
  let frame = FRAME.with(|frame| frame.get().cloned());
  frame
    .and_then(|frame| frame.message(message, wparam, lparam))
    // SAFETY: the arguments are those of the message.
    .unwrap_or_else(|| unsafe { DefWindowProcW(window, message, wparam, lparam) })
}

#[cfg(test)]
mod tests {
  use windows::Win32::Foundation::{HLOCAL, LocalFree};
  use windows::Win32::UI::Shell::CommandLineToArgvW;

  use super::*;

  /// The arguments that an app gets for `link`, with the command that apps register.
  fn arguments(link: &str) -> Vec<String> {
    let command = HSTRING::from(r#""C:\Program Files\app.exe" "%1""#.replace("%1", link));
    let mut count = 0;
    // SAFETY: the command lives until the call returns, which gives `count` texts in one block that is freed after.
    unsafe {
      let list = CommandLineToArgvW(&command, &raw mut count);
      let arguments = std::slice::from_raw_parts(list, usize::try_from(count).unwrap());
      let arguments = arguments.iter().map(|text| text.to_string().unwrap()).collect();
      LocalFree(Some(HLOCAL(list.cast())));
      arguments
    }
  }

  #[test]
  fn a_link_is_one_argument_of_its_app() {
    for (link, expected) in [
      (r#"app:x" --flag "y"#, "app:x%22%20--flag%20%22y"),
      (r"app:x\", "app:x%5C"),
      ("app:%USERNAME%`<\u{e9}\n>", "app:%25USERNAME%25%60%3C%C3%A9%0A%3E"),
      ("app:100%", "app:100%25"),
      (
        "app://host/verify?challenge=a%22%2Fb+c&x=[1]#d",
        "app://host/verify?challenge=a%22%2Fb+c&x=[1]#d",
      ),
    ] {
      let escaped = escaped(link);
      assert_eq!(escaped, expected);
      assert_eq!(arguments(&escaped)[1..], [expected]);
    }
    assert_eq!(arguments(r#"app:x" --flag "y"#).len(), 4, "the case that this is for");
  }
}
