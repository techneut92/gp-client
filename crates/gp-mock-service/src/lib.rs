//! A scripted gpservice for tests. It owns `io.github.techneut92.GPService` on a session bus, serves
//! `GPService1` (protocol 5) and `GPService2` (protocol 6) from a scenario file, decodes every request
//! with the gp-protocol types and records every call and signal. On Windows it serves protocol 6 on a named
//! pipe. The format is in `README.md`.

mod blackhole;
pub mod fake_sso;
mod json;
mod pattern;
mod project;
mod record;
mod scenario;
mod service;

pub use blackhole::Blackhole;
pub use record::{Event, Record};
pub use scenario::{LoadError, Scenario};
pub use service::{Bus, Mock, Sink, StartError};

#[cfg(unix)]
pub const BUS_NAME: &str = "io.github.techneut92.GPService";
#[cfg(unix)]
pub const OBJECT_PATH: &str = "/io/github/techneut92/GPService";
