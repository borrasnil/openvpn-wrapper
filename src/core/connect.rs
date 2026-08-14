use crate::Error;
use crate::app_config_dir;
use crate::core::auth::auth;
use crate::core::config::ConfigFile;
use crate::core::config::load_configs;
use rand::seq::SliceRandom;
use rand::thread_rng;
use std::process::Command;

fn load_random_config(configs: Vec<ConfigFile>) -> Result<ConfigFile, Error> {
    let mut rng = thread_rng();
    match configs.choose(&mut rng) {
        Some(config) => Ok(config.clone()),
        None => Err(Error::NoConfigsFound),
    }
}

pub fn connect() -> Result<ConfigFile, Error> {
    let config_dir = app_config_dir().ok_or(Error::ConfigDirUnavailable)?;
    let configs = load_configs(config_dir)?;
    let config: ConfigFile = load_random_config(configs)?;

    let credentials = auth(None)?;

    Command::new("openvpn")
        .arg("--config")
        .arg(config.path.clone())
        .arg("--auth-user-pass")
        .arg(credentials.path)
        .arg("--daemon")
        .spawn()?;

    Ok(config)
}
