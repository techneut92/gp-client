//! The certificates whose key is on a smart card, as Windows lists them. Windows copies those of a card into a store
//! of the user when the card goes in and leaves them there when it is taken out, so the key says whether the card is
//! there: it is opened, which takes no PIN, and not used. Nothing here shows a window or goes to the network.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::ffi::CStr;
use std::io::Error;
use std::ptr::{null, null_mut};
use std::slice;
use std::time::Duration;

use windows_sys::Win32::Foundation::{CRYPT_E_NOT_FOUND, FILETIME, SYSTEMTIME};
use windows_sys::Win32::Security::Cryptography::{
  CERT_CONTEXT, CERT_INFO, CERT_KEY_PROV_INFO_PROP_ID, CERT_NAME_ISSUER_FLAG, CERT_NAME_SIMPLE_DISPLAY_TYPE,
  CERT_STORE_OPEN_EXISTING_FLAG, CERT_STORE_PROV_SYSTEM_W, CERT_STORE_READONLY_FLAG, CERT_STORE_SIGNATURE_FLAG,
  CERT_SYSTEM_STORE_CURRENT_USER, CRYPT_KEY_PROV_INFO, CTL_USAGE, CertCloseStore, CertCompareCertificateName,
  CertDuplicateCertificateContext, CertEnumCertificatesInStore, CertFreeCertificateContext,
  CertGetCertificateContextProperty, CertGetEnhancedKeyUsage, CertGetIssuerCertificateFromStore, CertGetNameStringW,
  CertOpenStore, CertVerifyTimeValidity, HCERTSTORE, MS_SCARD_PROV, MS_SMART_CARD_KEY_STORAGE_PROVIDER, NCRYPT_HANDLE,
  NCRYPT_SILENT_FLAG, NCryptFreeObject, NCryptOpenKey, NCryptOpenStorageProvider, X509_ASN_ENCODING,
};
use windows_sys::Win32::System::Time::FileTimeToSystemTime;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
use windows_sys::core::PCWSTR;

use crate::card_keys::Keys;
use crate::pkcs11::CertInfo;
use crate::single_instance::wide;

const CLIENT_AUTHENTICATION: &str = "1.3.6.1.5.5.7.3.2";
const ANY_USE: &str = "2.5.29.37.0";
/// No real chain is longer. It ends one that goes in a circle.
const LONGEST_CHAIN: usize = 8;
/// How long a list waits for the cards. One that signs for a tunnel can wait for a touch, much longer than this.
const CARD_LIMIT: Duration = Duration::from_secs(3);

/// A certificate with its key on a smart card, as a request names it.
pub(crate) struct CardCertificate {
  /// The name of its key at the provider of Windows for smart cards.
  pub container: String,
  /// In DER: this certificate, then those that lead towards the root, which is left out.
  pub chain: Vec<Vec<u8>>,
}

/// What there is of a container.
pub(crate) enum Found {
  Card(CardCertificate),
  /// Windows lists the certificate, and its card is not there.
  NoCard,
  Unlisted,
}

/// Where the certificates come from.
pub(crate) enum Cards {
  /// The stores of the user, and the smart cards of the computer.
  User(Keys),
  #[cfg(any(test, feature = "test-support"))]
  Test(test_cards::TestCards),
}

impl Cards {
  pub fn of_the_user() -> Self {
    Self::User(Keys::new(CARD_LIMIT, remote_session, || {
      let provider = Provider::open()?;
      Ok(move |container: &str, spec| provider.try_key(container, spec))
    }))
  }

  /// The certificates that can sign in from a smart card that is there, the newest first.
  pub fn list(&self) -> std::io::Result<Vec<CertInfo>> {
    let mut found = self.fit()?;
    let mut gone = self
      .gone(found.iter().map(|(container, _)| container.clone()).collect())
      .into_iter();
    found.retain(|_| !gone.next().unwrap_or_default());
    let mut certs: Vec<CertInfo> = found.iter().map(|(container, cert)| cert.info(container)).collect();
    // Only then, since the number says little to most people.
    let alike = |a: &CertInfo, b: &CertInfo| (&a.name, &a.issuer, &a.expiry) == (&b.name, &b.issuer, &b.expiry);
    let numbered: Vec<bool> = certs
      .iter()
      .map(|cert| certs.iter().filter(|other| alike(cert, other)).count() > 1)
      .collect();
    for ((cert, (_, found)), _) in certs.iter_mut().zip(&found).zip(numbered).filter(|(_, twin)| *twin) {
      cert.serial = found.serial();
    }
    Ok(certs)
  }

