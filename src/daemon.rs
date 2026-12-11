use crate::error::Error;
use zeroize::{Zeroize, ZeroizeOnDrop};
use std::path::PathBuf;

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
struct Creds {
        user: String,
        pass: String,
}

struct State {
        // Holds the openvpn process
        creds: Option<Creds>,
        child: Option<tokio::process::Child>,
        config: Option<PathBuf>,
}

pub async fn run(sock: &PathBuf) -> Result<(), Error> {
        todo!();
}
