//! A local proxy, HTTP or SOCKS5, that takes every name to one server on this machine.

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use gp_protocol::{ProxyOptions, Secret};
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
  Http,
  Socks5,
}

/// What the proxy does with a request it could serve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Policy {
  Open,
  /// Asks for this user name and password.
  Login(&'static str, &'static str),
  /// Answers every request with this status line and header, as an HTTP proxy does.
  Answer(&'static str),
}

#[derive(Debug, Default, Clone)]
pub struct Seen {
  /// The `host:port` of every load let through.
  pub targets: Vec<String>,
  /// The logins that came: `user:password`, or the name of another kind than Basic.
  pub logins: Vec<String>,
}

pub struct Proxy {
  runtime: Option<tokio::runtime::Runtime>,
  kind: Kind,
  address: SocketAddr,
  seen: Arc<Mutex<Seen>>,
}

impl Proxy {
  pub fn start(kind: Kind, policy: Policy, server: &str) -> Self {
    Self::bind(IpAddr::V4(Ipv4Addr::LOCALHOST), kind, policy, server).unwrap()
  }

  /// `server` is the `host:port` every name leads to.
  pub fn bind(ip: IpAddr, kind: Kind, policy: Policy, server: &str) -> io::Result<Self> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
      .worker_threads(1)
      .enable_all()
      .build()?;
    let listener = runtime.block_on(TcpListener::bind((ip, 0)))?;
    let address = listener.local_addr()?;
    let seen: Arc<Mutex<Seen>> = Arc::default();
    let (server, all) = (server.to_owned(), Arc::clone(&seen));
    runtime.spawn(async move {
      while let Ok((stream, _)) = listener.accept().await {
        let (server, seen) = (server.clone(), Arc::clone(&all));
        tokio::spawn(async move {
          let _ = match kind {
            Kind::Http => http(stream, policy, &server, &seen).await,
            Kind::Socks5 => socks5(stream, policy, &server, &seen).await,
          };
        });
      }
    });
    Ok(Self {
      runtime: Some(runtime),
      kind,
      address,
      seen,
    })
  }

  pub fn seen(&self) -> Seen {
    self.seen.lock().unwrap().clone()
  }

  pub fn options(&self, login: Option<(&str, &str)>) -> ProxyOptions {
    let scheme = match self.kind {
      Kind::Http => "http",
      Kind::Socks5 => "socks5",
    };
    ProxyOptions {
      url: format!("{scheme}://{}", self.address),
      username: login.map(|(username, _)| username.to_owned()),
      password: login.map(|(_, password)| Secret::new(password)),
    }
  }
}

impl Drop for Proxy {
  fn drop(&mut self) {
    if let Some(runtime) = self.runtime.take() {
      runtime.shutdown_background();
    }
  }
}

async fn http(mut client: TcpStream, policy: Policy, server: &str, seen: &Mutex<Seen>) -> io::Result<()> {
  loop {
    let Some(head) = head(&mut client).await? else {
      return Ok(());
    };
    let mut lines = head.split("\r\n");
    let mut request = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (request.next().unwrap_or_default(), request.next().unwrap_or_default());
    let headers: Vec<&str> = lines.filter(|line| !line.is_empty()).collect();
    let login = headers.iter().find_map(|line| {
      let (name, value) = line.split_once(": ")?;
      name
        .eq_ignore_ascii_case("proxy-authorization")
        .then(|| match value.split_once(' ') {
          Some(("Basic", encoded)) => String::from_utf8(STANDARD.decode(encoded).unwrap()).unwrap(),
          other => other.map_or(value, |(kind, _)| kind).to_owned(),
        })
    });
    seen.lock().unwrap().logins.extend(login.clone());
    let refusal = match policy {
      Policy::Open => None,
      Policy::Login(username, password) if login == Some(format!("{username}:{password}")) => None,
      Policy::Login(..) => Some("407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"proxy\""),
      Policy::Answer(answer) => Some(answer),
    };
    if let Some(refusal) = refusal {
      let answer = format!("HTTP/1.1 {refusal}\r\nContent-Length: 0\r\n\r\n");
      client.write_all(answer.as_bytes()).await?;
      continue;
    }
    let mut upstream = TcpStream::connect(server).await?;
    if method == "CONNECT" {
      seen.lock().unwrap().targets.push(target.to_owned());
      client.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await?;
    } else {
      let (authority, path) = target
        .strip_prefix("http://")
        .and_then(|rest| rest.split_once('/'))
        .unwrap_or_default();
      seen.lock().unwrap().targets.push(authority.to_owned());
      let kept = headers.iter().filter(|line| {
        let name = line.split(':').next().unwrap_or_default().to_ascii_lowercase();
        !name.starts_with("proxy-") && name != "connection"
      });
      let mut forwarded = format!("{method} /{path} HTTP/1.1\r\nConnection: close\r\n");
      for line in kept {
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
      }
      forwarded.push_str("\r\n");
      upstream.write_all(forwarded.as_bytes()).await?;
    }
    copy_bidirectional(&mut client, &mut upstream).await?;
    return Ok(());
  }
}

