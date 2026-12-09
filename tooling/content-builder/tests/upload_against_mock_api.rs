//! End-to-end `run_upload_with` against an in-process HTTP server that speaks the CAS routes
//! (`cas/limits`, `cas/missing`, `cas/upload-urls`, `cas/multipart/*`, register).

use curated_content_builder::{run_upload_with, ApiClient, RetryPolicy, UploadOptions};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};

const PART: usize = 1024;

/// sha256, codec, size, and the parts received so far.
type MultipartUpload = (String, String, u64, HashMap<u32, Vec<u8>>);

#[derive(Default)]
struct Mock {
    /// Advertise `multipart` in `cas/limits`.
    advertise_multipart: bool,
    /// Serve the `cas/multipart/*` routes.
    multipart_routes: bool,
    /// Answer this many `cas/missing` calls with 524 before answering normally.
    missing_524s: usize,
    /// Answer this many single PUTs with 503 first.
    put_503s: usize,
    /// Answer this many part PUTs with a dropped connection first.
    part_drops: usize,
    objects: HashMap<(String, String), Vec<u8>>,
    uploads: HashMap<String, MultipartUpload>,
    missing_batches: Vec<usize>,
    log: Vec<String>,
    registered_files: usize,
}

type Shared = Arc<Mutex<Mock>>;

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    drop_connection: bool,
}

fn json_reply(status: u16, v: Value) -> Reply {
    Reply {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: v.to_string().into_bytes(),
        drop_connection: false,
    }
}

fn empty(status: u16) -> Reply {
    Reply {
        status,
        headers: vec![],
        body: vec![],
        drop_connection: false,
    }
}

