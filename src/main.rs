mod daemon;
mod error;
mod protocol;

use clap::{Parser, Subcommand};
use error::Error;
use protocol::{Request, Response};
use std::io::{BufRead, IsTerminal, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tracing::{error, info, instrument, warn};

#[derive(Debug, Subcommand)]
enum Commands {
    Auth,
    Connect {
        path: String,
    },
    Start,
    Stop,
    Status,
    Kill,
    #[command(name = "__daemon", hide = true)]
    __Daemon {
        #[arg(hide = true)]
        sock: PathBuf,
        #[arg(hide = true)]
        config_dir: PathBuf,
    },
}

impl Commands {
    fn name(&self) -> &'static str {
        match self {
            Commands::Auth => "auth",
            Commands::Connect { .. } => "connect",
            Commands::Start => "start",
            Commands::Stop => "stop",
            Commands::Status => "status",
            Commands::Kill => "kill",
            Commands::__Daemon { .. } => "__daemon",
        }
    }
}

#[derive(Debug, Parser)]
#[command(name = "vpn", version, about = "A openvpn config file wrapper")]
struct Cli {
    #[arg(short, long, global = true)]
    verbose: bool,
    #[arg(long, global = true, value_enum, default_value_t = clap::ColorChoice::Auto)]
    color: clap::ColorChoice,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug)]
struct App {
    config_dir: PathBuf,
    sock: PathBuf,
}

/// XDG-style config dir on every platform: `$XDG_CONFIG_HOME` when it
/// is absolute, otherwise `$HOME/.config`, joined with `openvpn-wrapper`.
fn xdg_config_dir(xdg: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(xdg) = xdg {
        let path = Path::new(xdg);
        if path.is_absolute() {
            return Some(path.join("openvpn-wrapper"));
        }
    }
    home.map(|home| home.join(".config").join("openvpn-wrapper"))
}

#[cfg(target_os = "macos")]
fn migrate_legacy_config_dir(preferred: &Path) {
    let Some(legacy) = dirs::config_dir().map(|path| path.join("openvpn-wrapper")) else {
        return;
    };
    if legacy == preferred || !legacy.exists() || preferred.exists() {
        return;
    }
    if let Some(parent) = preferred.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        warn!(error = %e, path = %parent.display(), "failed to create config parent for legacy migration");
        return;
    }
    if let Err(e) = std::fs::rename(&legacy, preferred) {
        warn!(error = %e, from = %legacy.display(), to = %preferred.display(), "failed to migrate legacy config dir");
    }
}

impl App {
    fn config_dir() -> Result<PathBuf, Error> {
        let xdg = std::env::var_os("XDG_CONFIG_HOME");
        let home = dirs::home_dir();
        let path =
            xdg_config_dir(xdg.as_deref(), home.as_deref()).ok_or(Error::ConfigDirNotFound)?;
        #[cfg(target_os = "macos")]
        migrate_legacy_config_dir(&path);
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
            .create(&config_dir)
            .map_err(|source| Error::IoAt {
                path: config_dir.display().to_string(),
                source,
            })?;

        let dir: PathBuf = match dirs::runtime_dir() {
            Some(d) => d.join("openvpn-wrapper"),
            None => PathBuf::from(format!("/tmp/openvpn-wrapper-{}", nix::unistd::getuid())),
        };

        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(|source| Error::IoAt {
                path: dir.display().to_string(),
                source,
            })?;

        Ok(App {
            config_dir,
            sock: dir.join("vpn.sock"),
        })
    }
}

/// Elevation programs in preference order. OpenBSD ships doas in
/// base and sudo is an optional port, so doas wins there. Elsewhere
/// sudo is assumed and doas is only a fallback.
#[cfg(target_os = "openbsd")]
const ELEVATION_PROGRAMS: [&str; 2] = ["doas", "sudo"];
#[cfg(not(target_os = "openbsd"))]
const ELEVATION_PROGRAMS: [&str; 2] = ["sudo", "doas"];

