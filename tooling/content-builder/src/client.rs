//! Thin HTTP client for content-builder ↔ Curated API.

use reqwest::blocking::{Client, Response};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug)]
pub enum ApiError {
    Http(reqwest::Error),
    Status { status: u16, message: String },
    Message(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Http(e) => write!(f, "{e}"),
            ApiError::Status { status, message } => write!(f, "HTTP {status}: {message}"),
            ApiError::Message(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    pub fn status(&self) -> Option<u16> {
        match self {
            ApiError::Status { status, .. } => Some(*status),
            ApiError::Http(e) => e.status().map(|s| s.as_u16()),
            ApiError::Message(_) => None,
        }
    }

    /// Worth trying again: HTTP 5xx (Cloudflare 52x included), 429, timeouts, and dropped
    /// or refused connections. Every Content Builder call is safe to repeat.
    pub fn is_retryable(&self) -> bool {
        match self {
            ApiError::Status { status, .. } => *status >= 500 || *status == 429,
            ApiError::Http(e) => {
                e.is_timeout()
                    || e.is_connect()
                    || e.is_request()
                    || e.is_body()
                    || e.status().is_some_and(|s| s.is_server_error() || s.as_u16() == 429)
            }
            ApiError::Message(_) => false,
        }
    }

    /// The server or proxy ran out of time (5xx or a client-side timeout), as opposed to a
    /// refused connection or rate limit. A smaller request may get through.
    pub fn is_slow_answer(&self) -> bool {
        match self {
            ApiError::Status { status, .. } => *status >= 500,
            ApiError::Http(e) => e.is_timeout() || e.status().is_some_and(|s| s.is_server_error()),
            ApiError::Message(_) => false,
        }
    }

    /// One-line form for retry notices.
    pub fn short(&self) -> String {
        match self {
            ApiError::Status { status, .. } => format!("HTTP {status}"),
            ApiError::Http(e) if e.is_timeout() => "request timed out".into(),
            ApiError::Http(e) if e.is_connect() => "could not connect".into(),
            other => other.to_string(),
        }
    }
}

/// Longest wait for one Curated API call. Cloudflare cuts proxied requests at about 100 s.
pub const API_TIMEOUT: Duration = Duration::from_secs(90);
/// Register sends the whole manifest, so allow extra time for the request body.
pub const REGISTER_TIMEOUT: Duration = Duration::from_secs(180);

/// Timeout for a PUT of `bytes` straight to the object store: one minute plus 64 KiB/s.
pub fn transfer_timeout(bytes: u64) -> Duration {
    Duration::from_secs(60 + bytes / 65_536)
}

impl From<reqwest::Error> for ApiError {
    fn from(value: reqwest::Error) -> Self {
        ApiError::Http(value)
    }
}

#[derive(Debug, Clone)]
pub struct ApiClient {
    base: String,
    token: Option<String>,
    http: Client,
}

#[derive(Debug, Deserialize)]
pub struct AuthResponse {
    pub user_id: String,
    pub token: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct OwnedGame {
    pub app_id: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DepotRow {
    /// Depot ID `<app_id>_<NN>`.
    pub depot_id: String,
    #[serde(default)]
    pub depot_number: Option<i16>,
    pub name: String,
    #[serde(default)]
    pub os: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CasLimits {
    pub max_objects_per_missing_request: u32,
    pub max_objects_per_upload_url_request: u32,
    pub max_object_bytes: i64,
    pub max_concurrent_puts: u32,
    pub presign_ttl_seconds: u32,
    #[serde(default)]
    pub codecs: Vec<String>,
    /// Largest object sent with one PUT. Larger objects use multipart. Absent on older APIs.
    #[serde(default)]
    pub max_single_put_bytes: Option<u64>,
    /// Present when the API has the `cas/multipart/*` routes.
    #[serde(default)]
    pub multipart: Option<MultipartLimits>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct MultipartLimits {
    pub part_size_bytes: u64,
    pub max_parts: u32,
    pub max_part_urls_per_request: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MultipartCreated {
    pub upload_id: String,
    pub part_size_bytes: u64,
    pub part_count: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PartUrl {
    pub part_number: u32,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PartUrlsResponse {
    pub parts: Vec<PartUrl>,
    #[serde(default = "default_part_url_ttl")]
    pub ttl_seconds: u32,
}

fn default_part_url_ttl() -> u32 {
    3600
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CompletedPart {
    pub part_number: u32,
    pub etag: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct CasObjectRef {
    pub sha256: String,
    pub codec: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CasMissingResponse {
    pub missing: Vec<CasObjectRef>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CasUploadUrlEntry {
    pub sha256: String,
    pub codec: String,
    pub key: String,
    pub url: String,
    pub ttl_seconds: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CasUploadUrlsResponse {
    pub uploads: Vec<CasUploadUrlEntry>,
    #[serde(default)]
    #[allow(dead_code)]
    pub download_auth: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ChunkUrl {
    pub index: u32,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UploadLimits {
    pub min_chunk_size: i64,
    pub max_chunk_size: i64,
    pub default_chunk_size: i64,
    pub max_upload_bytes: i64,
    pub max_concurrent_chunks: u32,
    #[serde(default)]
    pub max_bandwidth_probe_bytes: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BandwidthProbeResponse {
    pub bytes: usize,
    #[serde(default)]
    pub limits: Option<UploadLimits>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct InitUploadResponse {
    pub upload_id: Uuid,
    pub depot_id: String,
    pub version: String,
    pub artifact_uri: String,
    pub artifact_sha256: String,
    pub total_bytes: i64,
    pub chunk_size: i64,
    pub chunk_count: u32,
    pub chunks: Vec<ChunkUrl>,
    #[serde(default)]
    pub limits: Option<UploadLimits>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CompleteUploadResponse {
    pub artifact_uri: String,
    pub artifact_sha256: String,
    pub depot_id: String,
    pub version: String,
    pub total_bytes: i64,
}

#[derive(Debug, Clone)]
pub struct RegisterManifestFile {
    pub path: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub codec: String,
    pub compressed_size_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegisteredBuild {
    pub id: Uuid,
    pub version: String,
    #[serde(default)]
    pub artifact_uri: Option<String>,
    #[serde(default)]
    pub artifact_sha256: Option<String>,
    #[serde(default)]
    pub depot_id: Option<String>,
    #[serde(default)]
    pub scan_status: Option<String>,
}

#[derive(Debug, Serialize)]
struct LoginBody<'a> {
    login: &'a str,
    password: &'a str,
}

#[derive(Debug, Serialize)]
struct InitBody<'a> {
    version: &'a str,
    total_bytes: i64,
    artifact_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    depot_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    chunk_size: Option<i64>,
}

#[derive(Debug, Serialize)]
struct CasObjectBody<'a> {
    sha256: &'a str,
    codec: &'a str,
}

#[derive(Debug, Serialize)]
struct CasObjectUploadBody<'a> {
    sha256: &'a str,
    codec: &'a str,
    compressed_size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct CasMissingBody<'a> {
    objects: Vec<CasObjectBody<'a>>,
}

#[derive(Debug, Serialize)]
struct CasUploadUrlsBody<'a> {
    objects: Vec<CasObjectUploadBody<'a>>,
}

#[derive(Debug, Serialize)]
struct MultipartCreateBody<'a> {
    sha256: &'a str,
    codec: &'a str,
    compressed_size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct MultipartPartUrlsBody<'a> {
    sha256: &'a str,
    codec: &'a str,
    upload_id: &'a str,
    part_numbers: &'a [u32],
}

#[derive(Debug, Serialize)]
struct MultipartCompleteBody<'a> {
    sha256: &'a str,
    codec: &'a str,
    upload_id: &'a str,
    parts: &'a [CompletedPart],
}

#[derive(Debug, Serialize)]
struct MultipartAbortBody<'a> {
    sha256: &'a str,
    codec: &'a str,
    upload_id: &'a str,
}

#[derive(Debug, Serialize)]
struct ManifestFileBody<'a> {
    path: &'a str,
    sha256: &'a str,
    size_bytes: u64,
    codec: &'a str,
    compressed_size_bytes: u64,
}

#[derive(Debug, Serialize)]
struct CreateBuildBody<'a> {
    version: &'a str,
    depot_id: &'a str,
    delivery: &'static str,
    artifact_sha256: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    changelog: Option<&'a str>,
    files: Vec<ManifestFileBody<'a>>,
}

/// True when `app_id` appears in the developer's owned app list.
pub fn owns_app(owned: &[OwnedGame], app_id: i64) -> bool {
    owned.iter().any(|g| g.app_id == app_id)
}

impl ApiClient {
    pub fn new(api_base: &str, token: Option<&str>) -> Result<Self, ApiError> {
        let http = Client::builder()
            .timeout(Duration::from_secs(600))
            .build()?;
        Ok(Self {
            base: api_base.trim_end_matches('/').to_string(),
            token: token.map(|t| t.to_string()),
            http,
        })
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn bearer(&self) -> Result<String, ApiError> {
        self.token
            .as_ref()
            .map(|t| format!("Bearer {t}"))
            .ok_or_else(|| {
                ApiError::Message(
                    "not signed in: run `curated-content-builder login` first".into(),
                )
            })
    }

    fn map_error(resp: Response) -> ApiError {
        let status = resp.status().as_u16();
        let body = resp.text().unwrap_or_default();
        let message = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|v| {
                v.get("error")
                    .and_then(|e| e.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or(body);
        let message = if status == 403
            && (message.is_empty()
                || message.contains("not game owner")
                || message.eq_ignore_ascii_case("forbidden"))
        {
            "not game owner: uploads and depot listing are limited to apps you own".into()
        } else {
            message
        };
        ApiError::Status { status, message }
    }

    pub fn login(&self, login: &str, password: &str) -> Result<AuthResponse, ApiError> {
        let resp = self
            .http
            .post(self.url("/auth/login"))
            .json(&LoginBody { login, password })
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    /// Apps owned by the signed-in developer (`GET /games`).
    pub fn list_owned_games(&self) -> Result<Vec<OwnedGame>, ApiError> {
        let resp = self
            .http
            .get(self.url("/games"))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    /// Fail unless the session owns `app_id` (checked via `GET /games`).
    pub fn require_app_ownership(&self, app_id: i64) -> Result<(), ApiError> {
        let owned = self.list_owned_games()?;
        if owns_app(&owned, app_id) {
            return Ok(());
        }
        Err(ApiError::Message(format!(
            "app {app_id} is not owned by this developer account: \
uploads and depot listing are limited to apps you own"
        )))
    }

    pub fn list_depots(&self, app_id: i64) -> Result<Vec<DepotRow>, ApiError> {
        self.require_app_ownership(app_id)?;
        let resp = self
            .http
            .get(self.url(&format!("/games/app/{app_id}/depots")))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    pub fn cas_limits(&self, app_id: i64) -> Result<CasLimits, ApiError> {
        let resp = self
            .http
            .get(self.url(&format!("/games/app/{app_id}/builds/cas/limits")))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    pub fn cas_missing(
        &self,
        app_id: i64,
        objects: &[CasObjectRef],
    ) -> Result<Vec<CasObjectRef>, ApiError> {
        let body = CasMissingBody {
            objects: objects
                .iter()
                .map(|o| CasObjectBody {
                    sha256: &o.sha256,
                    codec: &o.codec,
                })
                .collect(),
        };
        let resp = self
            .http
            .post(self.url(&format!("/games/app/{app_id}/builds/cas/missing")))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .json(&body)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        let parsed: CasMissingResponse = resp.json()?;
        Ok(parsed.missing)
    }

    pub fn cas_upload_urls(
        &self,
        app_id: i64,
        objects: &[(CasObjectRef, u64)],
    ) -> Result<Vec<CasUploadUrlEntry>, ApiError> {
        let body = CasUploadUrlsBody {
            objects: objects
                .iter()
                .map(|(o, size)| CasObjectUploadBody {
                    sha256: &o.sha256,
                    codec: &o.codec,
                    compressed_size_bytes: *size,
                })
                .collect(),
        };
        let resp = self
            .http
            .post(self.url(&format!("/games/app/{app_id}/builds/cas/upload-urls")))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .json(&body)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        let parsed: CasUploadUrlsResponse = resp.json()?;
        Ok(parsed.uploads)
    }

    pub fn put_cas_object(&self, url: &str, bytes: &[u8], content_type: &str) -> Result<(), ApiError> {
        let resp = self
            .http
            .put(url)
            .timeout(transfer_timeout(bytes.len() as u64))
            .header(CONTENT_TYPE, content_type)
            .body(bytes.to_vec())
            .send()?;
        if resp.status() != StatusCode::NO_CONTENT && !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(())
    }

    fn post_json<B: Serialize>(&self, path: &str, body: &B) -> Result<Response, ApiError> {
        let resp = self
            .http
            .post(self.url(path))
            .timeout(API_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .json(body)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp)
    }

    /// Start a multipart upload of one CAS object (`cas/multipart/create`).
    pub fn cas_multipart_create(
        &self,
        app_id: i64,
        object: &CasObjectRef,
        compressed_size_bytes: u64,
    ) -> Result<MultipartCreated, ApiError> {
        let body = MultipartCreateBody {
            sha256: &object.sha256,
            codec: &object.codec,
            compressed_size_bytes,
        };
        Ok(self
            .post_json(&format!("/games/app/{app_id}/builds/cas/multipart/create"), &body)?
            .json()?)
    }

    pub fn cas_multipart_part_urls(
        &self,
        app_id: i64,
        object: &CasObjectRef,
        upload_id: &str,
        part_numbers: &[u32],
    ) -> Result<PartUrlsResponse, ApiError> {
        let body = MultipartPartUrlsBody {
            sha256: &object.sha256,
            codec: &object.codec,
            upload_id,
            part_numbers,
        };
        Ok(self
            .post_json(&format!("/games/app/{app_id}/builds/cas/multipart/part-urls"), &body)?
            .json()?)
    }

    pub fn cas_multipart_complete(
        &self,
        app_id: i64,
        object: &CasObjectRef,
        upload_id: &str,
        parts: &[CompletedPart],
    ) -> Result<(), ApiError> {
        let body = MultipartCompleteBody {
            sha256: &object.sha256,
            codec: &object.codec,
            upload_id,
            parts,
        };
        self.post_json(&format!("/games/app/{app_id}/builds/cas/multipart/complete"), &body)?;
        Ok(())
    }

    pub fn cas_multipart_abort(
        &self,
        app_id: i64,
        object: &CasObjectRef,
        upload_id: &str,
    ) -> Result<(), ApiError> {
        let body = MultipartAbortBody {
            sha256: &object.sha256,
            codec: &object.codec,
            upload_id,
        };
        self.post_json(&format!("/games/app/{app_id}/builds/cas/multipart/abort"), &body)?;
        Ok(())
    }

    /// PUT one multipart part to its presigned URL and return its `ETag` exactly as sent.
    /// No `Content-Type`: only `host` is signed.
    pub fn put_part(&self, url: &str, bytes: Vec<u8>) -> Result<String, ApiError> {
        let resp = self
            .http
            .put(url)
            .timeout(transfer_timeout(bytes.len() as u64))
            .body(bytes)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        resp.headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
            .ok_or_else(|| {
                ApiError::Message("object store answered a part upload without an ETag".into())
            })
    }

    pub fn content_upload_limits(&self, app_id: i64) -> Result<UploadLimits, ApiError> {
        let resp = self
            .http
            .get(self.url(&format!(
                "/games/app/{app_id}/builds/content-upload/limits"
            )))
            .header(AUTHORIZATION, self.bearer()?)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    /// POST a probe body so the caller can time upload bandwidth. Returns elapsed
    /// client-side time and the server response (includes limits when supported).
    pub fn bandwidth_probe(
        &self,
        app_id: i64,
        body: &[u8],
    ) -> Result<(Duration, BandwidthProbeResponse), ApiError> {
        let started = std::time::Instant::now();
        let resp = self
            .http
            .post(self.url(&format!(
                "/games/app/{app_id}/builds/content-upload/bandwidth-probe"
            )))
            .header(AUTHORIZATION, self.bearer()?)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(body.to_vec())
            .send()?;
        let elapsed = started.elapsed();
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok((elapsed, resp.json()?))
    }

    pub fn init_content_upload(
        &self,
        app_id: i64,
        version: &str,
        total_bytes: i64,
        artifact_sha256: &str,
        depot_id: Option<&str>,
        chunk_size: Option<i64>,
    ) -> Result<InitUploadResponse, ApiError> {
        let resp = self
            .http
            .post(self.url(&format!(
                "/games/app/{app_id}/builds/content-upload/init"
            )))
            .header(AUTHORIZATION, self.bearer()?)
            .json(&InitBody {
                version,
                total_bytes,
                artifact_sha256,
                depot_id,
                chunk_size,
            })
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    pub fn put_chunk(&self, url: &str, bytes: &[u8]) -> Result<(), ApiError> {
        let resp = self
            .http
            .put(url)
            .header(CONTENT_TYPE, "application/octet-stream")
            .body(bytes.to_vec())
            .send()?;
        if resp.status() != StatusCode::NO_CONTENT && !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(())
    }

    pub fn complete_content_upload(
        &self,
        app_id: i64,
        upload_id: Uuid,
    ) -> Result<CompleteUploadResponse, ApiError> {
        let resp = self
            .http
            .post(self.url(&format!(
                "/games/app/{app_id}/builds/content-upload/{upload_id}/complete"
            )))
            .header(AUTHORIZATION, self.bearer()?)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }

    pub fn register_build(
        &self,
        app_id: i64,
        version: &str,
        artifact_sha256: &str,
        depot_id: &str,
        changelog: Option<&str>,
        files: &[RegisterManifestFile],
    ) -> Result<RegisteredBuild, ApiError> {
        let body = CreateBuildBody {
            version,
            depot_id,
            delivery: "cas_files",
            artifact_sha256,
            changelog,
            files: files
                .iter()
                .map(|f| ManifestFileBody {
                    path: &f.path,
                    sha256: &f.sha256,
                    size_bytes: f.size_bytes,
                    codec: &f.codec,
                    compressed_size_bytes: f.compressed_size_bytes,
                })
                .collect(),
        };
        let resp = self
            .http
            .post(self.url(&format!("/games/app/{app_id}/builds")))
            .timeout(REGISTER_TIMEOUT)
            .header(AUTHORIZATION, self.bearer()?)
            .json(&body)
            .send()?;
        if !resp.status().is_success() {
            return Err(Self::map_error(resp));
        }
        Ok(resp.json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_joins_without_double_slash() {
        let c = ApiClient::new("http://localhost:8080/", None).unwrap();
        assert_eq!(c.url("/auth/login"), "http://localhost:8080/auth/login");
    }

    #[test]
    fn retryable_errors_are_5xx_429_and_network() {
        let st = |status| ApiError::Status {
            status,
            message: String::new(),
        };
        for code in [500, 502, 503, 520, 524, 429] {
            assert!(st(code).is_retryable(), "{code}");
        }
        for code in [400, 401, 403, 404, 409] {
            assert!(!st(code).is_retryable(), "{code}");
        }
        assert!(st(524).is_slow_answer());
        assert!(!st(429).is_slow_answer());
        assert!(!ApiError::Message("x".into()).is_retryable());
        let refused = Client::new()
            .get("http://127.0.0.1:9/")
            .timeout(Duration::from_secs(5))
            .send()
            .unwrap_err();
        assert!(ApiError::Http(refused).is_retryable());
    }

    #[test]
    fn transfer_timeout_grows_with_size() {
        assert_eq!(transfer_timeout(0), Duration::from_secs(60));
        assert_eq!(transfer_timeout(8_388_608), Duration::from_secs(188));
    }

    #[test]
    fn owns_app_matches_app_id() {
        let owned = vec![
            OwnedGame {
                app_id: 1000,
                title: Some("A".into()),
                id: None,
            },
            OwnedGame {
                app_id: 2000,
                title: None,
                id: None,
            },
        ];
        assert!(owns_app(&owned, 1000));
        assert!(owns_app(&owned, 2000));
        assert!(!owns_app(&owned, 3000));
    }

    #[test]
    fn api_depot_rows_use_depot_ids() {
        let rows: Vec<DepotRow> = serde_json::from_str(
            r#"[{"depot_id":"1000_00","depot_number":0,"name":"Base content","os":"any","arch":"any","language":"","game_id":"x"}]"#,
        )
        .unwrap();
        assert_eq!(rows[0].depot_id, "1000_00");
        assert_eq!(rows[0].depot_number, Some(0));
        let body = serde_json::to_value(InitBody {
            version: "1.0.0",
            total_bytes: 1,
            artifact_sha256: "ab",
            depot_id: Some("1000_01"),
            chunk_size: None,
        })
        .unwrap();
        assert_eq!(body["depot_id"], "1000_01");
        assert!(body.get("depot_key").is_none());
    }
}
