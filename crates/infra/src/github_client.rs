use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use reqwest::blocking::{Client, RequestBuilder};
use reqwest::Proxy;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;
use voicenote_core::{
    is_ignored_workspace_rel_path, normalize_github_repo, sanitize_rel_project_path,
    CodingFileAction, ProposedCodeFile,
};

const MAX_GITHUB_FILE_BYTES: usize = 200 * 1024;
const MAX_GITHUB_TREE_FILES: usize = 800;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubRepoInfo {
    pub full_name: String,
    pub default_branch: String,
    pub private: bool,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubTreeEntry {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubCommitOutcome {
    pub sha: String,
    pub html_url: String,
    pub branch: String,
    pub files_count: usize,
}

pub(crate) fn build_gh_client(proxy_url: &str, timeout_secs: u64) -> Result<Client, String> {
    let mut b = Client::builder()
        .user_agent("AsrQ/0.8 (CodingStudio)")
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(timeout_secs));
    let p = proxy_url.trim();
    if !p.is_empty() {
        let proxy = Proxy::all(p).map_err(|e| format!("Некорректный прокси: {e}"))?;
        b = b.proxy(proxy);
    }
    b.build().map_err(|e| format!("Ошибка HTTP-клиента: {e}"))
}

pub(crate) fn auth_req(mut rb: RequestBuilder, token: &str) -> RequestBuilder {
    rb = rb
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    let t = token.trim();
    if !t.is_empty() {
        rb = rb.bearer_auth(t);
    }
    rb
}

fn gh_error_detail(status: u16, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = v.get("message").and_then(|m| m.as_str()) {
            return format!("GitHub HTTP {status}: {msg}");
        }
    }
    if status == 401 {
        return "GitHub отклонил токен (HTTP 401). Проверьте PAT.".into();
    }
    if status == 403 && body.to_ascii_lowercase().contains("rate limit") {
        return "Превышен лимит GitHub API (укажите PAT-токен или повторите позже).".into();
    }
    format!("GitHub HTTP {status}: {}", body.chars().take(180).collect::<String>())
}

pub(crate) fn clean_repo_slug(raw_repo: &str) -> Result<String, String> {
    let slug = normalize_github_repo(raw_repo)?;
    if slug.is_empty() {
        return Err("Укажите репозиторий в формате owner/repo".into());
    }
    Ok(slug)
}

#[derive(Debug, Deserialize)]
struct GhUserDto {
    login: String,
}

#[derive(Debug, Deserialize)]
struct GhRepoDto {
    full_name: String,
    #[serde(default = "default_main")]
    default_branch: String,
    #[serde(default)]
    private: bool,
    #[serde(default)]
    description: Option<String>,
}

fn default_main() -> String {
    "main".into()
}

/// Verifies GitHub PAT and fetches up to 40 recently updated repositories for the authenticated user.
pub fn github_verify_and_list_repos(
    token: &str,
    proxy_url: &str,
) -> Result<(String, Vec<GitHubRepoInfo>), String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err("Вставьте GitHub PAT-токен для проверки и доступа к приватным репозиториям".into());
    }
    let client = build_gh_client(proxy_url, 20)?;
    let user_resp = auth_req(client.get("https://api.github.com/user"), tok)
        .send()
        .map_err(|e| format!("Нет связи с GitHub: {e}"))?;
    let u_status = user_resp.status();
    let u_body = user_resp.text().unwrap_or_default();
    if !u_status.is_success() {
        return Err(gh_error_detail(u_status.as_u16(), &u_body));
    }
    let user: GhUserDto = serde_json::from_str(&u_body)
        .map_err(|e| format!("Некорректный ответ /user: {e}"))?;

    let repos_resp = auth_req(
        client.get("https://api.github.com/user/repos?sort=updated&per_page=40&affiliation=owner,collaborator"),
        tok,
    )
    .send()
    .map_err(|e| format!("Ошибка загрузки репозиториев: {e}"))?;
    let r_status = repos_resp.status();
    let r_body = repos_resp.text().unwrap_or_default();
    if !r_status.is_success() {
        return Err(gh_error_detail(r_status.as_u16(), &r_body));
    }
    let dtos: Vec<GhRepoDto> = serde_json::from_str(&r_body)
        .map_err(|e| format!("Некорректный JSON /user/repos: {e}"))?;
    let repos = dtos
        .into_iter()
        .map(|d| GitHubRepoInfo {
            full_name: d.full_name,
            default_branch: d.default_branch,
            private: d.private,
            description: d.description.unwrap_or_default(),
        })
        .collect();
    Ok((user.login, repos))
}

