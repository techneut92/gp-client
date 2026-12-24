//! Why a certificate is not accepted, from what Windows says about it, and the check against the authorities of the
//! request. Both only read, and neither goes to the network: that would go past the proxy.

#![expect(unsafe_code, reason = "certificates are functions of the system")]

use std::path::PathBuf;

use gp_protocol::CertificateReason;
use windows::Win32::Foundation::CERT_E_CN_NO_MATCH;
use windows::Win32::Security::Cryptography::{
  AUTHTYPE_SERVER, CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL, CERT_CHAIN_CONTEXT, CERT_CHAIN_ENGINE_CONFIG, CERT_CHAIN_PARA,
  CERT_CHAIN_POLICY_PARA, CERT_CHAIN_POLICY_SSL, CERT_CHAIN_POLICY_STATUS, CERT_CONTEXT, CERT_STORE_ADD_ALWAYS,
  CERT_STORE_PROV_MEMORY, CERT_TRUST_IS_NOT_TIME_VALID, CERT_TRUST_IS_PARTIAL_CHAIN, CERT_TRUST_IS_UNTRUSTED_ROOT,
  CERT_USAGE_MATCH, CRYPT_STRING_BASE64HEADER, CTL_USAGE, CertAddEncodedCertificateToStore, CertCloseStore,
  CertCreateCertificateChainEngine, CertCreateCertificateContext, CertFreeCertificateChain,
  CertFreeCertificateChainEngine, CertFreeCertificateContext, CertGetCertificateChain, CertOpenStore,
  CertVerifyCertificateChainPolicy, CertVerifyTimeValidity, CryptStringToBinaryW, HCERTCHAINENGINE, HCERTSTORE,
  HTTPSPolicyCallbackData, USAGE_MATCH_TYPE_AND, X509_ASN_ENCODING, szOID_PKIX_KP_SERVER_AUTH,
};
use windows::core::{HSTRING, PSTR, PWSTR, Result};

use crate::end::note;

/// `CERT_CHAIN_DISABLE_AUTH_ROOT_AUTO_UPDATE` and `CERT_CHAIN_DISABLE_AIA`.
const NO_NETWORK: u32 = CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL | 0x100 | 0x2000;

/// A store in memory, which no other program sees and which ends with this value.
struct Store(HCERTSTORE);

impl Store {
  fn new(certificates: &[Vec<u8>]) -> Result<Self> {
    // SAFETY: a store in memory takes no parameters, and `Store` closes it.
    let store = Self(unsafe {
      CertOpenStore(
        CERT_STORE_PROV_MEMORY,
        Default::default(),
        None,
        Default::default(),
        None,
      )?
    });
    for certificate in certificates {
      // SAFETY: the store is open, and it keeps a copy of the bytes.
      unsafe {
        CertAddEncodedCertificateToStore(
          Some(store.0),
          X509_ASN_ENCODING,
          certificate,
          CERT_STORE_ADD_ALWAYS,
          None,
        )?
      };
    }
    Ok(store)
  }
}

impl Drop for Store {
  fn drop(&mut self) {
    // SAFETY: `new` opened the store, and nothing uses it any more.
    let _ = unsafe { CertCloseStore(Some(self.0), 0) };
  }
}

/// The rules of Windows with other authorities than its own.
struct Engine(HCERTCHAINENGINE);

impl Engine {
  fn new(authorities: &Store) -> Result<Self> {
    let config = CERT_CHAIN_ENGINE_CONFIG {
      cbSize: size_of::<CERT_CHAIN_ENGINE_CONFIG>() as u32,
      hExclusiveRoot: authorities.0,
      dwFlags: CERT_CHAIN_CACHE_ONLY_URL_RETRIEVAL,
      ..Default::default()
    };
    let mut engine = HCERTCHAINENGINE::default();
    // SAFETY: the configuration names its own size, and the engine takes a reference to the store. `Engine` frees it.
    unsafe { CertCreateCertificateChainEngine(&raw const config, &raw mut engine)? };
    Ok(Self(engine))
  }
}