  /// The certificate of `container`. The service would refuse one without its card as well, but by another name when
  /// another card is in a reader.
  pub fn find(&self, container: &str) -> std::io::Result<Found> {
    let Some((container, cert)) = self.fit()?.into_iter().find(|(name, _)| name == container) else {
      return Ok(Found::Unlisted);
    };
    if self.gone(vec![container.clone()]) == [true] {
      return Ok(Found::NoCard);
    }
    let chain = match self.open("CA") {
      Ok(authorities) => cert.chain(&authorities),
      Err(e) => {
        tracing::warn!("the certificates of authorities not read: {e}");
        vec![cert.der().to_vec()]
      }
    };
    Ok(Found::Card(CardCertificate { container, chain }))
  }

  /// Which of these containers are not there, alone or with their card.
  fn gone(&self, containers: Vec<String>) -> Vec<bool> {
    match self {
      Self::User(keys) => keys.gone(containers),
      #[cfg(any(test, feature = "test-support"))]
      Self::Test(cards) => cards.gone(&containers),
    }
  }

  /// One certificate for each container, the newest: a renewed one leaves the old one behind.
  fn fit(&self) -> std::io::Result<Vec<(String, Certificate)>> {
    let mut found: Vec<_> = self
      .open("MY")?
      .certificates()
      .into_iter()
      .filter(|cert| cert.valid_now() && cert.for_clients())
      .filter_map(|cert| Some((cert.container()?, cert)))
      .collect();
    found.sort_by_cached_key(|(container, cert)| (Reverse(cert.validity()), container.clone()));
    let mut seen = HashSet::new();
    found.retain(|(container, _)| seen.insert(container.clone()));
    Ok(found)
  }

  fn open(&self, name: &str) -> std::io::Result<Store> {
    match self {
      Self::User(_) => Store::of_user(name),
      #[cfg(any(test, feature = "test-support"))]
      Self::Test(cards) => Ok(cards.store()),
    }
  }
}

/// A store of certificates, open to read.
struct Store(HCERTSTORE);

impl Store {
  /// The store `name` of this user, with what the computer adds to it.
  #[expect(unsafe_code, reason = "the certificate store")]
  fn of_user(name: &str) -> std::io::Result<Self> {
    let flags = CERT_SYSTEM_STORE_CURRENT_USER | CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG;
    let name = wide(name);
    // SAFETY: this kind of store takes a text that ends in a zero and outlives the call.
    let store = unsafe { CertOpenStore(CERT_STORE_PROV_SYSTEM_W, 0, 0, flags, name.as_ptr().cast()) };
    if store.is_null() {
      return Err(Error::last_os_error());
    }
    Ok(Self(store))
  }

  #[expect(unsafe_code, reason = "the certificate store")]
  fn certificates(&self) -> Vec<Certificate> {
    let mut found = Vec::new();
    let mut last = null_mut();
    loop {
      // SAFETY: the store is open, and the call frees the certificate that it gave before.
      last = unsafe { CertEnumCertificatesInStore(self.0, last) };
      if last.is_null() {
        return found;
      }
      // SAFETY: `last` is a certificate until the next call. The duplicate is ours.
      found.push(Certificate(unsafe { CertDuplicateCertificateContext(last) }));
    }
  }
}

impl Drop for Store {
  #[expect(unsafe_code, reason = "the certificate store")]
  fn drop(&mut self) {
    // SAFETY: it is open and closed once. A certificate that is still held keeps what it needs of it.
    unsafe { CertCloseStore(self.0, 0) };
  }
}

/// A certificate, never null and freed once.
struct Certificate(*const CERT_CONTEXT);

impl Certificate {
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn context(&self) -> &CERT_CONTEXT {
    // SAFETY: it lives as long as we do, and nobody changes it.
    unsafe { &*self.0 }
  }

  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn details(&self) -> &CERT_INFO {
    // SAFETY: each certificate has them, for as long as it lives.
    unsafe { &*self.context().pCertInfo }
  }

  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn der(&self) -> &[u8] {
    let context = self.context();
    // SAFETY: it is as long as it says.
    unsafe { slice::from_raw_parts(context.pbCertEncoded, context.cbCertEncoded as usize) }
  }

