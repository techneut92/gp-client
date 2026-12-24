//! Smart-card certificates for the pickers, listed through `pkcs11-tool` and `openssl` as in 1.6.1.
//! The module path only drives this local listing; the backend loads its own system modules (3.6).
//! Blocking: run [`enumerate`] in `spawn_blocking`.

use std::io::Write;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CertInfo {
  /// Token manufacturer, as in the object's URI (e.g. `piv_II`).
  pub manufacturer: String,
  /// Object id in hex without `0x` (e.g. `03`). On Windows the container of the key.
  pub id: String,
  pub label: String,
  /// Subject DN in RFC 2253 form.
  pub subject: String,
  /// The holder and the issuer by name. Only Windows gives them.
  pub name: String,
  pub issuer: String,
  /// The serial number, only where two certificates are else the same to a reader.
  pub serial: String,
  /// Token label, for a PIV card the cardholder.
  pub token: String,
  /// Device model from the slot description, e.g. `YubiKey`.
  pub model: String,
  /// PIV slot purpose, e.g. `Key Management`.
  pub slot: String,
  /// Expiry as `YYYY-MM-DD`, empty when unknown.
  pub expiry: String,
}

impl CertInfo {
  /// The common name, taken from the subject when the listing has no name, else the whole subject.
  pub fn cn(&self) -> &str {
    if !self.name.is_empty() {
      return &self.name;
    }
    self
      .subject
      .split(',')
      .find_map(|p| p.trim().strip_prefix("CN="))
      .unwrap_or_else(|| self.subject.trim())
  }

  /// The PIV slot code for the object id (01 is 9a, 03 is 9d, ...).
  pub fn slot_code(&self) -> &str {
    match self.id.as_str() {
      "01" => "9a",
      "02" => "9c",
      "03" => "9d",
      "04" => "9e",
      other => other,
    }
  }

  /// Whether Windows listed it. Then it has an issuer and no slot, and its id is a name that says nothing to people.
  pub fn from_windows(&self) -> bool {
    cfg!(windows) && self.manufacturer.is_empty()
  }

  pub fn uri(&self) -> String {
    cert_uri(&self.manufacturer, &self.id)
  }
}

/// The one certificate URI format: no PIN and no module attribute, which the backend refuses (3.6). A certificate
/// that Windows lists has no manufacturer and is known by its container; one that was chosen on Linux is not found.
pub fn cert_uri(manufacturer: &str, id: &str) -> String {
  if cfg!(windows) && manufacturer.is_empty() {
    return id.to_owned();
  }
  format!("pkcs11:manufacturer={manufacturer};id=%{id};type=cert")
}

/// The PKCS#11 modules among the known locations that exist here, token modules first.
pub fn available_modules() -> Vec<String> {
  const CANDIDATES: &[&str] = &[
    "/app/lib/pkcs11/opensc-pkcs11.so",
    "/app/lib/opensc-pkcs11.so",
    "/usr/lib64/pkcs11/opensc-pkcs11.so",
    "/usr/lib/x86_64-linux-gnu/opensc-pkcs11.so",
    "/usr/lib/pkcs11/opensc-pkcs11.so",
    "/usr/lib64/opensc-pkcs11.so",
    "/usr/lib64/pkcs11/libykcs11.so",
    "/usr/lib/x86_64-linux-gnu/libykcs11.so.2",
    "/usr/lib64/libykcs11.so",
    "/usr/lib64/libykcs11.so.2",
    "/usr/lib64/softhsm/libsofthsm2.so",
    "/usr/lib/softhsm/libsofthsm2.so",
    "/usr/lib/x86_64-linux-gnu/softhsm/libsofthsm2.so",
    "/usr/lib64/p11-kit-proxy.so",
    "/usr/lib/x86_64-linux-gnu/pkcs11/p11-kit-proxy.so",
  ];
  CANDIDATES
    .iter()
    .filter(|p| std::path::Path::new(p).exists())
    .map(|p| (*p).to_owned())
    .collect()
}

