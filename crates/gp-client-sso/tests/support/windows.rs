//! The helper as a process on this computer. WebView2 runs on no other desktop than the one on the screen, so each
//! window opens left of all screens and without the focus: who works here sees none of them and keeps the keyboard.

#![expect(unsafe_code, reason = "windows and processes are functions of the system")]

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
  HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, RECT, SetHandleInformation, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
  CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::JobObjects::{
  AssignProcessToJobObject, CreateJobObjectW, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
  JobObjectBasicAccountingInformation, QueryInformationJobObject, TerminateJobObject,
};
use windows::Win32::System::Threading::{
  CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, GetExitCodeProcess, OpenProcess,
  PROCESS_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, ResumeThread, STARTF_USEPOSITION, STARTF_USESHOWWINDOW,
  STARTF_USESTDHANDLES, STARTUPINFOW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Controls::TDM_CLICK_BUTTON;
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_RETURN, VK_TAB};
use windows::Win32::UI::Shell::{ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID, AssocQueryStringW};
use windows::Win32::UI::WindowsAndMessaging::{
  EnumChildWindows, EnumWindows, GUITHREADINFO, GW_OWNER, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo,
  GetSystemMetrics, GetWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST,
  IsWindowVisible, PostMessageW, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos,
  WM_KEYDOWN, WM_KEYUP, WM_SETFOCUS,
};
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR};

const LEFT_OF_ALL_SCREENS: i32 = -20_000;
/// How much of a window shows at the right edge of the screen while its page gets a key.
const STRIP: i32 = 60;
/// How long a page takes to notice that it can be seen, or a window that it has the focus.
const SEEN: Duration = Duration::from_millis(500);
const HELPER_WINDOW: &str = "GPClientSignIn";
const DIALOG: &str = "#32770";
const FOCUS_BOUND: Duration = Duration::from_secs(10);
/// How long a test waits for the processes of WebView2 to give their folder free.
const FOLDER_BOUND: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy)]
pub enum Key {
  Tab,
  Return,
}

/// There is one kind of desktop here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
  Windows,
}

pub const ANY: Backend = Backend::Windows;

pub fn backends() -> Vec<Backend> {
  vec![Backend::Windows]
}

/// A top-level window without an owner, seen for the first time.
#[derive(Debug, Clone, Copy)]
struct Shown {
  window: usize,
  process: u32,
  at: Instant,
}

/// A process with the job that holds it and what it starts.
struct Process {
  id: u32,
  /// Windows gives `id` to no other process while this is open.
  _process: OwnedHandle,
  job: Arc<OwnedHandle>,
}

type Started = Mutex<Vec<Process>>;

/// The windows of all tests share one keyboard, so only one of them has it at a time.
pub fn keyboard() -> MutexGuard<'static, ()> {
  static KEYBOARD: Mutex<()> = Mutex::new(());
  KEYBOARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The processes of one test, their windows and their folders.
pub struct Desktop {
  root: Option<tempfile::TempDir>,
  started: Arc<Started>,
  shown: Arc<Mutex<Vec<Shown>>>,
  ended: Arc<AtomicBool>,
  watcher: Option<JoinHandle<()>>,
}

impl Desktop {
  pub fn new(_backend: Backend) -> Self {
    let started: Arc<Started> = Arc::default();
    let (shown, ended) = (Arc::default(), Arc::default());
    let watcher = std::thread::spawn({
      let (started, shown, ended) = (Arc::clone(&started), Arc::clone(&shown), Arc::clone(&ended));
      move || watch(&started, &shown, &ended)
    });
    Self {
      root: Some(tempfile::tempdir().unwrap()),
      started,
      shown,
      ended,
      watcher: Some(watcher),
    }
  }

  pub fn with_keyboard(backend: Backend) -> Self {
    Self::new(backend)
  }

  pub fn dir(&self, name: &str) -> PathBuf {
    let dir = self.root.as_ref().unwrap().path().join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
  }

