use crate::error::Error;
use crate::protocol::{Request, Response};
use rand::seq::SliceRandom;
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::process::Command;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Mutex;
use tracing::{instrument, warn};
use zeroize::{Zeroize, ZeroizeOnDrop};

const STOP_GRACE: Duration = Duration::from_secs(5);
const STARTUP_GRACE: Duration = Duration::from_secs(1);
const OUTPUT_KEEP_LINES: usize = 50;
const OUTPUT_TAIL_LINES: usize = 5;

#[derive(Clone, Zeroize, ZeroizeOnDrop)]
struct Creds {
    user: String,
    pass: String,
}

struct State {
    creds: Option<Creds>,
    child: Option<tokio::process::Child>,
    config: Option<PathBuf>,
    config_dir: PathBuf,
    auth_file: PathBuf,
    openvpn_bin: String,
    child_output: Arc<StdMutex<VecDeque<String>>>,
    shutdown: Arc<tokio::sync::Notify>,
}

impl State {
    fn new(config_dir: PathBuf, auth_file: PathBuf, openvpn_bin: String) -> Self {
        Self {
            creds: None,
            child: None,
            config: None,
            config_dir,
            auth_file,
            openvpn_bin,
            child_output: Arc::new(StdMutex::new(VecDeque::new())),
            shutdown: Arc::new(tokio::sync::Notify::new()),
        }
    }

    fn clear_child_state(&mut self) {
        self.config = None;
        let _ = std::fs::remove_file(&self.auth_file);
    }

    fn output_tail(&self) -> String {
        match self.child_output.lock() {
            Ok(lines) => lines
                .iter()
                .rev()
                .take(OUTPUT_TAIL_LINES)
                .rev()
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
            Err(_) => String::new(),
        }
    }

    fn reap_exited(&mut self) -> Result<(), Error> {
        let exited = match self.child.as_mut() {
            Some(child) => child.try_wait()?.is_some(),
            None => false,
        };
        if exited {
            self.child = None;
            self.clear_child_state();
        }
        Ok(())
    }

    fn ensure_fallback_script(&self) -> Result<PathBuf, Error> {
        let dir = self.config_dir.join("scripts");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("openvpn-fallback.sh");
        if !path.exists() {
            std::fs::write(
                &path,
                "#!/bin/sh\n# Fallback up/down script created by openvpn-wrapper.\n# The script referenced by the config was missing.\n# Replace this file with the real script if needed.\nexit 0\n",
            )?;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
        Ok(path)
    }

    fn prepare_spawn_args(&self, config: &Path, creds: &Creds) -> Result<Vec<String>, Error> {
        let text = std::fs::read_to_string(config)?;
        let config_parent = config.parent().map(Path::to_path_buf);
        let mut args: Vec<String> = Vec::new();
        let mut needs_auth = false;
        let mut fallback: Option<PathBuf> = None;

        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }
            let tokens: Vec<&str> = trimmed.split_whitespace().collect();
            match tokens.first().copied() {
                Some("auth-user-pass") if tokens.len() == 1 => {
                    needs_auth = true;
                }
                Some(kind @ ("up" | "down")) if tokens.len() >= 2 => {
                    let referenced = Path::new(tokens[1]);
                    let exists = referenced.exists()
                        || config_parent
                            .as_ref()
                            .is_some_and(|parent| parent.join(referenced).exists());
                    if !exists {
                        let script = match &fallback {
                            Some(path) => path.clone(),
                            None => {
                                let path = self.ensure_fallback_script()?;
                                fallback = Some(path.clone());
                                path
                            }
                        };
                        args.push(format!("--{kind}"));
                        args.push(script.display().to_string());
                    }
                }
                _ => {}
            }
        }

