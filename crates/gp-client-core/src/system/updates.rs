//! Release lookups (design 1.16): one client with the G4 timeouts and a per-process cache that the
//! banner, the launch notification and About share.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(windows)]
use anyhow::Context as _;
use serde::Deserialize;

use super::script::SUMS;
use super::{APP_VERSION, FIRST_BACKEND, Release, UpdateCheckError, channel, install};

const GITHUB: &str = "https://github.com";
/// The GitHub API root, without a trailing slash.
pub(crate) const GITHUB_API: &str = "https://api.github.com";
/// The releases a lookup reads per page, newest first. GitHub lists about 44 KB per release,
/// uncompressed, so a page has to fit the 10 s budget on a slow link.
const PER_PAGE: usize = 10;
/// The pages a lookup reads at most while none lists a release this app can use, such as when newer
/// releases of another major or release candidates fill the first page.
const MAX_PAGES: usize = 5;
/// How long the download of an asset may stand still.
#[cfg(windows)]
const ASSET_PAUSE: Duration = Duration::from_secs(30);

/// A repository this app installs releases from; every URL of it derives from its slug.
pub(crate) struct Repo {
  pub(super) slug: &'static str,
  /// Whether this app can use a release of it.
  usable: fn(&semver::Version) -> bool,
  /// The assets of a version that an update or install downloads beside `SHA256SUMS`.
  assets: fn(&str) -> Vec<String>,
  /// Every version in use is this one or newer, so a release of it is no update.
  oldest: &'static str,
}

pub(crate) const APP: Repo = Repo {
  slug: "techneut92/gp-client",
  usable: any_release,
  assets: app_assets,
  oldest: APP_VERSION,
};

pub(crate) const BACKEND: Repo = Repo {
  slug: "techneut92/GlobalProtect-Service",
  usable: speaks_protocol_6,
  assets: install::assets,
  oldest: FIRST_BACKEND,
};

fn any_release(_: &semver::Version) -> bool {
  true
}

#[cfg(unix)]
fn app_assets(_: &str) -> Vec<String> {
  vec![channel::bundle()]
}

#[cfg(windows)]
fn app_assets(version: &str) -> Vec<String> {
  vec![channel::installer(version)]
}

/// 1.x from [`FIRST_BACKEND`] on: a backend that stops serving protocol 6 is a new major (design 1.16).
fn speaks_protocol_6(version: &semver::Version) -> bool {
  version.major == 1
    && parse_version(FIRST_BACKEND).is_some_and(|first| version.cmp_precedence(&first) != Ordering::Less)
}

impl Repo {
  /// The releases page; `/latest`, `/tag/<tag>` and `/download/<tag>` hang off it.
  pub(crate) fn releases(&self) -> String {
    format!("{GITHUB}/{}/releases", self.slug)
  }

  /// Where the assets of `version` are downloaded from.
  pub(crate) fn download(&self, version: &str) -> String {
    format!("{}/download/v{version}", self.releases())
  }

  /// Whether `release` lists `SHA256SUMS` and every asset of `version` this app downloads.
  fn complete(&self, version: &semver::Version, release: &Listed) -> bool {
    let listed = |name: &str| release.assets.iter().any(|asset| asset.name == name);
    listed(SUMS) && (self.assets)(&version.to_string()).iter().all(|name| listed(name))
  }
}

/// Where and how releases are looked up.
pub(crate) struct Lookup {
  /// The GitHub API root, without a trailing slash; `None` for no release server, when every lookup is
  /// unreachable without opening a connection.
  pub api: Option<String>,
  pub connect_timeout: Duration,
  /// The budget of one lookup, every page it reads included.
  pub timeout: Duration,
  /// How long an answer is reused.
  pub ttl: Duration,
  /// The public API: through the system proxy and HTTPS only, redirects included. Off for a local
  /// test server, which serves plain HTTP and no proxy reaches.
  pub public: bool,
  /// While no release has the assets of this app there is no update, which is no failure then. So it is on Windows,
  /// for which the first releases have none.
  pub may_find_none: bool,
}

impl Lookup {
  /// The G4 timeouts against the API at `api`, public when it is HTTPS.
  pub(crate) fn at(api: &str) -> Self {
    Self {
      api: Some(api.to_owned()),
      connect_timeout: Duration::from_secs(5),
      timeout: Duration::from_secs(10),
      ttl: Duration::from_secs(15 * 60),
      public: api.starts_with("https://"),
      may_find_none: false,
    }
  }