/// Lists branch names for `repo` (works for public repos without PAT or private repos with PAT).
pub fn github_list_branches(repo: &str, token: &str, proxy_url: &str) -> Result<Vec<String>, String> {
    let slug = clean_repo_slug(repo)?;
    let client = build_gh_client(proxy_url, 20)?;
    let url = format!("https://api.github.com/repos/{slug}/branches?per_page=50");
    let resp = auth_req(client.get(&url), token)
        .send()
        .map_err(|e| format!("Нет связи с GitHub: {e}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(gh_error_detail(status.as_u16(), &body));
    }
    let arr: Vec<Value> = serde_json::from_str(&body)
        .map_err(|e| format!("Ошибка разбора веток: {e}"))?;
    Ok(arr
        .into_iter()
        .filter_map(|v| v.get("name").and_then(|n| n.as_str()).map(String::from))
        .collect())
}

/// Fetches the recursive file tree of `repo@branch`, filtered to source/text files.
pub fn github_fetch_tree(
    repo: &str,
    branch: &str,
    token: &str,
    proxy_url: &str,
) -> Result<Vec<GitHubTreeEntry>, String> {
    let slug = clean_repo_slug(repo)?;
    let br = if branch.trim().is_empty() { "main" } else { branch.trim() };
    let client = build_gh_client(proxy_url, 25)?;
    let url = format!("https://api.github.com/repos/{slug}/git/trees/{br}?recursive=1");
    let resp = auth_req(client.get(&url), token)
        .send()
        .map_err(|e| format!("Ошибка загрузки дерева GitHub: {e}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(gh_error_detail(status.as_u16(), &body));
    }
    let val: Value = serde_json::from_str(&body)
        .map_err(|e| format!("Некорректный JSON дерева GitHub: {e}"))?;
    let mut entries: Vec<GitHubTreeEntry> = val
        .get("tree")
        .and_then(|t| t.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    if item.get("type").and_then(|t| t.as_str()) != Some("blob") {
                        return None;
                    }
                    let path = item.get("path").and_then(|p| p.as_str())?.to_string();
                    if is_ignored_workspace_rel_path(&path) {
                        return None;
                    }
                    let size = item.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
                    Some(GitHubTreeEntry { path, size })
                })
                .take(MAX_GITHUB_TREE_FILES)
                .collect()
        })
        .unwrap_or_default();
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(entries)
}