        if needs_auth {
            let mut file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&self.auth_file)?;
            std::io::Write::write_all(
                &mut file,
                format!("{}\n{}\n", creds.user, creds.pass).as_bytes(),
            )?;
            drop(file);
            std::fs::set_permissions(&self.auth_file, std::fs::Permissions::from_mode(0o600))?;
            args.push("--auth-user-pass".to_string());
            args.push(self.auth_file.display().to_string());
        }

        Ok(args)
    }

    #[instrument(skip_all)]
    async fn spawn_child(&mut self, path: PathBuf) -> Result<(), Error> {
        let creds = match &self.creds {
            Some(creds) => creds.clone(),
            None => return Err(Error::NeedAuth),
        };
        let extra_args = self.prepare_spawn_args(&path, &creds)?;

        self.child_output = Arc::new(StdMutex::new(VecDeque::new()));
        let mut child = Command::new(&self.openvpn_bin)
            .arg("--config")
            .arg(&path)
            .args(&extra_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    Error::OpenVpnNotFound
                } else {
                    Error::Io(e)
                }
            })?;

        if let Some(stdout) = child.stdout.take() {
            spawn_capture(stdout, Arc::clone(&self.child_output));
        }
        if let Some(stderr) = child.stderr.take() {
            spawn_capture(stderr, Arc::clone(&self.child_output));
        }

        // Give immediate failures a chance to surface with their output
        // instead of reporting a connection that is already gone.
        let deadline = tokio::time::Instant::now() + STARTUP_GRACE;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    let _ = child.wait().await;
                    let tail = self.output_tail();
                    self.clear_child_state();
                    let message = if tail.is_empty() {
                        "openvpn exited during startup".to_string()
                    } else {
                        format!("openvpn exited during startup: {tail}")
                    };
                    return Err(Error::Daemon(message));
                }
                Ok(None) => {
                    if tokio::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    self.clear_child_state();
                    return Err(e.into());
                }
            }
        }

        self.child = Some(child);
        self.config = Some(path);
        Ok(())
    }

    #[instrument(skip_all)]
    async fn stop_child(&mut self) -> Result<(), Error> {
        let Some(mut child) = self.child.take() else {
            self.clear_child_state();
            return Ok(());
        };

        if let Some(pid) = child.id() {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid as i32),
                nix::sys::signal::Signal::SIGTERM,
            );
        }

        let deadline = tokio::time::Instant::now() + STOP_GRACE;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => {
                    self.clear_child_state();
                    return Ok(());
                }
                Ok(None) => {
                    if tokio::time::Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                Err(e) => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    self.clear_child_state();
                    return Err(e.into());
                }
            }
        }

        let result = child.kill().await;
        let waited = child.wait().await;
        self.clear_child_state();
        result?;
        waited?;
        Ok(())
    }
}

fn spawn_capture<R>(reader: R, output: Arc<StdMutex<VecDeque<String>>>)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if let Ok(mut queue) = output.lock() {
                queue.push_back(line);
                while queue.len() > OUTPUT_KEEP_LINES {
                    queue.pop_front();
                }
            }
        }
    });
}

#[instrument(skip_all)]
async fn handle_request(state: &mut State, request: Request) -> Response {
    if let Err(e) = state.reap_exited() {
        return Response::Err(e.to_string());
    }

    match request {
        Request::Auth { user, pass } => {
            state.creds = Some(Creds { user, pass });
            Response::Ok
        }
        Request::Connect { path } => {
            if state.child.is_some() {
                return Response::Err("already connected".to_string());
            }
            if state.creds.is_none() {
                return Response::NeedAuth;
            }
            if !path.exists() {
                let e = Error::ConfigNotFound(path.display().to_string());
                return Response::Err(e.to_string());
            }
            match state.spawn_child(path).await {
                Ok(()) => Response::Ok,
                Err(e) => Response::Err(e.to_string()),
            }
        }
        Request::Start => {
            if state.child.is_some() {
                return Response::Err("already connected".to_string());
            }
            if state.creds.is_none() {
                return Response::NeedAuth;
            }
            if let Err(e) = tokio::fs::create_dir_all(&state.config_dir).await {
                return Response::Err(Error::Io(e).to_string());
            }
            let mut configs = Vec::new();
            match tokio::fs::read_dir(&state.config_dir).await {
                Ok(mut entries) => {
                    while let Ok(Some(entry)) = entries.next_entry().await {
                        let path = entry.path();
                        let is_ovpn = path.extension().is_some_and(|ext| ext == "ovpn");
                        if is_ovpn && path.is_file() {
                            configs.push(path);
                        }
                    }
                }
                Err(e) => return Response::Err(Error::Io(e).to_string()),
            }
            if configs.is_empty() {
                return Response::Err(
                    Error::NoConfigs(state.config_dir.display().to_string()).to_string(),
                );
            }
            let chosen = {
                let mut rng = rand::thread_rng();
                configs.choose(&mut rng).cloned()
            };
            let Some(path) = chosen else {
                return Response::Err("no config to start".to_string());
            };
            match state.spawn_child(path).await {
                Ok(()) => Response::Ok,
                Err(e) => Response::Err(e.to_string()),
            }
        }
        Request::Stop => match state.stop_child().await {
            Ok(()) => Response::Ok,
            Err(e) => Response::Err(e.to_string()),
        },
        Request::Status => Response::Status {
            connected: state.child.is_some(),
            config: state.config.clone(),
            pid: state.child.as_ref().and_then(|child| child.id()),
        },
        Request::Kill => {
            state.shutdown.notify_one();
            Response::Ok
        }
    }
}

