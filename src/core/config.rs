use crate::core::country::{Country, SecureCountry};
use crate::error::Error;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Clone, Debug)]
pub enum Protocol {
    TCP,
    UDP,
}

impl FromStr for Protocol {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_uppercase().as_str() {
            "UDP" => Ok(Protocol::UDP),
            "TCP" => Ok(Protocol::TCP),
            _ => Err(Error::InvalidProtocol),
        }
    }
}

#[derive(Clone)]
pub struct ConfigFile {
    pub path: PathBuf,
    pub country: Country,
    pub route: SecureCountry,
    pub protocol: Protocol,
}

impl ConfigFile {
    pub fn from_path(path: PathBuf) -> Result<Self, Error> {
        let stem = path
            .file_stem()
            .and_then(OsStr::to_str)
            .ok_or(Error::InvalidConfigFile)?;

        if path.extension() != Some(OsStr::new("ovpn")) {
            return Err(Error::InvalidConfigFile);
        }

        let stem = stem.replace('.', "-");
        let parts: Vec<_> = stem.split('-').collect();

        let route: SecureCountry = parts.first().ok_or(Error::InvalidConfigFile)?.parse()?;
        let country: Country = parts.get(1).ok_or(Error::InvalidConfigFile)?.parse()?;
        let protocol: Protocol = parts.get(4).ok_or(Error::InvalidConfigFile)?.parse()?;

        Ok(Self {
            path,
            country,
            route,
            protocol,
        })
    }
}

pub fn load_configs(path: PathBuf) -> Result<Vec<ConfigFile>, Error> {
    // read path directory and find all configurations stored there
    // check if path is a directory
    if !path.is_dir() {
        return Err(Error::InvalidPath(path));
    }

    // Get all file paths from the config directory
    let paths: Vec<PathBuf> = path
        .read_dir()
        .map_err(|_| Error::InvalidPath(path.clone()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();

    // Build config structs from paths, skipping files that don't parse
    // (e.g. non-secure-core configs or malformed filenames).
    let configs: Vec<ConfigFile> = paths
        .into_iter()
        .filter_map(|path| match ConfigFile::from_path(path) {
            Ok(config) => Some(config),
            Err(err) => {
                eprintln!("skipping invalid config: {err}");
                None
            }
        })
        .collect();

    Ok(configs)
}
