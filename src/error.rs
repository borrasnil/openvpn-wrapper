use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("config '{0}' not found")]
    ConfigNotFound(String),

    #[error("config dir not found")]
    ConfigDirNotFound,

    #[error("no .ovpn configs found in '{0}'; add a config file there")]
    NoConfigs(String),

    #[error("failed to create socket")]
    SocketBuild,

    #[error("failed to start daemon")]
    DaemonSpawnFailed,

    #[error("authentication required; run 'vpn auth' first")]
    NeedAuth,

    #[error("daemon closed the connection")]
    ConnectionClosed,

    #[error("invalid response from daemon")]
    BadDaemonResponse,

    #[error("failed to connect")]
    ConnectFailed,

    #[error("username must not be empty")]
    UsernameEmpty,

    #[error("{0}")]
    Daemon(String),

    #[error("failed to stop daemon")]
    DaemonStopFailed,

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
