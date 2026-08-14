use anyhow::Result;
use clap::Parser;
use std::path::PathBuf;
use vpn::DEFAULT_CRED_PATH;
use vpn::cli::{Args, Commands};
use vpn::core::auth::{auth, save_creds};
use vpn::core::config::ConfigFile;
use vpn::core::connect::connect;

fn main() -> Result<()> {
    let args = Args::parse();
    match args.command {
        Commands::Auth { path } => {
            let creds = auth(path)?;
            println!("authenticated as {}", creds.username);
            save_creds(&creds)?;
        }
        Commands::Connect => {
            println!("connect");
            let config: ConfigFile = connect(PathBuf::from(DEFAULT_CRED_PATH));
            println!("Country: {}", config.country);
            println!("Route: {}", config.route);
            println!("Protocol: {:?}", config.protocol);
        }
        Commands::Stop => println!("stop"),
        Commands::Status => println!("status"),
    }
    Ok(())
}