  /// No release server: every lookup answers [`UpdateCheckError::Unreachable`] at once.
  pub(crate) fn nowhere() -> Self {
    Self {
      api: None,
      public: false,
      ..Self::at("")
    }
  }
}

pub(crate) struct Updates {
  lookup: Lookup,
  /// `None` without a release server or when the client could not be built; every lookup is then
  /// unreachable.
  client: Option<reqwest::Client>,
  /// Successful answers only, so a failed check is retried at the next one.
  cache: Mutex<HashMap<&'static str, (Instant, Release)>>,
}

#[derive(Deserialize)]
struct Listed {
  tag_name: String,
  #[serde(default)]
  draft: bool,
  #[serde(default)]
  prerelease: bool,
  #[serde(default)]
  assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
  name: String,
}

impl Updates {
  pub(crate) fn new(lookup: Lookup) -> Self {
    let client = lookup.api.as_ref().and_then(|_| client(&lookup));
    Self {
      lookup,
      client,
      cache: Mutex::new(HashMap::new()),
    }
  }

  /// The file `name` of release `version` of `repo`, which has at most `most` bytes. It takes as long as it needs,
  /// while something comes in.
  #[cfg(windows)]
  pub(crate) async fn asset(&self, repo: &Repo, version: &str, name: &str, most: usize) -> anyhow::Result<Vec<u8>> {
    let api = self.lookup.api.as_deref().context("no release server")?;
    let builder = reqwest::Client::builder()
      .connect_timeout(self.lookup.connect_timeout)
      .read_timeout(ASSET_PAUSE)
      .user_agent(format!("gp-client/{APP_VERSION}"));
    let (client, base) = if self.lookup.public {
      (builder.https_only(true), repo.download(version))
    } else {
      let base = format!("{api}/{}/releases/download/v{version}", repo.slug);
      (builder.no_proxy(), base)
    };
    let mut response = client
      .build()?
      .get(format!("{base}/{name}"))
      .send()
      .await?
      .error_for_status()?;
    let mut body = Vec::new();
    while let Some(part) = response.chunk().await? {
      anyhow::ensure!(body.len() + part.len() <= most, "{name} is larger than {most} bytes");
      body.extend_from_slice(&part);
    }
    Ok(body)
  }

  /// The newest release of `repo` this app can use, from the cache unless `force` or the answer is
  /// older than the TTL at `now`.
  pub(crate) async fn latest(&self, repo: &Repo, force: bool, now: Instant) -> Result<Release, UpdateCheckError> {
    if !force && let Some(release) = self.cached(repo, now) {
      return Ok(release);
    }
    let answer = match self.fetch(repo).await {
      Err(UpdateCheckError::NotFound) if self.lookup.may_find_none => Ok(Release {
        version: repo.oldest.to_owned(),
        url: repo.releases(),
      }),
      answer => answer,
    };
    if let Ok(release) = &answer {
      self.cache().insert(repo.slug, (now, release.clone()));
    }
    answer
  }

  fn cached(&self, repo: &Repo, now: Instant) -> Option<Release> {
    let cache = self.cache();
    let (at, release) = cache.get(repo.slug)?;
    (now.saturating_duration_since(*at) < self.lookup.ttl).then(|| release.clone())
  }

  fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, (Instant, Release)>> {
    self.cache.lock().unwrap_or_else(PoisonError::into_inner)
  }

  /// Lists the releases rather than asking for the latest one, which may be a release this app
  /// cannot use while a usable one exists. Drafts and pre-releases, by flag or by version, are skipped,
  /// and so is a release that does not list `SHA256SUMS` and the assets this app downloads yet: a
  /// release is published before its last asset is uploaded. The newest usable release of the first
  /// page that has one is the answer; up to [`MAX_PAGES`] pages are read within the timeout.
  async fn fetch(&self, repo: &Repo) -> Result<Release, UpdateCheckError> {
    let (Some(client), Some(api)) = (&self.client, &self.lookup.api) else {
      return Err(UpdateCheckError::Unreachable);
    };
    let deadline = Instant::now() + self.lookup.timeout;
    for page in 1..=MAX_PAGES {
      let left = deadline.saturating_duration_since(Instant::now());
      if left.is_zero() {
        tracing::info!("release lookup for {} ran out of time at page {page}", repo.slug);
        return Err(UpdateCheckError::Unreachable);
      }
      let listed = page_of(client, api, repo, page, left).await?;
      let last = listed.len() < PER_PAGE;
      if let Some(release) = newest_usable(repo, listed) {
        return Ok(release);
      }
      if last {
        break;
      }
    }
    Err(UpdateCheckError::NotFound)
  }
}

