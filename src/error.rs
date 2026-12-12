use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
	#[error("config '{0}' not found")]
	ConfigNotFound(String),

	#[error("failed to create socket")]
	SocketBuildError,

	#[error("failed to connect to socket")]
	SocketConnectionError,

	#[error("io error: {0}")]
	Io(#[from] std::io::Error),

        #[error("json error: {0}")]
        Json(#[from] serde_json::Error),
}