  /// Whether a window is as large as the screen.
  pub fn full_screen(&self) -> bool {
    windows_of(&self.started).into_iter().any(|(window, _)| {
      let mut own = RECT::default();
      // SAFETY: the rectangle is a local, and a window that is gone makes the call fail.
      unsafe {
        GetWindowRect(window, &raw mut own).is_ok()
          && own.right - own.left >= GetSystemMetrics(SM_CXSCREEN)
          && own.bottom - own.top >= GetSystemMetrics(SM_CYSCREEN)
      }
    })
  }

  /// Whether a window of these processes has the keyboard.
  pub fn in_front(&self) -> bool {
    // SAFETY: the call takes nothing.
    let front = unsafe { GetForegroundWindow() };
    windows_of(&self.started).iter().any(|(window, _)| *window == front)
  }

  fn window(&self, wanted: &str) -> Option<HWND> {
    let own = windows_of(&self.started).into_iter().map(|(window, _)| window);
    own.into_iter().find(|window| class(*window) == wanted)
  }

  /// The title of the dialog that is open.
  pub fn dialog(&self) -> Option<String> {
    let window = self.window(DIALOG)?;
    let mut title = [0; 256];
    // SAFETY: the buffer is a local, and the call takes its length with it.
    let length = unsafe { GetWindowTextW(window, &mut title) };
    Some(String::from_utf16_lossy(&title[..usize::try_from(length).unwrap()]))
  }

  /// Presses OK in the dialog.
  pub fn accept_dialog(&self) {
    let window = self.window(DIALOG).unwrap();
    // SAFETY: the message carries the number of the button.
    unsafe { PostMessageW(Some(window), TDM_CLICK_BUTTON.0 as u32, WPARAM(1), LPARAM(0)).unwrap() };
  }

  /// Hands `keys` to the button or the page that the helper gives the focus. The keyboard belongs to the window in front,
  /// so they go into the queue of this one.
  pub fn press(&self, keys: &[Key]) {
    let _keyboard = keyboard();
    let window = self.window(HELPER_WINDOW).expect("the helper has no window");
    let page = child(window, |window| class(window) == "Button").is_none();
    if page {
      // A page that nobody can see takes no key, so a strip of it comes to the edge of the screen for this moment.
      // SAFETY: a number of the system.
      place(window, HWND_TOPMOST, unsafe { GetSystemMetrics(SM_CXSCREEN) } - STRIP);
      std::thread::sleep(SEEN);
    }
    // SAFETY: the message carries nothing.
    unsafe { PostMessageW(Some(window), WM_SETFOCUS, WPARAM(0), LPARAM(0)).unwrap() };
    std::thread::sleep(SEEN);
    for key in keys {
      let code = match key {
        Key::Tab => VK_TAB,
        Key::Return => VK_RETURN,
      };
      post_key(focused(window), code);
      std::thread::sleep(Duration::from_millis(100));
    }
    if page {
      place(window, HWND_NOTOPMOST, LEFT_OF_ALL_SCREENS);
    }
  }
}

/// What has the focus in `window`. The browser takes it in a process of its own, so it can come later than asked.
fn focused(window: HWND) -> HWND {
  let deadline = Instant::now() + FOCUS_BOUND;
  loop {
    if let Some(focus) = focus(window) {
      return focus;
    }
    assert!(
      Instant::now() < deadline,
      "nothing in the window of the helper has the focus"
    );
    std::thread::sleep(Duration::from_millis(20));
  }
}

fn focus(window: HWND) -> Option<HWND> {
  let mut info = GUITHREADINFO {
    cbSize: size_of::<GUITHREADINFO>() as u32,
    ..Default::default()
  };
  // SAFETY: the structure is a local that names its own size.
  unsafe {
    let thread = GetWindowThreadProcessId(window, None);
    GetGUIThreadInfo(thread, &raw mut info).ok()?;
  }
  (!info.hwndFocus.is_invalid()).then_some(info.hwndFocus)
}

/// Moves a window without the focus.
fn place(window: HWND, order: HWND, x: i32) {
  // SAFETY: a window that is gone makes the call fail.
  let _ = unsafe { SetWindowPos(window, Some(order), x, 0, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE) };
}

