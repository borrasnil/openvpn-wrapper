use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
	#[error("config '{0}' not found")]
	ConfigNotFound(String),

	#[error("no last used config was found")]
	NoLastConfig(String),

	#[error("could not access config file {1:?}: {0}")]
	Io(std::io::Error, PathBuf),
}
