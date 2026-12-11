//! Gateway latency for the picker rows: one TCP handshake to the gateway's own port (A8), 3 s at most.

use std::time::{Duration, Instant};

use crate::session::snapshot::Latency;

pub const DEFAULT_PORT: u16 = 443;
pub const TIMEOUT: Duration = Duration::from_secs(3);

/// Host and port of a gateway address: `host`, `host:port`, `[v6]`, `[v6]:port` or a bare IPv6 address.
pub fn target(address: &str) -> Option<(String, u16)> {
  let address = address.trim();
  if address.is_empty() {
    return None;
  }
  if let Some(rest) = address.strip_prefix('[') {
    let (host, after) = rest.split_once(']')?;
    let port = match after {
      "" => DEFAULT_PORT,
      _ => after.strip_prefix(':')?.parse().ok()?,
    };
    return (!host.is_empty()).then(|| (host.to_owned(), port));
  }
  match address.matches(':').count() {
    0 => Some((address.to_owned(), DEFAULT_PORT)),
    1 => {
      let (host, port) = address.split_once(':')?;
      if host.is_empty() {
        return None;
      }
      Some((host.to_owned(), port.parse().ok()?))
    }
    _ => Some((address.to_owned(), DEFAULT_PORT)),
  }
}

/// Times a TCP connect to the first resolved address; anything that fails or takes 3 s is unreachable.
pub async fn ping(address: &str) -> Latency {
  let Some((host, port)) = target(address) else {
    return Latency::Unreachable;
  };
  let attempt = async {
    let addr = tokio::net::lookup_host((host.as_str(), port)).await.ok()?.next()?;
    let start = Instant::now();
    tokio::net::TcpStream::connect(addr).await.ok()?;
    Some(start.elapsed())
  };
  match tokio::time::timeout(TIMEOUT, attempt).await {
    Ok(Some(elapsed)) => Latency::Millis(u32::try_from(elapsed.as_millis()).unwrap_or(u32::MAX)),
    _ => Latency::Unreachable,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn address_forms() {
    let cases: [(&str, Option<(&str, u16)>); 9] = [
      ("gw.example.com", Some(("gw.example.com", 443))),
      ("gw:4443", Some(("gw", 4443))),
      ("[2001:db8::1]:443", Some(("2001:db8::1", 443))),
      ("[2001:db8::1]:8443", Some(("2001:db8::1", 8443))),
      ("[2001:db8::1]", Some(("2001:db8::1", 443))),
      ("2001:db8::1", Some(("2001:db8::1", 443))),
      ("gw:notaport", None),
      (":443", None),
      ("", None),
    ];
    for (input, expected) in cases {
      assert_eq!(target(input), expected.map(|(h, p)| (h.to_owned(), p)), "{input}");
    }
  }

  #[tokio::test]
  async fn a_listening_port_answers_and_a_closed_one_is_unreachable() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    assert!(matches!(ping(&format!("127.0.0.1:{port}")).await, Latency::Millis(_)));
    drop(listener);
    assert_eq!(ping(&format!("127.0.0.1:{port}")).await, Latency::Unreachable);
  }
}