/// The first visible window below `parent` that is `wanted`.
fn child(parent: HWND, wanted: impl Fn(HWND) -> bool) -> Option<HWND> {
  let mut found: Vec<(HWND, u32)> = Vec::new();
  // SAFETY: `collect` gets the vector only during this call.
  unsafe {
    let target = LPARAM((&raw mut found).expose_provenance().cast_signed());
    let _ = EnumChildWindows(Some(parent), Some(collect), target);
  }
  let mut windows = found.into_iter().map(|(window, _)| window);
  // SAFETY: a window that is gone makes the call fail.
  windows.find(|window| unsafe { IsWindowVisible(*window) }.as_bool() && wanted(*window))
}

/// Puts each window with its process in the vector at `found`, whose function waits for the enumeration.
unsafe extern "system" fn collect(window: HWND, found: LPARAM) -> BOOL {
  // SAFETY: `found` is that vector.
  let found = unsafe { &mut *std::ptr::with_exposed_provenance_mut::<Vec<(HWND, u32)>>(found.0.cast_unsigned()) };
  let mut process = 0;
  // SAFETY: `process` is a local, and a window that is gone makes the call fail.
  unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
  found.push((window, process));
  BOOL(1)
}

impl Drop for Desktop {
  fn drop(&mut self) {
    self.ended.store(true, Ordering::Relaxed);
    let _ = self.watcher.take().unwrap().join();
    for Process { job, .. } in self.started.lock().unwrap().iter() {
      kill_job(job);
    }
    let root = self.root.take().unwrap().keep();
    let deadline = Instant::now() + FOLDER_BOUND;
    while let Err(err) = std::fs::remove_dir_all(&root) {
      if Instant::now() >= deadline {
        assert!(std::thread::panicking(), "{} was left behind: {err}", root.display());
        break;
      }
      std::thread::sleep(Duration::from_millis(50));
    }
  }
}

fn post_key(window: HWND, code: VIRTUAL_KEY) {
  let code = WPARAM(code.0.into());
  // SAFETY: the messages carry numbers only: one repeat, and for the second that the key was down and goes up.
  unsafe {
    PostMessageW(Some(window), WM_KEYDOWN, code, LPARAM(1)).unwrap();
    // The first one can end the helper.
    let _ = PostMessageW(Some(window), WM_KEYUP, code, LPARAM(0xc000_0001));
  }
}

fn class(window: HWND) -> String {
  let mut name = [0; 64];
  // SAFETY: the buffer is a local, and the call takes its length with it.
  let length = unsafe { GetClassNameW(window, &mut name) };
  String::from_utf16_lossy(&name[..usize::try_from(length).unwrap_or_default()])
}

/// The top-level windows of the processes in `started`, not of those that they started, each with its process.
fn windows_of(started: &Started) -> Vec<(HWND, u32)> {
  let mut found: Vec<(HWND, u32)> = Vec::new();
  let target = LPARAM((&raw mut found).expose_provenance().cast_signed());
  // SAFETY: `collect` gets the vector only during this call.
  unsafe { EnumWindows(Some(collect), target).unwrap() };
  let started = started.lock().unwrap();
  found.retain(|(_, process)| started.iter().any(|started| started.id == *process));
  found
}

fn watch(started: &Started, shown: &Mutex<Vec<Shown>>, ended: &AtomicBool) {
  while !ended.load(Ordering::Relaxed) {
    for (window, process) in windows_of(started) {
      // SAFETY: a window that is gone makes these calls fail.
      let counts = unsafe { IsWindowVisible(window).as_bool() && GetWindow(window, GW_OWNER).is_err() };
      let mut shown = shown.lock().unwrap();
      if counts && !shown.iter().any(|shown| shown.window == window.0.addr()) {
        shown.push(Shown {
          window: window.0.addr(),
          process,
          at: Instant::now(),
        });
      }
    }
    std::thread::sleep(Duration::from_millis(10));
  }
}

/// Whether a program opens the links of `scheme`.
pub fn has_handler(scheme: &str) -> bool {
  let mut class = [0; 260];
  let mut length = class.len() as u32;
  // SAFETY: the texts live until the call returns, and `length` is the room in `class`.
  unsafe {
    AssocQueryStringW(
      ASSOCF_IS_PROTOCOL,
      ASSOCSTR_PROGID,
      &HSTRING::from(scheme),
      None,
      Some(PWSTR(class.as_mut_ptr())),
      &raw mut length,
    )
  }
  .is_ok()
}