#[instrument(skip_all)]
async fn handle_connection(stream: UnixStream, state: std::sync::Arc<Mutex<State>>) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        if line.trim().is_empty() {
            continue;
        }

        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => {
                let mut guard = state.lock().await;
                handle_request(&mut guard, request).await
            }
            Err(e) => Response::Err(format!("invalid request: {e}")),
        };

        let payload = match serde_json::to_string(&response) {
            Ok(payload) => payload,
            Err(_) => "{\"Err\":\"serialization failed\"}".to_string(),
        };

        if writer.write_all(payload.as_bytes()).await.is_err()
            || writer.write_all(b"\n").await.is_err()
            || writer.flush().await.is_err()
        {
            break;
        }
    }
}

/// Outcome of `daemonize` for the calling process.
pub enum Daemonize {
    /// This process is the daemon. Keep going and serve.
    Continue,
    /// This process is the fork parent. Exit with the given code.
    Exit(i32),
}

/// Pidfile path for a socket path: `vpn.sock` becomes `vpn.pid`.
pub fn pidfile_path(sock: &Path) -> PathBuf {
    sock.with_extension("pid")
}

fn redirect_stdio_to_null() {
    let null_read = File::open("/dev/null");
    let null_write = OpenOptions::new().write(true).open("/dev/null");
    match (null_read, null_write) {
        (Ok(read), Ok(write)) => {
            if let Err(e) = nix::unistd::dup2_stdin(&read) {
                warn!(error = %e, "failed to redirect stdin to /dev/null");
                return;
            }
            if let Err(e) = nix::unistd::dup2_stdout(&write) {
                warn!(error = %e, "failed to redirect stdout to /dev/null");
                return;
            }
            if let Err(e) = nix::unistd::dup2_stderr(&write) {
                warn!(error = %e, "failed to redirect stderr to /dev/null");
            }
        }
        (Err(e), _) | (_, Err(e)) => {
            warn!(error = %e, "failed to open /dev/null; continuing with inherited stdio");
        }
    }
}

fn ignore_sighup() {
    // SAFETY: SigIgn installs no user handler code. It only sets the
    // SIGHUP disposition to ignore, which is safe from any context.
    let _ = unsafe {
        nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGHUP,
            nix::sys::signal::SigHandler::SigIgn,
        )
    };
}

