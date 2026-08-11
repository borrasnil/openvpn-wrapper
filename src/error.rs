use std::path::{Path, PathBuf};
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

    #[error("Unkown country")]
    UnknownCountry,

    #[error("Invalid config file")]
    InvalidConfigFile,

    #[error("Invalid protocol")]
    InvalidProtocol,
}