  fn info(&self, container: &str) -> CertInfo {
    CertInfo {
      id: container.to_owned(),
      name: self.name(0),
      issuer: self.name(CERT_NAME_ISSUER_FLAG),
      expiry: date(&self.details().NotAfter),
      ..CertInfo::default()
    }
  }

  /// The common name as people write it, or what else says whose it is. `flags` chooses the holder or the issuer.
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn name(&self, flags: u32) -> String {
    let get = |buffer: *mut u16, length: u32| {
      // SAFETY: the certificate lives, and the buffer has that length or is null, which asks for the length.
      unsafe { CertGetNameStringW(self.0, CERT_NAME_SIMPLE_DISPLAY_TYPE, flags, null(), buffer, length) }
    };
    let mut buffer = vec![0; get(null_mut(), 0) as usize];
    let length = get(buffer.as_mut_ptr(), buffer.len() as u32) as usize;
    // The length counts the zero at the end.
    String::from_utf16_lossy(&buffer[..length.saturating_sub(1)])
  }

  /// The serial number in hex.
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn serial(&self) -> String {
    let number = &self.details().SerialNumber;
    // SAFETY: it is as long as it says. The last byte is the highest.
    let bytes = unsafe { slice::from_raw_parts(number.pbData, number.cbData as usize) };
    bytes.iter().rev().map(|byte| format!("{byte:02x}")).collect()
  }

  /// From when it is valid, and until when.
  fn validity(&self) -> (u64, u64) {
    let ticks = |time: &FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
    (ticks(&self.details().NotBefore), ticks(&self.details().NotAfter))
  }

  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn valid_now(&self) -> bool {
    // SAFETY: null stands for the time of now, and the details live as long as we do.
    unsafe { CertVerifyTimeValidity(null(), self.details()) == 0 }
  }

  /// The name of its key, when that is at a provider of Windows for smart cards. The old one is still named by
  /// some computers, for the same keys.
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn container(&self) -> Option<String> {
    let mut length = 0;
    let get = |buffer, length: &mut u32| {
      // SAFETY: the certificate lives, and the buffer has that length or is null, which asks for the length.
      unsafe { CertGetCertificateContextProperty(self.0, CERT_KEY_PROV_INFO_PROP_ID, buffer, length) != 0 }
    };
    if !get(null_mut(), &mut length) {
      return None;
    }
    let mut data = aligned::<CRYPT_KEY_PROV_INFO>(length);
    if !get(data.as_mut_ptr().cast(), &mut length) {
      return None;
    }
    // SAFETY: the buffer holds the structure, is aligned for it, and has the texts that it names.
    let (provider, container) = unsafe {
      let info = &*data.as_ptr().cast::<CRYPT_KEY_PROV_INFO>();
      (text(info.pwszProvName)?, text(info.pwszContainerName)?)
    };
    // SAFETY: two constants.
    let cards = unsafe { [text(MS_SMART_CARD_KEY_STORAGE_PROVIDER), text(MS_SCARD_PROV)] };
    cards.contains(&Some(provider)).then_some(container)
  }

  /// Whether nothing limits it to other uses than the sign-in of a client.
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn for_clients(&self) -> bool {
    let mut length = 0;
    let get = |usage, length: &mut u32| {
      // SAFETY: the certificate lives, and the buffer has that length or is null, which asks for the length.
      unsafe { CertGetEnhancedKeyUsage(self.0, 0, usage, length) != 0 }
    };
    if !get(null_mut(), &mut length) {
      return false;
    }
    let mut data = aligned::<CTL_USAGE>(length);
    let usage: *mut CTL_USAGE = data.as_mut_ptr().cast();
    if !get(usage, &mut length) {
      return false;
    }
    // The way of this call to say that nothing limits the uses.
    let unlimited = Error::last_os_error().raw_os_error() == Some(CRYPT_E_NOT_FOUND);
    // SAFETY: the buffer holds the structure, is aligned for it, and has the names of the uses.
    unsafe {
      let usage = &*usage;
      if usage.cUsageIdentifier == 0 {
        return unlimited;
      }
      slice::from_raw_parts(usage.rgpszUsageIdentifier, usage.cUsageIdentifier as usize)
        .iter()
        .map(|used| CStr::from_ptr(used.cast()).to_string_lossy())
        .any(|used| used == CLIENT_AUTHENTICATION || used == ANY_USE)
    }
  }

