//! A network of its own for one test, where every name lookup goes to a name server of the test.

use std::net::{Ipv4Addr, UdpSocket};
use std::process::Command;
use std::sync::{Arc, Mutex};

const INSIDE_VAR: &str = "GP_CLIENT_SSO_TEST_NETWORK";
const SETUP: &str = r#"ip link set lo up && mount --bind "$0/nsswitch.conf" /etc/nsswitch.conf &&
  mount --bind "$0/resolv.conf" /etc/resolv.conf && exec "$@""#;

/// Runs `body` for the test `name` in a process of its own that has only a loopback interface.
pub fn in_own_network(name: &str, body: impl FnOnce()) {
  if std::env::var_os(INSIDE_VAR).is_some() {
    return body();
  }
  let dir = tempfile::tempdir().unwrap();
  std::fs::write(dir.path().join("nsswitch.conf"), "hosts: files dns\n").unwrap();
  let resolver = format!("nameserver {}\n", Ipv4Addr::LOCALHOST);
  std::fs::write(dir.path().join("resolv.conf"), resolver).unwrap();
  let output = Command::new("unshare")
    .args(["-rnm", "sh", "-c", SETUP])
    .arg(dir.path())
    .arg(std::env::current_exe().unwrap())
    .args(["--exact", name, "--nocapture"])
    .env(INSIDE_VAR, "1")
    .output()
    .expect("this test needs unshare (the util-linux package)");
  let stdout = String::from_utf8_lossy(&output.stdout);
  assert!(
    output.status.success() && stdout.contains("test result: ok. 1 passed"),
    "{stdout}\n{}",
    String::from_utf8_lossy(&output.stderr)
  );
}

/// Knows no name, and keeps the ones it was asked for.
pub struct NameServer {
  asked: Arc<Mutex<Vec<String>>>,
}

impl NameServer {
  pub fn start() -> Self {
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 53)).unwrap();
    let asked: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = Arc::clone(&asked);
    std::thread::spawn(move || {
      let mut message = [0; 512];
      while let Ok((len, client)) = socket.recv_from(&mut message) {
        sink.lock().unwrap().push(question(&message[..len]));
        // The question goes back as a response with the code NXDOMAIN.
        message[2] |= 0x80;
        message[3] = 3;
        let _ = socket.send_to(&message[..len], client);
      }
    });
    Self { asked }
  }

  pub fn asked(&self) -> Vec<String> {
    self.asked.lock().unwrap().clone()
  }
}

/// The name in a DNS query: labels after the header of 12 bytes, each with its length in front.
fn question(message: &[u8]) -> String {
  let mut rest = message.get(12..).unwrap_or_default();
  let mut labels = Vec::new();
  while let Some((len, tail)) = rest.split_first().filter(|(len, _)| **len > 0) {
    let (label, next) = tail.split_at(tail.len().min(usize::from(*len)));
    labels.push(String::from_utf8_lossy(label).into_owned());
    rest = next;
  }
  labels.join(".")
}
