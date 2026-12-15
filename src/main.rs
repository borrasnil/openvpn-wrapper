mod daemon;
mod error;
mod protocol;

use clap::{Parser, Subcommand};
use error::Error;
use protocol::{Request, Response};
use std::io::{BufRead, IsTerminal, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tracing::{error, instrument};

#[derive(Debug, Subcommand)]
enum Commands {
    /// The difference between connect and start
    /// is that start uses a random config.
    Auth,
    Connect {
        path: String,
    },
    Start,
    Stop,
    Status,
    /// Stop the daemon.
    Kill,
    #[command(name = "__daemon", hide = true)]
    __Daemon {
        #[arg(hide = true)]
        sock: PathBuf,
        #[arg(hide = true)]
        config_dir: PathBuf,
    },
}

#[derive(Debug, Parser)]
#[command(
    name = "vpn",
    version,
    about = "A openvpn config file wrapper",
    disable_colored_help = true
)]
struct Cli {
    /// Enable debug tracing.
    #[arg(short, long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug)]
struct App {
    config_dir: PathBuf,
    sock: PathBuf,
}

impl App {
    fn config_dir() -> Result<PathBuf, Error> {
        let mut path = dirs::config_dir().ok_or(Error::ConfigDirNotFound)?;
        path.push("openvpn-wrapper");
        Ok(path)
    }

    #[instrument]
    fn new() -> Result<App, Error> {
        let config_dir = Self::config_dir()?;

        // Create the config dir as the CLI user before any sudo spawn,
        // so the user can drop .ovpn files straight into it.
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&config_dir)?;

        let dir: PathBuf = match dirs::runtime_dir() {
            Some(d) => d.join("openvpn-wrapper"),
            None => PathBuf::from(format!("/tmp/openvpn-wrapper-{}", nix::unistd::getuid())),
        };

        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|_| Error::SocketBuild)?;

        Ok(App {
            config_dir,
            sock: dir.join("vpn.sock"),
        })
    }
}

/// Build the sudo command that starts the daemon.
///
/// Stdio stays inherited so sudo can prompt for its password on the
/// terminal. The daemon detaches itself after sudo execs it. See
/// `daemon::detach`.
#[instrument]
fn daemon_spawn_command(exe: &Path, sock: &Path, config_dir: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new("sudo");
    cmd.arg(exe).arg("__daemon").arg(sock).arg(config_dir);
    cmd
}

