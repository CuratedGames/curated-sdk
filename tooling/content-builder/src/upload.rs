//! End-to-end: stage CAS blobs → upload missing objects → register build on a depot.

use crate::client::{
    ApiClient, ApiError, CasLimits, CasObjectRef, ChunkUrl, CompletedPart, MultipartLimits,
    RegisterManifestFile, UploadLimits,
};
use crate::retry::{with_retry, RetryPolicy, StepError};
use crate::pack::{
    chunk_len_at, manifest_content_sha256, prepare_cas_entries, read_file_chunk_at, PackError,
    PreparedCasFile,
};
use crate::throughput::{
    choose_chunk_size, choose_concurrency, BANDWIDTH_PROBE_BYTES, DEFAULT_CHUNK_SIZE,
    DEFAULT_CONCURRENCY, MAX_CHUNK_SIZE, MAX_CONCURRENCY, MIN_CHUNK_SIZE,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct UploadOptions {
    pub app_id: i64,
    pub content_root: PathBuf,
    pub version: String,
    /// Depot ID `<app_id>_<NN>`. `None`: the base depot `<app_id>_00`.
    pub depot_id: Option<String>,
    pub desc: Option<String>,
    pub build_output: Option<PathBuf>,
    /// Explicit chunk size. `None`: measure bandwidth and pick within server limits.
    pub chunk_size: Option<i64>,
    /// Parallel chunk PUTs. `None`: derive from measured bandwidth (capped by server).
    pub concurrency: Option<usize>,
}

#[derive(Debug, Clone)]
pub struct UploadResult {
    pub build: crate::client::RegisteredBuild,
    pub artifact_uri: String,
    pub artifact_sha256: String,
    pub depot_id: String,
    pub manifest_sha256: String,
    pub file_count: usize,
    pub uploaded_objects: usize,
    pub reused_objects: usize,
    pub concurrency: usize,
}

#[derive(Debug)]
pub enum UploadError {
    Api(ApiError),
    Pack(PackError),
    /// A network step that failed after retries.
    Step(StepError),
    Message(String),
}

impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UploadError::Api(e) => write!(f, "{e}"),
            UploadError::Pack(e) => write!(f, "{e}"),
            UploadError::Step(e) => write!(f, "{e}"),
            UploadError::Message(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for UploadError {}

impl From<ApiError> for UploadError {
    fn from(value: ApiError) -> Self {
        UploadError::Api(value)
    }
}

impl From<StepError> for UploadError {
    fn from(value: StepError) -> Self {
        UploadError::Step(value)
    }
}

impl From<PackError> for UploadError {
    fn from(value: PackError) -> Self {
        UploadError::Pack(value)
    }
}

/// Check a depot ID before any network call: `<app_id>_<NN>` (two-digit number) of the
/// app being uploaded. Returns the trimmed ID.
pub fn validate_depot_id(raw: &str, app_id: i64) -> Result<String, String> {
    let id = raw.trim();
    let well_formed = id.split_once('_').is_some_and(|(app, number)| {
        !app.is_empty()
            && app.bytes().all(|b| b.is_ascii_digit())
            && number.len() == 2
            && number.bytes().all(|b| b.is_ascii_digit())
    });
    if !well_formed {
        return Err(format!(
            "invalid depot id '{id}': expected <app_id>_<NN>, for example {app_id}_00 \
(the base depot) or {app_id}_01. Depot keys such as 'content' and UUIDs are no longer \
accepted; run `curated-content-builder list-depots --app-id {app_id}` to see the depot IDs"
        ));
    }
    let app_part = id.split('_').next().unwrap_or_default();
    if app_part != app_id.to_string() {
        return Err(format!(
            "depot id '{id}' belongs to app {app_part}, not app {app_id}: \
depot IDs of app {app_id} look like {app_id}_00"
        ));
    }
    Ok(id.to_string())
}

/// Depot to upload to: the given depot ID, else the base depot `<app_id>_00`.
fn resolve_depot_id(app_id: i64, opts: &UploadOptions) -> Result<String, UploadError> {
    match opts
        .depot_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => validate_depot_id(raw, app_id).map_err(UploadError::Message),
        None => Ok(format!("{app_id}_00")),
    }
}

fn staging_dir(opts: &UploadOptions) -> PathBuf {
    if let Some(out) = &opts.build_output {
        out.join(".cas-staging")
    } else {
        opts.content_root
            .parent()
            .unwrap_or(Path::new("."))
            .join("output")
            .join(".cas-staging")
    }
}

/// Values of the current API's `cas/limits`, used when that call fails. Multipart stays off
/// because the API that answers may not have the multipart routes.
fn fallback_cas_limits() -> CasLimits {
    CasLimits {
        max_objects_per_missing_request: 500,
        max_objects_per_upload_url_request: 100,
        max_object_bytes: 5_368_709_120,
        max_concurrent_puts: MAX_CONCURRENCY as u32,
        presign_ttl_seconds: 3600,
        codecs: vec!["zstd".into(), "identity".into()],
        max_single_put_bytes: None,
        multipart: None,
    }
}

/// APIs without multipart advertise 2000 objects per `cas/missing` request and check them one
/// by one, which runs past Cloudflare's 100 s limit. Their batches are capped at this size.
const OLDER_API_MAX_MISSING_BATCH: usize = 500;

/// Objects per `cas/missing` request: the advertised limit, capped for older APIs.
fn missing_batch_size(limits: &CasLimits) -> usize {
    let advertised = (limits.max_objects_per_missing_request as usize).max(1);
    if limits.multipart.is_some() {
        advertised
    } else {
        advertised.min(OLDER_API_MAX_MISSING_BATCH)
    }
}

/// Measure upload bandwidth (when possible) and resolve parallel PUT count for CAS.
pub fn resolve_cas_concurrency(
    client: &ApiClient,
    app_id: i64,
    opts: &UploadOptions,
) -> Result<(usize, CasLimits, Option<f64>), UploadError> {
    resolve_cas_concurrency_with(client, app_id, opts, &RetryPolicy::default())
}

fn resolve_cas_concurrency_with(
    client: &ApiClient,
    app_id: i64,
    opts: &UploadOptions,
    policy: &RetryPolicy,
) -> Result<(usize, CasLimits, Option<f64>), UploadError> {
    let mut measured_bps: Option<f64> = None;

    let probe_len = BANDWIDTH_PROBE_BYTES.max(1);
    let probe_body = vec![0u8; probe_len];

    match client.bandwidth_probe(app_id, &probe_body) {
        Ok((elapsed, _resp)) => {
            let secs = elapsed.as_secs_f64().max(1e-6);
            measured_bps = Some(probe_body.len() as f64 / secs);
            eprintln!(
                "Bandwidth probe: {} bytes in {:.2}s ({:.1} MiB/s)",
                probe_body.len(),
                secs,
                measured_bps.unwrap_or(0.0) / (1024.0 * 1024.0)
            );
        }
        Err(e) => {
            eprintln!("Bandwidth probe unavailable ({e}); falling back to CAS limits/defaults");
        }
    }

    let limits = match with_retry(policy, "reading upload limits", || client.cas_limits(app_id)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{e}; using default upload limits");
            fallback_cas_limits()
        }
    };

    let max_conc = (limits.max_concurrent_puts as usize).clamp(1, MAX_CONCURRENCY);
    // Reuse chunk-size field as a hint for target object size when tuning concurrency.
    let hint_bytes = opts.chunk_size.unwrap_or(8_388_608).max(1);
    let concurrency = opts
        .concurrency
        .map(|n| n.clamp(1, max_conc))
        .unwrap_or_else(|| {
            choose_concurrency(measured_bps, hint_bytes, max_conc).max(DEFAULT_CONCURRENCY.min(max_conc))
        })
        .clamp(1, max_conc);

    Ok((concurrency, limits, measured_bps))
}

