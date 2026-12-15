use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

fn read_pidfile(path: &PathBuf) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    text.trim().parse().ok()
}

fn process_alive(pid: u32) -> bool {
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

// 002 AC-11 and 004 AC-3, AC-4: the spawned parent exits after the
// socket is ready. The detached daemon is a different pid from the
// pidfile. SIGTERM to that pid removes socket and pidfile.
#[test]
fn sigterm_removes_socket_and_exits() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("vpn-daemon-signal-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test dir");
    let sock = dir.join("vpn.sock");
    let pid_path = sock.with_extension("pid");
    let config_dir = dir.join("configs");

    let mut child = Command::new(env!("CARGO_BIN_EXE_vpn"))
        .arg("__daemon")
        .arg(&sock)
        .arg(&config_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");
    let parent_pid = child.id();

    let mut daemon_pid = None;
    for _ in 0..100 {
        if let Some(pid) = read_pidfile(&pid_path) {
            daemon_pid = Some(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let daemon_pid = daemon_pid.expect("daemon never wrote its pidfile");
    assert_ne!(
        daemon_pid, parent_pid,
        "detached daemon pid equals fork parent pid"
    );

    let status = child.wait().expect("wait for fork parent");
    assert!(status.success(), "fork parent exit status: {status}");

    let kill = Command::new("kill")
        .arg("-TERM")
        .arg(daemon_pid.to_string())
        .status()
        .expect("run kill");
    assert!(kill.success(), "kill command failed");

    let mut gone = false;
    for _ in 0..100 {
        if !process_alive(daemon_pid) {
            gone = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone, "daemon still running after SIGTERM");
    assert!(!sock.exists(), "socket file still present after SIGTERM");
    assert!(!pid_path.exists(), "pidfile still present after SIGTERM");

    let _ = std::fs::remove_dir_all(&dir);
}