fn program_in_path(program: &str, path_var: Option<&std::ffi::OsStr>) -> bool {
    let Some(path_var) = path_var else {
        return false;
    };
    std::env::split_paths(path_var).any(|dir| {
        let candidate = dir.join(program);
        candidate.is_file()
            && candidate
                .metadata()
                .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
    })
}

fn elevation_program_with<'a>(
    programs: &[&'a str],
    mut available: impl FnMut(&str) -> bool,
) -> Option<&'a str> {
    programs.iter().copied().find(|program| available(program))
}

fn elevation_program() -> Option<&'static str> {
    elevation_program_with(&ELEVATION_PROGRAMS, |program| {
        program_in_path(program, std::env::var_os("PATH").as_deref())
    })
}

/// Build the elevation command that starts the daemon.
///
/// Stdio stays inherited so the elevation program can prompt for its
/// password on the terminal. The daemon detaches itself after the
/// elevation program execs it. See `daemon::daemonize`.
#[instrument]
fn daemon_spawn_command(
    exe: &Path,
    sock: &Path,
    config_dir: &Path,
) -> Result<std::process::Command, Error> {
    let program = elevation_program().ok_or(Error::ElevationNotFound)?;
    Ok(daemon_spawn_command_with(program, exe, sock, config_dir))
}

fn daemon_spawn_command_with(
    program: &str,
    exe: &Path,
    sock: &Path,
    config_dir: &Path,
) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg(exe).arg("__daemon").arg(sock).arg(config_dir);
    cmd
}

/// If daemon is not running spawn it through an elevation program.
#[instrument]
async fn connect_or_spawn(sock: &PathBuf, config_dir: &PathBuf) -> Result<UnixStream, Error> {
    // Try connecting to the socket, if it exists
    // the daemon exists too, no need to continue.
    if let Ok(s) = UnixStream::connect(sock).await {
        info!(sock = %sock.display(), "daemon already running");
        return Ok(s);
    }

    let exe = std::env::current_exe()?;
    let mut command = daemon_spawn_command(&exe, sock, config_dir)?;
    info!(sock = %sock.display(), program = %command.get_program().to_string_lossy(), "spawning daemon");
    let mut child = command.spawn()?;

    // The elevation program may prompt for a password first. Keep polling the socket
    // while its child lives, up to 60 seconds for password typing.
    // If the child exits before the socket accepts, fail at once.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        if let Ok(s) = UnixStream::connect(sock).await {
            // Wait briefly for the elevation program to exit. It holds
            // the terminal in raw relay mode while running the daemon
            // parent. Output printed during that window loses its
            // carriage returns and garbles the shell prompt. It exits
            // right after the daemon parent does, which is what just
            // became connectable.
            let spawn_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
            while tokio::time::Instant::now() < spawn_deadline {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) => {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                    Err(_) => break,
                }
            }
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

/// Stderr writer that always emits CRLF line endings.
///
/// While sudo relays through its pty, the real terminal sits in raw
/// mode with ONLCR off. Plain `\n` then moves down without returning
/// the carriage, so tracing lines stack up indented and corrupt the
/// shell prompt. Writing `\r\n` explicitly is harmless on a cooked
/// terminal, where ONLCR turns the `\n` into another `\r\n` at column 0.
struct CrLfWriter {
    prev: Option<u8>,
}

fn translate_crlf(prev: Option<u8>, buf: &[u8]) -> (Vec<u8>, Option<u8>) {
    let mut out = Vec::with_capacity(buf.len() + 1);
    let mut prev = prev;
    for &byte in buf {
        if byte == b'\n' && prev != Some(b'\r') {
            out.push(b'\r');
        }
        out.push(byte);
        prev = Some(byte);
    }
    (out, prev)
}

impl std::io::Write for CrLfWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let (out, prev) = translate_crlf(self.prev, buf);
        self.prev = prev;
        std::io::stderr().lock().write_all(&out)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