fn handle(state: &Shared, base: &str, method: &str, path: &str, body: &[u8]) -> Reply {
    let mut m = state.lock().unwrap();
    m.log.push(format!("{method} {path}"));
    let parsed: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let builds = "/games/app/1000/builds";
    match (method, path) {
        ("GET", "/games") => json_reply(200, json!([{ "app_id": 1000 }])),
        ("GET", p) if p == format!("{builds}/cas/limits") => {
            let mut limits = json!({
                "max_objects_per_missing_request": 3,
                "max_objects_per_upload_url_request": 2,
                "max_object_bytes": 5_368_709_120u64,
                "max_concurrent_puts": 4,
                "presign_ttl_seconds": 3600,
                "codecs": ["zstd", "identity"],
            });
            if m.advertise_multipart {
                limits["max_single_put_bytes"] = json!(PART);
                limits["multipart"] = json!({ "part_size_bytes": PART, "max_parts": 640, "max_part_urls_per_request": 2 });
            }
            json_reply(200, limits)
        }
        ("POST", p) if p == format!("{builds}/cas/missing") => {
            if m.missing_524s > 0 {
                m.missing_524s -= 1;
                return Reply {
                    status: 524,
                    headers: vec![],
                    body: b"error code: 524".to_vec(),
                    drop_connection: false,
                };
            }
            let objects = parsed["objects"].as_array().unwrap();
            m.missing_batches.push(objects.len());
            let missing: Vec<Value> = objects
                .iter()
                .filter(|o| {
                    let key = (
                        o["sha256"].as_str().unwrap().to_string(),
                        o["codec"].as_str().unwrap().to_string(),
                    );
                    !m.objects.contains_key(&key)
                })
                .cloned()
                .collect();
            json_reply(200, json!({ "missing": missing }))
        }
        ("POST", p) if p == format!("{builds}/cas/upload-urls") => {
            let objects = parsed["objects"].as_array().unwrap();
            assert!(
                objects.len() <= 2,
                "upload-urls batch over the advertised limit"
            );
            let uploads: Vec<Value> = objects
                .iter()
                .map(|o| {
                    let (sha, codec) =
                        (o["sha256"].as_str().unwrap(), o["codec"].as_str().unwrap());
                    json!({ "sha256": sha, "codec": codec, "key": format!("cas/v1/{codec}/{sha}"),
                            "url": format!("{base}/put/{codec}/{sha}"), "ttl_seconds": 3600 })
                })
                .collect();
            json_reply(200, json!({ "uploads": uploads }))
        }
        ("POST", p)
            if p.starts_with(&format!("{builds}/cas/multipart/")) && !m.multipart_routes =>
        {
            json_reply(404, json!({ "error": "not found" }))
        }
        ("POST", p) if p == format!("{builds}/cas/multipart/create") => {
            let size = parsed["compressed_size_bytes"].as_u64().unwrap();
            let id = format!("up{}", m.uploads.len() + 1);
            let sha = parsed["sha256"].as_str().unwrap().to_string();
            let codec = parsed["codec"].as_str().unwrap().to_string();
            m.uploads.insert(
                id.clone(),
                (sha.clone(), codec.clone(), size, HashMap::new()),
            );
            json_reply(
                200,
                json!({ "sha256": sha, "codec": codec, "key": "k", "upload_id": id,
                        "part_size_bytes": PART, "part_count": size.div_ceil(PART as u64) }),
            )
        }
        ("POST", p) if p == format!("{builds}/cas/multipart/part-urls") => {
            let id = parsed["upload_id"].as_str().unwrap();
            let nums = parsed["part_numbers"].as_array().unwrap();
            assert!(nums.len() <= 2, "part-urls batch over the advertised limit");
            let parts: Vec<Value> = nums
                .iter()
                .map(|n| json!({ "part_number": n, "url": format!("{base}/part/{id}/{n}") }))
                .collect();
            json_reply(200, json!({ "parts": parts, "ttl_seconds": 3600 }))
        }
        ("POST", p) if p == format!("{builds}/cas/multipart/complete") => {
            let id = parsed["upload_id"].as_str().unwrap();
            let (sha, codec, size, parts) = m.uploads.remove(id).unwrap();
            let listed = parsed["parts"].as_array().unwrap();
            let count = size.div_ceil(PART as u64) as usize;
            assert_eq!(listed.len(), count);
            let mut blob = Vec::new();
            for (i, part) in listed.iter().enumerate() {
                let n = part["part_number"].as_u64().unwrap() as u32;
                assert_eq!(n as usize, i + 1, "parts must be in ascending order");
                assert_eq!(part["etag"].as_str().unwrap(), format!("\"etag-{n}\""));
                let bytes = &parts[&n];
                if (n as usize) < count {
                    assert_eq!(bytes.len(), PART, "every part but the last is full size");
                }
                blob.extend_from_slice(bytes);
            }
            assert_eq!(blob.len() as u64, size);
            m.objects.insert((sha.clone(), codec.clone()), blob);
            json_reply(200, json!({ "sha256": sha, "codec": codec, "key": "k" }))
        }
        ("POST", p) if p == format!("{builds}/cas/multipart/abort") => empty(204),
        ("POST", p) if p == builds => {
            let files = parsed["files"].as_array().unwrap();
            let absent: Vec<&Value> = files
                .iter()
                .filter(|f| {
                    let key = (
                        f["sha256"].as_str().unwrap().to_string(),
                        f["codec"].as_str().unwrap().to_string(),
                    );
                    !m.objects.contains_key(&key)
                })
                .collect();
            if !absent.is_empty() {
                return json_reply(
                    409,
                    json!({ "error": "CAS objects missing; upload before register" }),
                );
            }
            m.registered_files = files.len();
            json_reply(
                200,
                json!({ "id": "00000000-0000-0000-0000-000000000001",
                        "version": parsed["version"], "depot_id": parsed["depot_id"] }),
            )
        }
        ("PUT", p) if p.starts_with("/put/") => {
            if m.put_503s > 0 {
                m.put_503s -= 1;
                return empty(503);
            }
            let mut it = p["/put/".len()..].splitn(2, '/');
            let codec = it.next().unwrap().to_string();
            let sha = it.next().unwrap().to_string();
            m.objects.insert((sha, codec), body.to_vec());
            empty(200)
        }
        ("PUT", p) if p.starts_with("/part/") => {
            if m.part_drops > 0 {
                m.part_drops -= 1;
                return Reply {
                    status: 0,
                    headers: vec![],
                    body: vec![],
                    drop_connection: true,
                };
            }
            let mut it = p["/part/".len()..].splitn(2, '/');
            let id = it.next().unwrap().to_string();
            let n: u32 = it.next().unwrap().parse().unwrap();
            assert!(body.len() <= PART);
            m.uploads.get_mut(&id).unwrap().3.insert(n, body.to_vec());
            Reply {
                status: 200,
                headers: vec![("ETag".into(), format!("\"etag-{n}\""))],
                body: vec![],
                drop_connection: false,
            }
        }
        _ => json_reply(404, json!({ "error": "not found" })),
    }
}

fn serve_connection(state: Shared, base: String, stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut out = stream;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap_or_default().to_string();
        let path = parts.next().unwrap_or_default().to_string();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            reader.read_line(&mut h).unwrap();
            let h = h.trim_end();
            if h.is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                if k.eq_ignore_ascii_case("content-length") {
                    len = v.trim().parse().unwrap();
                }
            }
        }
        let mut body = vec![0u8; len];
        reader.read_exact(&mut body).unwrap();
        let reply = handle(&state, &base, &method, &path, &body);
        if reply.drop_connection {
            return;
        }
        let mut head = format!(
            "HTTP/1.1 {} X\r\nContent-Length: {}\r\n",
            reply.status,
            reply.body.len()
        );
        for (k, v) in &reply.headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        if out
            .write_all(head.as_bytes())
            .and_then(|_| out.write_all(&reply.body))
            .is_err()
        {
            return;
        }
    }
}

fn start(mock: Mock) -> (String, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(mock));
    let (s, b) = (state.clone(), base.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (s, b) = (s.clone(), b.clone());
            std::thread::spawn(move || serve_connection(s, b, stream));
        }
    });
    (base, state)
}

