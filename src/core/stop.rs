use std::process::Command;

pub fn stop() {
    Command::new("pkill").arg("openvpn");
}
