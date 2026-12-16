use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config;

const API_BASE: &str = "https://api.nexusmods.com/v1";
const APPLICATION_NAME: &str = "ModSmith";
const APPLICATION_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, thiserror::Error)]
pub enum NexusError {
    #[error("no Nexus API key: set MODSMITH_NEXUS_KEY or write {0}")]
    MissingKey(String),
    #[error("cannot read Nexus API key file {path}: {source}")]
    KeyFile {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("Nexus API request failed: {0}")]
    Request(#[from] reqwest::Error),
    #[error("Nexus API returned HTTP {status}: {body}")]
    Http { status: u16, body: String },
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UserValidation {
    pub name: Option<String>,
    pub is_premium: bool,
    pub is_supporter: bool,
    pub user_id: u64,
}

/// Read the Nexus API key from `MODSMITH_NEXUS_KEY`, then from the key file.
pub fn read_api_key() -> Result<String, NexusError> {
    if let Ok(key) = std::env::var("MODSMITH_NEXUS_KEY") {
        let key = key.trim().to_owned();
        if !key.is_empty() {
            return Ok(key);
        }
    }
    let path = config::nexus_api_key_path()
        .ok_or_else(|| NexusError::MissingKey("(config dir unknown)".to_owned()))?;
    read_api_key_from(&path)
}

pub fn read_api_key_from(path: &Path) -> Result<String, NexusError> {
    let raw = std::fs::read_to_string(path).map_err(|source| NexusError::KeyFile {
        path: path.display().to_string(),
        source,
    })?;
    let key = raw.trim().to_owned();
    if key.is_empty() {
        return Err(NexusError::MissingKey(path.display().to_string()));
    }
    Ok(key)
}

pub struct NexusClient {
    http: reqwest::blocking::Client,
    api_key: String,
}

impl NexusClient {
    pub fn with_api_key(api_key: String) -> Result<Self, NexusError> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(format!("{APPLICATION_NAME}/{APPLICATION_VERSION}"))
            .build()?;
        Ok(Self { http, api_key })
    }

    pub fn from_config() -> Result<Self, NexusError> {
        Self::with_api_key(read_api_key()?)
    }

    fn get(&self, path: &str) -> Result<reqwest::blocking::Response, NexusError> {
        let url = format!("{API_BASE}{path}");
        let response = self
            .http
            .get(&url)
            .header("apikey", &self.api_key)
            .header("Application-Name", APPLICATION_NAME)
            .header("Application-Version", APPLICATION_VERSION)
            .send()?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().unwrap_or_default();
            return Err(NexusError::Http {
                status: status.as_u16(),
                body,
            });
        }
        Ok(response)
    }

    pub fn validate_user(&self) -> Result<UserValidation, NexusError> {
        Ok(self.get("/users/validate.json")?.json()?)
    }
}
