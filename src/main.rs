mod error;
use anyhow::Result;
use clap::{Parser, Subcommand};
use error::Error;
use std::fs;
use std::path::PathBuf;

const DEFAULT_CRED_PATH: &str = "/tmp/vpn-wrapper/openvpn.auth";

#[derive(Parser)]
struct Args {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    Auth { path: Option<PathBuf> },
    Connect,
    Stop,
    Status,
}

struct Credentials {
    username: String,
    password: String,
}

impl Credentials {
    fn from_path(path: PathBuf) -> Result<Credentials, Error> {
        let contents = fs::read_to_string(path)?;
        let mut lines = contents.lines();

        let username = lines.next().ok_or(Error::InvalidAuthFile)?.to_string();
        let password = lines.next().ok_or(Error::InvalidAuthFile)?.to_string();

        Ok(Credentials { username, password })
    }
}

fn main() -> Result<()> {
    let args = Args::parse();
    match args.command {
        Commands::Auth { path } => {
            let creds = auth(path)?;
            println!("authenticated as {}:{}", creds.username, creds.password);
            let _ = save_creds(&creds);
        }
        Commands::Connect => println!("connect"),
        Commands::Stop => println!("stop"),
        Commands::Status => println!("status"),
    }
    Ok(())
}

fn auth(path: Option<PathBuf>) -> Result<Credentials, Error> {
    let credentials: Result<Credentials, Error> = match path {
        Some(p) => load_creds(p),
        None => load_creds(PathBuf::from(DEFAULT_CRED_PATH)),
    };
    credentials
}

fn load_creds(path: PathBuf) -> Result<Credentials, Error> {
    let path = PathBuf::from(path);
    let credentials: Credentials = Credentials::from_path(path)?;

    Ok(credentials)
}

fn save_creds(credentials: &Credentials) -> Result<(), Error> {
    let contents = format!("{}\n{}\n", credentials.username, credentials.password);
    fs::write(DEFAULT_CRED_PATH, contents)?;
    Ok(())
}
