use clap::{Parser, Subcommand};

#[derive(Debug, Subcommand)]
enum Commands {
        // The difference between connect and start is that
        // connect can take a config path, start uses the 
        // default or last config file provided by the user.
	Auth,
	Connect {
                #[arg(short, long)]
                path: String
        },
	Start,
        Stop,
        Status,
}

#[derive(Debug, Parser)]
#[command(name = "vpn", version, about = "A simple openvpn config file wrapper")]
struct Cli {
	#[command(subcommand)]
	command: Commands,
}

fn main() {
        let args = Cli::parse();

        match args.command {
                Commands::Auth => {
                        println!("Auth");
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
