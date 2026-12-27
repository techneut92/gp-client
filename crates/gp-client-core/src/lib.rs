//! UI-independent core of GP Client: config, vault, identities, backend client and session.

pub mod config;
pub mod identity;
#[cfg_attr(windows, path = "windows/notify.rs")]
pub mod notify;
pub mod paths;
pub mod ping;
pub mod session;
#[cfg_attr(windows, path = "windows/single_instance.rs")]
pub mod single_instance;
pub mod sso;
pub mod system;
pub mod vault;

#[cfg(any(windows, test))]
#[path = "windows/adapters.rs"]
mod adapters;
#[cfg_attr(windows, path = "windows/autostart.rs")]
mod autostart;
mod backend;
#[cfg(any(windows, test))]
#[path = "windows/card_keys.rs"]
mod card_keys;
mod card_pins;
#[cfg(windows)]
#[path = "windows/cards.rs"]
mod cards;
#[cfg(windows)]
#[path = "windows/edition.rs"]
mod edition;
#[cfg(windows)]
#[path = "windows/elevated.rs"]
mod elevated;
mod handle;
mod import;
#[cfg(windows)]
#[path = "windows/installer.rs"]
mod installer;
mod keyring;
#[cfg_attr(
  windows,
  allow(dead_code, reason = "Windows lists the certificates itself, see `cards`")
)]
mod pkcs11;
mod runtime;
#[cfg(windows)]
#[path = "windows/service.rs"]
mod service;
#[cfg(unix)]
mod tiling;

pub use gp_protocol as protocol;
pub use handle::CoreHandle;
#[cfg(any(test, feature = "test-support"))]
pub use handle::{Held, Sent};
pub use import::ImportError;
pub use pkcs11::CertInfo;
#[cfg(windows)]
pub use runtime::Trust;
pub use runtime::{Bus, Core, CoreOptions};
pub use zeroize::Zeroizing;

/// The app id: desktop file, Flatpak, Wayland app id, keyring service and single-instance socket.
pub const APP_ID: &str = "io.github.techneut92.GPClient";
