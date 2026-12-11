mod error;
mod daemon;

use daemon::run;
use error::Error;
use clap::{Parser, Subcommand};
use std::sync::LazyLock;
use std::path::PathBuf;
use std::time::Duration;
use std::process::Stdio;
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use tokio::net::UnixStream;

#[derive(Debug, Subcommand)]
enum Commands {
        /// The difference between connect and start
        /// is that start uses a random config.
	Auth,
	Connect { path: String },
	Start,
        Stop,
        Status,
        #[command(hide=true)]
        __Daemon,
}

#[derive(Debug, Parser)]
#[command(name = "vpn", version, about = "A openvpn config file wrapper")]
struct Cli {
	#[command(subcommand)]
	command: Commands,
}

#[derive(Debug)]
struct App {
        configs: Vec<PathBuf>,
        sock: PathBuf,
}

impl App {
        const CONFIG_PATH: LazyLock<PathBuf> = LazyLock::new(|| {
                let mut path: PathBuf = dirs::config_dir().expect("config dir not found"); 
                path.push("openvpn-wrapper");
                path
        });

        fn new() -> Result<App, Error> {
                let configs: Vec<PathBuf> = std::fs::read_dir(&*App::CONFIG_PATH)
                        .expect("failed rading config dir")
                        .flatten()
                        .map(|c| c.path())
                        .collect();

                let dir: PathBuf = match dirs::runtime_dir() {
                        Some(d) => {
                                d.join("openpvn-wrapper");
                                d
                        }
                        None => PathBuf::from(format!("/tpm/openvpn-wrapper-{}", nix::unistd::getuid())),
                };

                std::fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(&dir)
                        .map_err(|_| Error::SocketBuildError);

                Ok(App { configs, sock: dir.join("vpn.sock") })
        }

        /// Connect using provided config path
        fn connect(&self, path: PathBuf) {
                todo!();
        }

        /// Connect randomly to a config
        fn start(&self) {
                todo!();
        }

        fn stop(&self) {
                todo!();
        }

        fn status(&self) {
                todo!();
        }
}

/// If daemon is not running spawn it.
async fn connect_or_spawn(sock: &PathBuf) -> Result<UnixStream, Error> {
        // Try connecting to the socket, if it exists
        // the daemon exists too, no need to continue.
        if let Ok(s) = UnixStream::connect(sock).await {
                return Ok(s);
        }


        let mut cmd = std::process::Command::new(std::env::current_exe()?);
        cmd.arg("__daemon")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());

        // Detach from the terminal so the daemon survives the CLI exit
        unsafe {
                cmd.pre_exec(|| {
                        nix::unistd::setsid().map_err(std::io::Error::from)?;
                        Ok(())
                });
        }
        cmd.spawn()?;

        for _ in 0..40 {
                tokio::time::sleep(Duration::from_millis(50)).await;
                if let Ok(s) = UnixStream::connect(sock).await {
                        return Ok(s);
                }
        }

        Err(Error::SocketConnectionError)
}

#[tokio::main(flavor="current_thread")]
async fn main() -> anyhow::Result<()> {
        let args = Cli::parse();
        let app = App::new()?;

        if let Commands::__Daemon = args.command {
                daemon::run(&app.sock).await?;
                return Ok(());
        }

        let stream = connect_or_spawn(&app.sock).await?;

        match args.command {
                Commands::Auth => {
                        // Ask for user and password on stdin
                        println!("Default path {:?}", App::CONFIG_PATH);
                }
                Commands::Connect { path } => {
                        println!("Connect: {}", path);
                }
                Commands::Start => {
                        println!("{:?}", app);
                }
                Commands::Stop => {
                        println!("Stop");
                }
                Commands::Status => {
                        println!("Status");
                }
                Commands::__Daemon => unreachable!(),
        }

        Ok(())
}