/// A process with what it starts, as `std::process::Child` has it.
pub struct Child {
  process: OwnedHandle,
  id: u32,
  job: Arc<OwnedHandle>,
  pub stdin: Option<File>,
  pub stdout: Option<File>,
  pub stderr: Option<File>,
}

impl Child {
  pub fn id(&self) -> u32 {
    self.id
  }

  pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
    let process = HANDLE(self.process.as_raw_handle());
    let mut code = 0;
    // SAFETY: `self` keeps the handle open, and `code` is a local.
    unsafe {
      if WaitForSingleObject(process, 0) != WAIT_OBJECT_0 {
        return Ok(None);
      }
      GetExitCodeProcess(process, &raw mut code)?;
    }
    Ok(Some(ExitStatus::from_raw(code)))
  }
}

/// Ends `child` and all that it started. As in the app, the processes of a helper that ended by itself get the time to
/// write its cookies.
pub fn kill_all(child: &mut Child) {
  let deadline = Instant::now() + FOLDER_BOUND;
  while matches!(child.try_wait(), Ok(Some(_))) && runs(&child.job) && Instant::now() < deadline {
    std::thread::sleep(Duration::from_millis(20));
  }
  kill_job(&child.job);
}

/// Whether a process of `job` still runs.
fn runs(job: &OwnedHandle) -> bool {
  let mut counted = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
  // SAFETY: the caller keeps the handle open, and `counted` is a local of the length that the call gets.
  let read = unsafe {
    QueryInformationJobObject(
      Some(HANDLE(job.as_raw_handle())),
      JobObjectBasicAccountingInformation,
      (&raw mut counted).cast(),
      size_of_val(&counted) as u32,
      None,
    )
  };
  read.is_ok() && counted.ActiveProcesses > 0
}

fn kill_job(job: &OwnedHandle) {
  // SAFETY: the caller keeps the handle open.
  let _ = unsafe { TerminateJobObject(HANDLE(job.as_raw_handle()), 1) };
}

fn wide(text: &OsStr) -> Vec<u16> {
  text.encode_wide().chain([0]).collect()
}

pub fn command(_desktop: Option<&Desktop>) -> Command {
  Command::new(env!("CARGO_BIN_EXE_gp-client-sso"))
}

/// How many windows the processes of `desktop` have shown.
pub fn toplevels(desktop: &Desktop, _pid: u32, _stderr: &[String], _started: Instant) -> usize {
  desktop.shown.lock().unwrap().len()
}

/// When the first window of the helper with this `pid` was shown.
pub fn mapped_at(desktop: &Desktop, pid: u32, _stderr: &[String], _started: Instant) -> Option<Instant> {
  let shown = desktop.shown.lock().unwrap();
  shown.iter().find(|shown| shown.process == pid).map(|shown| shown.at)
}

