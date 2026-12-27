use crate::models::Project;
use crate::scanner::{resolve_node_path, ScanError};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::Path;
use thiserror::Error;

const MAX_FULL_ASSET_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RANGE_CHUNK_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ProjectAssetPayload {
    pub status_code: u16,
    pub bytes: Vec<u8>,
    pub mime: &'static str,
    pub content_range: Option<String>,
    pub total_len: u64,
}

#[derive(Debug, Error)]
pub enum AssetReadError {
    #[error("{0}")]
    InvalidPath(String),
    #[error("{0}")]
    NotFound(String),
    #[error("Range Not Satisfiable")]
    RangeNotSatisfiable { total_len: u64 },
    #[error("{0}")]
    PayloadTooLarge(String),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg" | "opus") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("aac") => "audio/aac",
        Some("flac") => "audio/flac",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("mkv") => "video/x-matroska",
        Some("avi") => "video/x-msvideo",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("pdf") => "application/pdf",
        Some("txt" | "md") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

pub fn parse_byte_range(range_header: &str, total_len: u64, max_chunk: u64) -> Option<(u64, u64)> {
    let spec = range_header.strip_prefix("bytes=")?;
    let first_range = spec.split(',').next()?.trim();
    let (start_s, end_s) = first_range.split_once('-')?;
    let (start, requested_end) = if start_s.is_empty() {
        let suffix = end_s.parse::<u64>().ok()?;
        if suffix == 0 || total_len == 0 {
            return None;
        }
        (total_len.saturating_sub(suffix), total_len.saturating_sub(1))
    } else {
        let s = start_s.parse::<u64>().ok()?;
        let e = if end_s.is_empty() {
            s.saturating_add(max_chunk.saturating_sub(1))
        } else {
            end_s.parse::<u64>().ok()?
        };
        (s, e)
    };
    if start >= total_len || requested_end < start {
        return None;
    }
    let end = requested_end
        .min(start.saturating_add(max_chunk.saturating_sub(1)))
        .min(total_len.saturating_sub(1));
    Some((start, end))
}

pub fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

/// Read a raw project asset safely via `resolve_node_path` with optional HTTP `Range` chunking.
pub fn read_project_asset(
    project: &Project,
    rel_path: &str,
    range_header: Option<&str>,
) -> Result<ProjectAssetPayload, AssetReadError> {
    let target = resolve_node_path(project, rel_path).map_err(|e| match e {
        ScanError::OutsideRoot => AssetReadError::InvalidPath(e.to_string()),
        ScanError::RootMissing(msg) => AssetReadError::NotFound(msg),
        ScanError::Io(io_err) if io_err.kind() == ErrorKind::NotFound => {
            AssetReadError::NotFound(io_err.to_string())
        }
        ScanError::Io(io_err) => AssetReadError::Io(io_err),
    })?;
    let pre_meta = std::fs::metadata(&target).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            AssetReadError::NotFound(e.to_string())
        } else {
            AssetReadError::Io(e)
        }
    })?;
    if !pre_meta.is_file() {
        return Err(AssetReadError::NotFound(
            "Target is not a file".to_string(),
        ));
    }

    let mut f = std::fs::File::open(&target).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            AssetReadError::NotFound(e.to_string())
        } else {
            AssetReadError::Io(e)
        }
    })?;
    let meta = f.metadata()?;
    if !meta.is_file() {
        return Err(AssetReadError::NotFound(
            "Target is not a file".to_string(),
        ));
    }
    let total_len = meta.len();
    let mime = guess_mime(&target);

    if let Some(range_str) = range_header {
        let Some((start, end)) = parse_byte_range(range_str, total_len, MAX_RANGE_CHUNK_BYTES)
        else {
            return Err(AssetReadError::RangeNotSatisfiable { total_len });
        };
        let chunk_len = end - start + 1;
        f.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::with_capacity(chunk_len.min(64 * 1024) as usize);
        f.take(chunk_len).read_to_end(&mut buf)?;
        if buf.is_empty() {
            return Err(AssetReadError::RangeNotSatisfiable { total_len });
        }
        let actual_end = start + buf.len() as u64 - 1;
        let effective_total = total_len.max(actual_end + 1);
        let cr = format!("bytes {}-{}/{}", start, actual_end, effective_total);
        return Ok(ProjectAssetPayload {
            status_code: 206,
            bytes: buf,
            mime,
            content_range: Some(cr),
            total_len: effective_total,
        });
    }

    if total_len > MAX_FULL_ASSET_BYTES {
        return Err(AssetReadError::PayloadTooLarge(
            "Asset exceeds 64MB direct load limit; use Range streaming".to_string(),
        ));
    }
    let mut bytes = Vec::with_capacity(total_len.min(64 * 1024) as usize);
    f.take(MAX_FULL_ASSET_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FULL_ASSET_BYTES {
        return Err(AssetReadError::PayloadTooLarge(
            "Asset exceeds 64MB direct load limit; use Range streaming".to_string(),
        ));
    }
    let actual_len = bytes.len() as u64;
    Ok(ProjectAssetPayload {
        status_code: 200,
        bytes,
        mime,
        content_range: None,
        total_len: actual_len,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::IdeSyncConfig;
    use std::collections::HashMap;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_test_project(root: &Path) -> Project {
        Project {
            id: "proj-test".to_string(),
            name: "AssetsTest".to_string(),
            root_path: root.to_string_lossy().to_string(),
            template_id: "software_dev".to_string(),
            description: String::new(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            ignore_patterns: Vec::new(),
            stages: Vec::new(),
            reviews: Vec::new(),
            todos: Vec::new(),
            version_finals: HashMap::new(),
            node_stage_links: HashMap::new(),
            node_notes: HashMap::new(),
            custom_fields: HashMap::new(),
            node_parent_overrides: HashMap::new(),
            node_orders: HashMap::new(),
            human_locked_nodes: Vec::new(),
            change_notices: Vec::new(),
            node_aliases: HashMap::new(),
            virtual_nodes: Vec::new(),
            hidden_nodes: Vec::new(),
            node_links: Vec::new(),
            node_colors: HashMap::new(),
            node_triage: HashMap::new(),
            node_roles: HashMap::new(),
            sub_canvases: Vec::new(),
            arch_guardrails: Vec::new(),
            causal_veins: Vec::new(),
            guardrail_changelog: Vec::new(),
            ide_sync: IdeSyncConfig::default(),
            alias_language: None,
            git_sync_enabled: false,
        }
    }

    #[test]
    fn guess_mime_maps_web_media_pdf_and_fallback() {
        assert_eq!(guess_mime(Path::new("index.html")), "text/html; charset=utf-8");
        assert_eq!(guess_mime(Path::new("PAGE.HTM")), "text/html; charset=utf-8");
        assert_eq!(
            guess_mime(Path::new("bundle.mjs")),
            "application/javascript; charset=utf-8"
        );
        assert_eq!(guess_mime(Path::new("styles.css")), "text/css; charset=utf-8");
        assert_eq!(
            guess_mime(Path::new("config.json")),
            "application/json; charset=utf-8"
        );
        assert_eq!(guess_mime(Path::new("core.wasm")), "application/wasm");
        assert_eq!(guess_mime(Path::new("icon.svg")), "image/svg+xml");
        assert_eq!(guess_mime(Path::new("hero.PNG")), "image/png");
        assert_eq!(guess_mime(Path::new("photo.jpeg")), "image/jpeg");
        assert_eq!(guess_mime(Path::new("bgm.mp3")), "audio/mpeg");
        assert_eq!(guess_mime(Path::new("clip.mp4")), "video/mp4");
        assert_eq!(guess_mime(Path::new("font.woff2")), "font/woff2");
        assert_eq!(guess_mime(Path::new("spec.pdf")), "application/pdf");
        assert_eq!(guess_mime(Path::new("spec.PDF")), "application/pdf");
        assert_eq!(
            guess_mime(Path::new("README.md")),
            "text/plain; charset=utf-8"
        );
        assert_eq!(
            guess_mime(Path::new("data.unknown")),
            "application/octet-stream"
        );
        assert_eq!(guess_mime(Path::new("Makefile")), "application/octet-stream");
    }

    #[test]
    fn parse_byte_range_handles_normal_open_suffix_clamped_invalid_and_empty() {
        assert_eq!(parse_byte_range("bytes=0-99", 1000, 500), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=0-", 1000, 256), Some((0, 255)));
        assert_eq!(parse_byte_range("bytes=950-", 1000, 256), Some((950, 999)));
        assert_eq!(parse_byte_range("bytes=10-999", 1000, 100), Some((10, 109)));
        assert_eq!(parse_byte_range("bytes=-100", 1000, 500), Some((900, 999)));
        assert_eq!(parse_byte_range("bytes=-5000", 100, 500), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=-500", 1000, 100), Some((500, 599)));
        assert_eq!(parse_byte_range("bytes=0-9, 20-29", 100, 50), Some((0, 9)));

        // Invalid / out-of-bounds / zero-length cases
        assert_eq!(parse_byte_range("bytes=1000-1010", 1000, 500), None);
        assert_eq!(parse_byte_range("bytes=200-100", 1000, 500), None);
        assert_eq!(parse_byte_range("bytes=-0", 1000, 500), None);
        assert_eq!(parse_byte_range("items=0-10", 1000, 500), None);
        assert_eq!(parse_byte_range("bytes=abc-def", 1000, 500), None);
        assert_eq!(parse_byte_range("bytes=0-0", 0, 500), None);
        assert_eq!(parse_byte_range("bytes=-10", 0, 500), None);
    }

    #[test]
    fn percent_decode_handles_ascii_utf8_and_malformed_sequences() {
        assert_eq!(percent_decode("proj/hello%20world.txt"), "proj/hello world.txt");
        assert_eq!(
            percent_decode("%E6%A9%99%E8%84%89/doc%2B1.pdf"),
            "橙脉/doc+1.pdf"
        );
        assert_eq!(percent_decode("100%ZZ_done%"), "100%ZZ_done%");
        assert_eq!(percent_decode("plain/path.png"), "plain/path.png");
    }

    #[test]
    fn read_project_asset_handles_full_partial_range_traversal_and_directory() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_parent = std::env::temp_dir().join(format!(
            "ambervein_assets_test_{}_{}",
            std::process::id(),
            nanos
        ));
        let repo_root = tmp_parent.join("repo");
        let nested_dir = repo_root.join("nested");
        std::fs::create_dir_all(&nested_dir).unwrap();
        std::fs::write(tmp_parent.join("outside.txt"), b"secret").unwrap();
        std::fs::write(repo_root.join("hello.txt"), b"0123456789abcdef").unwrap();
        std::fs::write(repo_root.join("doc.pdf"), b"%PDF-1.4\n").unwrap();

        let project = make_test_project(&repo_root);

        // 200 full read
        let full = read_project_asset(&project, "hello.txt", None).unwrap();
        assert_eq!(full.status_code, 200);
        assert_eq!(full.bytes, b"0123456789abcdef");
        assert_eq!(full.mime, "text/plain; charset=utf-8");
        assert_eq!(full.content_range, None);
        assert_eq!(full.total_len, 16);

        // PDF mime check
        let pdf = read_project_asset(&project, "doc.pdf", None).unwrap();
        assert_eq!(pdf.status_code, 200);
        assert_eq!(pdf.mime, "application/pdf");

        // 206 partial read
        let partial = read_project_asset(&project, "hello.txt", Some("bytes=4-9")).unwrap();
        assert_eq!(partial.status_code, 206);
        assert_eq!(partial.bytes, b"456789");
        assert_eq!(partial.content_range.as_deref(), Some("bytes 4-9/16"));
        assert_eq!(partial.total_len, 16);

        // 206 suffix read
        let suffix = read_project_asset(&project, "hello.txt", Some("bytes=-4")).unwrap();
        assert_eq!(suffix.status_code, 206);
        assert_eq!(suffix.bytes, b"cdef");
        assert_eq!(suffix.content_range.as_deref(), Some("bytes 12-15/16"));

        // 416 range error
        let range_err = read_project_asset(&project, "hello.txt", Some("bytes=100-200"))
            .expect_err("out-of-bounds range must fail");
        assert!(matches!(
            range_err,
            AssetReadError::RangeNotSatisfiable { total_len: 16 }
        ));

        // ../ traversal rejected via resolve_node_path
        let traversal_err = read_project_asset(&project, "../outside.txt", None)
            .expect_err("parent traversal must be rejected");
        assert!(matches!(traversal_err, AssetReadError::InvalidPath(_)));

        // Directory rejected as NotFound
        let dir_err = read_project_asset(&project, "nested", None)
            .expect_err("directory must be rejected as NotFound");
        assert!(matches!(dir_err, AssetReadError::NotFound(_)));

        // Non-existent file inside project must return NotFound (HTTP 404), not InvalidPath (HTTP 400)
        let missing_err = read_project_asset(&project, "does_not_exist.png", None)
            .expect_err("missing asset must fail");
        assert!(
            matches!(missing_err, AssetReadError::NotFound(_)),
            "expected NotFound for missing asset, got: {:?}",
            missing_err
        );

        let _ = std::fs::remove_dir_all(&tmp_parent);
    }
}
