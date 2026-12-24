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
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub uploaded_timestamp: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NexusUpdateStatus {
    pub domain: String,
    pub mod_id: u64,
    pub installed_file_id: u64,
    pub installed_file_name: Option<String>,
    pub installed_version: Option<String>,
    pub latest_file_id: Option<u64>,
    pub latest_file_name: Option<String>,
    pub latest_version: Option<String>,
    pub latest_category: Option<String>,
    pub latest_uploaded_timestamp: Option<u64>,
    pub update_available: bool,
}

fn non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn file_display_name(file: &NexusFileInfo) -> Option<String> {
    non_empty(Some(file.name.as_str())).or_else(|| non_empty(Some(file.file_name.as_str())))
}

fn file_version(file: &NexusFileInfo) -> Option<String> {
    non_empty(file.version.as_deref()).or_else(|| non_empty(file.mod_version.as_deref()))
}

/// Compare the installed Nexus file with the latest main file from
/// `files.json`. Optional/secondary files never hide a newer main file, and
/// sibling MAIN variants with the same version (e.g. ESL vs ESP) do not count
/// as an update.
pub fn update_status_from_files(
    domain: &str,
    mod_id: u64,
    installed_file_id: u64,
    files: &[NexusFileInfo],
) -> NexusUpdateStatus {
    let installed = files.iter().find(|file| file.file_id == installed_file_id);
    let main_exists = files.iter().any(|file| {
        file.category_name
            .as_deref()
            .is_some_and(|category| category.trim().eq_ignore_ascii_case("MAIN"))
    });
    let primary_exists = files.iter().any(|file| file.is_primary == Some(true));
    let latest = files
        .iter()
        .filter(|file| {
            if main_exists {
                file.category_name
                    .as_deref()
                    .is_some_and(|category| category.trim().eq_ignore_ascii_case("MAIN"))
            } else if primary_exists {
                file.is_primary == Some(true)
            } else {
                true
            }
        })
        .max_by_key(|file| {
            (
                file.uploaded_timestamp.unwrap_or(0),
                file.is_primary == Some(true),
                file.file_id,
            )
        });
    let update_available = latest.is_some_and(|latest| {
        if latest.file_id == installed_file_id {
            return false;
        }
        let Some(installed) = installed else {
            return true;
        };
        let latest_version = file_version(latest);
        let installed_version = file_version(installed);
        match (latest_version, installed_version) {
            (Some(latest_version), Some(installed_version)) => {
                if latest_version.eq_ignore_ascii_case(&installed_version) {
                    false
                } else {
                    match (latest.uploaded_timestamp, installed.uploaded_timestamp) {
                        (Some(latest_ts), Some(installed_ts)) => latest_ts > installed_ts,
                        _ => true,
                    }
                }
            }
            _ => match (latest.uploaded_timestamp, installed.uploaded_timestamp) {
                (Some(latest_ts), Some(installed_ts)) => latest_ts > installed_ts,
                _ => false,
            },
        }
    });
    NexusUpdateStatus {
        domain: domain.to_owned(),
        mod_id,
        installed_file_id,
        installed_file_name: installed.and_then(file_display_name),
        installed_version: installed.and_then(file_version),
        latest_file_id: latest.map(|file| file.file_id),
        latest_file_name: latest.and_then(file_display_name),
        latest_version: latest.and_then(file_version),
        latest_category: latest.and_then(|file| non_empty(file.category_name.as_deref())),
        latest_uploaded_timestamp: latest.and_then(|file| file.uploaded_timestamp),
        update_available,
    }
}

/// Canonical Nexus mod page URL for a game id (`fo4`, `cp2077`, `starfield`)
/// or domain (`fallout4`, `cyberpunk2077`).
pub fn mod_page_url(game: &str, mod_id: u64) -> Option<String> {
    let domain = crate::games::canonical_game(game)
        .and_then(crate::games::nexus_domain)?;
    Some(format!("https://www.nexusmods.com/{domain}/mods/{mod_id}"))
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
    download_http: reqwest::blocking::Client,
    api_key: String,
}