fn cas_content_type(codec: &str) -> &'static str {
    if codec == "zstd" {
        "application/zstd"
    } else {
        "application/octet-stream"
    }
}

fn short_sha(sha: &str) -> &str {
    &sha[..12.min(sha.len())]
}

fn mib(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KIB * KIB * KIB {
        format!("{:.2} GiB", b / (KIB * KIB * KIB))
    } else if b >= KIB * KIB {
        format!("{:.1} MiB", b / (KIB * KIB))
    } else if b >= KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

/// Send `items` to `request` in batches of at most `max_batch`. A batch that fails with a
/// retryable error is retried after a backoff; a slow answer (5xx, 524, timeout) also halves
/// the batch size for the rest of the run, so a server that cannot answer a large batch in
/// time still gets through. `on_progress(done, total)` runs after every batch.
pub fn run_batches<T, R>(
    policy: &RetryPolicy,
    step: &str,
    items: &[T],
    max_batch: usize,
    mut request: impl FnMut(&[T]) -> Result<Vec<R>, ApiError>,
    mut on_progress: impl FnMut(usize, usize),
) -> Result<Vec<R>, StepError> {
    let total = items.len();
    let max_attempts = policy.max_attempts.max(1);
    let mut size = max_batch.max(1);
    let mut out = Vec::new();
    let mut done = 0;
    let mut attempt = 1;
    while done < total {
        let end = (done + size).min(total);
        match request(&items[done..end]) {
            Ok(part) => {
                out.extend(part);
                done = end;
                attempt = 1;
                on_progress(done, total);
            }
            Err(e) if attempt < max_attempts && e.is_retryable() => {
                if e.is_slow_answer() && end - done > 1 {
                    size = (end - done).div_ceil(2);
                }
                let delay = policy.delay(attempt);
                eprintln!(
                    "{step} ({done}/{total}): {}; retrying in {}s with batches of {size} (attempt {}/{max_attempts})",
                    e.short(),
                    delay.as_secs_f64(),
                    attempt + 1
                );
                (policy.sleep)(delay);
                attempt += 1;
            }
            Err(source) => {
                return Err(StepError {
                    step: format!("{step} (objects {}-{} of {total})", done + 1, end),
                    attempts: attempt,
                    source,
                })
            }
        }
    }
    Ok(out)
}

/// Run `work` on every item with up to `concurrency` threads. Stops at the first error.
fn parallel_for<T: Sync>(
    items: &[T],
    concurrency: usize,
    work: impl Fn(&T) -> Result<(), UploadError> + Sync,
) -> Result<(), UploadError> {
    if items.is_empty() {
        return Ok(());
    }
    let concurrency = concurrency.clamp(1, MAX_CONCURRENCY).min(items.len());
    let next = AtomicUsize::new(0);
    let first_error: Mutex<Option<UploadError>> = Mutex::new(None);
    let failed = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..concurrency {
            scope.spawn(|| loop {
                if failed.load(Ordering::SeqCst) {
                    break;
                }
                let i = next.fetch_add(1, Ordering::SeqCst);
                if i >= items.len() {
                    break;
                }
                if let Err(e) = work(&items[i]) {
                    failed.store(true, Ordering::SeqCst);
                    if let Ok(mut g) = first_error.lock() {
                        g.get_or_insert(e);
                    }
                    break;
                }
            });
        }
    });
    match first_error.into_inner().ok().flatten() {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// Upload counters shared by worker threads, printed as objects finish and on a heartbeat.
struct Progress {
    total_objects: usize,
    total_bytes: u64,
    done_objects: AtomicUsize,
    done_bytes: AtomicU64,
}

const HEARTBEAT: Duration = Duration::from_secs(15);

impl Progress {
    fn new(total_objects: usize, total_bytes: u64) -> Self {
        Self {
            total_objects,
            total_bytes,
            done_objects: AtomicUsize::new(0),
            done_bytes: AtomicU64::new(0),
        }
    }

    fn add_bytes(&self, bytes: u64) -> u64 {
        self.done_bytes.fetch_add(bytes, Ordering::SeqCst) + bytes
    }

    fn object_done(&self, object: &CasObjectRef, new_bytes: u64) {
        let bytes = self.add_bytes(new_bytes);
        let objects = self.done_objects.fetch_add(1, Ordering::SeqCst) + 1;
        eprintln!(
            "Uploaded object {objects}/{} ({} {}; {} of {} sent)",
            self.total_objects,
            short_sha(&object.sha256),
            object.codec,
            mib(bytes),
            mib(self.total_bytes)
        );
    }

    fn heartbeat_line(&self, elapsed: Duration) -> String {
        format!(
            "Still uploading after {}s: {}/{} objects, {} of {} sent",
            elapsed.as_secs(),
            self.done_objects.load(Ordering::SeqCst),
            self.total_objects,
            mib(self.done_bytes.load(Ordering::SeqCst)),
            mib(self.total_bytes)
        )
    }
}

struct UploadCtx<'a> {
    client: &'a ApiClient,
    app_id: i64,
    policy: RetryPolicy,
    concurrency: usize,
    progress: &'a Progress,
}

