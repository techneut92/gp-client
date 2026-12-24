use std::io::Write;
use std::process::ExitCode;

use gp_mock_service::{Bus, Event, Mock, Record, Scenario};

const USAGE: &str = if cfg!(windows) {
  "usage: gp-mock-service --pipe NAME [--var NAME=VALUE]... SCENARIO.jsonl

Serves the scenario on the named pipe NAME and prints every record as a JSON line on stdout. It runs
until it is stopped or loses the pipe."
} else {
  "usage: gp-mock-service [--var NAME=VALUE]... SCENARIO.jsonl

Serves the scenario on the session bus and prints every record as a JSON line on stdout. It runs
until it is stopped or loses the bus."
};
const PLACE: &str = if cfg!(windows) { "pipe" } else { "session bus" };

#[tokio::main]
async fn main() -> ExitCode {
  let mut vars = Vec::new();
  let mut path = None;
  #[cfg(windows)]
  let mut pipe = None;
  let mut args = std::env::args().skip(1);
  while let Some(arg) = args.next() {
    match arg.as_str() {
      "-h" | "--help" => {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
      }
      "--var" => match args.next().as_deref().and_then(|var| var.split_once('=')) {
        Some((name, value)) => vars.push((name.to_owned(), value.to_owned())),
        None => return usage(),
      },
      #[cfg(windows)]
      "--pipe" => match args.next() {
        Some(name) => pipe = Some(name),
        None => return usage(),
      },
      _ if path.is_none() && !arg.starts_with('-') => path = Some(arg),
      _ => return usage(),
    }
  }
  let Some(path) = path else { return usage() };
  #[cfg(unix)]
  let bus = Bus::Session;
  #[cfg(windows)]
  let Some(bus) = pipe.map(Bus::Pipe) else {
    return usage();
  };
  let scenario = match Scenario::load(&path, &vars) {
    Ok(scenario) => scenario,
    Err(err) => {
      eprintln!("gp-mock-service: {path}: {err}");
      return ExitCode::from(2);
    }
  };
  let print = |record: &Record| {
    let mut out = std::io::stdout().lock();
    // A closed stdout only means nobody reads the records any more.
    let _ = serde_json::to_writer(&mut out, record)
      .map_err(std::io::Error::other)
      .and_then(|()| writeln!(out))
      .and_then(|()| out.flush());
  };
  let mock = match Mock::start(scenario, bus, Some(Box::new(print))).await {
    Ok(mock) => mock,
    Err(err) => {
      eprintln!("gp-mock-service: cannot serve on the {PLACE}: {err}");
      return ExitCode::FAILURE;
    }
  };
  mock.closed().await;
  let finished = mock.records().iter().any(|record| record.event == Event::Finished);
  // Writes the records stdout has not taken yet.
  mock.stop().await;
  if finished {
    ExitCode::SUCCESS
  } else {
    eprintln!("gp-mock-service: off the {PLACE} before the last step");
    ExitCode::FAILURE
  }
}

fn usage() -> ExitCode {
  eprintln!("{USAGE}");
  ExitCode::from(2)
}