/// Tracing stays off by default. It turns on in debug builds, with
/// `-v`, or when `RUST_LOG` sets a filter. Returns whether tracing is on,
/// so `main` can pick tracing errors or a plain user-facing error.
fn apply_color_choice(choice: clap::ColorChoice) {
    match choice {
        clap::ColorChoice::Auto => anstream::ColorChoice::Auto,
        clap::ColorChoice::Always => anstream::ColorChoice::Always,
        clap::ColorChoice::Never => anstream::ColorChoice::Never,
    }
    .write_global();
}

/// Seed the anstream global choice from argv before parsing, so clap
/// help and parse errors honor an explicit `--color` value too. This
/// only reads the flag. Env and TTY detection stay inside anstream.
fn seed_color_choice_from_argv() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for (index, arg) in args.iter().enumerate() {
        if arg == "--" {
            break;
        }
        let value: Option<&str> = if arg == "--color" {
            args.get(index + 1).map(String::as_str)
        } else {
            arg.strip_prefix("--color=")
        };
        if let Some(value) = value {
            if let Ok(choice) = value.parse::<clap::ColorChoice>() {
                apply_color_choice(choice);
            }
            break;
        }
    }
}

fn format_pretty_error(message: &str) -> String {
    let error_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::Red)));
    let message_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlack)));
    format!(
        "{}ERROR:{} {}{}{}",
        error_style.render(),
        error_style.render_reset(),
        message_style.render(),
        message,
        message_style.render_reset()
    )
}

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
            // Span close events make `-v` visible on success paths too.
            // Without them, instrumented functions emit nothing unless
            // they log an event, so a working command looks untraced.
            let _ = tracing_subscriber::fmt()
                .with_ansi(
                    anstream::AutoStream::choice(&std::io::stderr())
                        != anstream::ColorChoice::Never,
                )
                .with_writer(|| CrLfWriter { prev: None })
                .with_span_events(tracing_subscriber::fmt::format::FmtSpan::CLOSE)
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
    Ok("credentials stored.".to_string())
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
    eprint!("Password : ");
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
    eprint!("Username : ");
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

/// The status output for a connection that must be up. This is the
/// same formatting `status_cmd` uses, so connect and start show the
/// one status format and nothing else on success.
#[instrument(skip_all)]
async fn connected_status_output(client: &mut Client) -> Result<String, Error> {
    let (connected, config, pid) = client.request_status().await?;
    match (connected, config) {
        (true, Some(config)) => Ok(format_status_styled(true, Some(config), pid)),
        (true, None) => Err(Error::BadDaemonResponse),
        (false, _) => Err(Error::ConnectFailed),
    }
}

#[instrument(skip_all)]
async fn connect_cmd(client: &mut Client, path: &Path, cwd: &Path) -> Result<String, Error> {
    let absolute = absolutize(path, cwd);
    client
        .expect_ok(&Request::Connect { path: absolute })
        .await?;
    connected_status_output(client).await
}

#[instrument(skip_all)]
async fn start_cmd(client: &mut Client) -> Result<String, Error> {
    client.expect_ok(&Request::Start).await?;
    connected_status_output(client).await
}

#[instrument(skip_all)]
async fn stop_cmd(client: &mut Client) -> Result<String, Error> {
    let (connected, _, _) = client.request_status().await?;
    if !connected {
        return Ok("not connected.".to_string());
    }
    client.expect_ok(&Request::Stop).await?;
    Ok("stopped.".to_string())
}

const STATUS_HEADER_WIDTH: usize = 44;

fn status_dashes(state: &str) -> String {
    let suffix = format!("vpn {}", env!("CARGO_PKG_VERSION"));
    let prefix_len = state.chars().count() + 2;
    let suffix_len = suffix.chars().count() + 2;
    let count = STATUS_HEADER_WIDTH.saturating_sub(prefix_len + suffix_len);
    "─".repeat(count)
}

#[cfg(test)]
fn status_header_plain(state: &str) -> String {
    format!(
        "{state}  {}  vpn {}",
        status_dashes(state),
        env!("CARGO_PKG_VERSION")
    )
}