  fn chain(&self, authorities: &Store) -> Vec<Vec<u8>> {
    let mut chain = vec![self.der().to_vec()];
    let mut next = self.issuer(authorities);
    while let Some(issuer) = next.filter(|issuer| !issuer.is_root() && chain.len() < LONGEST_CHAIN) {
      chain.push(issuer.der().to_vec());
      next = issuer.issuer(authorities);
    }
    chain
  }

  /// The one in `authorities` whose key signed this certificate.
  #[expect(unsafe_code, reason = "the certificate store")]
  fn issuer(&self, authorities: &Store) -> Option<Self> {
    let mut last = null();
    loop {
      let mut unproven = CERT_STORE_SIGNATURE_FLAG;
      // SAFETY: the store is open and the certificate lives. The call frees the issuer that it gave before.
      let issuer = unsafe { CertGetIssuerCertificateFromStore(authorities.0, self.0, last, &raw mut unproven) };
      if issuer.is_null() {
        return None;
      }
      if unproven == 0 {
        // SAFETY: a certificate until the next call, which there may not be. The duplicate is ours.
        let own = Self(unsafe { CertDuplicateCertificateContext(issuer) });
        if own.valid_now() {
          // SAFETY: it came from the call above, and nobody uses it after this.
          unsafe { CertFreeCertificateContext(issuer) };
          return Some(own);
        }
      }
      last = issuer;
    }
  }

  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn is_root(&self) -> bool {
    let details = self.details();
    // SAFETY: both names live as long as we do.
    unsafe { CertCompareCertificateName(X509_ASN_ENCODING, &raw const details.Issuer, &raw const details.Subject) != 0 }
  }
}

impl Drop for Certificate {
  #[expect(unsafe_code, reason = "a certificate of Windows")]
  fn drop(&mut self) {
    // SAFETY: it is ours and freed once.
    unsafe { CertFreeCertificateContext(self.0) };
  }
}

/// Whether the user works on this computer from another one, over remote desktop.
#[expect(unsafe_code, reason = "GetSystemMetrics")]
fn remote_session() -> bool {
  // SAFETY: it only takes a number.
  unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 }
}

/// The provider of Windows for smart cards.
struct Provider(NCRYPT_HANDLE);

impl Provider {
  #[expect(unsafe_code, reason = "calls CNG")]
  fn open() -> Result<Self, i32> {
    let mut provider = 0;
    // SAFETY: the name is a constant text that ends in a zero.
    match unsafe { NCryptOpenStorageProvider(&raw mut provider, MS_SMART_CARD_KEY_STORAGE_PROVIDER, 0) } {
      0 => Ok(Self(provider)),
      code => Err(code),
    }
  }

  /// Opens a key and closes it. Silent: where Windows would show a window, such as to ask for the card, it fails.
  #[expect(unsafe_code, reason = "calls CNG")]
  fn try_key(&self, container: &str, spec: u32) -> i32 {
    let name = wide(container);
    let mut key = 0;
    // SAFETY: the provider is open, and the name ends in a zero and outlives the call.
    let code = unsafe { NCryptOpenKey(self.0, &raw mut key, name.as_ptr(), spec, NCRYPT_SILENT_FLAG) };
    if code == 0 {
      // SAFETY: the key is open, and nobody uses it after this.
      unsafe { NCryptFreeObject(key) };
    }
    code
  }
}

impl Drop for Provider {
  #[expect(unsafe_code, reason = "calls CNG")]
  fn drop(&mut self) {
    // SAFETY: it is open and closed once, after its keys.
    unsafe { NCryptFreeObject(self.0) };
  }
}

/// Zeroes for a structure `T` with what it names behind it, `length` bytes in all.
fn aligned<T>(length: u32) -> Vec<u64> {
  vec![0; (length as usize).max(size_of::<T>()).div_ceil(size_of::<u64>())]
}

