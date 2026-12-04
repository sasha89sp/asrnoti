use crate::stt::validate_proxy_url;
use reqwest::blocking::Client;
use reqwest::{Method, Proxy, StatusCode};
use std::thread;
use std::time::Duration;
use thiserror::Error;
use voicenote_core::WebDavConfig;

#[derive(Debug, Error)]
pub enum WebDavError {
    #[error("Недопустимый URL WebDAV (требуется https:// или http://): {0}")]
    InvalidUrl(String),
    #[error("Ошибка прокси: {0}")]
    InvalidProxy(String),
    #[error("Некорректный относительный путь WebDAV: {0}")]
    InvalidPath(String),
    #[error("Ошибка авторизации WebDAV (проверьте логин и пароль приложения)")]
    Unauthorized,
    #[error("Хранилище WebDAV заблокировано другим устройством ({0})")]
    LeaseLocked(String),
    #[error("Ошибка сети WebDAV: {0}")]
    Network(String),
    #[error("HTTP {status} от WebDAV-сервера: {body}")]
    HttpStatus { status: u16, body: String },
}

/// Real WebDAV HTTP client supporting Basic Auth, HTTP/SOCKS5 proxy, retries, and MKCOL/PROPFIND/GET/PUT/DELETE.
pub struct WebDavClient {
    base_url: String,
    remote_root: String,
    username: String,
    password: String,
    http: Client,
}

impl WebDavClient {
    pub fn new(
        config: &WebDavConfig,
        password: impl Into<String>,
        proxy_url: &str,
    ) -> Result<Self, WebDavError> {
        let base = config.endpoint_url.trim().trim_end_matches('/');
        if !(base.starts_with("https://") || base.starts_with("http://")) {
            return Err(WebDavError::InvalidUrl(base.to_string()));
        }
        validate_proxy_url(proxy_url).map_err(|e| WebDavError::InvalidProxy(e.to_string()))?;

        let mut builder = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(40));
        if !proxy_url.trim().is_empty() {
            let proxy = Proxy::all(proxy_url.trim())
                .map_err(|e| WebDavError::InvalidProxy(e.to_string()))?;
            builder = builder.proxy(proxy);
        }
        let http = builder
            .build()
            .map_err(|e| WebDavError::Network(e.to_string()))?;