/// The client of `lookup`; `None` when it could not be built, which makes every lookup unreachable.
fn client(lookup: &Lookup) -> Option<reqwest::Client> {
  let builder = reqwest::Client::builder()
    .connect_timeout(lookup.connect_timeout)
    .timeout(lookup.timeout)
    .user_agent(format!("gp-client/{APP_VERSION}"));
  let builder = if lookup.public {
    builder.https_only(true)
  } else {
    builder.no_proxy()
  };
  builder
    .build()
    .inspect_err(|e| tracing::warn!("no HTTP client for release lookups: {e}"))
    .ok()
}

/// Page `page` of the releases of `repo` at the API root `api`.
async fn page_of(
  client: &reqwest::Client,
  api: &str,
  repo: &Repo,
  page: usize,
  timeout: Duration,
) -> Result<Vec<Listed>, UpdateCheckError> {
  let url = format!("{api}/repos/{}/releases?per_page={PER_PAGE}&page={page}", repo.slug);
  let response = client
    .get(&url)
    .header(reqwest::header::ACCEPT, "application/vnd.github+json")
    .timeout(timeout)
    .send()
    .await
    .map_err(|e| {
      tracing::info!("release lookup for {} failed: {e}", repo.slug);
      UpdateCheckError::Unreachable
    })?;
  let status = response.status();
  if status == reqwest::StatusCode::NOT_FOUND {
    return Err(UpdateCheckError::NotFound);
  }
  if !status.is_success() {
    tracing::info!("release lookup for {} answered {status}", repo.slug);
    return Err(UpdateCheckError::Server);
  }
  let body = response.bytes().await.map_err(|e| {
    tracing::info!("release lookup for {} failed: {e}", repo.slug);
    UpdateCheckError::Unreachable
  })?;
  serde_json::from_slice(&body).map_err(|_| UpdateCheckError::BadResponse)
}

fn newest_usable(repo: &Repo, listed: Vec<Listed>) -> Option<Release> {
  listed
    .into_iter()
    .filter(|release| !release.draft && !release.prerelease)
    .filter_map(|release| Some((parse_version(&release.tag_name)?, release)))
    .filter(|(version, release)| version.pre.is_empty() && (repo.usable)(version) && repo.complete(version, release))
    .max_by(|(a, _), (b, _)| a.cmp_precedence(b))
    .map(|(version, release)| Release {
      version: version.to_string(),
      url: format!("{}/tag/{}", repo.releases(), release.tag_name.trim()),
    })
}

/// SemVer with an optional leading `v`.
pub(crate) fn parse_version(text: &str) -> Option<semver::Version> {
  let text = text.trim();
  semver::Version::parse(text.strip_prefix('v').unwrap_or(text)).ok()
}

/// SemVer precedence, so `1.7.0-rc.1 < 1.7.0` and build metadata does not count; `None` when either
/// is no SemVer.
pub fn version_cmp(a: &str, b: &str) -> Option<Ordering> {
  Some(parse_version(a)?.cmp_precedence(&parse_version(b)?))
}

/// Whether an app that runs as `running` is offered `release`: a release candidate also gets the release it became.
pub(crate) fn replaces(release: &str, running: &str) -> bool {
  version_cmp(release, running) == Some(Ordering::Greater)
}

