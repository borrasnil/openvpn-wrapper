use crate::DEFAULT_CRED_PATH;
use crate::error::Error;
use std::fs;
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
    let credentials: Result<Credentials, Error> = match path {
        Some(p) => load_creds(p),
        None => load_creds(PathBuf::from(DEFAULT_CRED_PATH)),
    };
    credentials
}

pub fn save_creds(credentials: &Credentials) -> Result<(), Error> {
    let path = std::path::Path::new(DEFAULT_CRED_PATH);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let contents = format!("{}\n{}\n", credentials.username, credentials.password);
    fs::write(DEFAULT_CRED_PATH, contents)?;
    Ok(())
}

fn load_creds(path: PathBuf) -> Result<Credentials, Error> {
    let path = PathBuf::from(path);
    let credentials: Credentials = Credentials::from_path(path)?;

    Ok(credentials)
}