/// One object waiting for upload: identity, compressed size, staged blob.
#[derive(Debug, Clone)]
pub struct PendingObject {
    pub object: CasObjectRef,
    pub size: u64,
    pub blob_path: PathBuf,
}

/// Split objects into whole-blob PUTs and multipart uploads. Without advertised multipart
/// support every object is a single PUT.
pub fn plan_uploads(
    objects: Vec<PendingObject>,
    limits: &CasLimits,
) -> (Vec<PendingObject>, Vec<PendingObject>) {
    let Some(mp) = limits.multipart.as_ref() else {
        return (objects, Vec::new());
    };
    let threshold = limits.max_single_put_bytes.unwrap_or(mp.part_size_bytes);
    objects.into_iter().partition(|o| o.size <= threshold)
}

fn object_step(verb: &str, o: &PendingObject) -> String {
    format!(
        "{verb} object {} ({}, {})",
        short_sha(&o.object.sha256),
        o.object.codec,
        mib(o.size)
    )
}

/// Presigned URL plus the moment it was issued, so an old URL is replaced before use.
struct SignedUrl {
    url: String,
    issued: Instant,
    ttl: Duration,
}

impl SignedUrl {
    fn new(url: String, ttl_seconds: u32) -> Self {
        Self {
            url,
            issued: Instant::now(),
            ttl: Duration::from_secs(ttl_seconds.into()),
        }
    }

    /// Leave a minute of margin so a PUT does not start just before expiry.
    fn is_stale(&self) -> bool {
        self.issued.elapsed() + Duration::from_secs(60) >= self.ttl
    }
}

fn upload_single_batch(ctx: &UploadCtx, batch: &[PendingObject]) -> Result<(), UploadError> {
    let refs: Vec<(CasObjectRef, u64)> =
        batch.iter().map(|o| (o.object.clone(), o.size)).collect();
    let uploads = with_retry(
        &ctx.policy,
        &format!("requesting upload URLs for {} objects", refs.len()),
        || ctx.client.cas_upload_urls(ctx.app_id, &refs),
    )?;
    let mut urls: HashMap<CasObjectRef, SignedUrl> = HashMap::new();
    for u in uploads {
        let key = CasObjectRef {
            sha256: u.sha256,
            codec: u.codec,
        };
        urls.insert(key, SignedUrl::new(u.url, u.ttl_seconds));
    }
    for o in batch {
        if !urls.contains_key(&o.object) {
            return Err(UploadError::Message(format!(
                "server returned no upload URL for object {} ({})",
                o.object.sha256, o.object.codec
            )));
        }
    }
    let urls = Mutex::new(urls);
    parallel_for(batch, ctx.concurrency, |o| {
        let signed = urls
            .lock()
            .ok()
            .and_then(|mut m| m.remove(&o.object))
            .ok_or_else(|| UploadError::Message("upload URL table is unavailable".into()))?;
        put_single(ctx, o, signed)
    })
}

fn fresh_single_url(ctx: &UploadCtx, o: &PendingObject) -> Result<SignedUrl, UploadError> {
    let refs = [(o.object.clone(), o.size)];
    let uploads = with_retry(&ctx.policy, &object_step("requesting a new upload URL for", o), || {
        ctx.client.cas_upload_urls(ctx.app_id, &refs)
    })?;
    uploads
        .into_iter()
        .next()
        .map(|u| SignedUrl::new(u.url, u.ttl_seconds))
        .ok_or_else(|| UploadError::Message("server returned no upload URL".into()))
}

