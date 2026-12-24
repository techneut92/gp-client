//! Sign-in contract types, the callback, HTML and header parsers, and the check of a proxy, shared by GP Client and
//! its sign-in helper.
//!
//! No I/O: the helper and the GUI's browser flow feed it what they read, so both paths parse identically.

pub mod contract;
mod parse;
pub mod proxy;

pub use parse::{
  Field, InvalidReason, MAX_CALLBACK_LEN, MAX_STATUS_LEN, MAX_TOKEN_LEN, MAX_VALUE_LEN, ParseError, is_callback_uri,
  parse_callback, parse_headers, parse_html,
};