/// The certificates the module shows, with token, model, slot and, where readable, subject and expiry.
pub fn enumerate(module: &str) -> std::io::Result<Vec<CertInfo>> {
  let out = Command::new("pkcs11-tool")
    .args(["--module", module, "-O"])
    .stderr(Stdio::null())
    .output()?;
  let mut certs = parse_objects(&String::from_utf8_lossy(&out.stdout));
  let (token, model) = Command::new("pkcs11-tool")
    .args(["--module", module, "-T"])
    .stderr(Stdio::null())
    .output()
    .map(|o| parse_token(&String::from_utf8_lossy(&o.stdout)))
    .unwrap_or_default();
  for cert in &mut certs {
    cert.token.clone_from(&token);
    cert.model.clone_from(&model);
    cert.slot = piv_slot(&cert.id);
    if let Some((subject, expiry)) = read_cert_meta(module, &cert.id) {
      if !subject.is_empty() {
        cert.subject = subject;
      }
      cert.expiry = expiry;
    }
  }
  Ok(certs)
}

fn piv_slot(id: &str) -> String {
  match id {
    "01" => "PIV Authentication".into(),
    "02" => "Digital Signature".into(),
    "03" => "Key Management".into(),
    "04" => "Card Authentication".into(),
    other => format!("id {other}"),
  }
}

fn friendly_model(description: &str) -> String {
  let d = description.trim();
  if d.contains("YubiKey") {
    "YubiKey".into()
  } else if d.is_empty() {
    "smart card".into()
  } else {
    d.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
  }
}

/// Token label and model from `pkcs11-tool -T`.
fn parse_token(text: &str) -> (String, String) {
  let (mut label, mut model) = (String::new(), String::new());
  for line in text.lines() {
    let t = line.trim();
    if let Some(v) = t.strip_prefix("token label") {
      label = v.trim_start_matches([' ', ':']).trim().to_owned();
    } else if t.starts_with("Slot ")
      && let Some((_, description)) = t.split_once("): ")
    {
      model = friendly_model(description);
    }
  }
  (label, model)
}

