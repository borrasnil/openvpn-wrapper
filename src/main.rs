mod error;

use error::Error;
use clap::{Parser, Subcommand};
use std::sync::LazyLock;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
enum Commands {
        // The difference between connect and start is that
        // connect can take a config path, start uses the 
        // default or last config file provided by the user.
	Auth,
	Connect {
                path: String
        },
	Start,
        Stop,
        Status,
}

#[derive(Debug, Parser)]
#[command(name = "vpn", version, about = "A openvpn config file wrapper")]
struct Cli {
	#[command(subcommand)]
	command: Commands,
}

struct App {
        configs: Vec<PathBuf>,
        last_config: Option<PathBuf>
}

impl App {
        const DEFAULT_PATH: LazyLock<PathBuf> = LazyLock::new(|| {
                let mut path: PathBuf = dirs::config_dir().expect("config dir not found"); 
                path.push("openvpn-wrapper");
                path
        });

        fn connect(&self, path: PathBuf) {
                todo!();
        }

        fn start(&self) {
                match self.last_config {
                        Some(ref path) => self.connect(path.to_path_buf()),
                        None => todo!(),
                }
        }
}

fn main() {
        let args = Cli::parse();

        match args.command {
                Commands::Auth => {
                        // Ask for user and password on stdin
                        println!("Default path {:?}", App::DEFAULT_PATH);
                }
                Commands::Connect { path } => {
                        println!("Connect: {}", path);
                }
                Commands::Start => {
                        println!("Start");
                }
                Commands::Stop => {
                        println!("Stop");
                }
                Commands::Status => {
                        println!("Status");
                }
        }
}
