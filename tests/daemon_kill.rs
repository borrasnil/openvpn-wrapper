use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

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

// 006 AC-1: Kill over the socket replies Ok, then the daemon exits and
// removes socket and pidfile.
#[test]
fn kill_request_shuts_down_daemon() {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("vpn-daemon-kill-test-{}", std::process::id()));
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

    let mut daemon_pid = None;
    for _ in 0..100 {
        if let Ok(text) = std::fs::read_to_string(&pid_path)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            daemon_pid = Some(pid);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let daemon_pid = daemon_pid.expect("daemon never wrote its pidfile");
    let parent_status = child.wait().expect("wait for fork parent");
    assert!(parent_status.success(), "fork parent exit: {parent_status}");

    let stream = UnixStream::connect(&sock).expect("connect to daemon socket");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("set read timeout");
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut writer = stream;
    writer.write_all(b"\"Kill\"\n").expect("write kill request");
    writer.flush().expect("flush kill request");

    let mut line = String::new();
    reader.read_line(&mut line).expect("read kill response");
    assert_eq!(line.trim(), "\"Ok\"");

    let mut gone = false;
    for _ in 0..100 {
        if !process_alive(daemon_pid) {
            gone = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(gone, "daemon still running after Kill");
    assert!(!sock.exists(), "socket file still present after Kill");
    assert!(!pid_path.exists(), "pidfile still present after Kill");

    let _ = std::fs::remove_dir_all(&dir);
}
