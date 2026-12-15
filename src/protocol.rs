use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
pub enum Request {
    Auth { user: String, pass: String },
    Connect { path: PathBuf },
    Start,
    Stop,
    Status,
    Kill,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Response {
    Ok,
    NeedAuth,
    Status {
        connected: bool,
        config: Option<PathBuf>,
        pid: Option<u32>,
    },
    Err(String),
}
