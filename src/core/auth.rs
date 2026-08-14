use crate::default_cred_path;
use crate::error::Error;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

pub struct Credentials {
    pub path: PathBuf,
    pub username: String,
    pub password: String,
}

impl Credentials {
    pub fn from_path(path: PathBuf) -> Result<Credentials, Error> {
        let contents = fs::read_to_string(path.clone())?;
        let mut lines = contents.lines();

        let username = lines.next().ok_or(Error::InvalidAuthFile)?.to_string();
        let password = lines.next().ok_or(Error::InvalidAuthFile)?.to_string();

        Ok(Credentials {
            path,
            username,
            password,
        })
    }
}

pub fn auth(path: Option<PathBuf>) -> Result<Credentials, Error> {
    let path = match path {
        Some(path) => path,
        None => default_cred_path().ok_or(Error::ConfigDirUnavailable)?,
    };

    Credentials::from_path(path)
}

pub fn save_creds(credentials: &Credentials) -> Result<(), Error> {
    let path = default_cred_path().ok_or(Error::ConfigDirUnavailable)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let contents = format!("{}\n{}\n", credentials.username, credentials.password);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&path)?;
    std::io::Write::write_all(&mut file, contents.as_bytes())?;

    Ok(())
}