fn read_cert_meta(module: &str, id: &str) -> Option<(String, String)> {
  let der = Command::new("pkcs11-tool")
    .args(["--module", module, "--read-object", "--type", "cert", "--id", id])
    .stderr(Stdio::null())
    .output()
    .ok()?;
  if !der.status.success() || der.stdout.is_empty() {
    return None;
  }
  let mut child = Command::new("openssl")
    .args([
      "x509", "-inform", "DER", "-noout", "-subject", "-enddate", "-nameopt", "RFC2253", "-dateopt", "iso_8601",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .ok()?;
  child.stdin.take()?.write_all(&der.stdout).ok()?;
  let out = child.wait_with_output().ok()?;
  Some(parse_x509_text(&String::from_utf8_lossy(&out.stdout)))
}

fn parse_x509_text(text: &str) -> (String, String) {
  let (mut subject, mut expiry) = (String::new(), String::new());
  for line in text.lines() {
    if let Some(v) = line.strip_prefix("subject=") {
      subject = v.trim().to_owned();
    } else if let Some(v) = line.strip_prefix("notAfter=") {
      expiry = v.split_whitespace().next().unwrap_or("").to_owned();
    }
  }
  (subject, expiry)
}

/// Certificate objects from `pkcs11-tool -O`.
fn parse_objects(text: &str) -> Vec<CertInfo> {
  #[derive(Default)]
  struct Block {
    label: String,
    subject: String,
    uri: String,
  }

  fn flush(block: &mut Block, certs: &mut Vec<CertInfo>) {
    let current = std::mem::take(block);
    if let (Some(manufacturer), Some(id)) = (
      uri_field(&current.uri, "manufacturer="),
      uri_field(&current.uri, "id=%"),
    ) && !id.is_empty()
    {
      certs.push(CertInfo {
        manufacturer,
        id,
        label: current.label,
        subject: current.subject,
        ..CertInfo::default()
      });
    }
  }

  let mut certs = Vec::new();
  let mut block = Block::default();
  let mut in_cert = false;
  for line in text.lines() {
    let t = line.trim();
    if t.starts_with("Certificate Object") {
      flush(&mut block, &mut certs);
      in_cert = true;
      continue;
    }
    if ["Public Key", "Private Key", "Data object", "Profile object"]
      .iter()
      .any(|p| t.starts_with(p))
    {
      if in_cert {
        flush(&mut block, &mut certs);
      }
      in_cert = false;
      continue;
    }
    if !in_cert {
      continue;
    }
    if let Some(v) = t.strip_prefix("label:") {
      block.label = v.trim().to_owned();
    } else if let Some(v) = t.strip_prefix("subject:") {
      block.subject = v.trim().trim_start_matches("DN:").trim().to_owned();
    } else if let Some(v) = t.strip_prefix("uri:") {
      block.uri = v.trim().to_owned();
    }
  }
  flush(&mut block, &mut certs);
  certs
}

/// The value of `key` in a `;`-separated PKCS#11 URI.
fn uri_field(uri: &str, key: &str) -> Option<String> {
  let start = uri.find(key)? + key.len();
  let rest = &uri[start..];
  let end = rest.find([';', '?']).unwrap_or(rest.len());
  Some(rest[..end].to_owned())
}

#[cfg(test)]
mod tests {
  use super::*;

  const OBJECTS: &str = "\
Using slot 0 with a present token (0x0)
Public Key Object; RSA 2048 bits
  label:      PIV AUTH pubkey
  uri:        pkcs11:model=PKCS%2315%20emulated;manufacturer=piv_II;id=%01;type=public
Certificate Object; type = X.509 cert
  label:      Certificate for PIV Authentication
  subject:    DN: CN=Alice Example, O=Example
  ID:         01
  uri:        pkcs11:model=PKCS%2315%20emulated;manufacturer=piv_II;serial=00000000;token=Alice;id=%01;object=Certificate%20for%20PIV%20Authentication;type=cert
Certificate Object; type = X.509 cert
  label:      Certificate for Key Management
  subject:    DN: CN=Alice Example
  uri:        pkcs11:manufacturer=piv_II;id=%03;type=cert
Data object 1234
  label:      'Card Capability Container'
";

  #[test]
  fn certificate_objects_are_parsed_and_other_objects_skipped() {
    let certs = parse_objects(OBJECTS);
    assert_eq!(certs.len(), 2);
    assert_eq!(certs[0].manufacturer, "piv_II");
    assert_eq!(certs[0].id, "01");
    assert_eq!(certs[0].label, "Certificate for PIV Authentication");
    assert_eq!(certs[0].subject, "CN=Alice Example, O=Example");
    assert_eq!(certs[0].cn(), "Alice Example");
    assert_eq!(certs[1].slot_code(), "9d");
    assert_eq!(certs[1].uri(), "pkcs11:manufacturer=piv_II;id=%03;type=cert");
  }

  #[test]
  fn token_label_and_model_come_from_the_slot_list() {
    let text = "\
Available slots:
Slot 0 (0x0): Yubico YubiKey OTP+FIDO+CCID 00 00
  token label        : Alice Example
  token manufacturer : piv_II
";
    assert_eq!(parse_token(text), ("Alice Example".into(), "YubiKey".into()));
    assert_eq!(friendly_model("Generic Smart Card Reader 01"), "Generic Smart");
  }

  #[test]
  fn openssl_subject_and_expiry() {
    let text = "subject=CN=Alice Example,O=Example\nnotAfter=2027-06-01 12:00:00Z\n";
    assert_eq!(
      parse_x509_text(text),
      ("CN=Alice Example,O=Example".into(), "2027-06-01".into())
    );
  }
}