/// Downloads and base64-decodes a single text file from GitHub Contents API.
pub fn github_read_file(
    repo: &str,
    branch: &str,
    rel_path: &str,
    token: &str,
    proxy_url: &str,
) -> Result<String, String> {
    let slug = clean_repo_slug(repo)?;
    let clean_path = sanitize_rel_project_path(rel_path)?;
    let br = if branch.trim().is_empty() { "main" } else { branch.trim() };
    let client = build_gh_client(proxy_url, 20)?;
    let url = format!("https://api.github.com/repos/{slug}/contents/{clean_path}?ref={br}");
    let resp = auth_req(client.get(&url), token)
        .send()
        .map_err(|e| format!("Ошибка загрузки файла с GitHub: {e}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(gh_error_detail(status.as_u16(), &body));
    }
    let v: Value = serde_json::from_str(&body)
        .map_err(|e| format!("Некорректный ответ contents API: {e}"))?;
    let encoded = v
        .get("content")
        .and_then(|c| c.as_str())
        .ok_or_else(|| format!("Файл {clean_path} не содержит текстовых данных (возможно, слишком большой или папка)"))?;
    let compact: String = encoded.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = STANDARD
        .decode(compact.as_bytes())
        .map_err(|e| format!("Ошибка декодирования base64 для {clean_path}: {e}"))?;
    if bytes.len() > MAX_GITHUB_FILE_BYTES {
        return Ok(format!(
            "{}\n\n... [файл обрезан до 200 КБ]",
            String::from_utf8_lossy(&bytes[..MAX_GITHUB_FILE_BYTES])
        ));
    }
    if bytes.iter().take(1024).any(|&b| b == 0) {
        return Err(format!("Файл {clean_path} бинарный"));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Atomically commits selected `ProposedCodeFile` changes to `repo@branch` using GitHub Git Data API.
pub fn github_commit_files(
    repo: &str,
    branch: &str,
    message: &str,
    files: &[ProposedCodeFile],
    token: &str,
    proxy_url: &str,
) -> Result<GitHubCommitOutcome, String> {
    let tok = token.trim();
    if tok.is_empty() {
        return Err("Для Commit & Push на GitHub требуется PAT-токен с правом записи (repo/contents:write)".into());
    }
    let slug = clean_repo_slug(repo)?;
    let br = if branch.trim().is_empty() { "main" } else { branch.trim() };
    let selected: Vec<&ProposedCodeFile> = files.iter().filter(|f| f.selected).collect();
    if selected.is_empty() {
        return Err("Не выбрано ни одного файла для коммита".into());
    }
    let commit_msg = if message.trim().is_empty() {
        format!("feat: AI coding update ({} files)", selected.len())
    } else {
        message.trim().to_string()
    };

    let client = build_gh_client(proxy_url, 40)?;
    // 1. Resolve current branch HEAD commit & its base tree SHA
    let ref_url = format!("https://api.github.com/repos/{slug}/git/ref/heads/{br}");
    let head_sha = gh_get_json(&client, &ref_url, tok)?
        .pointer("/object/sha")
        .and_then(|s| s.as_str())
        .map(String::from)
        .ok_or_else(|| format!("Не найдена ветка {br} в {slug}"))?;

    let commit_url = format!("https://api.github.com/repos/{slug}/git/commits/{head_sha}");
    let base_tree_sha = gh_get_json(&client, &commit_url, tok)?
        .pointer("/tree/sha")
        .and_then(|s| s.as_str())
        .map(String::from)
        .ok_or_else(|| "Не удалось получить tree SHA базового коммита".to_string())?;

    // 2. Create blobs for created/modified files & assemble tree entries
    let mut tree_entries = Vec::with_capacity(selected.len());
    for f in &selected {
        let clean = sanitize_rel_project_path(&f.path)?;
        match f.action {
            CodingFileAction::Delete => {
                tree_entries.push(json!({
                    "path": clean,
                    "mode": "100644",
                    "type": "blob",
                    "sha": Value::Null
                }));
            }
            CodingFileAction::Create | CodingFileAction::Modify => {
                let blob_url = format!("https://api.github.com/repos/{slug}/git/blobs");
                let blob_resp = gh_post_json(
                    &client,
                    &blob_url,
                    tok,
                    &json!({ "content": f.content, "encoding": "utf-8" }),
                )?;
                let blob_sha = blob_resp
                    .get("sha")
                    .and_then(|s| s.as_str())
                    .ok_or_else(|| format!("GitHub не вернул SHA блоба для {clean}"))?;
                tree_entries.push(json!({
                    "path": clean,
                    "mode": "100644",
                    "type": "blob",
                    "sha": blob_sha
                }));
            }
        }
    }

    // 3. Create tree, commit, and fast-forward branch ref
    let tree_url = format!("https://api.github.com/repos/{slug}/git/trees");
    let new_tree = gh_post_json(
        &client,
        &tree_url,
        tok,
        &json!({ "base_tree": base_tree_sha, "tree": tree_entries }),
    )?;
    let new_tree_sha = new_tree
        .get("sha")
        .and_then(|s| s.as_str())
        .ok_or_else(|| "GitHub не вернул SHA нового дерева".to_string())?;

    let create_commit_url = format!("https://api.github.com/repos/{slug}/git/commits");
    let new_commit = gh_post_json(
        &client,
        &create_commit_url,
        tok,
        &json!({
            "message": commit_msg,
            "tree": new_tree_sha,
            "parents": [head_sha]
        }),
    )?;
    let new_commit_sha = new_commit
        .get("sha")
        .and_then(|s| s.as_str())
        .map(String::from)
        .ok_or_else(|| "GitHub не вернул SHA нового коммита".to_string())?;
    let html_url = new_commit
        .get("html_url")
        .and_then(|s| s.as_str())
        .map(String::from)
        .unwrap_or_else(|| format!("https://github.com/{slug}/commit/{new_commit_sha}"));

    let patch_resp = auth_req(client.patch(&ref_url), tok)
        .json(&json!({ "sha": new_commit_sha, "force": false }))
        .send()
        .map_err(|e| format!("Ошибка обновления ветки {br}: {e}"))?;
    let p_status = patch_resp.status();
    let p_body = patch_resp.text().unwrap_or_default();
    if !p_status.is_success() {
        return Err(gh_error_detail(p_status.as_u16(), &p_body));
    }

    Ok(GitHubCommitOutcome {
        sha: new_commit_sha,
        html_url,
        branch: br.to_string(),
        files_count: selected.len(),
    })
}

pub(crate) fn gh_get_json(client: &Client, url: &str, token: &str) -> Result<Value, String> {
    let resp = auth_req(client.get(url), token)
        .send()
        .map_err(|e| format!("Нет связи с GitHub: {e}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(gh_error_detail(status.as_u16(), &body));
    }
    serde_json::from_str(&body).map_err(|e| format!("Некорректный JSON GitHub: {e}"))
}

fn gh_post_json(client: &Client, url: &str, token: &str, payload: &Value) -> Result<Value, String> {
    let resp = auth_req(client.post(url), token)
        .json(payload)
        .send()
        .map_err(|e| format!("Ошибка POST к GitHub: {e}"))?;
    let status = resp.status();
    let body = resp.text().unwrap_or_default();
    if !status.is_success() {
        return Err(gh_error_detail(status.as_u16(), &body));
    }
    serde_json::from_str(&body).map_err(|e| format!("Некорректный JSON ответа GitHub: {e}"))
}