fn put_single(ctx: &UploadCtx, o: &PendingObject, mut signed: SignedUrl) -> Result<(), UploadError> {
    let bytes = fs::read(&o.blob_path).map_err(|e| UploadError::Pack(PackError::Io(e)))?;
    if bytes.len() as u64 != o.size {
        return Err(UploadError::Message(format!(
            "blob {} ({}): read {} bytes, expected {}",
            o.object.sha256,
            o.object.codec,
            bytes.len(),
            o.size
        )));
    }
    let step = object_step("uploading", o);
    let mut refreshed = false;
    loop {
        if signed.is_stale() {
            signed = fresh_single_url(ctx, o)?;
            refreshed = true;
        }
        match with_retry(&ctx.policy, &step, || {
            ctx.client
                .put_cas_object(&signed.url, &bytes, cas_content_type(&o.object.codec))
        }) {
            Ok(()) => break,
            // An expired or rejected signature: sign once more before giving up.
            Err(e) if !refreshed && e.source.status() == Some(403) => {
                signed = fresh_single_url(ctx, o)?;
                refreshed = true;
            }
            Err(e) => return Err(e.into()),
        }
    }
    ctx.progress.object_done(&o.object, o.size);
    Ok(())
}

enum MultipartOutcome {
    Uploaded,
    /// The API advertised multipart but has no such route: upload with one PUT instead.
    Unsupported,
}

fn upload_multipart(
    ctx: &UploadCtx,
    o: &PendingObject,
    mp: &MultipartLimits,
) -> Result<MultipartOutcome, UploadError> {
    let created = match with_retry(&ctx.policy, &object_step("starting multipart upload of", o), || {
        ctx.client.cas_multipart_create(ctx.app_id, &o.object, o.size)
    }) {
        Ok(c) => c,
        Err(e) if matches!(e.source.status(), Some(404 | 405)) => {
            return Ok(MultipartOutcome::Unsupported)
        }
        Err(e) => return Err(e.into()),
    };
    let result = upload_parts(ctx, o, mp, &created.upload_id, created.part_size_bytes, created.part_count);
    if result.is_err() {
        let _ = ctx
            .client
            .cas_multipart_abort(ctx.app_id, &o.object, &created.upload_id);
    }
    result.map(|()| MultipartOutcome::Uploaded)
}

/// Byte range `[start, end)` of 1-based part `n`.
pub fn part_range(size: u64, part_size: u64, n: u32) -> (u64, u64) {
    let start = (u64::from(n) - 1) * part_size;
    (start, (start + part_size).min(size))
}

