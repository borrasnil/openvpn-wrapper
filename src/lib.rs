pub mod cli;
pub mod core;
pub mod error;

pub use error::Error;
pub const DEFAULT_CRED_PATH: &str = "/tmp/vpn-wrapper/openvpn.auth";
