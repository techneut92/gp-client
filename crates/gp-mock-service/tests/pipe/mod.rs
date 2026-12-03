use std::io::{BufRead, BufReader, Read};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Duration;

pub const WAIT: Duration = Duration::from_secs(10);

/// The lines of a child's pipe, read on a thread of its own: a child that hangs fails the test that
/// waits for its line, and the test's guards then end the child.
pub struct Lines {
  what: String,
  lines: Receiver<std::io::Result<String>>,
}

impl Lines {
  /// `what` names the pipe in a failure, such as "the stdout of gp-fake-sso".
  pub fn new(what: impl Into<String>, pipe: impl Read + Send + 'static) -> Self {
    let (sender, lines) = mpsc::channel();
    std::thread::spawn(move || {
      let mut pipe = BufReader::new(pipe);
      loop {
        let mut line = String::new();
        let read = pipe.read_line(&mut line);
        let end = !matches!(read, Ok(read) if read > 0);
        if sender.send(read.map(|_| line)).is_err() || end {
          return;
        }
      }
    });
    Self {
      what: what.into(),
      lines,
    }
  }

  /// The next line with its newline, or `""` at the end of the pipe.
  pub fn line(&self) -> String {
    self.line_within(WAIT)
  }

  pub fn line_within(&self, deadline: Duration) -> String {
    match self.lines.recv_timeout(deadline) {
      Ok(Ok(line)) => line,
      Ok(Err(err)) => panic!("reading {}: {err}", self.what),
      Err(RecvTimeoutError::Disconnected) => String::new(),
      Err(RecvTimeoutError::Timeout) => panic!("{} had no line within {deadline:?}", self.what),
    }
  }
}