fn upload_parts(
    ctx: &UploadCtx,
    o: &PendingObject,
    mp: &MultipartLimits,
    upload_id: &str,
    part_size: u64,
    part_count: u32,
) -> Result<(), UploadError> {
    if part_size == 0 || u64::from(part_count) != o.size.div_ceil(part_size).max(1) {
        return Err(UploadError::Message(format!(
            "server planned {part_count} parts of {part_size} bytes for object {} of {} bytes",
            o.object.sha256, o.size
        )));
    }
    eprintln!(
        "Uploading object {} ({}) in {part_count} parts of {}",
        short_sha(&o.object.sha256),
        mib(o.size),
        mib(part_size)
    );
    let etags: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; part_count as usize]);
    let numbers: Vec<u32> = (1..=part_count).collect();
    let per_request = (mp.max_part_urls_per_request as usize).max(1);
    let url_step = object_step("requesting part URLs for", o);
    let part_urls = |nums: &[u32]| -> Result<HashMap<u32, SignedUrl>, UploadError> {
        let resp = with_retry(&ctx.policy, &url_step, || {
            ctx.client
                .cas_multipart_part_urls(ctx.app_id, &o.object, upload_id, nums)
        })?;
        let ttl = resp.ttl_seconds;
        let map: HashMap<u32, SignedUrl> = resp
            .parts
            .into_iter()
            .map(|p| (p.part_number, SignedUrl::new(p.url, ttl)))
            .collect();
        if let Some(n) = nums.iter().find(|n| !map.contains_key(n)) {
            return Err(UploadError::Message(format!(
                "server returned no URL for part {n} of object {}",
                o.object.sha256
            )));
        }
        Ok(map)
    };
    for group in numbers.chunks(per_request) {
        let urls = Mutex::new(part_urls(group)?);
        parallel_for(group, ctx.concurrency, |&n| {
            let (start, end) = part_range(o.size, part_size, n);
            let len = (end - start) as usize;
            let bytes = read_file_chunk_at(&o.blob_path, start, len)?;
            if bytes.len() != len {
                return Err(UploadError::Message(format!(
                    "part {n} of {}: read {} bytes, expected {len}",
                    o.object.sha256,
                    bytes.len()
                )));
            }
            let mut signed = urls
                .lock()
                .ok()
                .and_then(|mut m| m.remove(&n))
                .ok_or_else(|| UploadError::Message("part URL table is unavailable".into()))?;
            let step = format!(
                "uploading part {n}/{part_count} of object {}",
                short_sha(&o.object.sha256)
            );
            let mut refreshed = false;
            let etag = loop {
                if signed.is_stale() {
                    signed = part_urls(&[n])?.remove(&n).expect("checked by part_urls");
                    refreshed = true;
                }
                match with_retry(&ctx.policy, &step, || ctx.client.put_part(&signed.url, bytes.clone())) {
                    Ok(etag) => break etag,
                    Err(e) if !refreshed && e.source.status() == Some(403) => {
                        signed = part_urls(&[n])?.remove(&n).expect("checked by part_urls");
                        refreshed = true;
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            if let Ok(mut g) = etags.lock() {
                g[(n - 1) as usize] = Some(etag);
            }
            ctx.progress.add_bytes(len as u64);
            Ok(())
        })?;
    }
    let parts: Vec<CompletedPart> = etags
        .into_inner()
        .map_err(|_| UploadError::Message("part list is unavailable".into()))?
        .into_iter()
        .enumerate()
        .map(|(i, etag)| {
            etag.map(|etag| CompletedPart {
                part_number: i as u32 + 1,
                etag,
            })
            .ok_or_else(|| UploadError::Message(format!("part {} was not uploaded", i + 1)))
        })
        .collect::<Result<_, _>>()?;
    with_retry(&ctx.policy, &object_step("completing multipart upload of", o), || {
        ctx.client
            .cas_multipart_complete(ctx.app_id, &o.object, upload_id, &parts)
    })?;
    ctx.progress.object_done(&o.object, 0);
    Ok(())
}

fn upload_objects(
    ctx: &UploadCtx,
    single: Vec<PendingObject>,
    large: Vec<PendingObject>,
    limits: &CasLimits,
) -> Result<(), UploadError> {
    let url_batch = (limits.max_objects_per_upload_url_request as usize).max(1);
    for batch in single.chunks(url_batch) {
        upload_single_batch(ctx, batch)?;
    }
    let Some(mp) = limits.multipart.as_ref() else {
        return Ok(());
    };
    let mut fallback = Vec::new();
    for (i, o) in large.iter().enumerate() {
        match upload_multipart(ctx, o, mp)? {
            MultipartOutcome::Uploaded => {}
            MultipartOutcome::Unsupported => {
                eprintln!(
                    "The API has no multipart upload route; sending the remaining large objects with one PUT each"
                );
                fallback.extend(large[i..].iter().cloned());
                break;
            }
        }
    }
    for batch in fallback.chunks(url_batch) {
        upload_single_batch(ctx, batch)?;
    }
    Ok(())
}

fn unique_cas_objects(prepared: &[PreparedCasFile]) -> Vec<PendingObject> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for p in prepared {
        let key = (p.entry.sha256.clone(), p.entry.codec.clone());
        if seen.insert(key) {
            out.push(PendingObject {
                object: CasObjectRef {
                    sha256: p.entry.sha256.clone(),
                    codec: p.entry.codec.clone(),
                },
                size: p.entry.compressed_size_bytes,
                blob_path: p.blob_path.clone(),
            });
        }
    }
    out
}

/// Stage content files, upload missing CAS objects, and register the build.
pub fn run_upload(client: &ApiClient, opts: UploadOptions) -> Result<UploadResult, UploadError> {
    run_upload_with(client, opts, RetryPolicy::default())
}

/// [`run_upload`] with an explicit retry policy.
pub fn run_upload_with(
    client: &ApiClient,
    opts: UploadOptions,
    policy: RetryPolicy,
) -> Result<UploadResult, UploadError> {
    if opts.version.trim().is_empty() {
        return Err(UploadError::Message("version is required".into()));
    }
    let depot_id = resolve_depot_id(opts.app_id, &opts)?;
    with_retry(&policy, &format!("checking that you own app {}", opts.app_id), || {
        client.require_app_ownership(opts.app_id)
    })?;

    let stage = staging_dir(&opts);
    eprintln!(
        "Staging CAS blobs from {} to {}",
        opts.content_root.display(),
        stage.display()
    );
    let prepared = prepare_cas_entries(&opts.content_root, &stage)?;
    let manifest_sha256 = manifest_content_sha256(
        &prepared.iter().map(|p| p.entry.clone()).collect::<Vec<_>>(),
    );
    eprintln!(
        "Prepared {} files (manifest sha256 {}…)",
        prepared.len(),
        &manifest_sha256[..12.min(manifest_sha256.len())]
    );

    let unique = unique_cas_objects(&prepared);
    let all_refs: Vec<CasObjectRef> = unique.iter().map(|o| o.object.clone()).collect();

    let (concurrency, limits, _bps) =
        resolve_cas_concurrency_with(client, opts.app_id, &opts, &policy)?;
    eprintln!("Upload plan: concurrency={concurrency}");

    let batch = missing_batch_size(&limits);
    eprintln!(
        "Checking which of {} objects Curated already has (batches of {batch})",
        all_refs.len()
    );
    let missing = run_batches(
        &policy,
        "checking which objects Curated already has",
        &all_refs,
        batch,
        |chunk| client.cas_missing(opts.app_id, chunk),
        |done, total| eprintln!("Checked {done}/{total} objects"),
    )?;
    let missing_set: HashSet<&CasObjectRef> = missing.iter().collect();
    let to_upload: Vec<PendingObject> = unique
        .iter()
        .filter(|o| missing_set.contains(&o.object))
        .cloned()
        .collect();
    let uploaded_objects = to_upload.len();
    let reused_objects = all_refs.len().saturating_sub(uploaded_objects);
    let upload_bytes: u64 = to_upload.iter().map(|o| o.size).sum();

    if !to_upload.is_empty() {
        let (single, large) = plan_uploads(to_upload, &limits);
        let mut plan = format!(
            "Uploading {uploaded_objects} objects ({}), {reused_objects} already on Curated: {} with one PUT each",
            mib(upload_bytes),
            single.len()
        );
        if let Some(mp) = limits.multipart.as_ref() {
            plan.push_str(&format!(
                ", {} in parts of {}",
                large.len(),
                mib(mp.part_size_bytes)
            ));
        }
        eprintln!("{plan}");
        let progress = Progress::new(uploaded_objects, upload_bytes);
        let ctx = UploadCtx {
            client,
            app_id: opts.app_id,
            policy,
            concurrency,
            progress: &progress,
        };
        let finished = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let mut last = Instant::now();
                while !finished.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(200));
                    if last.elapsed() >= HEARTBEAT {
                        last = Instant::now();
                        eprintln!("{}", progress.heartbeat_line(started.elapsed()));
                    }
                }
            });
            let result = upload_objects(&ctx, single, large, &limits);
            finished.store(true, Ordering::SeqCst);
            result
        })?;
    } else {
        eprintln!("All {} objects are already on Curated", all_refs.len());
    }

    let register_files: Vec<RegisterManifestFile> = prepared
        .iter()
        .map(|p| RegisterManifestFile {
            path: p.entry.path.clone(),
            sha256: p.entry.sha256.clone(),
            size_bytes: p.entry.size_bytes,
            codec: p.entry.codec.clone(),
            compressed_size_bytes: p.entry.compressed_size_bytes,
        })
        .collect();

    let version = opts.version.trim();
    eprintln!(
        "Registering build {version} on depot {depot_id} ({} files)",
        register_files.len()
    );
    let build = with_retry(
        &policy,
        &format!("registering build {version} on depot {depot_id}"),
        || {
            client.register_build(
                opts.app_id,
                version,
                &manifest_sha256,
                &depot_id,
                opts.desc.as_deref(),
                &register_files,
            )
        },
    )
    .map_err(|e| register_error(e, version, &depot_id))?;

    let artifact_uri = build
        .artifact_uri
        .clone()
        .unwrap_or_default();
    let artifact_sha256 = build
        .artifact_sha256
        .clone()
        .unwrap_or_else(|| manifest_sha256.clone());

    eprintln!(
        "Registered build {} on depot {} (scan: {})",
        build.id,
        build.depot_id.as_deref().unwrap_or(&depot_id),
        build.scan_status.as_deref().unwrap_or("pending")
    );

    Ok(UploadResult {
        build,
        artifact_uri,
        artifact_sha256,
        depot_id,
        manifest_sha256,
        file_count: prepared.len(),
        uploaded_objects,
        reused_objects,
        concurrency,
    })
}