/// Starts `command` with pipes for its streams: std has no way to say where and how its window opens.
pub fn spawn(command: &mut Command, desktop: Option<&Desktop>) -> Child {
  /// A process inherits every handle that may be inherited at that moment, also one that is meant for another.
  static ONE: Mutex<()> = Mutex::new(());
  let mut line = std::iter::once(command.get_program())
    .chain(command.get_args())
    .map(|word| format!("\"{}\"", word.to_str().unwrap()))
    .collect::<Vec<_>>()
    .join(" ")
    .encode_utf16()
    .chain([0])
    .collect::<Vec<u16>>();
  let mut variables: Vec<_> = std::env::vars_os()
    .filter(|(name, _)| !command.get_envs().any(|(own, _)| own.eq_ignore_ascii_case(name)))
    .chain(
      command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned()))),
    )
    .collect();
  variables.sort();
  let mut environment: Vec<u16> = Vec::new();
  for (mut name, value) in variables {
    name.push("=");
    name.push(value);
    environment.extend(wide(&name));
  }
  environment.push(0);

  let (input, stdin) = io::pipe().unwrap();
  let (stdout, output) = io::pipe().unwrap();
  let (stderr, errors) = io::pipe().unwrap();
  let own = [input.as_raw_handle(), output.as_raw_handle(), errors.as_raw_handle()].map(HANDLE);
  let startup = STARTUPINFOW {
    cb: size_of::<STARTUPINFOW>() as u32,
    dwX: LEFT_OF_ALL_SCREENS.cast_unsigned(),
    dwFlags: STARTF_USESTDHANDLES | STARTF_USESHOWWINDOW | STARTF_USEPOSITION,
    wShowWindow: SW_SHOWNOACTIVATE.0 as u16,
    hStdInput: own[0],
    hStdOutput: own[1],
    hStdError: own[2],
    ..Default::default()
  };
  let mut started = PROCESS_INFORMATION::default();
  let one = ONE.lock().unwrap();
  // SAFETY: the texts and structures live until the calls return, the pipes until the process has its own copies. The
  // handles that the calls make get their owners here, and the first thread runs only once the job holds the process.
  let (process, job) = unsafe {
    for handle in own {
      SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT).unwrap();
    }
    CreateProcessW(
      PCWSTR::null(),
      Some(PWSTR(line.as_mut_ptr())),
      None,
      None,
      true,
      CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
      Some(environment.as_ptr().cast()),
      PCWSTR::null(),
      &raw const startup,
      &raw mut started,
    )
    .unwrap();
    let process = OwnedHandle::from_raw_handle(started.hProcess.0);
    let thread = OwnedHandle::from_raw_handle(started.hThread.0);
    let job = OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null()).unwrap().0);
    AssignProcessToJobObject(HANDLE(job.as_raw_handle()), started.hProcess).unwrap();
    ResumeThread(HANDLE(thread.as_raw_handle()));
    (process, Arc::new(job))
  };
  drop((input, output, errors));
  drop(one);
  if let Some(desktop) = desktop {
    desktop.started.lock().unwrap().push(Process {
      id: started.dwProcessId,
      _process: process.try_clone().unwrap(),
      job: Arc::clone(&job),
    });
  }
  Child {
    process,
    id: started.dwProcessId,
    job,
    stdin: Some(OwnedHandle::from(stdin).into()),
    stdout: Some(OwnedHandle::from(stdout).into()),
    stderr: Some(OwnedHandle::from(stderr).into()),
  }
}

/// Every process that runs, with its parent and the name of its program.
fn processes() -> Vec<(u32, u32, String)> {
  let mut found = Vec::new();
  let mut entry = PROCESSENTRY32W {
    dwSize: size_of::<PROCESSENTRY32W>() as u32,
    ..Default::default()
  };
  // SAFETY: the snapshot gets an owner, and `entry` is a local that names its own size.
  unsafe {
    let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
    let _owner = OwnedHandle::from_raw_handle(snapshot.0);
    let mut more = Process32FirstW(snapshot, &raw mut entry);
    while more.is_ok() {
      let length = entry
        .szExeFile
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(entry.szExeFile.len());
      let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
      found.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
      more = Process32NextW(snapshot, &raw mut entry);
    }
  }
  found
}

/// The processes of WebView2 that `pid` started: the browser itself first, then those that it started.
pub fn browser_processes(pid: u32) -> Vec<u32> {
  let all = processes();
  let mut found = vec![pid];
  let mut index = 0;
  while let Some(&parent) = found.get(index) {
    found.extend(
      all
        .iter()
        .filter(|(_, of, name)| *of == parent && name.eq_ignore_ascii_case("msedgewebview2.exe"))
        .map(|(id, ..)| *id),
    );
    index += 1;
  }
  found.split_off(1)
}

/// Whether `pid` has ended.
pub fn gone(pid: u32) -> bool {
  // SAFETY: the handle gets an owner, and the call waits for nothing.
  unsafe {
    let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else {
      return true;
    };
    let process = OwnedHandle::from_raw_handle(process.0);
    WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) == WAIT_OBJECT_0
  }
}

/// Ends a process that a test started.
pub fn kill(pid: u32) {
  // SAFETY: the handle gets an owner.
  unsafe {
    let process = OpenProcess(PROCESS_TERMINATE, false, pid).unwrap();
    let process = OwnedHandle::from_raw_handle(process.0);
    TerminateProcess(HANDLE(process.as_raw_handle()), 1).unwrap();
  }
}