        let clean_root = config.remote_root.trim().trim_matches('/').to_string();
        Ok(Self {
            base_url: base.to_string(),
            remote_root: if clean_root.is_empty() {
                "VoiceNote".to_string()
            } else {
                clean_root
            },
            username: config.username.trim().to_string(),
            password: password.into(),
            http,
        })
    }

    pub fn build_url(&self, rel_path: &str) -> Result<String, WebDavError> {
        let trimmed = rel_path.trim().trim_start_matches('/');
        if trimmed.contains("..") || trimmed.contains('\\') {
            return Err(WebDavError::InvalidPath(rel_path.to_string()));
        }
        if trimmed.is_empty() {
            Ok(format!("{}/{}", self.base_url, self.remote_root))
        } else {
            Ok(format!("{}/{}/{}", self.base_url, self.remote_root, trimmed))
        }
    }

    /// Tests credentials & reachability via `PROPFIND` Depth: 0 (creating root folder if absent).
    pub fn test_connection(&self) -> Result<String, WebDavError> {
        self.ensure_dir("")?;
        self.ensure_dir("objects")?;
        self.ensure_dir("locks")?;
        self.ensure_dir("backups")?;
        Ok(format!(
            "WebDAV подключён ({}/{})",
            self.base_url, self.remote_root
        ))
    }

    /// Creates a remote WebDAV collection (`MKCOL`). Succeeds silently if it already exists (`405`).
    pub fn ensure_dir(&self, rel_path: &str) -> Result<(), WebDavError> {
        let url = self.build_url(rel_path)?;
        let method = Method::from_bytes(b"MKCOL").map_err(|e| WebDavError::Network(e.to_string()))?;
        let resp = self.send_with_retry(|| {
            self.http
                .request(method.clone(), &url)
                .basic_auth(&self.username, Some(&self.password))
        })?;
        match resp.status() {
            StatusCode::CREATED
            | StatusCode::OK
            | StatusCode::NO_CONTENT
            | StatusCode::METHOD_NOT_ALLOWED => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(WebDavError::Unauthorized),
            s => Err(WebDavError::HttpStatus {
                status: s.as_u16(),
                body: resp.text().unwrap_or_default(),
            }),
        }
    }

    /// Downloads a remote file (`GET`). Returns `Ok(None)` on `404 Not Found`.
    pub fn get_bytes(&self, rel_path: &str) -> Result<Option<Vec<u8>>, WebDavError> {
        let url = self.build_url(rel_path)?;
        let resp = self.send_with_retry(|| {
            self.http
                .get(&url)
                .basic_auth(&self.username, Some(&self.password))
        })?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(WebDavError::Unauthorized),
            s if s.is_success() => resp
                .bytes()
                .map(|b| Some(b.to_vec()))
                .map_err(|e| WebDavError::Network(e.to_string())),
            s => Err(WebDavError::HttpStatus {
                status: s.as_u16(),
                body: resp.text().unwrap_or_default(),
            }),
        }
    }

    /// Uploads bytes atomically via `PUT`.
    pub fn put_bytes(&self, rel_path: &str, data: &[u8]) -> Result<(), WebDavError> {
        let url = self.build_url(rel_path)?;
        let payload = data.to_vec();
        let resp = self.send_with_retry(|| {
            self.http
                .put(&url)
                .basic_auth(&self.username, Some(&self.password))
                .header("Content-Type", "application/octet-stream")
                .body(payload.clone())
        })?;
        match resp.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(WebDavError::Unauthorized),
            s if s.is_success() => Ok(()),
            s => Err(WebDavError::HttpStatus {
                status: s.as_u16(),
                body: resp.text().unwrap_or_default(),
            }),
        }
    }

    /// Deletes a remote resource (`DELETE`), treating `404` as already deleted.
    pub fn delete(&self, rel_path: &str) -> Result<(), WebDavError> {
        let url = self.build_url(rel_path)?;
        let resp = self.send_with_retry(|| {
            self.http
                .delete(&url)
                .basic_auth(&self.username, Some(&self.password))
        })?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(WebDavError::Unauthorized),
            s if s.is_success() => Ok(()),
            s => Err(WebDavError::HttpStatus {
                status: s.as_u16(),
                body: resp.text().unwrap_or_default(),
            }),
        }
    }

    /// Lists direct child filenames inside a remote collection via `PROPFIND` Depth: 1.
    pub fn list_files(&self, rel_dir: &str) -> Result<Vec<String>, WebDavError> {
        let url = self.build_url(rel_dir)?;
        let method =
            Method::from_bytes(b"PROPFIND").map_err(|e| WebDavError::Network(e.to_string()))?;
        let resp = self.send_with_retry(|| {
            self.http
                .request(method.clone(), &url)
                .basic_auth(&self.username, Some(&self.password))
                .header("Depth", "1")
                .header("Content-Type", "application/xml; charset=utf-8")
                .body(r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#)
        })?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(Vec::new()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(WebDavError::Unauthorized),
            s if s.is_success() || s.as_u16() == 207 => {
                let xml = resp.text().unwrap_or_default();
                Ok(extract_webdav_filenames(&xml, rel_dir))
            }
            s => Err(WebDavError::HttpStatus {
                status: s.as_u16(),
                body: resp.text().unwrap_or_default(),
            }),
        }
    }

    fn send_with_retry<F>(&self, build_req: F) -> Result<reqwest::blocking::Response, WebDavError>
    where
        F: Fn() -> reqwest::blocking::RequestBuilder,
    {
        let mut backoff_ms = 300u64;
        for attempt in 0..3 {
            match build_req().send() {
                Ok(resp) => {
                    let code = resp.status().as_u16();
                    if (code == 429 || code >= 500) && attempt < 2 {
                        thread::sleep(Duration::from_millis(backoff_ms));
                        backoff_ms *= 2;
                        continue;
                    }
                    return Ok(resp);
                }
                Err(err) => {
                    if attempt < 2 {
                        thread::sleep(Duration::from_millis(backoff_ms));
                        backoff_ms *= 2;
                        continue;
                    }
                    return Err(WebDavError::Network(err.to_string()));
                }
            }
        }
        Err(WebDavError::Network("Превышено число попыток WebDAV".into()))
    }
}

/// Extracts file basenames from WebDAV `multistatus` XML `<href>` elements without external XML crates.
pub fn extract_webdav_filenames(xml: &str, dir_hint: &str) -> Vec<String> {
    let mut names = Vec::new();
    let dir_name = dir_hint.trim_matches('/');
    let mut cursor = xml;
    while let Some(open_pos) = find_tag_start(cursor, "href") {
        let after_open = &cursor[open_pos..];
        let Some(gt) = after_open.find('>') else {
            break;
        };
        let content_start = &after_open[gt + 1..];
        let Some(close_pos) = find_tag_end(content_start, "href") else {
            break;
        };
        let href = content_start[..close_pos].trim().trim_end_matches('/');
        if let Some(last) = href.rsplit('/').next() {
            if !last.is_empty() && last != dir_name && !last.contains("..") {
                names.push(last.to_string());
            }
        }
        cursor = &content_start[close_pos..];
    }
    names.sort();
    names.dedup();
    names
}

fn find_tag_start(haystack: &str, local: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    let pat_plain = format!("<{local}");
    let pat_ns = format!(":{local}");
    match (lower.find(&pat_plain), lower.find(&pat_ns)) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn find_tag_end(haystack: &str, local: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    let pat_plain = format!("</{local}>");
    let pat_ns = format!(":{local}>");
    if let Some(p) = lower.find(&pat_plain) {
        return Some(p);
    }
    if let Some(p) = lower.find(&pat_ns) {
        if let Some(lt) = lower[..p].rfind("</") {
            return Some(lt);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multistatus_href_names() {
        let xml = r#"<D:multistatus><D:response><D:href>/VoiceNote/objects/</D:href></D:response>
            <D:response><D:href>/VoiceNote/objects/abc123.enc</D:href></D:response>
            <D:response><D:href>/VoiceNote/objects/def456.enc</D:href></D:response></D:multistatus>"#;
        let files = extract_webdav_filenames(xml, "objects");
        assert_eq!(files, vec!["abc123.enc", "def456.enc"]);
    }
}