impl Drop for Engine {
  fn drop(&mut self) {
    // SAFETY: `new` made the engine, and nothing uses it any more.
    unsafe { CertFreeCertificateChainEngine(Some(self.0)) };
  }
}

/// A certificate as the server sent it, with those of the authorities between it and the root.
pub struct Chain {
  certificate: *mut CERT_CONTEXT,
  others: Store,
}

impl Chain {
  /// `None` when the first text is no certificate.
  pub fn new(certificate: &str, others: &[String]) -> Option<Self> {
    let certificate = certificates(certificate).into_iter().next()?;
    let others: Vec<Vec<u8>> = others.iter().flat_map(|text| certificates(text)).collect();
    let others = Store::new(&others).ok()?;
    // SAFETY: the context keeps a copy of the bytes, and `Chain` frees it.
    let certificate = unsafe { CertCreateCertificateContext(X509_ASN_ENCODING, &certificate) };
    (!certificate.is_null()).then_some(Self { certificate, others })
  }

  /// What Windows has against the certificate for `host`, by its own authorities or by those of `engine`.
  fn problem(&self, engine: Option<&Engine>, host: &str) -> Result<Option<CertificateReason>> {
    let mut usages = [PSTR(szOID_PKIX_KP_SERVER_AUTH.0.cast_mut())];
    let wanted = CERT_CHAIN_PARA {
      cbSize: size_of::<CERT_CHAIN_PARA>() as u32,
      RequestedUsage: CERT_USAGE_MATCH {
        dwType: USAGE_MATCH_TYPE_AND,
        Usage: CTL_USAGE {
          cUsageIdentifier: 1,
          rgpszUsageIdentifier: usages.as_mut_ptr(),
        },
      },
      ..Default::default()
    };
    let mut chain: *mut CERT_CHAIN_CONTEXT = std::ptr::null_mut();
    // SAFETY: `self` and `engine` keep what they point to for the call, and `wanted` points to a local. On success `chain`
    // is a context that `the_name_differs` only reads and that is freed below.
    unsafe {
      CertGetCertificateChain(
        engine.map(|engine| engine.0),
        self.certificate,
        None,
        Some(self.others.0),
        &raw const wanted,
        NO_NETWORK,
        None,
        &raw mut chain,
      )?;
      let status = (*chain).TrustStatus.dwErrorStatus;
      let other_name = the_name_differs(chain, host);
      // Before, within or after the time in which the certificate counts.
      let time = CertVerifyTimeValidity(None, (*self.certificate).pCertInfo);
      CertFreeCertificateChain(chain);
      Ok(reason(status, time, other_name))
    }
  }

  /// Why the certificate is not accepted for `host`; `None` when Windows has nothing against it.
  pub fn reason(&self, host: &str) -> Option<CertificateReason> {
    self.problem(None, host).unwrap_or(Some(CertificateReason::Invalid))
  }
}

impl Drop for Chain {
  fn drop(&mut self) {
    // SAFETY: `new` made the context, and nothing uses it any more.
    let _ = unsafe { CertFreeCertificateContext(Some(self.certificate)) };
  }
}

/// In the order of the window on Linux, whose reasons these are.
fn reason(status: u32, time: i32, other_name: bool) -> Option<CertificateReason> {
  if status & CERT_TRUST_IS_NOT_TIME_VALID != 0 {
    Some(if time < 0 {
      CertificateReason::NotYetValid
    } else {
      CertificateReason::Expired
    })
  } else if other_name {
    Some(CertificateReason::HostnameMismatch)
  } else if status & (CERT_TRUST_IS_UNTRUSTED_ROOT | CERT_TRUST_IS_PARTIAL_CHAIN) != 0 {
    Some(CertificateReason::Untrusted)
  } else {
    (status != 0).then_some(CertificateReason::Invalid)
  }
}