/// A release server on loopback for tests (design 7.2).
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod stub {
  use std::sync::Arc;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use std::time::Duration;

  use serde_json::{Value, json};
  use tokio::io::{AsyncReadExt, AsyncWriteExt};
  use tokio::net::TcpListener;

  use super::{Repo, SUMS};

  pub enum Reply {
    Json(u16, String),
    /// A 200 with `body`, sent at `rate` bytes per second. What a busy machine sends late does not delay the rest.
    Slow {
      body: String,
      rate: usize,
    },
    /// A 200 with a file.
    Bytes(Vec<u8>),
    /// Takes the request and never answers.
    Hang,
  }

  /// A listed release of `tag` with `assets`, as GitHub lists it.
  pub(crate) fn release(tag: &str, assets: &[String]) -> Value {
    let assets: Vec<Value> = assets.iter().map(|name| json!({ "name": name })).collect();
    json!({ "tag_name": tag, "name": tag, "assets": assets })
  }

  /// The release of `tag` with `SHA256SUMS` and every asset of it that `repo` downloads.
  pub(crate) fn complete(repo: &Repo, tag: &str) -> Value {
    let mut assets = (repo.assets)(tag.trim_start_matches('v'));
    assets.push(SUMS.to_owned());
    release(tag, &assets)
  }

  /// A page with the complete release of every tag.
  pub(crate) fn listing(repo: &Repo, tags: &[&str]) -> String {
    Value::Array(tags.iter().map(|tag| complete(repo, tag)).collect()).to_string()
  }

  /// The number in query parameter `name` of a request path.
  #[cfg(test)]
  pub(crate) fn param(path: &str, name: &str) -> Option<usize> {
    let (_, query) = path.split_once('?')?;
    query
      .split('&')
      .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('=')?.parse().ok())
  }

  /// Whether a request path asks for the releases of `repo`.
  pub(crate) fn asks_for(repo: &Repo, path: &str) -> bool {
    path.starts_with(&format!("/repos/{}/releases", repo.slug))
  }

  /// A release server on a loopback port; it stops when dropped.
  pub struct Server {
    port: u16,
    hits: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
  }

  impl Server {
    pub fn url(&self) -> String {
      format!("http://127.0.0.1:{}", self.port)
    }

    /// Requests seen so far.
    pub fn hits(&self) -> usize {
      self.hits.load(Ordering::SeqCst)
    }
  }

  impl Drop for Server {
    fn drop(&mut self) {
      self.task.abort();
    }
  }

  fn head(status: u16, length: usize) -> String {
    format!(
      "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
    )
  }

  /// Answers each request by its path with `reply`; on the current tokio runtime.
  pub async fn serve(reply: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let reply = Arc::new(reply);
    let counter = Arc::clone(&hits);
    let task = tokio::spawn(async move {
      let mut held = Vec::new();
      while let Ok((mut stream, _)) = listener.accept().await {
        let mut request = Vec::new();
        let mut buf = [0; 1024];
        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
          match stream.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => request.extend_from_slice(&buf[..n]),
          }
        }
        counter.fetch_add(1, Ordering::SeqCst);
        let request = String::from_utf8_lossy(&request);
        let path = request.split_whitespace().nth(1).unwrap_or("").to_owned();
        match reply(&path) {
          Reply::Hang => held.push(stream),
          Reply::Json(status, body) => {
            let _ = stream
              .write_all(format!("{}{body}", head(status, body.len())).as_bytes())
              .await;
            let _ = stream.shutdown().await;
          }
          Reply::Bytes(body) => {
            let _ = stream.write_all(head(200, body.len()).as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
          }
          Reply::Slow { body, rate } => {
            tokio::spawn(async move {
              let _ = stream.write_all(head(200, body.len()).as_bytes()).await;
              let begun = tokio::time::Instant::now();
              let mut sent = 0;
              for chunk in body.as_bytes().chunks(8 * 1024) {
                sent += chunk.len();
                tokio::time::sleep_until(begun + Duration::from_secs_f64(sent as f64 / rate as f64)).await;
                if stream.write_all(chunk).await.is_err() {
                  return;
                }
              }
              let _ = stream.shutdown().await;
            });
          }
        }
      }
    });
    Server { port, hits, task }
  }
}

#[cfg(test)]
mod tests {
  use std::sync::{Arc, Mutex};

  use super::stub::{self, Reply, serve};
  use super::*;

  #[test]
  fn versions_compare_by_semver_precedence() {
    let cases = [
      ("1.7.0-rc.1", "1.7.0", Some(Ordering::Less)),
      ("1.7.0", "1.7.0-rc.1", Some(Ordering::Greater)),
      ("1.7.0-rc.1", "1.7.0-rc.2", Some(Ordering::Less)),
      ("1.7.0-rc.10", "1.7.0-rc.2", Some(Ordering::Greater)),
      ("1.10.0", "1.9.9", Some(Ordering::Greater)),
      ("v2.0.0", "2.0.0", Some(Ordering::Equal)),
      ("2.0.0+abc", "2.0.0", Some(Ordering::Equal)),
      ("1.7", "1.7.0", None),
      ("garbage", "1.7.0", None),
    ];
    for (a, b, expected) in cases {
      assert_eq!(version_cmp(a, b), expected, "{a} vs {b}");
    }
  }

