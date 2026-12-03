use std::path::PathBuf;

use gp_protocol::CertificateReason;
use webkit6::gio;
use webkit6::gio::prelude::*;

use crate::end::note;

pub fn reason(flags: gio::TlsCertificateFlags) -> CertificateReason {
  use gio::TlsCertificateFlags as F;
  if flags.contains(F::EXPIRED) {
    CertificateReason::Expired
  } else if flags.contains(F::NOT_ACTIVATED) {
    CertificateReason::NotYetValid
  } else if flags.contains(F::BAD_IDENTITY) {
    CertificateReason::HostnameMismatch
  } else if flags.contains(F::UNKNOWN_CA) {
    CertificateReason::Untrusted
  } else {
    CertificateReason::Invalid
  }
}

/// The host CA bundles of the request: a chain WebKit rejected is checked against them once per host, for the
/// Flatpak runtime whose system trust store can come up empty.
pub struct Bundles(Vec<gio::TlsFileDatabase>);

impl Bundles {
  pub fn load(files: &[PathBuf]) -> Self {
    Self(
      files
        .iter()
        .filter_map(|file| match gio::TlsFileDatabase::new(file) {
          Ok(database) => {
            note!("CA bundle {} loaded", file.display());
            Some(database)
          }
          Err(err) => {
            note!("CA bundle {} skipped: {err}", file.display());
            None
          }
        })
        .collect(),
    )
  }

  pub fn trust(&self, certificate: &gio::TlsCertificate, host: &str) -> bool {
    let identity = gio::NetworkAddress::new(host, 443);
    self.0.iter().any(|database| {
      database
        .verify_chain(
          certificate,
          gio::TLS_DATABASE_PURPOSE_AUTHENTICATE_SERVER,
          Some(&identity),
          None::<&gio::TlsInteraction>,
          gio::TlsDatabaseVerifyFlags::NONE,
          None::<&gio::Cancellable>,
        )
        .is_ok_and(|flags| flags.is_empty())
    })
  }

  pub fn is_empty(&self) -> bool {
    self.0.is_empty()
  }
}

#[cfg(test)]
mod tests {
  use gio::TlsCertificateFlags as F;

  use super::*;

  #[test]
  fn reasons_in_order() {
    assert_eq!(reason(F::EXPIRED | F::UNKNOWN_CA), CertificateReason::Expired);
    assert_eq!(
      reason(F::NOT_ACTIVATED | F::BAD_IDENTITY),
      CertificateReason::NotYetValid
    );
    assert_eq!(
      reason(F::BAD_IDENTITY | F::UNKNOWN_CA),
      CertificateReason::HostnameMismatch
    );
    assert_eq!(reason(F::UNKNOWN_CA), CertificateReason::Untrusted);
    assert_eq!(reason(F::REVOKED), CertificateReason::Invalid);
    assert_eq!(reason(F::GENERIC_ERROR | F::INSECURE), CertificateReason::Invalid);
  }
}