#[cfg(test)]
fn format_status(connected: bool, config: Option<PathBuf>, pid: Option<u32>) -> String {
    if !connected {
        return "Status : disconnected".to_string();
    }
    let mut lines = vec![status_header_plain("connected")];
    if let Some(config) = config {
        lines.push(format!("  {:<6} : {}", "Config", config.display()));
    }
    if let Some(pid) = pid {
        lines.push(format!("  {:<6} : {}", "PID", pid));
    }
    lines.join("\n")
}

fn styled_segment(style: anstyle::Style, text: &str) -> String {
    format!("{}{}{}", style.render(), text, style.render_reset())
}

fn format_status_styled(connected: bool, config: Option<PathBuf>, pid: Option<u32>) -> String {
    let gray_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightBlack)));
    let white_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::White)));

    if !connected {
        return format!(
            "{}{}",
            styled_segment(gray_style, "Status"),
            styled_segment(white_style, " : disconnected")
        );
    }

    let state_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Ansi(anstyle::AnsiColor::BrightGreen)));
    let pid_style =
        anstyle::Style::new().fg_color(Some(anstyle::Color::Rgb(anstyle::RgbColor(86, 182, 242))));
    let suffix = format!("vpn {}", env!("CARGO_PKG_VERSION"));
    let mut lines = vec![format!(
        "{}  {}  {}",
        styled_segment(state_style, "connected"),
        status_dashes("connected"),
        styled_segment(gray_style, &suffix)
    )];
    if let Some(config) = config {
        lines.push(format!(
            "  {}{}{}",
            styled_segment(gray_style, &format!("{:<6}", "Config")),
            styled_segment(white_style, " : "),
            styled_segment(white_style, &config.display().to_string())
        ));
    }
    if let Some(pid) = pid {
        lines.push(format!(
            "  {}{}{}",
            styled_segment(gray_style, &format!("{:<6}", "PID")),
            styled_segment(white_style, " : "),
            styled_segment(pid_style, &pid.to_string())
        ));
    }
    lines.join("\n")
}

#[instrument(skip_all)]
async fn status_cmd(client: &mut Client) -> Result<String, Error> {
    let (connected, config, pid) = client.request_status().await?;
    Ok(format_status_styled(connected, config, pid))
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
fn elevation_kill_command_with(program: &str, pid: u32) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    cmd.arg("kill").arg("-TERM").arg(pid.to_string());
    cmd
}

#[instrument]
fn elevation_kill_command(pid: u32) -> Result<std::process::Command, Error> {
    let program = elevation_program().ok_or(Error::ElevationNotFound)?;
    Ok(elevation_kill_command_with(program, pid))
}

#[instrument]
async fn elevation_kill(pid: u32) -> Result<(), Error> {
    let status = elevation_kill_command(pid)?.spawn()?.wait()?;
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
        Ok(()) => Ok("daemon stopped.".to_string()),
        Err(Error::Daemon(message)) => match read_pidfile(sock) {
            Some(pid) => {
                elevation_kill(pid).await?;
                Ok("daemon stopped.".to_string())
            }
            None => Err(Error::Daemon(message)),
        },
        Err(Error::ConnectionClosed) => match read_pidfile(sock) {
            Some(pid) if !pid_alive(pid) => Ok("daemon stopped.".to_string()),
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
        Err(_) => Ok("daemon is not running.".to_string()),
    }
}

#[instrument]
async fn run(args: Cli) -> anyhow::Result<()> {
    if let Commands::__Daemon { sock, config_dir } = args.command {
        daemon::run(&sock, config_dir).await?;
        return Ok(());
    }

    let app = App::new()?;
    let command_name = args.command.name();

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
    info!(command = command_name, "command completed");
    anstream::println!("{output}");

    Ok(())
}