  #[test]
  fn every_url_of_a_repository_derives_from_its_slug() {
    assert_eq!(APP.releases(), "https://github.com/techneut92/gp-client/releases");
    assert_eq!(
      BACKEND.download("1.7.2"),
      "https://github.com/techneut92/GlobalProtect-Service/releases/download/v1.7.2"
    );
  }

  #[test]
  fn the_backend_offers_1_x_from_the_first_backend_on() {
    for (version, usable) in [
      ("1.7.0", true),
      ("1.9.3", true),
      ("1.9.0-rc.1", true),
      ("1.7.0-rc.1", false),
      ("1.6.9", false),
      ("2.0.0", false),
      ("0.9.0", false),
    ] {
      let parsed = parse_version(version).unwrap();
      assert_eq!((BACKEND.usable)(&parsed), usable, "{version}");
      assert!((APP.usable)(&parsed), "{version}");
    }
  }

  fn lookup(api: String, timeout: Duration) -> Lookup {
    Lookup {
      connect_timeout: timeout,
      timeout,
      ..Lookup::at(&api)
    }
  }

  #[test]
  fn only_an_https_api_is_the_public_one() {
    let github = Lookup::at(GITHUB_API);
    assert!(github.public);
    assert_eq!(
      (github.connect_timeout, github.timeout, github.ttl),
      (
        Duration::from_secs(5),
        Duration::from_secs(10),
        Duration::from_secs(900)
      )
    );
    assert!(!Lookup::at("http://127.0.0.1:8080").public);
  }

  /// A lookup without a release server builds no client, so it opens no connection anywhere.
  #[tokio::test]
  async fn a_lookup_without_a_server_is_unreachable_at_once() {
    let nowhere = Lookup::nowhere();
    assert_eq!((nowhere.api.as_deref(), nowhere.public), (None, false));
    let updates = Updates::new(nowhere);
    assert!(updates.client.is_none());
    for repo in [&APP, &BACKEND] {
      for force in [false, true] {
        assert_eq!(
          updates.latest(repo, force, Instant::now()).await,
          Err(UpdateCheckError::Unreachable)
        );
      }
    }
  }

  fn no_assets(_: &str) -> Vec<String> {
    Vec::new()
  }

  /// A repository whose releases need `SHA256SUMS` only.
  fn repo(slug: &'static str) -> Repo {
    Repo {
      slug,
      usable: any_release,
      assets: no_assets,
      oldest: "0.0.0",
    }
  }

  fn list(tags: &[&str]) -> String {
    stub::listing(&repo("o/any"), tags)
  }

