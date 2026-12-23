//! One GP Client per user session, on Windows: not guarded yet, so each start runs. A callback start
//! never runs, as on Linux, so a callback never stays in the arguments of a running app.

use std::convert::Infallible;

use crate::CoreHandle;

const CALLBACK_SCHEME: &str = "globalprotectcallback:";

/// Nothing claims a name yet.
pub struct Listener(Infallible);

pub enum Instance {
  /// This is the first instance: serve the listener with [`serve`].
  Primary(Listener),
  /// A callback start found no instance to take it; exit now, before any toolkit starts.
  Forwarded { accepted: bool },
  /// Run without the guard.
  Unguarded,
}

/// `args` are the process arguments.
pub fn acquire(args: impl IntoIterator<Item = String>) -> Instance {
  if args.into_iter().any(|arg| arg.starts_with(CALLBACK_SCHEME)) {
    Instance::Forwarded { accepted: false }
  } else {
    Instance::Unguarded
  }
}

pub fn serve(listener: Listener, _core: &CoreHandle, _reveal: impl Fn() + Send + Sync + 'static) {
  match listener.0 {}
}

/// Lets a restarted app claim the name: nothing holds it.
#[allow(dead_code, reason = "called by the app restart of the system task")]
pub(crate) async fn release() {}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn a_callback_start_never_runs() {
    let start = |args: &[&str]| acquire(args.iter().map(|arg| (*arg).to_owned()));
    assert!(matches!(start(&["gp-client.exe", "--hidden"]), Instance::Unguarded));
    let callback = start(&["gp-client.exe", "globalprotectcallback:cas-as=1"]);
    assert!(matches!(callback, Instance::Forwarded { accepted: false }));
  }
}