/// If daemon is not running spawn it through sudo.
#[instrument]
async fn connect_or_spawn(sock: &PathBuf, config_dir: &PathBuf) -> Result<UnixStream, Error> {
    // Try connecting to the socket, if it exists
    // the daemon exists too, no need to continue.
    if let Ok(s) = UnixStream::connect(sock).await {
        return Ok(s);
    }

    let exe = std::env::current_exe()?;
    let mut child = daemon_spawn_command(&exe, sock, config_dir).spawn()?;

    // Sudo may prompt for a password first. Keep polling the socket
    // while the sudo child lives, up to 60 seconds for password typing.
    // If the child exits before the socket accepts, fail at once.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(s) = UnixStream::connect(sock).await {
            return Ok(s);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                error!(status = %status, sock = %sock.display(), "daemon spawn exited before socket ready");
                return Err(Error::DaemonSpawnFailed);
            }
            Ok(None) => {}
            Err(e) => return Err(e.into()),
        }
        if tokio::time::Instant::now() >= deadline {
            error!(sock = %sock.display(), "timed out waiting for daemon socket");
            return Err(Error::DaemonSpawnFailed);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Tracing stays off by default. It turns on in debug builds, with
/// `-v`, or when `RUST_LOG` sets a filter. Returns whether tracing is on,
/// so `main` can pick tracing errors or a plain user-facing error.
fn init_tracing(verbose: bool) -> bool {
    // An empty RUST_LOG parses as an all-off filter. Treat it as unset.
    let env_filter = match std::env::var("RUST_LOG") {
        Ok(value) if !value.trim().is_empty() => {
            tracing_subscriber::EnvFilter::try_from_default_env().ok()
        }
        _ => None,
    };
    let filter = if let Some(filter) = env_filter {
        Some(filter)
    } else if verbose || cfg!(debug_assertions) {
        Some(tracing_subscriber::EnvFilter::new("debug"))
    } else {
        None
    };
    match filter {
        // No ANSI styling in tracing output. Escape codes interfere
        // with zsh prompt redraw around sudo password prompts.
        Some(filter) => {
            let _ = tracing_subscriber::fmt()
                .with_ansi(false)
                .with_env_filter(filter)
                .try_init();
            true
        }
        None => false,
    }
}

/// One persistent daemon connection for a CLI invocation.
struct Client {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    fn new(stream: UnixStream) -> Self {
        let (reader, writer) = stream.into_split();
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }

    #[instrument(skip_all)]
    async fn request(&mut self, request: &Request) -> Result<Response, Error> {
        let payload = serde_json::to_string(request)?;
        self.writer.write_all(payload.as_bytes()).await?;
        self.writer.write_all(b"\n").await?;
        self.writer.flush().await?;

        let mut line = String::new();
        let read = self.reader.read_line(&mut line).await?;
        if read == 0 {
            return Err(Error::ConnectionClosed);
        }
        serde_json::from_str(line.trim_end()).map_err(|_| Error::BadDaemonResponse)
    }

    #[instrument(skip_all)]
    async fn expect_ok(&mut self, request: &Request) -> Result<(), Error> {
        match self.request(request).await? {
            Response::Ok => Ok(()),
            Response::NeedAuth => Err(Error::NeedAuth),
            Response::Err(message) => Err(Error::Daemon(message)),
            Response::Status { .. } => Err(Error::BadDaemonResponse),
        }
    }

    #[instrument(skip_all)]
    async fn request_status(&mut self) -> Result<(bool, Option<PathBuf>, Option<u32>), Error> {
        match self.request(&Request::Status).await? {
            Response::Status {
                connected,
                config,
                pid,
            } => Ok((connected, config, pid)),
            Response::NeedAuth => Err(Error::NeedAuth),
            Response::Err(message) => Err(Error::Daemon(message)),
            Response::Ok => Err(Error::BadDaemonResponse),
        }
    }
}

#[instrument(skip_all)]
async fn auth_with_credentials(
    client: &mut Client,
    user: String,
    pass: String,
) -> Result<String, Error> {
    if user.trim().is_empty() {
        return Err(Error::UsernameEmpty);
    }
    client.expect_ok(&Request::Auth { user, pass }).await?;
    Ok("Credentials stored.".to_string())
}

/// Restores terminal echo on drop.
struct EchoGuard {
    original: nix::sys::termios::Termios,
}

impl EchoGuard {
    fn new() -> Result<Self, Error> {
        let stdin = std::io::stdin();
        let fd = stdin.as_fd();
        let original = nix::sys::termios::tcgetattr(fd).map_err(std::io::Error::from)?;
        let mut hidden = original.clone();
        hidden
            .local_flags
            .remove(nix::sys::termios::LocalFlags::ECHO);
        nix::sys::termios::tcsetattr(fd, nix::sys::termios::SetArg::TCSANOW, &hidden)
            .map_err(std::io::Error::from)?;
        Ok(Self { original })
    }
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        let _ = nix::sys::termios::tcsetattr(
            std::io::stdin().as_fd(),
            nix::sys::termios::SetArg::TCSANOW,
            &self.original,
        );
    }
}

fn trim_password_end(value: &str) -> String {
    value.trim_end_matches(['\r', '\n']).to_string()
}

#[instrument(skip_all)]
fn read_password() -> Result<String, Error> {
    eprint!("Password: ");
    std::io::stderr().flush()?;

    let mut password = String::new();
    if std::io::stdin().is_terminal() {
        let guard = EchoGuard::new()?;
        let result = std::io::stdin().lock().read_line(&mut password);
        drop(guard);
        result?;
        eprintln!();
    } else {
        std::io::stdin().lock().read_line(&mut password)?;
    }
    Ok(trim_password_end(&password))
}

