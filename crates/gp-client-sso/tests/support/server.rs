//! A local HTTP and HTTPS server whose answers each test scripts, with a CA of its own.

use std::convert::Infallible;
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, DnType, IsCa, KeyPair, KeyUsagePurpose, SanType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

#[derive(Debug, Clone)]
pub struct Request {
  pub method: String,
  pub path: String,
  pub headers: Vec<(String, String)>,
  pub body: String,
}

impl Request {
  pub fn header(&self, name: &str) -> Option<&str> {
    self
      .headers
      .iter()
      .find(|(key, _)| key.eq_ignore_ascii_case(name))
      .map(|(_, value)| value.as_str())
  }

  pub fn cookie(&self, name: &str) -> Option<&str> {
    self.header("cookie")?.split(';').find_map(|pair| {
      let (key, value) = pair.trim().split_once('=')?;
      (key == name).then_some(value)
    })
  }

  pub fn route(&self) -> &str {
    self.path.split('?').next().unwrap_or_default()
  }
}

pub struct Response {
  status: u16,
  headers: Vec<(String, String)>,
  body: String,
  wait: Option<Duration>,
}

impl Response {
  pub fn html(body: impl Into<String>) -> Self {
    Self {
      status: 200,
      headers: vec![("content-type".into(), "text/html; charset=utf-8".into())],
      body: body.into(),
      wait: None,
    }
  }

  pub fn redirect(location: impl Into<String>) -> Self {
    Self {
      status: 302,
      headers: vec![("location".into(), location.into())],
      body: String::new(),
      wait: None,
    }
  }

  pub fn not_found() -> Self {
    Self {
      status: 404,
      headers: Vec::new(),
      body: String::new(),
      wait: None,
    }
  }

  /// No answer at all: the request stays open until the server stops.
  pub fn held() -> Self {
    Self::not_found().after(Duration::MAX)
  }

  pub const fn status(mut self, status: u16) -> Self {
    self.status = status;
    self
  }

  pub fn after(mut self, delay: Duration) -> Self {
    self.wait = Some(delay);
    self
  }

  pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
    self.headers.push((name.into(), value.into()));
    self
  }
}

type Handler = Arc<dyn Fn(&Request) -> Response + Send + Sync>;

pub struct Server {
  runtime: Option<tokio::runtime::Runtime>,
  base: String,
  requests: Arc<Mutex<Vec<Request>>>,
  failing_handshakes: Arc<AtomicBool>,
}

impl Server {
  pub fn http(ip: Ipv4Addr, handler: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
    Self::start(ip, None, Arc::new(handler))
  }

  pub fn https(
    ip: Ipv4Addr,
    tls: Arc<ServerConfig>,
    handler: impl Fn(&Request) -> Response + Send + Sync + 'static,
  ) -> Self {
    Self::start(ip, Some(TlsAcceptor::from(tls)), Arc::new(handler))
  }

  /// While `fail` holds, new connections get plain text instead of a TLS handshake, which fails it.
  pub fn fail_handshakes(&self, fail: bool) {
    self.failing_handshakes.store(fail, Ordering::SeqCst);
  }

  pub fn url(&self, path: &str) -> String {
    format!("{}{path}", self.base)
  }

  pub fn origin(&self) -> String {
    self.base.clone()
  }

  /// `host:port`, as `Failure.server` names it.
  pub fn authority(&self) -> String {
    self.base.split_once("://").unwrap().1.to_owned()
  }

  pub fn requests(&self) -> Vec<Request> {
    self.requests.lock().unwrap().clone()
  }

  /// Whether a request for `route` arrived, answered or not.
  pub fn served(&self, route: &str) -> bool {
    self.requests().iter().any(|request| request.route() == route)
  }

  fn start(ip: Ipv4Addr, tls: Option<TlsAcceptor>, handler: Handler) -> Self {
    let runtime = tokio::runtime::Builder::new_multi_thread()
      .worker_threads(1)
      .enable_all()
      .build()
      .unwrap();
    let listener = runtime.block_on(tokio::net::TcpListener::bind((ip, 0))).unwrap();
    let port = listener.local_addr().unwrap().port();
    let scheme = if tls.is_some() { "https" } else { "http" };
    let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
    let failing_handshakes: Arc<AtomicBool> = Arc::default();
    runtime.spawn(accept(
      listener,
      tls,
      handler,
      Arc::clone(&requests),
      Arc::clone(&failing_handshakes),
    ));
    Self {
      runtime: Some(runtime),
      base: format!("{scheme}://{ip}:{port}"),
      requests,
      failing_handshakes,
    }
  }
}