impl NexusClient {
    pub fn with_api_key(api_key: String) -> Result<Self, NexusError> {
        let http = reqwest::blocking::Client::builder()
            .user_agent(format!("{APPLICATION_NAME}/{APPLICATION_VERSION}"))
            .timeout(Duration::from_secs(15))
            .build()?;
        // Large mod archives can take many minutes; do not cap the total body
        // transfer time (keep only a connection timeout).
        let download_http = reqwest::blocking::Client::builder()
            .user_agent(format!("{APPLICATION_NAME}/{APPLICATION_VERSION}"))
            .connect_timeout(Duration::from_secs(30))
            .build()?;
        Ok(Self { http, download_http, api_key })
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

    /// Check whether a newer file is available for a mod. `game` accepts both
    /// ModSmith ids (`fo4`, `cp2077`, `starfield`) and Nexus domains.
    pub fn mod_update_status(
        &self,
        game: &str,
        mod_id: u64,
        installed_file_id: u64,
    ) -> Result<NexusUpdateStatus, NexusError> {
        let domain = crate::games::canonical_game(game)
            .and_then(crate::games::nexus_domain)
            .ok_or_else(|| NexusError::Api(format!("unsupported game '{game}' for Nexus update check")))?;
        let files = self.mod_files(domain, mod_id)?;
        if files.is_empty() {
            return Err(NexusError::Api(format!(
                "Nexus returned no files for {domain} mod {mod_id}"
            )));
        }
        Ok(update_status_from_files(domain, mod_id, installed_file_id, &files))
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
        self.download_to_file_with_progress(url, dest, |_, _| {})
    }

    /// Stream an HTTP URL to `dest` via a temporary `.part` file while reporting
    /// `(downloaded_bytes, total_bytes)` at a throttled interval.
    pub fn download_to_file_with_progress<F>(
        &self,
        url: &str,
        dest: &Path,
        mut progress: F,
    ) -> Result<(), NexusError>
    where
        F: FnMut(u64, Option<u64>),
    {
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let part = dest.with_extension(format!(
            "part-{}",
            std::process::id()
        ));
        let mut response = self.download_http.get(url).send()?;
        let status = response.status();
        if !status.is_success() {
            let body: String = response.text().unwrap_or_default().chars().take(300).collect();
            return Err(NexusError::Http {
                status: status.as_u16(),
                body,
            });
        }
        let total = response.content_length();
        let mut file = std::fs::File::create(&part)?;
        use std::io::{Read, Write};
        let mut downloaded = 0u64;
        let mut last_report = std::time::Instant::now();
        progress(0, total);
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let read = response.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read])?;
            downloaded += read as u64;
            if last_report.elapsed() >= std::time::Duration::from_millis(150) {
                progress(downloaded, total);
                last_report = std::time::Instant::now();
            }
        }
        file.flush()?;
        drop(file);
        progress(downloaded, total);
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

    fn test_file(
        file_id: u64,
        name: &str,
        version: &str,
        uploaded_timestamp: u64,
        is_primary: bool,
    ) -> NexusFileInfo {
        NexusFileInfo {
            file_id,
            name: name.to_owned(),
            file_name: format!("{name}-{file_id}.zip"),
            mod_version: Some(version.to_owned()),
            size: Some(1024),
            size_kb: Some(1),
            md5: None,
            category_name: Some(if is_primary { "MAIN" } else { "OPTIONAL" }.to_owned()),
            is_primary: Some(is_primary),
            version: Some(version.to_owned()),
            uploaded_timestamp: Some(uploaded_timestamp),
        }
    }

    #[test]
    fn update_status_compares_against_latest_primary_file() {
        let files = vec![
            test_file(100, "Main 1.0", "1.0", 1000, true),
            test_file(200, "Main 1.1", "1.1", 2000, true),
            test_file(300, "Optional patch", "9.0", 3000, false),
        ];
        let available = update_status_from_files("fallout4", 42, 100, &files);
        assert!(available.update_available);
        assert_eq!(available.latest_file_id, Some(200));
        assert_eq!(available.latest_version.as_deref(), Some("1.1"));
        assert_eq!(available.installed_version.as_deref(), Some("1.0"));

        let current = update_status_from_files("fallout4", 42, 200, &files);
        assert!(!current.update_available);
        assert_eq!(current.latest_file_id, Some(200));

        let removed_old_file = update_status_from_files("fallout4", 42, 999, &files);
        assert!(removed_old_file.update_available);
        assert_eq!(removed_old_file.installed_file_name, None);

        let optional_only = vec![test_file(400, "Optional", "1", 4000, false)];
        let no_primary = update_status_from_files("fallout4", 42, 100, &optional_only);
        assert!(no_primary.update_available);
        assert_eq!(no_primary.latest_file_id, Some(400));

        // ESL/ESP sibling main files with the same version are not an update.
        let mut esl = test_file(131403, "Loot Detector (ESL)", "3800", 1528349792, false);
        esl.category_name = Some("MAIN".to_owned());
        let esp = test_file(131404, "Loot Detector (ESP)", "3800", 1528349839, true);
        let siblings = vec![esl, esp];
        let same_version = update_status_from_files("fallout4", 4380, 131403, &siblings);
        assert!(!same_version.update_available);
        assert_eq!(same_version.latest_file_id, Some(131404));
    }

    #[test]
    fn mod_page_url_uses_nexus_domain() {
        assert_eq!(
            mod_page_url("fo4", 12345).as_deref(),
            Some("https://www.nexusmods.com/fallout4/mods/12345")
        );
        assert_eq!(
            mod_page_url("cyberpunk2077", 7780).as_deref(),
            Some("https://www.nexusmods.com/cyberpunk2077/mods/7780")
        );
        assert_eq!(mod_page_url("unknown", 1), None);
    }
}