#[instrument(skip_all)]
async fn auth_cmd(client: &mut Client) -> Result<String, Error> {
    eprint!("Username: ");
    std::io::stderr().flush()?;
    let mut username = String::new();
    std::io::stdin().lock().read_line(&mut username)?;
    let username = username.trim().to_string();
    if username.is_empty() {
        return Err(Error::UsernameEmpty);
    }
    let password = read_password()?;
    auth_with_credentials(client, username, password).await
}

fn absolutize(path: &Path, cwd: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    }
}

#[instrument(skip_all)]
async fn connect_cmd(client: &mut Client, path: &Path, cwd: &Path) -> Result<String, Error> {
    let absolute = absolutize(path, cwd);
    client
        .expect_ok(&Request::Connect { path: absolute })
        .await?;
    Ok("Connected.".to_string())
}

#[instrument(skip_all)]
async fn start_cmd(client: &mut Client) -> Result<String, Error> {
    client.expect_ok(&Request::Start).await?;
    let (connected, config, _) = client.request_status().await?;
    match (connected, config) {
        (true, Some(config)) => Ok(format!("Connected using {}.", config.display())),
        _ => Err(Error::ConnectFailed),
    }
}

#[instrument(skip_all)]
async fn stop_cmd(client: &mut Client) -> Result<String, Error> {
    let (connected, _, _) = client.request_status().await?;
    if !connected {
        return Ok("Not connected.".to_string());
    }
    client.expect_ok(&Request::Stop).await?;
    Ok("Stopped.".to_string())
}

fn format_status(connected: bool, config: Option<PathBuf>, pid: Option<u32>) -> String {
    if !connected {
        return "Status: disconnected".to_string();
    }
    let mut out = String::from("Status: connected");
    if let Some(config) = config {
        out.push_str(&format!("\nConfig: {}", config.display()));
    }
    if let Some(pid) = pid {
        out.push_str(&format!("\nPID: {pid}"));
    }
    out
}

#[instrument(skip_all)]
async fn status_cmd(client: &mut Client) -> Result<String, Error> {
    let (connected, config, pid) = client.request_status().await?;
    Ok(format_status(connected, config, pid))
}