/// Incompressible bytes, so the blob is stored as `identity` and keeps its size.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut x = seed;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn write_content(root: &Path) {
    std::fs::create_dir_all(root.join("data")).unwrap();
    for i in 0..5 {
        std::fs::write(
            root.join(format!("small{i}.txt")),
            format!("small file {i}"),
        )
        .unwrap();
    }
    std::fs::write(root.join("copy.txt"), "small file 0").unwrap();
    std::fs::write(root.join("data/big.bin"), noise(5 * PART - 120, 7)).unwrap();
}

fn no_sleep() -> RetryPolicy {
    RetryPolicy {
        sleep: |_| {},
        ..RetryPolicy::default()
    }
}

fn upload(base: &str, dir: &Path) -> Result<curated_content_builder::UploadResult, String> {
    let client = ApiClient::new(base, Some("token")).unwrap();
    run_upload_with(
        &client,
        UploadOptions {
            app_id: 1000,
            content_root: dir.join("content"),
            version: "1.0.0".into(),
            depot_id: None,
            desc: None,
            build_output: Some(dir.join("output")),
            chunk_size: None,
            concurrency: Some(3),
        },
        no_sleep(),
    )
    .map_err(|e| e.to_string())
}

#[test]
fn multipart_upload_with_retries_reaches_register() {
    let dir = tempfile::tempdir().unwrap();
    write_content(&dir.path().join("content"));
    let (base, state) = start(Mock {
        advertise_multipart: true,
        multipart_routes: true,
        missing_524s: 1,
        put_503s: 2,
        part_drops: 1,
        ..Mock::default()
    });
    let result = upload(&base, dir.path()).unwrap();
    assert_eq!(result.file_count, 7);
    assert_eq!(result.uploaded_objects, 6);
    assert_eq!(result.reused_objects, 0);

    let m = state.lock().unwrap();
    assert_eq!(m.registered_files, 7);
    // The 524 halved the advertised batch of 3 to 2.
    assert!(
        m.missing_batches.iter().all(|&n| n <= 2),
        "{:?}",
        m.missing_batches
    );
    assert_eq!(m.missing_batches.iter().sum::<usize>(), 6);
    let big = noise(5 * PART - 120, 7);
    assert!(
        m.objects.values().any(|v| *v == big),
        "large object assembled from parts"
    );
    assert!(m.log.iter().any(|l| l.ends_with("/cas/multipart/complete")));
    assert_eq!(
        m.log
            .iter()
            .filter(|l| l.ends_with("/cas/multipart/part-urls"))
            .count(),
        3
    );
}

#[test]
fn falls_back_to_single_put_when_multipart_routes_are_missing() {
    let dir = tempfile::tempdir().unwrap();
    write_content(&dir.path().join("content"));
    let (base, state) = start(Mock {
        advertise_multipart: true,
        multipart_routes: false,
        ..Mock::default()
    });
    upload(&base, dir.path()).unwrap();
    let m = state.lock().unwrap();
    assert_eq!(m.registered_files, 7);
    let big = noise(5 * PART - 120, 7);
    assert!(m.objects.values().any(|v| *v == big));
    assert!(m.log.iter().any(|l| l.starts_with("PUT /put/identity/")));
}

#[test]
fn older_api_without_multipart_uses_single_puts() {
    let dir = tempfile::tempdir().unwrap();
    write_content(&dir.path().join("content"));
    let (base, state) = start(Mock::default());
    upload(&base, dir.path()).unwrap();
    let m = state.lock().unwrap();
    assert_eq!(m.registered_files, 7);
    assert!(!m.log.iter().any(|l| l.contains("multipart")));
    assert_eq!(m.missing_batches, vec![3, 3]);
}

#[test]
fn second_upload_reuses_every_object() {
    let dir = tempfile::tempdir().unwrap();
    write_content(&dir.path().join("content"));
    let (base, state) = start(Mock {
        advertise_multipart: true,
        multipart_routes: true,
        ..Mock::default()
    });
    upload(&base, dir.path()).unwrap();
    state.lock().unwrap().log.clear();
    let again = upload(&base, dir.path()).unwrap();
    assert_eq!(again.uploaded_objects, 0);
    assert_eq!(again.reused_objects, 6);
    let m = state.lock().unwrap();
    assert!(!m.log.iter().any(|l| l.starts_with("PUT")));
}

#[test]
fn persistent_524_names_the_step_without_concurrency_advice() {
    let dir = tempfile::tempdir().unwrap();
    write_content(&dir.path().join("content"));
    let (base, _state) = start(Mock {
        missing_524s: usize::MAX,
        ..Mock::default()
    });
    let err = upload(&base, dir.path()).unwrap_err();
    assert!(
        err.starts_with("checking which objects Curated already has (objects 1-1 of 6) failed after 6 attempts: HTTP 524"),
        "{err}"
    );
    assert!(err.contains("100 seconds"), "{err}");
    assert!(!err.to_lowercase().contains("concurrency"), "{err}");
}