/// # Safety
/// `chain` is a context of `CertGetCertificateChain` that was not freed.
unsafe fn the_name_differs(chain: *const CERT_CHAIN_CONTEXT, host: &str) -> bool {
  /// Everything but the name was judged already: `SECURITY_FLAG_IGNORE_` for a wrong use, the authority, a revoked one and
  /// the time.
  const ONLY_THE_NAME: u32 = 0x200 | 0x100 | 0x80 | 0x2000;
  let host = HSTRING::from(host);
  let mut server = HTTPSPolicyCallbackData {
    dwAuthType: AUTHTYPE_SERVER,
    fdwChecks: ONLY_THE_NAME,
    pwszServerName: PWSTR(host.as_ptr().cast_mut()),
    ..Default::default()
  };
  server.Anonymous.cbSize = size_of::<HTTPSPolicyCallbackData>() as u32;
  let policy = CERT_CHAIN_POLICY_PARA {
    cbSize: size_of::<CERT_CHAIN_POLICY_PARA>() as u32,
    pvExtraPolicyPara: (&raw mut server).cast(),
    ..Default::default()
  };
  let mut status = CERT_CHAIN_POLICY_STATUS {
    cbSize: size_of::<CERT_CHAIN_POLICY_STATUS>() as u32,
    ..Default::default()
  };
  // SAFETY: the caller keeps `chain`; the structures are locals that name their own sizes, and `host` outlives the call.
  let checked =
    unsafe { CertVerifyCertificateChainPolicy(CERT_CHAIN_POLICY_SSL, chain, &raw const policy, &raw mut status) };
  !checked.as_bool() || status.dwError == CERT_E_CN_NO_MATCH.0.cast_unsigned()
}

/// Every certificate in a text of PEM.
fn certificates(text: &str) -> Vec<Vec<u8>> {
  const BEGIN: &str = "-----BEGIN CERTIFICATE-----";
  const END: &str = "-----END CERTIFICATE-----";
  text
    .split(BEGIN)
    .skip(1)
    .filter_map(|rest| rest.split_once(END))
    .filter_map(|(body, _)| decoded(&format!("{BEGIN}{body}{END}")))
    .collect()
}

fn decoded(text: &str) -> Option<Vec<u8>> {
  let text: Vec<u16> = text.encode_utf16().collect();
  let mut length = u32::try_from(text.len()).ok()?;
  let mut bytes = vec![0; text.len()];
  // SAFETY: the bytes are fewer than the characters they are written in, and `length` says how many have room.
  unsafe {
    CryptStringToBinaryW(
      &text,
      CRYPT_STRING_BASE64HEADER,
      Some(bytes.as_mut_ptr()),
      &raw mut length,
      None,
      None,
    )
  }
  .ok()?;
  bytes.truncate(usize::try_from(length).ok()?);
  Some(bytes)
}

/// The authorities of the request: a chain that WebView2 refused is checked against them once per host. The app names none
/// on Windows, whose own authorities count there; the tests do, which add none to Windows.
pub struct Bundles(Vec<(Engine, Store)>);

impl Bundles {
  pub fn load(files: &[PathBuf]) -> Self {
    let load = |file: &PathBuf| {
      let text = std::fs::read_to_string(file).map_err(|err| err.to_string())?;
      let store = Store::new(&certificates(&text)).map_err(|err| err.message())?;
      let engine = Engine::new(&store).map_err(|err| err.message())?;
      Ok::<_, String>((engine, store))
    };
    Self(
      files
        .iter()
        .filter_map(|file| match load(file) {
          Ok(bundle) => {
            note!("CA bundle {} loaded", file.display());
            Some(bundle)
          }
          Err(err) => {
            note!("CA bundle {} skipped: {err}", file.display());
            None
          }
        })
        .collect(),
    )
  }

  pub fn trust(&self, chain: &Chain, host: &str) -> bool {
    self
      .0
      .iter()
      .any(|(engine, _)| chain.problem(Some(engine), host).is_ok_and(|problem| problem.is_none()))
  }
}
