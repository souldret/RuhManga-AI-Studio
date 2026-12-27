//! Offline integration tests for `ruhmanga-models` using a local loopback HTTP server.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use ruhmanga_models::{
    DEFAULT_DETECTOR_MODEL_ID, DEFAULT_SEGMENTATION_MODEL_ID, DISTILL_SEGMENTATION_MODEL_ID,
    DownloadOptions, MODEL_MANIFEST_SCHEMA_VERSION, ModelError, ModelFileRole, ModelFileSpec,
    ModelFormat, ModelKind, ModelManifest, ModelPrecision, ModelRegistry, ModelStatus,
    ModelStorage, bytes_to_lower_hex, download_model,
};
use sha2::{Digest, Sha256};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "ruhmanga_models_test_{label}_{}_{nanos}",
        std::process::id()
    ))
}

fn spawn_one_shot_http_server(status_line: &'static str, body: Vec<u8>) -> std::io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;

    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut req_buf = [0_u8; 1024];
            let _ = stream.read(&mut req_buf);
            let header = format!(
                "HTTP/1.1 {status_line}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    Ok(format!("http://127.0.0.1:{}/model.onnx", addr.port()))
}

fn make_test_manifest(url: String, payload: &[u8], override_sha: Option<String>) -> ModelManifest {
    let sha = override_sha.unwrap_or_else(|| bytes_to_lower_hex(&Sha256::digest(payload)));
    ModelManifest {
        schema_version: MODEL_MANIFEST_SCHEMA_VERSION,
        model_id: "test-detector-fp32".to_owned(),
        display_name: "Test Detector".to_owned(),
        model_kind: ModelKind::Detection,
        architecture: "RT-DETR".to_owned(),
        version: "1.0.0".to_owned(),
        revision: "test-rev-001".to_owned(),
        source_repository: "https://example.invalid/repo".to_owned(),
        source_url: url.clone(),
        license: "Apache-2.0".to_owned(),
        model_format: ModelFormat::Onnx,
        precision: ModelPrecision::Fp32,
        file_size_bytes: payload.len() as u64,
        sha256: sha.clone(),
        files: vec![ModelFileSpec {
            filename: "detector.onnx".to_owned(),
            role: ModelFileRole::PrimaryModel,
            source_url: url,
            file_size_bytes: payload.len() as u64,
            sha256: sha,
        }],
        input_metadata: Vec::new(),
        output_metadata: Vec::new(),
        preprocessing: None,
        postprocessing: None,
        class_mapping: Vec::new(),
        supported_devices: vec!["cpu".to_owned()],
        onnx_opset: Some(17),
        contract_verified: true,
        supported_languages: Vec::new(),
        known_limitations: Vec::new(),
        llm_metadata: None,
    }
}

#[test]
fn builtin_registry_loads_and_validates_all_manifests() -> Result<(), Box<dyn std::error::Error>> {
    let registry = ModelRegistry::load_builtin()?;
    let list = registry.list();
    assert!(list.len() >= 5);
    let primary = registry.get(DEFAULT_DETECTOR_MODEL_ID)?;
    assert_eq!(primary.file_size_bytes, 168_481_531);
    assert_eq!(
        primary.sha256,
        "065744e91c0594ad8663aa8b870ce3fb27222942eded5a3cc388ce23421bd195"
    );
    let seg_primary = registry.get(DEFAULT_SEGMENTATION_MODEL_ID)?;
    assert_eq!(seg_primary.model_kind, ModelKind::Segmentation);
    let tr_fast = registry.get(ruhmanga_models::FAST_TRANSLATION_MODEL_ID)?;
    assert_eq!(tr_fast.model_kind, ModelKind::Translation);
    assert_eq!(tr_fast.model_format, ModelFormat::Gguf);
    let tr_primary = registry.get(ruhmanga_models::DEFAULT_TRANSLATION_MODEL_ID)?;
    assert_eq!(tr_primary.model_kind, ModelKind::Translation);
    assert!(tr_primary.llm_metadata.is_some());
    assert_eq!(seg_primary.file_size_bytes, 57_312_337);
    assert_eq!(seg_primary.files.len(), 2);
    assert_eq!(seg_primary.license, "MIT");
    let seg_distill = registry.get(DISTILL_SEGMENTATION_MODEL_ID)?;
    assert_eq!(seg_distill.model_kind, ModelKind::Segmentation);
    assert!(seg_distill.license.contains("DINOv3"));
    assert!(matches!(
        registry.get("nonexistent-model"),
        Err(ModelError::UnknownModel { .. })
    ));
    Ok(())
}

#[test]
fn manifest_validation_rejects_bad_schema_and_traversal() {
    let payload = b"\x08\x09\x12\x04onnx_payload";
    let mut bad_schema =
        make_test_manifest("https://example.invalid/a.onnx".to_owned(), payload, None);
    bad_schema.schema_version = 99;
    assert!(matches!(
        bad_schema.validate(),
        Err(ModelError::UnsupportedSchemaVersion { found: 99, .. })
    ));

    let mut bad_file =
        make_test_manifest("https://example.invalid/a.onnx".to_owned(), payload, None);
    bad_file.files[0].filename = "../escape.onnx".to_owned();
    assert!(matches!(
        bad_file.validate(),
        Err(ModelError::InvalidFileName { .. })
    ));
}

#[test]
fn download_verify_offline_resolution_and_corrupt_preservation()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = unique_temp_dir("download_flow");
    let storage = ModelStorage::with_root(&dir)?;
    let payload = b"\x08\x09\x12\x10fake_onnx_binary_weights_for_unit_test_0123456789".to_vec();

    // 1. Valid local HTTP download -> verifies SHA-256 -> writes receipt -> resolves offline
    let url_ok = spawn_one_shot_http_server("200 OK", payload.clone())?;
    let manifest = make_test_manifest(url_ok, &payload, None);
    assert_eq!(storage.inspect_status(&manifest), ModelStatus::NotInstalled);
    assert!(matches!(
        storage.resolve_verified_primary_path(&manifest),
        Err(ModelError::ModelNotInstalled { .. })
    ));

    let opts = DownloadOptions {
        https_only: false,
        ..DownloadOptions::default()
    };
    let mut progress_seen = false;
    let rep = download_model(&manifest, &storage, &opts, |_file, p| {
        if p.downloaded_bytes > 0 {
            progress_seen = true;
        }
    })?;
    assert!(progress_seen);
    assert!(!rep.already_verified);
    assert_eq!(storage.inspect_status(&manifest), ModelStatus::Verified);

    // Offline verification uses cache when untouched and passes forced rehash
    let cached = storage.verify_model(&manifest, false)?;
    assert!(cached.from_cache);
    let fresh = storage.verify_model(&manifest, true)?;
    assert!(!fresh.from_cache);
    assert!(fresh.verified);

    // 2. Hash mismatch on forced re-download MUST preserve existing verified model file
    let bad_body = b"\x08\x09\x12\x10CORRUPTED_DATA_SAME_LENGTH_AS_ORIGINAL_0123456789".to_vec();
    assert_eq!(bad_body.len(), payload.len());
    let url_bad_hash = spawn_one_shot_http_server("200 OK", bad_body)?;
    let mut bad_hash_manifest = manifest.clone();
    bad_hash_manifest.files[0].source_url = url_bad_hash;
    let force_opts = DownloadOptions {
        https_only: false,
        force: true,
        ..DownloadOptions::default()
    };
    let err = download_model(&bad_hash_manifest, &storage, &force_opts, |_, _| {});
    assert!(matches!(err, Err(ModelError::HashMismatch { .. })));

    // Existing verified file MUST remain intact!
    let still_ok = storage.verify_model(&manifest, true)?;
    assert!(still_ok.verified);

    // 3. HTTP 404 rejection
    let url_404 = spawn_one_shot_http_server("404 Not Found", b"not found".to_vec())?;
    let mut m404 = manifest.clone();
    m404.files[0].source_url = url_404;
    assert!(matches!(
        download_model(&m404, &storage, &force_opts, |_, _| {}),
        Err(ModelError::HttpStatus { status: 404, .. })
    ));

    // 4. Oversized download rejection
    let url_over = spawn_one_shot_http_server("200 OK", payload.clone())?;
    let mut m_over = manifest.clone();
    m_over.files[0].source_url = url_over;
    let tiny_cap = DownloadOptions {
        https_only: false,
        force: true,
        max_download_bytes: 8,
        ..DownloadOptions::default()
    };
    assert!(matches!(
        download_model(&m_over, &storage, &tiny_cap, |_, _| {}),
        Err(ModelError::DownloadOversized { .. })
    ));

    // 5. HTML error page detection
    let html = b"<!DOCTYPE html><html><body>Rate Limited</body></html>".to_vec();
    let url_html = spawn_one_shot_http_server("200 OK", html.clone())?;
    let m_html = make_test_manifest(url_html, &html, None);
    assert!(matches!(
        download_model(&m_html, &storage, &force_opts, |_, _| {}),
        Err(ModelError::HtmlErrorPageDetected { .. })
    ));

    // 6. HTTPS enforcement in default options rejects plain HTTP
    let url_http = "http://127.0.0.1:9/model.onnx".to_owned();
    let mut m_http = make_test_manifest(url_http, &payload, None);
    m_http.model_id = "test-https-only-check".to_owned();
    assert!(matches!(
        download_model(&m_http, &storage, &DownloadOptions::default(), |_, _| {}),
        Err(ModelError::DownloadFailed { .. })
    ));

    // 7. Corrupting file on disk invalidates verification
    let primary_path = storage.primary_model_path(&manifest)?;
    std::fs::write(&primary_path, b"corrupted")?;
    assert_eq!(storage.inspect_status(&manifest), ModelStatus::Corrupted);
    assert!(storage.verify_model(&manifest, false).is_err());

    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