/// A retried register that ends in 409 "version already exists" most likely means an earlier
/// attempt reached the server and only its answer was lost.
fn register_error(e: StepError, version: &str, depot_id: &str) -> UploadError {
    let duplicate = e.source.status() == Some(409)
        && e.source.to_string().contains("version already exists");
    if e.attempts > 1 && duplicate {
        return UploadError::Message(format!(
            "registering build {version} on depot {depot_id}: an earlier attempt that did not get \
an answer has most likely registered it already. Check admin Game Build > Builds before you \
upload again."
        ));
    }
    UploadError::Step(e)
}

fn fallback_limits() -> UploadLimits {
    UploadLimits {
        min_chunk_size: MIN_CHUNK_SIZE,
        max_chunk_size: MAX_CHUNK_SIZE,
        default_chunk_size: DEFAULT_CHUNK_SIZE,
        max_upload_bytes: 5_368_709_120,
        max_concurrent_chunks: MAX_CONCURRENCY as u32,
        max_bandwidth_probe_bytes: Some(1_048_576),
    }
}

/// Measure upload bandwidth (when possible) and resolve chunk size + concurrency (legacy zip helpers).
pub fn resolve_throughput(
    client: &ApiClient,
    app_id: i64,
    opts: &UploadOptions,
) -> Result<(i64, usize, UploadLimits, Option<f64>), UploadError> {
    let mut limits = fallback_limits();
    let mut measured_bps: Option<f64> = None;

    let probe_len = BANDWIDTH_PROBE_BYTES
        .min(
            limits
                .max_bandwidth_probe_bytes
                .unwrap_or(1_048_576)
                .max(1) as usize,
        )
        .max(1);
    let probe_body = vec![0u8; probe_len];

    match client.bandwidth_probe(app_id, &probe_body) {
        Ok((elapsed, resp)) => {
            if let Some(l) = resp.limits {
                limits = l;
            }
            let secs = elapsed.as_secs_f64().max(1e-6);
            measured_bps = Some(resp.bytes.max(probe_len) as f64 / secs);
        }
        Err(_) => {
            if let Ok(l) = client.content_upload_limits(app_id) {
                limits = l;
            }
        }
    }

    let chunk_size = opts.chunk_size.unwrap_or_else(|| {
        choose_chunk_size(
            measured_bps,
            limits.min_chunk_size,
            limits.max_chunk_size,
            limits.default_chunk_size,
        )
    });

    let max_conc = (limits.max_concurrent_chunks as usize).clamp(1, MAX_CONCURRENCY);
    let concurrency = opts
        .concurrency
        .map(|n| n.clamp(1, max_conc))
        .unwrap_or_else(|| choose_concurrency(measured_bps, chunk_size, max_conc));

    Ok((chunk_size, concurrency, limits, measured_bps))
}