/// # Safety
/// `text` is null or ends in a zero.
#[expect(unsafe_code, reason = "a text of Windows")]
unsafe fn text(text: PCWSTR) -> Option<String> {
  if text.is_null() {
    return None;
  }
  // SAFETY: as the caller says.
  unsafe {
    let length = (0..).take_while(|at| *text.add(*at) != 0).count();
    Some(String::from_utf16_lossy(slice::from_raw_parts(text, length)))
  }
}

/// `YYYY-MM-DD`, empty for a time that is none.
#[expect(unsafe_code, reason = "FileTimeToSystemTime")]
fn date(time: &FILETIME) -> String {
  let mut parts = SYSTEMTIME::default();
  // SAFETY: both live through the call.
  if unsafe { FileTimeToSystemTime(time, &raw mut parts) } == 0 {
    return String::new();
  }
  format!("{:04}-{:02}-{:02}", parts.wYear, parts.wMonth, parts.wDay)
}

/// Certificates of a test, in a store in memory: no test reads those of the user.
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod test_cards {
  use std::sync::{Arc, Mutex, PoisonError};

  use windows_sys::Win32::Security::Cryptography::{
    CERT_STORE_ADD_ALWAYS, CERT_STORE_PROV_MEMORY, CertAddEncodedCertificateToStore, CertSetCertificateContextProperty,
  };

  use super::*;

  struct Placed {
    der: Vec<u8>,
    /// The provider and the container of its key.
    key: Option<(String, String)>,
  }

  /// What Windows lists for a test. Each clone is the same list.
  #[derive(Clone, Default)]
  pub struct TestCards {
    placed: Arc<Mutex<Vec<Placed>>>,
    /// The containers of the cards that are not in a reader.
    out: Arc<Mutex<HashSet<String>>>,
  }

  impl TestCards {
    /// A certificate in DER whose key is on a card, under the name `container`.
    pub fn insert(&self, der: &[u8], container: &str) {
      self.place(der, Some(("Microsoft Smart Card Key Storage Provider", container)));
    }

    /// `key` is the provider and the container of the key; an authority has none.
    pub fn place(&self, der: &[u8], key: Option<(&str, &str)>) {
      self.placed.lock().unwrap_or_else(PoisonError::into_inner).push(Placed {
        der: der.to_vec(),
        key: key.map(|(provider, container)| (provider.to_owned(), container.to_owned())),
      });
    }

    pub fn clear(&self) {
      self.placed.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }

    /// Takes the card with `container` out of its reader. Its certificate stays, as Windows leaves it.
    pub fn take_out(&self, container: &str) {
      let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
      out.insert(container.to_owned());
    }

    pub fn put_in(&self, container: &str) {
      self
        .out
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(container);
    }

    pub(super) fn gone(&self, containers: &[String]) -> Vec<bool> {
      let out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
      containers.iter().map(|container| out.contains(container)).collect()
    }

    #[expect(unsafe_code, reason = "a certificate store in memory")]
    pub(super) fn store(&self) -> Store {
      // SAFETY: a store in memory takes nothing else.
      let store = unsafe { CertOpenStore(CERT_STORE_PROV_MEMORY, 0, 0, 0, null()) };
      assert!(!store.is_null(), "no store in memory");
      for Placed { der, key } in self.placed.lock().unwrap_or_else(PoisonError::into_inner).iter() {
        let mut added = null_mut();
        // SAFETY: a certificate with its length, and names that live through the calls.
        unsafe {
          let (data, length) = (der.as_ptr(), der.len() as u32);
          let how = CERT_STORE_ADD_ALWAYS;
          let ok = CertAddEncodedCertificateToStore(store, X509_ASN_ENCODING, data, length, how, &raw mut added);
          assert_ne!(ok, 0, "not a certificate");
          if let Some((provider, container)) = key {
            let (mut provider, mut container) = (wide(provider), wide(container));
            let info = CRYPT_KEY_PROV_INFO {
              pwszContainerName: container.as_mut_ptr(),
              pwszProvName: provider.as_mut_ptr(),
              ..CRYPT_KEY_PROV_INFO::default()
            };
            let info = (&raw const info).cast();
            assert_ne!(
              CertSetCertificateContextProperty(added, CERT_KEY_PROV_INFO_PROP_ID, 0, info),
              0,
              "no key"
            );
          }
          CertFreeCertificateContext(added);
        }
      }
      Store(store)
    }
  }
}

#[cfg(test)]
#[path = "cards/tests.rs"]
mod tests;