  #[tokio::test]
  async fn answers_map_to_releases_and_typed_errors() {
    let paths = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&paths);
    let server = serve(move |path| {
      seen.lock().unwrap().push(path.to_owned());
      let slug = path.trim_start_matches("/repos/").split("/releases").next().unwrap();
      match slug {
        "o/ok" => Reply::Json(200, list(&["v1.7.10", "v1.7.2"])),
        "o/bare" => Reply::Json(200, list(&["2.0.0-rc.1", "2.0.0"])),
        "o/flagged" => {
          let mut pre = stub::complete(&repo("o/any"), "v3.0.0");
          pre["prerelease"] = true.into();
          let mut draft = stub::complete(&repo("o/any"), "v2.9.0");
          draft["draft"] = true.into();
          let page = [pre, draft, stub::complete(&repo("o/any"), "v2.1.0")];
          Reply::Json(200, serde_json::Value::from(page.to_vec()).to_string())
        }
        "o/missing" => Reply::Json(404, r#"{"message":"Not Found"}"#.into()),
        "o/limited" => Reply::Json(403, r#"{"message":"API rate limit exceeded"}"#.into()),
        "o/broken" => Reply::Json(500, String::new()),
        "o/garbage" => Reply::Json(200, "<html>".into()),
        "o/object" => Reply::Json(200, r#"{"tag_name":"v1.7.2"}"#.into()),
        "o/badtag" => Reply::Json(200, list(&["nightly"])),
        _ => Reply::Json(200, "[]".into()),
      }
    })
    .await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    let now = Instant::now();
    assert_eq!(
      updates.latest(&repo("o/ok"), false, now).await,
      Ok(Release {
        version: "1.7.10".into(),
        url: "https://github.com/o/ok/releases/tag/v1.7.10".into(),
      })
    );
    assert_eq!(
      updates.latest(&repo("o/bare"), false, now).await.unwrap().version,
      "2.0.0",
      "a pre-release tag is no release, flagged or not"
    );
    assert_eq!(
      updates.latest(&repo("o/flagged"), false, now).await.unwrap().version,
      "2.1.0",
      "drafts and pre-releases are skipped"
    );
    for (slug, error) in [
      ("o/missing", UpdateCheckError::NotFound),
      ("o/limited", UpdateCheckError::Server),
      ("o/broken", UpdateCheckError::Server),
      ("o/garbage", UpdateCheckError::BadResponse),
      ("o/object", UpdateCheckError::BadResponse),
      ("o/badtag", UpdateCheckError::NotFound),
      ("o/empty", UpdateCheckError::NotFound),
    ] {
      assert_eq!(updates.latest(&repo(slug), false, now).await, Err(error), "{slug}");
    }
    assert_eq!(paths.lock().unwrap()[0], "/repos/o/ok/releases?per_page=10&page=1");
  }

  /// What an app that runs as `running` is offered when GitHub lists `tags`. None of them is flagged as a
  /// pre-release, so that only the tag can say it.
  async fn offered(running: &str, tags: &[&str]) -> Option<String> {
    let page = stub::listing(&APP, tags);
    let server = serve(move |_| Reply::Json(200, page.clone())).await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    let release = updates.latest(&APP, false, Instant::now()).await.ok()?;
    replaces(&release.version, running).then_some(release.version)
  }

  #[tokio::test]
  async fn a_release_candidate_gets_its_release_and_nobody_gets_a_release_candidate() {
    for (running, tags, expected) in [
      ("2.2.0-rc.1", &["v2.2.0-rc.2", "v2.2.0-rc.1", "v2.1.0"][..], None),
      ("2.2.0-rc.1", &["v2.3.0-rc.1", "v2.2.0-rc.1"], None),
      (
        "2.2.0-rc.1",
        &["v2.2.0", "v2.2.0-rc.2", "v2.2.0-rc.1", "v2.1.0"],
        Some("2.2.0"),
      ),
      ("2.2.0-rc.10", &["v2.2.0", "v2.2.0-rc.10"], Some("2.2.0")),
      ("2.2.0-rc.1", &["v2.2.1", "v2.2.0"], Some("2.2.1")),
      ("2.2.0", &["v2.3.0-rc.1", "v2.2.0", "v2.2.0-rc.1"], None),
      ("2.1.0", &["v2.2.0-rc.1", "v2.1.0"], None),
    ] {
      assert_eq!(
        offered(running, tags).await.as_deref(),
        expected,
        "{running} with {tags:?}"
      );
    }
  }

  /// A newest release outside 1.x, or an older line released last, does not hide the newest usable
  /// backend.
  #[tokio::test]
  async fn the_backend_lookup_finds_the_newest_usable_release() {
    let page = stub::listing(
      &BACKEND,
      &["v2.0.0", "v1.6.10", "v1.9.3", "v1.10.0-rc.1", "v1.9.4-rc.1", "v1.7.0"],
    );
    let server = serve(move |_| Reply::Json(200, page.clone())).await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    assert_eq!(
      updates.latest(&BACKEND, false, Instant::now()).await,
      Ok(Release {
        version: "1.9.3".into(),
        url: "https://github.com/techneut92/GlobalProtect-Service/releases/tag/v1.9.3".into(),
      })
    );

    let page = stub::listing(&BACKEND, &["v2.0.0", "v1.6.0"]);
    let unusable = serve(move |_| Reply::Json(200, page.clone())).await;
    let updates = Updates::new(lookup(unusable.url(), Duration::from_secs(10)));
    assert_eq!(
      updates.latest(&BACKEND, false, Instant::now()).await,
      Err(UpdateCheckError::NotFound)
    );
  }

  /// Newer releases this app cannot use, a new major and release candidates, fill the first page; the
  /// lookup reads on to the newest usable release, and gives up after [`MAX_PAGES`] or a page that is
  /// not full.
  #[tokio::test]
  async fn the_lookup_reads_on_while_a_page_holds_no_usable_release() {
    let unusable: Vec<String> = (0..PER_PAGE)
      .map(|n| match n % 3 {
        0 => format!("v2.0.{n}"),
        1 => format!("v1.8.0-rc.{n}"),
        _ => format!("v2.1.0-rc.{n}"),
      })
      .collect();
    let first = stub::listing(&BACKEND, &unusable.iter().map(String::as_str).collect::<Vec<_>>());
    let full = first.clone();
    let server = serve(move |path| match stub::param(path, "page") {
      Some(1) => Reply::Json(200, first.clone()),
      Some(2) => Reply::Json(200, stub::listing(&BACKEND, &["v1.9.4", "v1.9.3", "v1.6.0"])),
      _ => Reply::Json(500, String::new()),
    })
    .await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    assert_eq!(
      updates.latest(&BACKEND, false, Instant::now()).await,
      Ok(Release {
        version: "1.9.4".into(),
        url: "https://github.com/techneut92/GlobalProtect-Service/releases/tag/v1.9.4".into(),
      })
    );
    assert_eq!(server.hits(), 2);

    let endless = serve(move |_| Reply::Json(200, full.clone())).await;
    let updates = Updates::new(lookup(endless.url(), Duration::from_secs(10)));
    assert_eq!(
      updates.latest(&BACKEND, false, Instant::now()).await,
      Err(UpdateCheckError::NotFound)
    );
    assert_eq!(endless.hits(), MAX_PAGES, "bounded");
  }

  /// Every page of a lookup shares its one timeout.
  #[tokio::test]
  async fn the_pages_share_the_timeout() {
    let unusable: Vec<String> = (0..PER_PAGE).map(|n| format!("v2.0.{n}")).collect();
    let page = stub::listing(&BACKEND, &unusable.iter().map(String::as_str).collect::<Vec<_>>());
    // Two pages arrive in 2.5 s, and the third would after it.
    let timeout = Duration::from_secs(3);
    let server = serve(move |_| Reply::Slow {
      body: page.clone(),
      rate: page.len() * 4 / 5,
    })
    .await;
    let updates = Updates::new(lookup(server.url(), timeout));
    let begun = Instant::now();
    assert_eq!(
      updates.latest(&BACKEND, false, Instant::now()).await,
      Err(UpdateCheckError::Unreachable)
    );
    let took = begun.elapsed();
    assert!(took < timeout * 2, "{took:?}");
    assert!(server.hits() >= 2, "the first page arrives well within the timeout");
  }

  /// A release is published before its last asset is uploaded; until it lists `SHA256SUMS` and what
  /// this machine downloads, the previous release stays the answer.
  #[tokio::test]
  async fn a_release_counts_once_its_assets_are_uploaded() {
    let without = |repo: &Repo, tag: &str, missing: usize| {
      let mut assets = (repo.assets)(tag.trim_start_matches('v'));
      assets.push(SUMS.to_owned());
      assets.remove(missing);
      stub::release(tag, &assets)
    };
    let mut backend: Vec<_> = (0..=(BACKEND.assets)("1.7.2").len())
      .map(|missing| without(&BACKEND, &format!("v1.7.{}", missing + 3), missing))
      .collect();
    assert!(backend.len() >= 2, "a package and the sums");
    backend.push(stub::complete(&BACKEND, "v1.7.2"));
    let backend = serde_json::Value::from(backend).to_string();
    let other_arch = if std::env::consts::ARCH == "aarch64" {
      "x86_64"
    } else {
      "aarch64"
    };
    let app = serde_json::Value::from(vec![
      stub::release(
        "v2.2.0",
        &[format!("{}-{other_arch}.flatpak", crate::APP_ID), SUMS.to_owned()],
      ),
      without(&APP, "v2.1.0", (APP.assets)("2.1.0").len()),
      stub::complete(&APP, "v2.0.1"),
    ])
    .to_string();
    let server = serve(move |path| {
      Reply::Json(
        200,
        if path.contains(BACKEND.slug) {
          backend.clone()
        } else {
          app.clone()
        },
      )
    })
    .await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    let now = Instant::now();
    assert_eq!(updates.latest(&BACKEND, false, now).await.unwrap().version, "1.7.2");
    assert_eq!(updates.latest(&APP, false, now).await.unwrap().version, "2.0.1");
  }

  #[tokio::test]
  async fn a_dead_or_silent_server_is_unreachable_within_the_timeout() {
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let updates = Updates::new(lookup(format!("http://127.0.0.1:{port}"), Duration::from_secs(5)));
    assert_eq!(
      updates.latest(&APP, false, Instant::now()).await,
      Err(UpdateCheckError::Unreachable)
    );

    let silent = serve(|_| Reply::Hang).await;
    let timeout = Duration::from_millis(500);
    let updates = Updates::new(lookup(silent.url(), timeout));
    let begun = Instant::now();
    assert_eq!(
      updates.latest(&APP, false, Instant::now()).await,
      Err(UpdateCheckError::Unreachable)
    );
    let took = begun.elapsed();
    assert!(took >= timeout && took < timeout * 10, "{took:?}");
  }

  /// A full page of releases as large as GitHub lists them, about 44 KB each, arrives within the
  /// timeout on a 1 Mbit/s link that both lookups share.
  #[tokio::test]
  async fn a_full_page_arrives_within_the_timeout_on_a_slow_link() {
    let server = serve(|path| {
      let count = stub::param(path, "per_page").unwrap_or(100);
      let page = (0..count).map(|n| {
        let mut release = stub::complete(&repo("o/big"), &format!("v1.7.{n}"));
        release["body"] = "x".repeat(44_000).into();
        release
      });
      Reply::Slow {
        body: serde_json::Value::from_iter(page).to_string(),
        rate: 125_000 / 2,
      }
    })
    .await;
    let updates = Updates::new(Lookup::at(&server.url()));
    assert_eq!(
      updates
        .latest(&repo("o/big"), false, Instant::now())
        .await
        .map(|release| release.version),
      Ok(format!("1.7.{}", PER_PAGE - 1))
    );
  }

  /// The public lookup never speaks plain HTTP, so no redirect can take it there either.
  #[tokio::test]
  async fn the_public_lookup_is_https_only() {
    let server = serve(|_| Reply::Json(200, list(&["v1.7.2"]))).await;
    let updates = Updates::new(Lookup {
      public: true,
      ..lookup(server.url(), Duration::from_secs(5))
    });
    assert_eq!(
      updates.latest(&repo("o/ok"), false, Instant::now()).await,
      Err(UpdateCheckError::Unreachable)
    );
    assert_eq!(server.hits(), 0);
  }

  #[tokio::test]
  async fn successes_are_cached_for_the_ttl_and_force_asks_again() {
    let server = serve(|path| {
      let repo = if path.contains(BACKEND.slug) { &BACKEND } else { &APP };
      Reply::Json(200, stub::listing(repo, &["v1.7.2"]))
    })
    .await;
    let updates = Updates::new(lookup(server.url(), Duration::from_secs(10)));
    let start = Instant::now();
    updates.latest(&BACKEND, false, start).await.unwrap();
    updates
      .latest(&BACKEND, false, start + Duration::from_secs(899))
      .await
      .unwrap();
    assert_eq!(server.hits(), 1);
    updates.latest(&APP, false, start).await.unwrap();
    assert_eq!(server.hits(), 2, "per repository");
    updates
      .latest(&BACKEND, true, start + Duration::from_secs(1))
      .await
      .unwrap();
    assert_eq!(server.hits(), 3, "force");
    updates
      .latest(&BACKEND, false, start + Duration::from_secs(900))
      .await
      .unwrap();
    assert_eq!(server.hits(), 3, "the forced answer restarted the TTL");
    updates
      .latest(&BACKEND, false, start + Duration::from_secs(902))
      .await
      .unwrap();
    assert_eq!(server.hits(), 4, "expired");

    let failing = serve(|_| Reply::Json(503, String::new())).await;
    let updates = Updates::new(lookup(failing.url(), Duration::from_secs(10)));
    for _ in 0..2 {
      assert_eq!(updates.latest(&APP, false, start).await, Err(UpdateCheckError::Server));
    }
    assert_eq!(failing.hits(), 2, "failures are not cached");
  }
}