fn main() {
    seed_color_choice_from_argv();
    let args = Cli::parse();
    apply_color_choice(args.color);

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
        }
        let message = format!("{e:#}");
        anstream::eprintln!("{}", format_pretty_error(&message));
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 003 spawn shape: the elevation program runs the daemon binary on
    // the terminal with socket and config dir arguments. Stdio
    // inheritance is the std default, so it can prompt. Detach happens
    // in the daemon itself.
    #[test]
    fn daemon_spawn_command_uses_elevation_with_daemon_args() {
        let cmd = daemon_spawn_command_with(
            "doas",
            Path::new("/usr/local/bin/vpn"),
            Path::new("/tmp/openvpn-wrapper-501/vpn.sock"),
            Path::new("/tmp/openvpn-wrapper-501/configs"),
        );
        assert_eq!(cmd.get_program(), "doas");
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
        assert_eq!(out, "credentials stored.");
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
        let (mut client, task, received) = client_and_fake(vec![
            Response::Ok,
            Response::Status {
                connected: true,
                config: Some(PathBuf::from("/work/dir/rel.ovpn")),
                pid: Some(777),
            },
        ]);
        let out = connect_cmd(&mut client, Path::new("rel.ovpn"), Path::new("/work/dir"))
            .await
            .expect("connect");
        assert_eq!(
            strip_ansi(&out),
            format!(
                "{}\n  Config : /work/dir/rel.ovpn\n  PID    : 777",
                expected_connected_header()
            )
        );
        let _ = task.await;
        let requests = received_requests(&received);
        assert!(matches!(
            &requests[..],
            [Request::Connect { path }, Request::Status] if path == Path::new("/work/dir/rel.ovpn")
        ));
    }

    #[tokio::test]
    async fn connect_disconnected_followup_fails() {
        let (mut client, task, _) = client_and_fake(vec![
            Response::Ok,
            Response::Status {
                connected: false,
                config: None,
                pid: None,
            },
        ]);
        let err = connect_cmd(&mut client, Path::new("/x.ovpn"), Path::new("/"))
            .await
            .expect_err("connect should fail");
        assert_eq!(err.to_string(), "failed to connect");
        let _ = task.await;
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
        assert_eq!(
            strip_ansi(&out),
            format!(
                "{}\n  Config : /cfg/a.ovpn\n  PID    : 4242",
                expected_connected_header()
            )
        );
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
        assert_eq!(out, "stopped.");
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
        assert_eq!(out, "not connected.");
        let _ = task.await;
        assert_eq!(received_requests(&received).len(), 1);
    }

    fn expected_connected_header() -> String {
        let suffix = format!("vpn {}", env!("CARGO_PKG_VERSION"));
        let prefix = "connected  ";
        let dashes = 44usize.saturating_sub(prefix.chars().count() + suffix.chars().count() + 2);
        format!("{prefix}{}  {suffix}", "─".repeat(dashes))
    }

    fn strip_ansi(value: &str) -> String {
        let mut out = String::new();
        let mut chars = value.chars();
        while let Some(ch) = chars.next() {
            if ch == '\u{1b}' {
                // Skip ESC, the CSI introducer '[', then parameters
                // until the final byte in '@'..='~'.
                let _ = chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            } else {
                out.push(ch);
            }
        }
        out
    }

    #[test]
    fn status_plain_format_aligned() {
        assert_eq!(
            format_status(true, Some(PathBuf::from("/cfg/a.ovpn")), Some(4242)),
            format!(
                "{}\n  Config : /cfg/a.ovpn\n  PID    : 4242",
                expected_connected_header()
            )
        );
        assert_eq!(format_status(false, None, None), "Status : disconnected");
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
        assert_eq!(
            strip_ansi(&out),
            format!(
                "{}\n  Config : /cfg/a.ovpn\n  PID    : 4242",
                expected_connected_header()
            )
        );
        assert!(out.contains("\u{1b}[90m"), "label gray missing: {out:?}");
        assert!(out.contains("\u{1b}[37m"), "colon white missing: {out:?}");
        assert!(
            out.contains("\u{1b}[37m/cfg/a.ovpn"),
            "path white missing: {out:?}"
        );
        assert!(
            out.contains("\u{1b}[92m"),
            "state light green missing: {out:?}"
        );
        assert!(
            out.contains("\u{1b}[38;2;86;182;242m"),
            "pid sky blue missing: {out:?}"
        );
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
        assert_eq!(strip_ansi(&out), "Status : disconnected");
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
        assert_eq!(out, "daemon stopped.");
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
        assert_eq!(out, "daemon is not running.");
    }

    // 006 AC-4 command shape. The elevation prompt itself is manual.
    #[test]
    fn elevation_kill_command_shape() {
        let cmd = elevation_kill_command_with("doas", 4242);
        assert_eq!(cmd.get_program(), "doas");
        let args: Vec<String> = cmd
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["kill", "-TERM", "4242"]);
    }

    #[test]
    fn elevation_program_prefers_first_available() {
        assert_eq!(
            elevation_program_with(&["doas", "sudo"], |program| program == "sudo"),
            Some("sudo")
        );
        assert_eq!(
            elevation_program_with(&["doas", "sudo"], |_| true),
            Some("doas")
        );
        assert_eq!(elevation_program_with(&["sudo", "doas"], |_| false), None);
    }

    #[test]
    fn program_in_path_finds_executable_only() {
        let dir = std::env::temp_dir().join(format!("vpn-path-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create path test dir");
        let tool = dir.join("mytool");
        std::fs::write(&tool, "x").expect("write tool");
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755))
            .expect("chmod tool");
        let path_var = std::env::join_paths([&dir]).expect("join path");
        assert!(program_in_path("mytool", Some(path_var.as_os_str())));
        assert!(!program_in_path("missing", Some(path_var.as_os_str())));
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o644))
            .expect("chmod tool");
        assert!(!program_in_path("mytool", Some(path_var.as_os_str())));
        assert!(!program_in_path("mytool", None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xdg_config_dir_prefers_absolute_xdg() {
        let home = Path::new("/Users/kam");
        assert_eq!(
            xdg_config_dir(Some(std::ffi::OsStr::new("/xdg")), Some(home)),
            Some(PathBuf::from("/xdg/openvpn-wrapper"))
        );
    }

    #[test]
    fn xdg_config_dir_falls_back_to_home_dot_config() {
        let home = Path::new("/Users/kam");
        assert_eq!(
            xdg_config_dir(None, Some(home)),
            Some(PathBuf::from("/Users/kam/.config/openvpn-wrapper"))
        );
        assert_eq!(
            xdg_config_dir(Some(std::ffi::OsStr::new("relative/xdg")), Some(home)),
            Some(PathBuf::from("/Users/kam/.config/openvpn-wrapper"))
        );
        assert_eq!(xdg_config_dir(None, None), None);
    }

    #[test]
    fn crlf_translation_adds_missing_carriage_returns() {
        assert_eq!(translate_crlf(None, b"a\nb\n").0, b"a\r\nb\r\n");
        assert_eq!(translate_crlf(None, b"a\r\n").0, b"a\r\n");
        // Split across writes: a trailing \r must not be doubled.
        let (first, prev) = translate_crlf(None, b"a\r");
        let (second, _) = translate_crlf(prev, b"\n");
        assert_eq!(first, b"a\r");
        assert_eq!(second, b"\n");
    }

    // 007 AC-10
    #[test]
    fn pretty_error_format() {
        assert_eq!(
            format_pretty_error("failed to start daemon"),
            "\u{1b}[31mERROR:\u{1b}[0m \u{1b}[90mfailed to start daemon\u{1b}[0m"
        );
    }

    #[test]
    fn password_trim_keeps_spaces() {
        assert_eq!(trim_password_end("secret \r\n"), "secret ");
        assert_eq!(trim_password_end("a b\n"), "a b");
        assert_eq!(trim_password_end("\n"), "");
    }
}
