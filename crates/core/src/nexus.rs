use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use reqwest::header::HeaderMap;
use serde::{Deserialize, Serialize};

use crate::config;

const API_BASE: &str = "https://api.nexusmods.com/v1";
const API_ROOT: &str = "https://api.nexusmods.com";
const GRAPHQL_URL: &str = "https://api.nexusmods.com/v2/graphql";
const APPLICATION_NAME: &str = "ModSmith";
const APPLICATION_VERSION: &str = env!("CARGO_PKG_VERSION");
const MAX_ATTEMPTS: u32 = 3;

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
    #[error("Nexus API error: {0}")]
    Api(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UserValidation {
    pub name: Option<String>,
    pub is_premium: bool,
    pub is_supporter: bool,
    pub user_id: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DownloadLink {
    #[serde(rename = "URI")]
    pub uri: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub short_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct NexusFileInfo {
    pub file_id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub file_name: String,
    #[serde(default)]
    pub mod_version: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub size_kb: Option<u64>,
    #[serde(default)]
    pub md5: Option<String>,
    #[serde(default)]
    pub category_name: Option<String>,
    #[serde(default)]
    pub is_primary: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct FilesResponse {
    #[serde(default)]
    files: Vec<NexusFileInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionRevisionInfo {
    #[serde(rename = "revisionNumber")]
    pub revision_number: u32,
    pub id: u64,
    #[serde(rename = "collectionId")]
    pub collection_id: u64,
    #[serde(rename = "downloadLink")]
    pub download_link: String,
    #[serde(rename = "modCount")]
    pub mod_count: u32,
    #[serde(default)]
    pub latest: Option<bool>,
    pub collection: CollectionSummary,
    #[serde(rename = "modFiles", default)]
    pub mod_files: Vec<CollectionModFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionSummary {
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionModFile {
    #[serde(rename = "fileId")]
    pub file_id: u64,
    #[serde(default)]
    pub optional: bool,
    pub file: CollectionModFileRef,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CollectionModFileRef {
    #[serde(rename = "modId")]
    pub mod_id: u64,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NexusUsage {
    pub hourly_limit: Option<u32>,
    pub hourly_remaining: Option<u32>,
    pub hourly_reset: Option<u64>,
    pub daily_limit: Option<u32>,
    pub daily_remaining: Option<u32>,
    pub daily_reset: Option<u64>,
    pub updated_at: Option<u64>,
}

static NEXUS_USAGE: OnceLock<Mutex<Option<NexusUsage>>> = OnceLock::new();

fn usage_path() -> Option<PathBuf> {
    config::config_dir().map(|dir| dir.join("nexus_usage.json"))
}

pub fn load_nexus_usage() -> Option<NexusUsage> {
    let path = usage_path()?;
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn cached_nexus_usage() -> Option<NexusUsage> {
    let lock = NEXUS_USAGE.get_or_init(|| Mutex::new(load_nexus_usage()));
    lock.lock().ok().and_then(|guard| guard.clone())
}

fn store_nexus_usage(usage: &NexusUsage) {
    let lock = NEXUS_USAGE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(usage.clone());
    }
    if let Some(path) = usage_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(usage) {
            let _ = std::fs::write(path, bytes);
        }
    }
}

fn header_u32(headers: &HeaderMap, name: &str) -> Option<u32> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse().ok())
}

fn apply_usage_headers(headers: &HeaderMap, usage: &mut NexusUsage) -> bool {
    let mut changed = false;
    macro_rules! apply {
        ($field:ident, $name:literal, $parser:ident) => {
            if let Some(value) = $parser(headers, $name) {
                if usage.$field != Some(value) {
                    usage.$field = Some(value);
                    changed = true;
                }
            }
        };
    }
    apply!(hourly_limit, "x-rl-hourly-limit", header_u32);
    apply!(hourly_remaining, "x-rl-hourly-remaining", header_u32);
    apply!(hourly_reset, "x-rl-hourly-reset", header_u64);
    apply!(daily_limit, "x-rl-daily-limit", header_u32);
    apply!(daily_remaining, "x-rl-daily-remaining", header_u32);
    apply!(daily_reset, "x-rl-daily-reset", header_u64);
    changed
}

fn record_usage_headers(headers: &HeaderMap) {
    let mut usage = cached_nexus_usage().unwrap_or_default();
    if apply_usage_headers(headers, &mut usage) {
        usage.updated_at = Some(config::now_unix());
        store_nexus_usage(&usage);
    }
}

/// Save a Nexus API key (trimmed) to `<config>/nexus_api_key` with mode 0600.
pub fn write_api_key(api_key: &str) -> Result<PathBuf, NexusError> {
    let key = api_key.trim();
    if key.is_empty() {
        return Err(NexusError::Api("Nexus API key is empty".to_owned()));
    }
    if key.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(NexusError::Api("Nexus API key contains whitespace or control characters".to_owned()));
    }
    let path = config::nexus_api_key_path()
        .ok_or_else(|| NexusError::MissingKey("(config dir unknown)".to_owned()))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true).mode(0o600);
        let mut file = options.open(&path)?;
        file.write_all(key.as_bytes())?;
        file.write_all(b"\n")?;
        let permissions = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(&path, permissions)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&path, format!("{key}\n"))?;
    }
    Ok(path)
}

/// Remove the stored Nexus API key file; returns whether a file existed.
pub fn clear_api_key() -> Result<bool, NexusError> {
    let Some(path) = config::nexus_api_key_path() else {
        return Ok(false);
    };
    match std::fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(NexusError::Io(error)),
    }
}

pub struct NexusClient {
    http: reqwest::blocking::Client,
    api_key: String,
}

impl NexusClient {
    pub fn with_api_key(api_key: String) -> Result<Self, NexusError> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(format!("{APPLICATION_NAME}/{APPLICATION_VERSION}"))
            .timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self { http, api_key })
    }

    pub fn from_config() -> Result<Self, NexusError> {
        Self::with_api_key(read_api_key()?)
    }

    fn auth_headers(&self, request: reqwest::blocking::RequestBuilder) -> reqwest::blocking::RequestBuilder {
        request
            .header("apikey", &self.api_key)
            .header("Application-Name", APPLICATION_NAME)
            .header("Application-Version", APPLICATION_VERSION)
    }

    fn get_raw(&self, url: &str, query: &[(&str, String)]) -> Result<reqwest::blocking::Response, NexusError> {
        let mut last_error = None;
        for attempt in 0..MAX_ATTEMPTS {
            let mut request = self.auth_headers(self.http.get(url));
            if !query.is_empty() {
                request = request.query(query);
            }
            match request.send() {
                Ok(response) => {
                    record_usage_headers(response.headers());
                    let status = response.status();
                    if status.is_success() {
                        return Ok(response);
                    }
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    let body: String = response.text().unwrap_or_default().chars().take(600).collect();
                    last_error = Some(NexusError::Http {
                        status: status.as_u16(),
                        body,
                    });
                    if !retryable || attempt + 1 == MAX_ATTEMPTS {
                        break;
                    }
                }
                Err(error) => {
                    last_error = Some(NexusError::Request(error));
                    if attempt + 1 == MAX_ATTEMPTS {
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(500 * u64::from(attempt + 1)));
        }
        Err(last_error.unwrap_or_else(|| NexusError::Api("request failed".to_owned())))
    }

    fn get(&self, path: &str) -> Result<reqwest::blocking::Response, NexusError> {
        self.get_raw(&format!("{API_BASE}{path}"), &[])
    }

    pub fn validate_user(&self) -> Result<UserValidation, NexusError> {
        Ok(self.get("/users/validate.json")?.json()?)
    }

    pub fn mod_files(
        &self,
        game_domain: &str,
        mod_id: u64,
    ) -> Result<Vec<NexusFileInfo>, NexusError> {
        let response: FilesResponse = self
            .get(&format!("/games/{game_domain}/mods/{mod_id}/files.json"))?
            .json()?;
        Ok(response.files)
    }

    pub fn file_info(
        &self,
        game_domain: &str,
        mod_id: u64,
        file_id: u64,
    ) -> Result<NexusFileInfo, NexusError> {
        let files = self.mod_files(game_domain, mod_id)?;
        files
            .into_iter()
            .find(|f| f.file_id == file_id)
            .ok_or_else(|| {
                NexusError::Api(format!(
                    "file {file_id} not found for {game_domain} mod {mod_id}"
                ))
            })
    }

    /// Resolve a CDN download link for a mod file. `key`/`expires`/`user_id` are the
    /// parameters from an `nxm://` link and are needed for free accounts.
    pub fn download_links(
        &self,
        game_domain: &str,
        mod_id: u64,
        file_id: u64,
        nxm: Option<(&str, &str, &str)>,
    ) -> Result<Vec<DownloadLink>, NexusError> {
        let url = format!("{API_BASE}/games/{game_domain}/mods/{mod_id}/files/{file_id}/download_link.json");
        let mut query: Vec<(&str, String)> = Vec::new();
        if let Some((key, expires, user_id)) = nxm {
            query.push(("key", key.to_owned()));
            query.push(("expires", expires.to_owned()));
            query.push(("user_id", user_id.to_owned()));
        }
        let links: Vec<DownloadLink> = self.get_raw(&url, &query)?.json()?;
        if links.is_empty() {
            return Err(NexusError::Api("Nexus returned no download links".to_owned()));
        }
        Ok(links)
    }

    fn graphql(&self, query: &str, variables: serde_json::Value) -> Result<serde_json::Value, NexusError> {
        let payload = serde_json::json!({"query": query, "variables": variables});
        let mut last_error = None;
        for attempt in 0..MAX_ATTEMPTS {
            let request = self
                .auth_headers(self.http.post(GRAPHQL_URL))
                .json(&payload);
            match request.send() {
                Ok(response) => {
                    record_usage_headers(response.headers());
                    let status = response.status();
                    let text = response.text().unwrap_or_default();
                    if !status.is_success() {
                        last_error = Some(NexusError::Http {
                            status: status.as_u16(),
                            body: text.chars().take(600).collect(),
                        });
                        if (status.as_u16() == 429 || status.is_server_error())
                            && attempt + 1 < MAX_ATTEMPTS
                        {
                            std::thread::sleep(Duration::from_millis(500 * u64::from(attempt + 1)));
                            continue;
                        }
                        break;
                    }
                    let parsed: serde_json::Value = serde_json::from_str(&text)
                        .map_err(|e| NexusError::Api(format!("invalid GraphQL response: {e}")))?;
                    if let Some(errors) = parsed.get("errors") {
                        return Err(NexusError::Api(format!("GraphQL errors: {errors}")));
                    }
                    return parsed
                        .get("data")
                        .cloned()
                        .ok_or_else(|| NexusError::Api("GraphQL response has no data".to_owned()));
                }
                Err(error) => {
                    last_error = Some(NexusError::Request(error));
                    if attempt + 1 < MAX_ATTEMPTS {
                        std::thread::sleep(Duration::from_millis(500 * u64::from(attempt + 1)));
                        continue;
                    }
                    break;
                }
            }
        }
        Err(last_error.unwrap_or_else(|| NexusError::Api("GraphQL request failed".to_owned())))
    }

    /// Fetch the Nexus mod-page category label (e.g. "Body, Face, and Hair",
    /// "Models and Textures") for a mod via GraphQL. Returns `None` when Nexus
    /// has no category or the field is empty.
    pub fn mod_category(
        &self,
        game_id: u64,
        mod_id: u64,
    ) -> Result<Option<String>, NexusError> {
        let query = format!(
            "query {{ mod(modId: {mod_id}, gameId: {game_id}) {{ name category }} }}"
        );
        let data = self.graphql(&query, serde_json::json!({}))?;
        let category = data
            .get("mod")
            .and_then(|value| value.get("category"))
            .and_then(|value| value.as_str())
            .map(str::trim)
            .filter(|category| !category.is_empty())
            .map(str::to_owned);
        Ok(category)
    }

    /// Fetch a collection revision by slug, optionally pinned to a revision number.
    pub fn collection_revision(
        &self,
        slug: &str,
        game_domain: Option<&str>,
        revision: Option<u32>,
    ) -> Result<CollectionRevisionInfo, NexusError> {
        let query = r#"query($slug:String,$domainName:String,$revision:Int){
            collectionRevision(slug:$slug, domainName:$domainName, revision:$revision){
                revisionNumber id collectionId downloadLink modCount latest
                collection { name slug }
                modFiles { fileId optional file { modId } }
            }
        }"#;
        let data = self.graphql(
            query,
            serde_json::json!({"slug": slug, "domainName": game_domain, "revision": revision}),
        )?;
        let revision_value = data
            .get("collectionRevision")
            .cloned()
            .filter(|v| !v.is_null())
            .ok_or_else(|| NexusError::Api(format!("collection '{slug}' not found")))?;
        serde_json::from_value(revision_value)
            .map_err(|e| NexusError::Api(format!("unexpected collection revision payload: {e}")))
    }

    /// Download the curator archive (7z with `collection.json`) for a collection revision.
    pub fn download_collection_archive(
        &self,
        revision: &CollectionRevisionInfo,
        dest: &Path,
    ) -> Result<PathBuf, NexusError> {
        let link_url = if revision.download_link.starts_with("http") {
            revision.download_link.clone()
        } else {
            format!("{API_ROOT}{}", revision.download_link)
        };
        let response = self.get_raw(&link_url, &[])?;
        let body: serde_json::Value = response.json()?;
        let uri = body
            .get("download_links")
            .and_then(|v| v.as_array())
            .and_then(|links| links.first())
            .and_then(|link| link.get("URI"))
            .and_then(|uri| uri.as_str())
            .or_else(|| {
                body.get("download_link")
                    .and_then(|d| d.get("URI"))
                    .and_then(|uri| uri.as_str())
            })
            .ok_or_else(|| NexusError::Api("collection download_link response has no URI".to_owned()))?
            .to_owned();
        self.download_to_file(&uri, dest)?;
        Ok(dest.to_path_buf())
    }

    /// Stream an HTTP URL to `dest` via a temporary `.part` file.
    pub fn download_to_file(&self, url: &str, dest: &Path) -> Result<(), NexusError> {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let part = dest.with_extension(format!(
            "part-{}",
            std::process::id()
        ));
        let mut response = self.http.get(url).send()?;
        let status = response.status();
        if !status.is_success() {
            let body: String = response.text().unwrap_or_default().chars().take(300).collect();
            return Err(NexusError::Http {
                status: status.as_u16(),
                body,
            });
        }
        let mut file = std::fs::File::create(&part)?;
        std::io::copy(&mut response, &mut file)?;
        use std::io::Write;
        file.flush()?;
        drop(file);
        std::fs::rename(&part, dest)?;
        Ok(())
    }
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use reqwest::header::HeaderValue;

    #[test]
    fn parses_rate_limit_headers() {
        let mut headers = HeaderMap::new();
        headers.insert("x-rl-hourly-limit", HeaderValue::from_static("100"));
        headers.insert("x-rl-hourly-remaining", HeaderValue::from_static("87"));
        headers.insert("x-rl-hourly-reset", HeaderValue::from_static("1700000000"));
        headers.insert("x-rl-daily-limit", HeaderValue::from_static("2500"));
        headers.insert("x-rl-daily-remaining", HeaderValue::from_static("1234"));
        headers.insert("x-rl-daily-reset", HeaderValue::from_static("1700086400"));
        let mut usage = NexusUsage::default();
        assert!(apply_usage_headers(&headers, &mut usage));
        assert_eq!(usage.hourly_limit, Some(100));
        assert_eq!(usage.hourly_remaining, Some(87));
        assert_eq!(usage.hourly_reset, Some(1_700_000_000));
        assert_eq!(usage.daily_limit, Some(2500));
        assert_eq!(usage.daily_remaining, Some(1234));
        assert_eq!(usage.daily_reset, Some(1_700_086_400));
        assert!(!apply_usage_headers(&headers, &mut usage));
    }
}
