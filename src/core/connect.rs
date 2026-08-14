use crate::DEFAULT_CRED_PATH;
use crate::Error;
use crate::core::auth::Credentials;
use crate::core::auth::auth;
use crate::core::config::ConfigFile;
use crate::core::config::load_configs;
use rand::seq::SliceRandom;
use rand::thread_rng;
use std::path::PathBuf;
use std::process::Command;

fn load_random_config(configs: Vec<ConfigFile>) -> Result<ConfigFile, Error> {
    let mut rng = thread_rng();
    match configs.choose(&mut rng) {
        Some(config) => Ok(config.clone()),
        None => Err(Error::InvalidConfigFile),
    }
}

pub fn connect(config_path: PathBuf) -> ConfigFile {
    let configs = load_configs(config_path).unwrap();
    let config: ConfigFile = load_random_config(configs).unwrap();

    let credentials = auth(None).unwrap();

    let connection = Command::new("openvpn")
        .arg("--config")
        .arg(config.path.clone())
        .arg("--auth")
        .arg(credentials.path)
        .arg("--daemon");

    config
}