impl Drop for Server {
  fn drop(&mut self) {
    if let Some(runtime) = self.runtime.take() {
      runtime.shutdown_background();
    }
  }
}

async fn accept(
  listener: tokio::net::TcpListener,
  tls: Option<TlsAcceptor>,
  handler: Handler,
  requests: Arc<Mutex<Vec<Request>>>,
  failing_handshakes: Arc<AtomicBool>,
) {
  while let Ok((stream, _)) = listener.accept().await {
    if failing_handshakes.load(Ordering::SeqCst) {
      tokio::spawn(fail_handshake(stream));
      continue;
    }
    let (tls, handler, requests) = (tls.clone(), Arc::clone(&handler), Arc::clone(&requests));
    tokio::spawn(async move {
      let service = service_fn(move |request: hyper::Request<Incoming>| {
        let (handler, requests) = (Arc::clone(&handler), Arc::clone(&requests));
        async move { Ok::<_, Infallible>(respond(&handler, &requests, request).await) }
      });
      match tls {
        Some(acceptor) => {
          if let Ok(stream) = acceptor.accept(stream).await {
            let _ = http1::Builder::new()
              .serve_connection(TokioIo::new(stream), service)
              .await;
          }
        }
        None => {
          let _ = http1::Builder::new()
            .serve_connection(TokioIo::new(stream), service)
            .await;
        }
      }
    });
  }
}

/// Answers a TLS client hello with plain text.
async fn fail_handshake(mut stream: tokio::net::TcpStream) {
  let mut hello = [0; 16 * 1024];
  let _ = stream.read(&mut hello).await;
  let _ = stream
    .write_all(b"HTTP/1.1 400 Bad Request\r\nconnection: close\r\n\r\n")
    .await;
  let _ = stream.shutdown().await;
}

async fn respond(
  handler: &Handler,
  requests: &Mutex<Vec<Request>>,
  request: hyper::Request<Incoming>,
) -> hyper::Response<Full<Cursor<Vec<u8>>>> {
  let (parts, body) = request.into_parts();
  let body = body.collect().await.map(|body| body.to_bytes()).unwrap_or_default();
  let request = Request {
    method: parts.method.to_string(),
    path: parts.uri.path_and_query().map(ToString::to_string).unwrap_or_default(),
    headers: parts
      .headers
      .iter()
      .map(|(name, value)| (name.as_str().to_owned(), value.to_str().unwrap_or_default().to_owned()))
      .collect(),
    body: String::from_utf8_lossy(&body).into_owned(),
  };
  requests.lock().unwrap().push(request.clone());
  let response = handler(&request);
  if let Some(wait) = response.wait {
    tokio::time::sleep(wait).await;
  }
  let mut builder = hyper::Response::builder().status(response.status);
  for (name, value) in &response.headers {
    builder = builder.header(name, value);
  }
  builder
    .body(Full::new(Cursor::new(response.body.into_bytes())))
    .unwrap()
}

/// A test CA and server certificates it signs for 127.0.0.1, 127.0.0.2 and localhost.
pub struct Pki {
  ca: CertifiedIssuer<'static, KeyPair>,
}

impl Pki {
  pub fn new() -> Self {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params
      .distinguished_name
      .push(DnType::CommonName, "GP Client helper test CA");
    params.key_usages = vec![
      KeyUsagePurpose::KeyCertSign,
      KeyUsagePurpose::CrlSign,
      KeyUsagePurpose::DigitalSignature,
    ];
    Self {
      ca: CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap(),
    }
  }

  pub fn write_ca(&self, dir: &Path) -> PathBuf {
    let path = dir.join("test-ca.pem");
    std::fs::write(&path, self.ca.pem()).unwrap();
    path
  }

  pub fn server(&self, expired: bool) -> Arc<ServerConfig> {
    let key = KeyPair::generate().unwrap();
    let mut params = CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
    params
      .subject_alt_names
      .extend([Ipv4Addr::new(127, 0, 0, 1), Ipv4Addr::new(127, 0, 0, 2)].map(|ip| SanType::IpAddress(IpAddr::V4(ip))));
    params.distinguished_name.push(DnType::CommonName, "localhost");
    if expired {
      params.not_before = rcgen::date_time_ymd(2020, 1, 1);
      params.not_after = rcgen::date_time_ymd(2021, 1, 1);
    }
    let leaf = params.signed_by(&key, &self.ca).unwrap();
    let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
      .with_safe_default_protocol_versions()
      .unwrap()
      .with_no_client_auth()
      .with_single_cert(
        vec![leaf.der().clone(), self.ca.der().clone()],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
      )
      .unwrap();
    Arc::new(config)
  }
}