pub fn put_chunks_parallel(
    client: &ApiClient,
    zip_path: &Path,
    chunks: &[ChunkUrl],
    chunk_size: usize,
    total_bytes: u64,
    concurrency: usize,
) -> Result<(), UploadError> {
    if chunks.is_empty() {
        return Ok(());
    }
    let chunk_count = chunks.len() as u32;
    let concurrency = concurrency.clamp(1, MAX_CONCURRENCY).min(chunks.len());
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let first_error: Mutex<Option<UploadError>> = Mutex::new(None);

    std::thread::scope(|scope| {
        for _ in 0..concurrency {
            scope.spawn(|| {
                loop {
                    if first_error.lock().ok().and_then(|g| g.as_ref().map(|_| ())).is_some() {
                        break;
                    }
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    if i >= chunks.len() {
                        break;
                    }
                    let meta = &chunks[i];
                    let expected = chunk_len_at(
                        total_bytes,
                        chunk_size as u64,
                        meta.index,
                        chunk_count,
                    ) as usize;
                    let offset = meta.index as u64 * chunk_size as u64;
                    let bytes = match read_file_chunk_at(zip_path, offset, expected) {
                        Ok(b) => b,
                        Err(e) => {
                            if let Ok(mut g) = first_error.lock() {
                                if g.is_none() {
                                    *g = Some(UploadError::Pack(e));
                                }
                            }
                            break;
                        }
                    };
                    if bytes.len() != expected {
                        if let Ok(mut g) = first_error.lock() {
                            if g.is_none() {
                                *g = Some(UploadError::Message(format!(
                                    "chunk {}: read {} bytes, expected {expected}",
                                    meta.index,
                                    bytes.len()
                                )));
                            }
                        }
                        break;
                    }
                    if let Err(e) = client.put_chunk(&meta.url, &bytes) {
                        if let Ok(mut g) = first_error.lock() {
                            if g.is_none() {
                                *g = Some(UploadError::Api(e));
                            }
                        }
                        break;
                    }
                    let _finished = done.fetch_add(1, Ordering::SeqCst) + 1;
                }
            });
        }
    });

    if let Some(err) = first_error.into_inner().ok().and_then(|e| e) {
        return Err(err);
    }
    let finished = done.load(Ordering::SeqCst);
    if finished != chunks.len() {
        return Err(UploadError::Message(format!(
            "uploaded {finished} of {} chunks",
            chunks.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_dir_uses_build_output() {
        let opts = UploadOptions {
            app_id: 1,
            content_root: PathBuf::from("C:/game/content"),
            version: "1.0.0".into(),
            depot_id: None,
            desc: None,
            build_output: Some(PathBuf::from("C:/game/output")),
            chunk_size: None,
            concurrency: None,
        };
        assert_eq!(
            staging_dir(&opts),
            PathBuf::from("C:/game/output/.cas-staging")
        );
        assert_eq!(resolve_depot_id(1, &opts).unwrap(), "1_00");
    }

    #[test]
    fn depot_ids_are_app_and_two_digits() {
        assert_eq!(validate_depot_id("1000_00", 1000).unwrap(), "1000_00");
        assert_eq!(validate_depot_id(" 1000_07 ", 1000).unwrap(), "1000_07");
        for bad in [
            "content",
            "",
            "1000",
            "1000_7",
            "1000_100",
            "_00",
            "abc_00",
            "1000-00",
            "00000000-0000-0000-0000-000000000000",
        ] {
            let e = validate_depot_id(bad, 1000).unwrap_err();
            assert!(e.contains("<app_id>_<NN>"), "{bad}: {e}");
            assert!(e.contains("1000_00"), "{bad}: {e}");
        }
        let other = validate_depot_id("2000_00", 1000).unwrap_err();
        assert!(other.contains("not app 1000"), "{other}");
    }

    #[test]
    fn unique_cas_objects_dedupes_by_hash_and_codec() {
        let a = PreparedCasFile {
            entry: crate::pack::ManifestEntry {
                path: "a".into(),
                sha256: "aa".repeat(32),
                size_bytes: 1,
                codec: "zstd".into(),
                compressed_size_bytes: 1,
            },
            blob_path: PathBuf::from("/tmp/a"),
        };
        let b = PreparedCasFile {
            entry: crate::pack::ManifestEntry {
                path: "b".into(),
                sha256: "aa".repeat(32),
                size_bytes: 1,
                codec: "zstd".into(),
                compressed_size_bytes: 1,
            },
            blob_path: PathBuf::from("/tmp/a"),
        };
        let u = unique_cas_objects(&[a, b]);
        assert_eq!(u.len(), 1);
    }

    fn limits(missing: u32, multipart: bool) -> CasLimits {
        CasLimits {
            max_objects_per_missing_request: missing,
            max_single_put_bytes: multipart.then_some(8_388_608),
            multipart: multipart.then_some(MultipartLimits {
                part_size_bytes: 8_388_608,
                max_parts: 640,
                max_part_urls_per_request: 100,
            }),
            ..fallback_cas_limits()
        }
    }

    #[test]
    fn missing_batches_follow_advertised_limit_and_cap_older_apis() {
        assert_eq!(missing_batch_size(&limits(500, true)), 500);
        assert_eq!(missing_batch_size(&limits(300, true)), 300);
        assert_eq!(missing_batch_size(&limits(2000, false)), 500);
        assert_eq!(missing_batch_size(&limits(100, false)), 100);
        assert_eq!(missing_batch_size(&fallback_cas_limits()), 500);
    }

    #[test]
    fn cas_limits_parse_with_and_without_multipart() {
        let new: CasLimits = serde_json::from_str(
            r#"{"max_objects_per_missing_request":500,"max_objects_per_upload_url_request":100,
                "max_object_bytes":5368709120,"max_concurrent_puts":8,"presign_ttl_seconds":3600,
                "lease_ttl_seconds":3600,"codecs":["zstd","identity"],"max_single_put_bytes":8388608,
                "multipart":{"part_size_bytes":8388608,"max_parts":640,"max_part_urls_per_request":100},
                "max_register_files":100000,"max_register_request_bytes":33554432}"#,
        )
        .unwrap();
        assert_eq!(new.max_single_put_bytes, Some(8_388_608));
        assert_eq!(new.multipart.unwrap().max_part_urls_per_request, 100);
        let old: CasLimits = serde_json::from_str(
            r#"{"max_objects_per_missing_request":2000,"max_objects_per_upload_url_request":100,
                "max_object_bytes":5368709120,"max_concurrent_puts":8,"presign_ttl_seconds":3600}"#,
        )
        .unwrap();
        assert!(old.multipart.is_none());
        assert!(old.max_single_put_bytes.is_none());
    }

    fn pending(size: u64) -> PendingObject {
        PendingObject {
            object: CasObjectRef {
                sha256: format!("{size:064}"),
                codec: "zstd".into(),
            },
            size,
            blob_path: PathBuf::from("/tmp/x"),
        }
    }

    #[test]
    fn plan_uploads_sends_objects_over_single_put_limit_to_multipart() {
        let objects = vec![pending(1), pending(8_388_608), pending(8_388_609)];
        let (single, large) = plan_uploads(objects.clone(), &limits(500, true));
        assert_eq!(single.iter().map(|o| o.size).collect::<Vec<_>>(), vec![1, 8_388_608]);
        assert_eq!(large.iter().map(|o| o.size).collect::<Vec<_>>(), vec![8_388_609]);
        let (single, large) = plan_uploads(objects, &limits(2000, false));
        assert_eq!(single.len(), 3);
        assert!(large.is_empty());
    }

    #[test]
    fn sizes_print_in_readable_units() {
        assert_eq!(mib(512), "512 B");
        assert_eq!(mib(1536), "1.5 KiB");
        assert_eq!(mib(8_388_608), "8.0 MiB");
        assert_eq!(mib(5_368_709_120), "5.00 GiB");
    }

    #[test]
    fn part_ranges_are_full_size_except_the_last() {
        assert_eq!(part_range(20, 8, 1), (0, 8));
        assert_eq!(part_range(20, 8, 2), (8, 16));
        assert_eq!(part_range(20, 8, 3), (16, 20));
        assert_eq!(part_range(16, 8, 2), (8, 16));
    }

    fn status(code: u16) -> ApiError {
        ApiError::Status {
            status: code,
            message: "error code: 524".into(),
        }
    }

    #[test]
    fn run_batches_halves_batch_on_524_and_keeps_order() {
        let items: Vec<u32> = (0..450).collect();
        let mut sizes = Vec::new();
        let mut progress = Vec::new();
        let out = run_batches(
            &crate::retry::no_sleep_policy(),
            "checking",
            &items,
            500,
            |chunk| {
                sizes.push(chunk.len());
                if chunk.len() > 100 {
                    Err(status(524))
                } else {
                    Ok(chunk.to_vec())
                }
            },
            |done, total| progress.push((done, total)),
        )
        .unwrap();
        assert_eq!(out, items);
        assert_eq!(&sizes[..4], &[450, 225, 113, 57]);
        assert!(sizes[3..].iter().all(|&n| n <= 57));
        assert_eq!(progress.last(), Some(&(450, 450)));
    }

    #[test]
    fn run_batches_does_not_shrink_on_rate_limit_and_stops_on_client_error() {
        let items: Vec<u32> = (0..10).collect();
        let mut sizes = Vec::new();
        let mut calls = 0;
        let out = run_batches(
            &crate::retry::no_sleep_policy(),
            "checking",
            &items,
            5,
            |chunk| {
                calls += 1;
                sizes.push(chunk.len());
                if calls == 1 {
                    Err(status(429))
                } else {
                    Ok(chunk.to_vec())
                }
            },
            |_, _| {},
        )
        .unwrap();
        assert_eq!(out, items);
        assert_eq!(sizes, vec![5, 5, 5]);

        let err = run_batches(
            &crate::retry::no_sleep_policy(),
            "checking which objects Curated already has",
            &items,
            5,
            |_: &[u32]| -> Result<Vec<u32>, ApiError> { Err(status(400)) },
            |_, _| {},
        )
        .unwrap_err();
        assert_eq!(err.attempts, 1);
        assert_eq!(err.step, "checking which objects Curated already has (objects 1-5 of 10)");
    }

    #[test]
    fn retried_register_that_finds_its_own_build_says_so() {
        let dup = || StepError {
            step: "registering build 1.0 on depot 1000_00".into(),
            attempts: 2,
            source: ApiError::Status {
                status: 409,
                message: "version already exists on this depot".into(),
            },
        };
        let msg = register_error(dup(), "1.0", "1000_00").to_string();
        assert!(msg.contains("most likely registered it already"), "{msg}");
        let first_try = StepError { attempts: 1, ..dup() };
        let msg = register_error(first_try, "1.0", "1000_00").to_string();
        assert!(msg.contains("version already exists"), "{msg}");
    }
}