/// Parent side of `daemonize`: wait until the socket accepts a
/// connection or the child exits. Returns the parent exit code.
fn wait_for_socket(sock: &Path, child: nix::unistd::Pid) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if std::os::unix::net::UnixStream::connect(sock).is_ok() {
            return 0;
        }
        match nix::sys::wait::waitpid(child, Some(nix::sys::wait::WaitPidFlag::WNOHANG)) {
            Ok(
                nix::sys::wait::WaitStatus::Exited(_, _)
                | nix::sys::wait::WaitStatus::Signaled(_, _, _),
            ) => return 1,
            Ok(_) => {}
            Err(_) => return 1,
        }
        if Instant::now() >= deadline {
            return 1;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Fork, then detach in the child.
///
/// sudo leaves its command as a process group leader, so a direct
/// `setsid` in the daemon fails with EPERM. The fork child is not a
/// group leader, so its `setsid` succeeds. The parent waits for the
/// socket, then exits, which lets sudo finish while the daemon keeps
/// serving in its own session.
#[instrument]
pub fn daemonize(sock: &Path) -> Daemonize {
    // SAFETY: called from `main` before the tokio runtime or any other
    // threads exist, in a single-threaded process. The child only calls
    // `setsid`, signal setup, and stdio redirect before building its own
    // runtime. No locks are held across the fork.
    let forked = unsafe { nix::unistd::fork() };
    match forked {
        Ok(nix::unistd::ForkResult::Parent { child }) => {
            Daemonize::Exit(wait_for_socket(sock, child))
        }
        Ok(nix::unistd::ForkResult::Child) => {
            if let Err(e) = nix::unistd::setsid() {
                warn!(error = %e, "setsid failed after fork; continuing attached");
            }
            ignore_sighup();
            redirect_stdio_to_null();
            Daemonize::Continue
        }
        Err(e) => {
            warn!(error = %e, "fork failed; continuing attached");
            ignore_sighup();
            redirect_stdio_to_null();
            Daemonize::Continue
        }
    }
}

#[instrument]
async fn prepare_socket_path(sock: &Path) -> Result<(), Error> {
    if sock.exists() {
        match UnixStream::connect(sock).await {
            Ok(_) => return Err(Error::SocketBuild),
            Err(_) => {
                tokio::fs::remove_file(sock)
                    .await
                    .map_err(|_| Error::SocketBuild)?;
            }
        }
    }
    Ok(())
}

#[instrument]
async fn run_inner(sock: PathBuf, config_dir: PathBuf, openvpn_bin: &str) -> Result<(), Error> {
    prepare_socket_path(&sock).await?;

    let listener = UnixListener::bind(&sock).map_err(|_| Error::SocketBuild)?;
    tokio::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o666))
        .await
        .map_err(|_| Error::SocketBuild)?;

    let pid_path = pidfile_path(&sock);
    if let Err(e) = tokio::fs::write(&pid_path, format!("{}\n", std::process::id())).await {
        warn!(error = %e, path = %pid_path.display(), "failed to write pidfile");
    }

    let auth_file = sock.with_extension("auth");
    let state = std::sync::Arc::new(Mutex::new(State::new(
        config_dir,
        auth_file,
        openvpn_bin.to_string(),
    )));

    let shutdown_notify = {
        let guard = state.lock().await;
        Arc::clone(&guard.shutdown)
    };

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;

    loop {
        tokio::select! {
            _ = shutdown_notify.notified() => break,
            _ = terminate.recv() => break,
            _ = interrupt.recv() => break,
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        tokio::spawn(handle_connection(stream, std::sync::Arc::clone(&state)));
                    }
                    Err(e) => {
                        warn!(error = %e, "accept failed; continuing");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        }
    }

    {
        let mut guard = state.lock().await;
        if let Err(e) = guard.stop_child().await {
            warn!(error = %e, "failed to stop child on shutdown");
        }
    }

    if let Err(e) = tokio::fs::remove_file(&sock).await {
        warn!(error = %e, path = %sock.display(), "failed to remove socket file");
    }
    if let Err(e) = tokio::fs::remove_file(&pid_path).await {
        warn!(error = %e, path = %pid_path.display(), "failed to remove pidfile");
    }

    Ok(())
}

