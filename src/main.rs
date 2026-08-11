use anyhow::Result;
use clap::Parser;
use vpn::cli::{Args, Commands};
use vpn::core::auth::{auth, save_creds};

fn main() -> Result<()> {
    let args = Args::parse();
    match args.command {
        Commands::Auth { path } => {
            let creds = auth(path)?;
            println!("authenticated as {}", creds.username);
            save_creds(&creds)?;
        }
        Commands::Connect => println!("connect"),
        Commands::Stop => println!("stop"),
        Commands::Status => println!("status"),
    }
    Ok(())
}