/// The request line and headers, without the empty line that ends them.
async fn head(client: &mut TcpStream) -> io::Result<Option<String>> {
  let mut head = Vec::new();
  while !head.ends_with(b"\r\n\r\n") {
    match client.read_u8().await {
      Ok(byte) => head.push(byte),
      Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
      Err(err) => return Err(err),
    }
  }
  Ok(Some(String::from_utf8_lossy(&head[..head.len() - 4]).into_owned()))
}

/// RFC 1928 and RFC 1929, for the CONNECT command alone.
async fn socks5(mut client: TcpStream, policy: Policy, server: &str, seen: &Mutex<Seen>) -> io::Result<()> {
  const NONE: u8 = 0;
  const LOGIN: u8 = 2;
  const REFUSED: u8 = 0xff;
  assert_eq!(client.read_u8().await?, 5);
  let count = client.read_u8().await?;
  let offered = bytes(&mut client, count).await?;
  let wanted = match policy {
    Policy::Open => NONE,
    Policy::Login(..) => LOGIN,
    Policy::Answer(_) => REFUSED,
  };
  let method = if offered.contains(&wanted) { wanted } else { REFUSED };
  client.write_all(&[5, method]).await?;
  if method == REFUSED {
    return Ok(());
  }
  if let Policy::Login(username, password) = policy {
    assert_eq!(client.read_u8().await?, 1);
    let mut login = [String::new(), String::new()];
    for part in &mut login {
      let length = client.read_u8().await?;
      *part = String::from_utf8_lossy(&bytes(&mut client, length).await?).into_owned();
    }
    seen.lock().unwrap().logins.push(login.join(":"));
    let accepted = login == [username, password];
    client.write_all(&[1, u8::from(!accepted)]).await?;
    if !accepted {
      return Ok(());
    }
  }
  let mut request = [0; 4];
  client.read_exact(&mut request).await?;
  assert_eq!(request[..2], [5, 1]);
  let host = match request[3] {
    1 => IpAddr::from(<[u8; 4]>::try_from(bytes(&mut client, 4).await?).unwrap()).to_string(),
    3 => {
      let length = client.read_u8().await?;
      String::from_utf8_lossy(&bytes(&mut client, length).await?).into_owned()
    }
    4 => IpAddr::from(<[u8; 16]>::try_from(bytes(&mut client, 16).await?).unwrap()).to_string(),
    other => panic!("address type {other}"),
  };
  let port = client.read_u16().await?;
  seen.lock().unwrap().targets.push(format!("{host}:{port}"));
  let mut upstream = TcpStream::connect(server).await?;
  client.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
  copy_bidirectional(&mut client, &mut upstream).await?;
  Ok(())
}

async fn bytes(client: &mut TcpStream, count: u8) -> io::Result<Vec<u8>> {
  let mut bytes = vec![0; usize::from(count)];
  client.read_exact(&mut bytes).await?;
  Ok(bytes)
}
