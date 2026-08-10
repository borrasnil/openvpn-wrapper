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
}
