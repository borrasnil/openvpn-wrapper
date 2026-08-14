pub mod cli;
pub mod core;
pub mod error;

pub use error::Error;

use std::path::PathBuf;

pub fn app_config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("vpn-wrapper"))
}

pub fn default_cred_path() -> Option<PathBuf> {
    app_config_dir().map(|dir| dir.join("openvpn.auth"))
}
