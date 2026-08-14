use std::path::PathBuf;
use thiserror::Error;

#[allow(dead_code)]
#[derive(Error, Debug)]
pub enum Error {
    #[error("Invalid Path: {0}")]
    InvalidPath(PathBuf),

    #[error("I/O error")]
    Io(#[from] std::io::Error),

    #[error("Invalid auth file")]
    InvalidAuthFile,

    #[error("Unknown country")]
    UnknownCountry,

    #[error("Invalid config file")]
    InvalidConfigFile,

    #[error("No configuration directory found")]
    ConfigDirUnavailable,

    #[error("No valid config files found")]
    NoConfigsFound,

    #[error("Invalid protocol")]
    InvalidProtocol,
}