#[instrument]
fn read_pidfile(sock: &Path) -> Option<u32> {
    std::fs::read_to_string(sock.with_extension("pid"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

#[instrument]
fn pid_alive(pid: u32) -> bool {
    match nix::sys::signal::kill(
        nix::unistd::Pid::from_raw(pid as i32),
        None::<nix::sys::signal::Signal>,
    ) {
        Ok(()) => true,
        Err(nix::errno::Errno::EPERM) => true,
        Err(_) => false,
    }
}

#[instrument]
fn sudo_kill_command(pid: u32) -> std::process::Command {
    let mut cmd = std::process::Command::new("sudo");
    cmd.arg("kill").arg("-TERM").arg(pid.to_string());
    cmd
}

#[instrument]
async fn sudo_kill(pid: u32) -> Result<(), Error> {
    let status = sudo_kill_command(pid).spawn()?.wait()?;
    if !status.success() {
        return Err(Error::DaemonStopFailed);
    }
    for _ in 0..100 {
        if !pid_alive(pid) {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(Error::DaemonStopFailed)
}

#[instrument(skip_all)]
async fn kill_with_client(client: &mut Client, sock: &Path) -> Result<String, Error> {
    match client.expect_ok(&Request::Kill).await {
        Ok(()) => Ok("Daemon stopped.".to_string()),
        Err(Error::Daemon(message)) => match read_pidfile(sock) {
            Some(pid) => {
                sudo_kill(pid).await?;
                Ok("Daemon stopped.".to_string())
            }
            None => Err(Error::Daemon(message)),
        },
        Err(Error::ConnectionClosed) => match read_pidfile(sock) {
            Some(pid) if !pid_alive(pid) => Ok("Daemon stopped.".to_string()),
            _ => Err(Error::ConnectionClosed),
        },
        Err(e) => Err(e),
    }
}

#[instrument]
async fn kill_cmd(sock: &Path) -> Result<String, Error> {
    match UnixStream::connect(sock).await {
        Ok(stream) => {
            let mut client = Client::new(stream);
            kill_with_client(&mut client, sock).await
        }
        Err(_) => Ok("Daemon is not running.".to_string()),
    }
}

#[instrument]
async fn run(args: Cli) -> anyhow::Result<()> {
    if let Commands::__Daemon { sock, config_dir } = args.command {
        daemon::run(&sock, config_dir).await?;
        return Ok(());
    }

    let app = App::new()?;

    let output = match args.command {
        Commands::Auth => {
            let stream = connect_or_spawn(&app.sock, &app.config_dir).await?;
            auth_cmd(&mut Client::new(stream)).await?
        }
        Commands::Connect { path } => {
            let stream = connect_or_spawn(&app.sock, &app.config_dir).await?;
            let cwd = std::env::current_dir()?;
            connect_cmd(&mut Client::new(stream), Path::new(&path), &cwd).await?
        }
        Commands::Start => {
            let stream = connect_or_spawn(&app.sock, &app.config_dir).await?;
            start_cmd(&mut Client::new(stream)).await?
        }
        Commands::Stop => {
            let stream = connect_or_spawn(&app.sock, &app.config_dir).await?;
            stop_cmd(&mut Client::new(stream)).await?
        }
        Commands::Status => {
            let stream = connect_or_spawn(&app.sock, &app.config_dir).await?;
            status_cmd(&mut Client::new(stream)).await?
        }
        Commands::Kill => kill_cmd(&app.sock).await?,
        Commands::__Daemon { .. } => unreachable!(),
    };
    println!("{output}");

    Ok(())
}

fn main() {
    let args = Cli::parse();

    // Daemonize before any runtime or tracing subscriber exists. The
    // fork parent waits for the socket, then exits. The fork child
    // detaches and continues into the runtime below.
    if let Commands::__Daemon { sock, .. } = &args.command
        && let daemon::Daemonize::Exit(code) = daemon::daemonize(sock)
    {
        std::process::exit(code);
    }

    let tracing_on = init_tracing(args.verbose);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let result = match runtime {
        Ok(runtime) => runtime.block_on(run(args)),
        Err(e) => Err(e.into()),
    };
    if let Err(e) = result {
        if tracing_on {
            error!(error = %e, "command failed");
        } else {
            eprintln!("error: {e:#}");
        }
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 003 spawn shape: sudo runs the daemon binary on the terminal with
    // socket and config dir arguments. Stdio inheritance is the std
    // default, so sudo can prompt. Detach happens in the daemon itself.
    #[test]
    fn daemon_spawn_command_uses_sudo_with_daemon_args() {
        let cmd = daemon_spawn_command(
            Path::new("/usr/local/bin/vpn"),
            Path::new("/tmp/openvpn-wrapper-501/vpn.sock"),
            Path::new("/tmp/openvpn-wrapper-501/configs"),
        );
        assert_eq!(cmd.get_program(), "sudo");
        let args: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "/usr/local/bin/vpn",
                "__daemon",
                "/tmp/openvpn-wrapper-501/vpn.sock",
                "/tmp/openvpn-wrapper-501/configs",
            ]
        );
    }

    type Received = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    async fn fake_daemon(stream: UnixStream, responses: Vec<Response>, received: Received) {
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();
        for response in responses {
            match lines.next_line().await {
                Ok(Some(line)) => received.lock().expect("received lock").push(line),
                _ => return,
            }
            let payload = serde_json::to_string(&response).expect("serialize response");
            if writer.write_all(payload.as_bytes()).await.is_err()
                || writer.write_all(b"\n").await.is_err()
            {
                return;
            }
        }
    }

    fn client_and_fake(
        responses: Vec<Response>,
    ) -> (Client, tokio::task::JoinHandle<()>, Received) {
        let (client_stream, daemon_stream) = UnixStream::pair().expect("socket pair");
        let received: Received = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let task = tokio::spawn(fake_daemon(
            daemon_stream,
            responses,
            std::sync::Arc::clone(&received),
        ));
        (Client::new(client_stream), task, received)
    }

    fn received_requests(received: &Received) -> Vec<Request> {
        received
            .lock()
            .expect("received lock")
            .iter()
            .map(|line| serde_json::from_str(line).expect("parse recorded request"))
            .collect()
    }

    // AC-1 core flow. Prompt echo behaviour is covered by the PTY check.
    #[tokio::test]
    async fn auth_sends_credentials_and_confirms() {
        let (mut client, task, received) = client_and_fake(vec![Response::Ok]);
        let out = auth_with_credentials(&mut client, "alice".to_string(), "secret".to_string())
            .await
            .expect("auth");
        assert_eq!(out, "Credentials stored.");
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(
            &requests[..],
            [Request::Auth { user, pass }] if user == "alice" && pass == "secret"
        ));
    }

    // AC-2
    #[tokio::test]
    async fn auth_empty_username_sends_nothing() {
        let (mut client, task, received) = client_and_fake(vec![]);
        let err = auth_with_credentials(&mut client, "   ".to_string(), "x".to_string())
            .await
            .expect_err("empty username");
        assert_eq!(err.to_string(), "username must not be empty");
        assert!(received_requests(&received).is_empty());
        let _ = task.await;
    }

    // AC-3, AC-4
    #[tokio::test]
    async fn connect_absolutizes_and_confirms() {
        let (mut client, task, received) = client_and_fake(vec![Response::Ok]);
        let out = connect_cmd(&mut client, Path::new("rel.ovpn"), Path::new("/work/dir"))
            .await
            .expect("connect");
        assert_eq!(out, "Connected.");
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(
            &requests[..],
            [Request::Connect { path }] if path == Path::new("/work/dir/rel.ovpn")
        ));
    }

    // AC-5
    #[tokio::test]
    async fn connect_daemon_error_passes_through() {
        let (mut client, task, _) =
            client_and_fake(vec![Response::Err("already connected".to_string())]);
        let err = connect_cmd(&mut client, Path::new("/x.ovpn"), Path::new("/"))
            .await
            .expect_err("connect should fail");
        assert_eq!(err.to_string(), "already connected");
        let _ = task.await;
    }

    // AC-6
    #[tokio::test]
    async fn connect_needauth_message() {
        let (mut client, task, _) = client_and_fake(vec![Response::NeedAuth]);
        let err = start_cmd(&mut client).await.expect_err("start should fail");
        assert_eq!(
            err.to_string(),
            "authentication required; run 'vpn auth' first"
        );
        let _ = task.await;
    }

    // AC-7
    #[tokio::test]
    async fn start_uses_followup_status_config() {
        let (mut client, task, received) = client_and_fake(vec![
            Response::Ok,
            Response::Status {
                connected: true,
                config: Some(PathBuf::from("/cfg/a.ovpn")),
                pid: Some(4242),
            },
        ]);
        let out = start_cmd(&mut client).await.expect("start");
        assert_eq!(out, "Connected using /cfg/a.ovpn.");
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(&requests[..], [Request::Start, Request::Status]));
    }

    // AC-8
    #[tokio::test]
    async fn start_disconnected_followup_fails() {
        let (mut client, task, _) = client_and_fake(vec![
            Response::Ok,
            Response::Status {
                connected: false,
                config: None,
                pid: None,
            },
        ]);
        let err = start_cmd(&mut client).await.expect_err("start should fail");
        assert_eq!(err.to_string(), "failed to connect");
        let _ = task.await;
    }

    // AC-9
    #[tokio::test]
    async fn stop_connected_sends_stop() {
        let (mut client, task, received) = client_and_fake(vec![
            Response::Status {
                connected: true,
                config: Some(PathBuf::from("/cfg/a.ovpn")),
                pid: Some(7),
            },
            Response::Ok,
        ]);
        let out = stop_cmd(&mut client).await.expect("stop");
        assert_eq!(out, "Stopped.");
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(&requests[..], [Request::Status, Request::Stop]));
    }

    // AC-10
    #[tokio::test]
    async fn stop_idle_sends_no_stop() {
        let (mut client, task, received) = client_and_fake(vec![Response::Status {
            connected: false,
            config: None,
            pid: None,
        }]);
        let out = stop_cmd(&mut client).await.expect("stop idle");
        assert_eq!(out, "Not connected.");
        let _ = task.await;
        assert_eq!(received_requests(&received).len(), 1);
    }

    // AC-11
    #[tokio::test]
    async fn status_connected_format() {
        let (mut client, task, _) = client_and_fake(vec![Response::Status {
            connected: true,
            config: Some(PathBuf::from("/cfg/a.ovpn")),
            pid: Some(4242),
        }]);
        let out = status_cmd(&mut client).await.expect("status");
        assert_eq!(out, "Status: connected\nConfig: /cfg/a.ovpn\nPID: 4242");
        let _ = task.await;
    }

    // AC-12
    #[tokio::test]
    async fn status_disconnected_format() {
        let (mut client, task, _) = client_and_fake(vec![Response::Status {
            connected: false,
            config: None,
            pid: None,
        }]);
        let out = status_cmd(&mut client).await.expect("status");
        assert_eq!(out, "Status: disconnected");
        let _ = task.await;
    }

    // AC-13
    #[tokio::test]
    async fn closed_connection_errors() {
        let (client_stream, daemon_stream) = UnixStream::pair().expect("socket pair");
        let server = tokio::spawn(async move {
            let (reader, _writer) = daemon_stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            let _ = lines.next_line().await;
            // Close without responding.
        });
        let mut client = Client::new(client_stream);
        let err = status_cmd(&mut client)
            .await
            .expect_err("closed connection");
        assert_eq!(err.to_string(), "daemon closed the connection");
        let _ = server.await;
    }

    // AC-14
    #[tokio::test]
    async fn malformed_response_errors() {
        let (client_stream, mut daemon_stream) = UnixStream::pair().expect("socket pair");
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            let _ = daemon_stream.write_all(b"garbage\n").await;
        });
        let mut client = Client::new(client_stream);
        let err = status_cmd(&mut client)
            .await
            .expect_err("malformed response");
        assert_eq!(err.to_string(), "invalid response from daemon");
        let _ = server.await;
    }

    // 006 AC-1 client side
    #[tokio::test]
    async fn kill_with_client_ok_stops() {
        let (mut client, task, received) = client_and_fake(vec![Response::Ok]);
        let out = kill_with_client(&mut client, Path::new("/unused/vpn.sock"))
            .await
            .expect("kill");
        assert_eq!(out, "Daemon stopped.");
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(&requests[..], [Request::Kill]));
    }

    // 006 AC-2
    #[tokio::test]
    async fn kill_without_daemon_reports_not_running() {
        let out = kill_cmd(Path::new("/tmp/vpn-kill-test-no-daemon/vpn.sock"))
            .await
            .expect("kill without daemon");
        assert_eq!(out, "Daemon is not running.");
    }

    // 006 AC-4 command shape. The sudo prompt itself is manual.
    #[test]
    fn sudo_kill_command_shape() {
        let cmd = sudo_kill_command(4242);
        assert_eq!(cmd.get_program(), "sudo");
        let args: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["kill", "-TERM", "4242"]);
    }

    #[test]
    fn password_trim_keeps_spaces() {
        assert_eq!(trim_password_end("secret \r\n"), "secret ");
        assert_eq!(trim_password_end("a b\n"), "a b");
        assert_eq!(trim_password_end("\n"), "");
    }
}
