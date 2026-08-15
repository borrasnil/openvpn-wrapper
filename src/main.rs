use anyhow::Result;
use clap::Parser;
use vpn::cli::{Args, Commands};
use vpn::core::auth::{auth, save_creds};
use vpn::core::connect::connect;
use vpn::core::stop::stop;

fn main() -> Result<()> {
    let args = Args::parse();
    match args.command {
        Commands::Auth { path } => {
            let creds = auth(path)?;
            println!("authenticated as {}", creds.username);
            save_creds(&creds)?;
        }
        Commands::Connect => {
            let config = connect()?;
            let country = config.country;
            let route = config.route;
            println!("Country: {:?}", country);
            println!("Route: {:?}", route);
            println!("Protocol: {:?}", config.protocol);
        }
        Commands::Stop => {
            stop();
            println!("stop")
        }
        Commands::Status => println!("status"),
    }
    Ok(())
}