#[instrument]
pub async fn run(sock: &Path, config_dir: PathBuf) -> Result<(), Error> {
    run_inner(sock.to_path_buf(), config_dir, "openvpn").await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("vpn-daemon-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    fn write_fake_openvpn(dir: &Path, stays_alive: bool) -> PathBuf {
        let path = dir.join("openvpn");
        let body = if stays_alive {
            "#!/bin/sh\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n"
        } else {
            "#!/bin/sh\nexit 0\n"
        };
        std::fs::write(&path, body).expect("write fake openvpn");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake openvpn");
        path
    }

    fn state_with_creds(config_dir: PathBuf, bin: &Path) -> State {
        let auth_file = config_dir.with_extension("auth");
        let mut state = State::new(config_dir, auth_file, bin.display().to_string());
        state.creds = Some(Creds {
            user: "user".to_string(),
            pass: "pass".to_string(),
        });
        state
    }

    // AC-4
    #[tokio::test]
    async fn auth_then_status_disconnected() {
        let dir = test_dir("auth-status");
        let bin = write_fake_openvpn(&dir, true);
        let mut state = State::new(
            dir.clone(),
            dir.with_extension("auth"),
            bin.display().to_string(),
        );

        let resp = handle_request(
            &mut state,
            Request::Auth {
                user: "u".to_string(),
                pass: "p".to_string(),
            },
        )
        .await;
        assert!(matches!(resp, Response::Ok));

        let resp = handle_request(&mut state, Request::Status).await;
        assert!(matches!(
            resp,
            Response::Status {
                connected: false,
                config: None,
                pid: None
            }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // 006 AC-1 handler side: Kill replies Ok and fires the shutdown notify.
    #[tokio::test]
    async fn kill_replies_ok_and_notifies_shutdown() {
        let dir = test_dir("kill-notify");
        let bin = write_fake_openvpn(&dir, true);
        let mut state = State::new(
            dir.clone(),
            dir.with_extension("auth"),
            bin.display().to_string(),
        );

        let resp = handle_request(&mut state, Request::Kill).await;
        assert!(matches!(resp, Response::Ok));
        tokio::time::timeout(Duration::from_secs(1), state.shutdown.notified())
            .await
            .expect("shutdown notify should fire");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // AC-5
    #[tokio::test]
    async fn connect_without_creds_needs_auth() {
        let dir = test_dir("need-auth");
        let bin = write_fake_openvpn(&dir, true);
        let mut state = State::new(
            dir.clone(),
            dir.with_extension("auth"),
            bin.display().to_string(),
        );
        let config = dir.join("a.ovpn");
        std::fs::write(&config, "fake").expect("write config");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(matches!(resp, Response::NeedAuth));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // AC-6
    #[tokio::test]
    async fn connect_missing_config_errors() {
        let dir = test_dir("missing-config");
        let bin = write_fake_openvpn(&dir, true);
        let mut state = state_with_creds(dir.clone(), &bin);

        let resp = handle_request(
            &mut state,
            Request::Connect {
                path: dir.join("nope.ovpn"),
            },
        )
        .await;
        assert!(matches!(resp, Response::Err(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn connect_missing_openvpn_names_program() {
        let dir = test_dir("missing-openvpn");
        let bin = dir.join("no-such-openvpn");
        let mut state = state_with_creds(dir.clone(), &bin);
        let config = dir.join("a.ovpn");
        std::fs::write(&config, "fake").expect("write config");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(
            matches!(&resp, Response::Err(m) if m.contains("'openvpn' not found on PATH")),
            "connect: {resp:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // AC-7, AC-9
    #[tokio::test]
    async fn connect_status_stop_cycle() {
        let dir = test_dir("cycle");
        let bin = write_fake_openvpn(&dir, true);
        let mut state = state_with_creds(dir.clone(), &bin);
        let config = dir.join("a.ovpn");
        std::fs::write(&config, "fake").expect("write config");

        let resp = handle_request(
            &mut state,
            Request::Connect {
                path: config.clone(),
            },
        )
        .await;
        assert!(matches!(resp, Response::Ok), "connect: {resp:?}");

        let resp = handle_request(&mut state, Request::Status).await;
        assert!(
            matches!(resp, Response::Status { connected: true, config: Some(ref p), pid: Some(_) } if *p == config),
            "status: {resp:?}"
        );

        let resp = handle_request(
            &mut state,
            Request::Connect {
                path: config.clone(),
            },
        )
        .await;
        assert!(matches!(resp, Response::Err(_)), "second connect: {resp:?}");

        let resp = handle_request(&mut state, Request::Stop).await;
        assert!(matches!(resp, Response::Ok), "stop: {resp:?}");

        let resp = handle_request(&mut state, Request::Status).await;
        assert!(matches!(
            resp,
            Response::Status {
                connected: false,
                config: None,
                pid: None
            }
        ));

        let resp = handle_request(&mut state, Request::Stop).await;
        assert!(matches!(resp, Response::Ok), "second stop: {resp:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // AC-8
    #[tokio::test]
    async fn start_picks_ovpn_and_creates_missing_dir() {
        let dir = test_dir("start");
        let bin = write_fake_openvpn(&dir, true);
        let config_dir = dir.join("configs");
        std::fs::create_dir_all(&config_dir).expect("create config dir");
        let good = config_dir.join("good.ovpn");
        std::fs::write(&good, "fake").expect("write ovpn");
        std::fs::write(config_dir.join("note.txt"), "fake").expect("write txt");

        let mut state = state_with_creds(config_dir.clone(), &bin);
        let resp = handle_request(&mut state, Request::Start).await;
        assert!(matches!(resp, Response::Ok), "start: {resp:?}");
        let resp = handle_request(&mut state, Request::Status).await;
        assert!(
            matches!(resp, Response::Status { connected: true, config: Some(ref p), pid: Some(_) } if *p == good),
            "status: {resp:?}"
        );
        assert!(matches!(
            handle_request(&mut state, Request::Stop).await,
            Response::Ok
        ));

        let missing = dir.join("missing-configs");
        let mut state = state_with_creds(missing.clone(), &bin);
        let resp = handle_request(&mut state, Request::Start).await;
        assert!(
            matches!(&resp, Response::Err(m) if m.contains("no .ovpn configs found")),
            "start missing: {resp:?}"
        );
        assert!(missing.is_dir());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn write_openvpn_script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("openvpn");
        std::fs::write(&path, body).expect("write fake openvpn");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake openvpn");
        path
    }

    fn write_recording_openvpn(dir: &Path) -> PathBuf {
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\ntrap 'exit 0' TERM\nwhile true; do sleep 1; done\n",
            dir.join("args.txt").display()
        );
        write_openvpn_script(dir, &body)
    }

    // AC-10, updated by the startup grace: a child that exits at once
    // fails the connect itself and leaves status disconnected.
    #[tokio::test]
    async fn connect_early_exit_errors_and_status_disconnected() {
        let dir = test_dir("exited");
        let bin = write_fake_openvpn(&dir, false);
        let mut state = state_with_creds(dir.clone(), &bin);
        let config = dir.join("a.ovpn");
        std::fs::write(&config, "fake").expect("write config");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(
            matches!(&resp, Response::Err(m) if m.contains("openvpn exited during startup")),
            "connect: {resp:?}"
        );

        let resp = handle_request(&mut state, Request::Status).await;
        assert!(matches!(
            resp,
            Response::Status {
                connected: false,
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn early_exit_error_includes_child_output() {
        let dir = test_dir("early-output");
        let bin = write_openvpn_script(&dir, "#!/bin/sh\necho fatal-boom >&2\nexit 3\n");
        let mut state = state_with_creds(dir.clone(), &bin);
        let config = dir.join("a.ovpn");
        std::fs::write(&config, "fake").expect("write config");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(
            matches!(&resp, Response::Err(m) if m.contains("fatal-boom")),
            "connect: {resp:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn auth_file_passed_to_child_and_removed_on_stop() {
        let dir = test_dir("auth-file");
        let bin = write_recording_openvpn(&dir);
        let config_dir = dir.join("configs");
        std::fs::create_dir_all(&config_dir).expect("create config dir");
        let config = config_dir.join("a.ovpn");
        std::fs::write(&config, "client\nauth-user-pass\n").expect("write config");
        let mut state = state_with_creds(config_dir.clone(), &bin);
        let auth_file = config_dir.with_extension("auth");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(matches!(resp, Response::Ok), "connect: {resp:?}");

        let args = std::fs::read_to_string(dir.join("args.txt")).expect("read args");
        assert!(
            args.contains(&format!("--auth-user-pass\n{}", auth_file.display())),
            "args: {args}"
        );
        assert_eq!(
            std::fs::read_to_string(&auth_file).expect("read auth file"),
            "user\npass\n"
        );
        let mode = std::fs::metadata(&auth_file)
            .expect("auth file metadata")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        let resp = handle_request(&mut state, Request::Stop).await;
        assert!(matches!(resp, Response::Ok), "stop: {resp:?}");
        assert!(!auth_file.exists(), "auth file still present after stop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn missing_up_down_scripts_use_fallback() {
        let dir = test_dir("fallback");
        let bin = write_recording_openvpn(&dir);
        let config_dir = dir.join("configs");
        std::fs::create_dir_all(&config_dir).expect("create config dir");
        let config = config_dir.join("a.ovpn");
        std::fs::write(
            &config,
            "up /nonexistent-vpn/up.sh\ndown /nonexistent-vpn/down.sh\n",
        )
        .expect("write config");
        let mut state = state_with_creds(config_dir.clone(), &bin);
        let fallback = config_dir.join("scripts").join("openvpn-fallback.sh");

        let resp = handle_request(&mut state, Request::Connect { path: config }).await;
        assert!(matches!(resp, Response::Ok), "connect: {resp:?}");

        let args = std::fs::read_to_string(dir.join("args.txt")).expect("read args");
        assert!(
            args.contains(&format!("--up\n{}", fallback.display())),
            "args: {args}"
        );
        assert!(
            args.contains(&format!("--down\n{}", fallback.display())),
            "args: {args}"
        );
        let body = std::fs::read_to_string(&fallback).expect("read fallback script");
        assert!(body.contains("exit 0"), "fallback body: {body}");
        let mode = std::fs::metadata(&fallback)
            .expect("fallback metadata")
            .permissions()
            .mode();
        assert_ne!(mode & 0o100, 0, "fallback script is not executable");

        let resp = handle_request(&mut state, Request::Stop).await;
        assert!(matches!(resp, Response::Ok), "stop: {resp:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    async fn connect_with_retry(sock: &Path) -> UnixStream {
        for _ in 0..100 {
            if let Ok(stream) = UnixStream::connect(sock).await {
                return stream;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("daemon socket never accepted a connection");
    }

    // AC-1, AC-2, AC-3
    #[tokio::test]
    async fn server_serves_lines_and_removes_stale_socket() {
        let dir = test_dir("server");
        let bin = write_fake_openvpn(&dir, true);
        let sock = dir.join("vpn.sock");
        std::fs::write(&sock, "stale").expect("write stale socket file");

        let bin_string = bin.display().to_string();
        let server_sock = sock.clone();
        let server_dir = dir.clone();
        let server =
            tokio::spawn(async move { run_inner(server_sock, server_dir, &bin_string).await });
        let stream = connect_with_retry(&sock).await;
        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();

        writer
            .write_all(b"not json\n")
            .await
            .expect("write malformed line");
        let line = lines.next_line().await.expect("read line").expect("line");
        let resp: Response = serde_json::from_str(&line).expect("parse response");
        assert!(matches!(resp, Response::Err(_)), "malformed: {resp:?}");

        writer.write_all(b"\n").await.expect("write empty line");
        let auth = serde_json::to_string(&Request::Auth {
            user: "u".to_string(),
            pass: "p".to_string(),
        })
        .expect("serialize auth");
        writer.write_all(auth.as_bytes()).await.expect("write auth");
        writer.write_all(b"\n").await.expect("write newline");
        let line = lines.next_line().await.expect("read line").expect("line");
        let resp: Response = serde_json::from_str(&line).expect("parse response");
        assert!(matches!(resp, Response::Ok), "auth: {resp:?}");

        writer.write_all(b"{\"Status\":null}\n").await.ok();
        // Status request has no fields; send the canonical encoding instead.
        let status = serde_json::to_string(&Request::Status).expect("serialize status");
        writer
            .write_all(status.as_bytes())
            .await
            .expect("write status");
        writer.write_all(b"\n").await.expect("write newline");
        let line = lines.next_line().await.expect("read line").expect("line");
        let resp: Response = serde_json::from_str(&line).expect("parse response");
        // First line read here may answer the deliberately wrong line above.
        if matches!(resp, Response::Err(_)) {
            let line = lines.next_line().await.expect("read line").expect("line");
            let resp: Response = serde_json::from_str(&line).expect("parse response");
            assert!(
                matches!(
                    resp,
                    Response::Status {
                        connected: false,
                        ..
                    }
                ),
                "status: {resp:?}"
            );
        } else {
            assert!(
                matches!(
                    resp,
                    Response::Status {
                        connected: false,
                        ..
                    }
                ),
                "status: {resp:?}"
            );
        }

        server.abort();
        let _ = server.await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
