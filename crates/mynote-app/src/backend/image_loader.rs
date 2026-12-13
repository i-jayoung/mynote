//! GPUI `HttpClient` implementation for MyNote: loads remote HTTP(S) images (with in-memory
//! caching) as well as local vault-relative, absolute, and `file://` image paths in Markdown.

use super::AppBackend;
use futures_util::future::BoxFuture;
use gpui::http_client::{
    AsyncBody, HttpClient, Request, Response, StatusCode, Url,
    http::{HeaderValue, header},
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const MAX_CACHED_IMAGES: usize = 64;
const MAX_CACHED_BYTES: usize = 4 * 1024 * 1024;

pub struct MyNoteHttpClient {
    backend: Arc<AppBackend>,
    client: reqwest::blocking::Client,
    user_agent: HeaderValue,
    cache: Arc<RwLock<HashMap<String, Vec<u8>>>>,
}

impl MyNoteHttpClient {
    pub fn new(backend: Arc<AppBackend>) -> Self {
        let ua_str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) MyNote/0.3.5";
        let client = reqwest::blocking::Client::builder()
            .user_agent(ua_str)
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(6))
            .redirect(reqwest::redirect::Policy::limited(6))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            backend,
            client,
            user_agent: HeaderValue::from_static(ua_str),
            cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    fn resolve_local_path(&self, raw: &str) -> Option<PathBuf> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Strip optional query string or fragment on local paths (e.g. `img.png?v=1#center`)
        let without_frag = trimmed.split('#').next().unwrap_or(trimmed);
        let clean = without_frag.split('?').next().unwrap_or(without_frag);
        let decoded = percent_decode_str(clean);

        let candidate = if let Some(rest) = decoded
            .strip_prefix("file://localhost/")
            .or_else(|| decoded.strip_prefix("file:///"))
            .or_else(|| decoded.strip_prefix("file://"))
        {
            #[cfg(windows)]
            {
                let p = rest.trim_start_matches('/').replace('/', "\\");
                PathBuf::from(p)
            }
            #[cfg(not(windows))]
            {
                if rest.starts_with('/') {
                    PathBuf::from(rest)
                } else {
                    PathBuf::from(format!("/{rest}"))
                }
            }
        } else {
            PathBuf::from(&decoded)
        };

        if candidate.is_absolute() {
            return candidate.is_file().then_some(candidate);
        }

        // Try relative to current active note's directory first
        if let Ok(guard) = self.backend.active_note_dir.read()
            && let Some(ref note_dir) = *guard
        {
            let p = note_dir.join(&candidate);
            if p.is_file() {
                return Some(p);
            }
        }

        // Try relative to vault root and vault `assets/` directory
        if let Ok(vault) = self.backend.vault.read() {
            let root = vault.root();
            let p1 = root.join(&candidate);
            if p1.is_file() {
                return Some(p1);
            }
            let p2 = root.join("assets").join(&candidate);
            if p2.is_file() {
                return Some(p2);
            }
        }

        None
    }

    fn fetch_uri(&self, raw_uri: String) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let trimmed = raw_uri.trim().to_string();

        // Normalize protocol-relative URLs like `//example.com/img.png`
        let normalized = if trimmed.starts_with("//") {
            format!("https:{trimmed}")
        } else {
            trimmed
        };

        let is_http = normalized.starts_with("http://") || normalized.starts_with("https://");
        if !is_http {
            let resolved = self.resolve_local_path(&normalized);
            return Box::pin(async move {
                let path = resolved.ok_or_else(|| {
                    anyhow::anyhow!("本地图片文件不存在：{}", normalized)
                })?;
                let bytes = std::fs::read(&path)?;
                let mime = guess_mime(&path);
                let resp = Response::builder()
                    .status(StatusCode::OK)
                    .header(header::CONTENT_TYPE, mime)
                    .body(AsyncBody::from(bytes))?;
                Ok(resp)
            });
        }

        // Check in-memory cache first for snappy re-renders
        if let Ok(guard) = self.cache.read()
            && let Some(cached) = guard.get(&normalized)
        {
            let bytes = cached.clone();
            return Box::pin(async move {
                let resp = Response::builder()
                    .status(StatusCode::OK)
                    .body(AsyncBody::from(bytes))?;
                Ok(resp)
            });
        }

        let client = self.client.clone();
        let cache = self.cache.clone();
        Box::pin(async move {
            let (tx, rx) = tokio::sync::oneshot::channel();
            std::thread::spawn(move || {
                let res = (|| -> anyhow::Result<(u16, Option<String>, Vec<u8>)> {
                    let resp = client
                        .get(&normalized)
                        .header(
                            reqwest::header::ACCEPT,
                            "image/avif,image/webp,image/png,image/jpeg,image/gif,image/svg+xml,image/*;q=0.8,*/*;q=0.5",
                        )
                        .send()?;
                    let status = resp.status().as_u16();
                    let ct = resp
                        .headers()
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_string);
                    let bytes = resp.bytes()?.to_vec();
                    if (200..300).contains(&status)
                        && !bytes.is_empty()
                        && bytes.len() <= MAX_CACHED_BYTES
                        && let Ok(mut guard) = cache.write()
                    {
                        if guard.len() >= MAX_CACHED_IMAGES {
                            guard.clear();
                        }
                        guard.insert(normalized.clone(), bytes.clone());
                    }
                    Ok((status, ct, bytes))
                })();
                let _ = tx.send(res);
            });

            let (status, ct, bytes) = rx
                .await
                .map_err(|_| anyhow::anyhow!("image fetch worker terminated"))??;
            let mut builder = Response::builder()
                .status(StatusCode::from_u16(status).unwrap_or(StatusCode::OK));
            if let Some(ct_val) = ct
                && let Ok(hv) = HeaderValue::from_str(&ct_val)
            {
                builder = builder.header(header::CONTENT_TYPE, hv);
            }
            Ok(builder.body(AsyncBody::from(bytes))?)
        })
    }
}

impl HttpClient for MyNoteHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(
        &self,
        req: Request<AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        let uri = req.uri().to_string();
        self.fetch_uri(uri)
    }

    // Override `get` directly so local paths containing spaces, backslashes, or CJK
    // characters work without failing `http::Request::builder().uri(...)`.
    fn get(
        &self,
        uri: &str,
        _body: AsyncBody,
        _follow_redirects: bool,
    ) -> BoxFuture<'static, anyhow::Result<Response<AsyncBody>>> {
        self.fetch_uri(uri.to_string())
    }
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

fn percent_decode_str(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| input.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_decode_handles_spaces_and_cjk() {
        assert_eq!(percent_decode_str("assets/my%20photo.png"), "assets/my photo.png");
        assert_eq!(
            percent_decode_str("assets/%E6%B5%8B%E8%AF%95.png"),
            "assets/测试.png"
        );
    }
}
