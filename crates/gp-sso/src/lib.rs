//! The version, the sign-in contract types, the callback, HTML and header parsers, and the check of a proxy, shared by
//! GP Client and its sign-in helper.
//!
//! No I/O: the helper and the GUI's browser flow feed it what they read, so both paths parse identically.

pub mod contract;
mod parse;
pub mod proxy;

pub use parse::{
  Field, InvalidReason, MAX_CALLBACK_LEN, MAX_STATUS_LEN, MAX_TOKEN_LEN, MAX_VALUE_LEN, ParseError, is_callback_uri,
  parse_callback, parse_headers, parse_html,
};

/// The version of GP Client and its sign-in helper: `X.Y.Z`, and `X.Y.Z-rc.N` in a release candidate.
pub const APP_VERSION: &str = env!("APP_VERSION");
