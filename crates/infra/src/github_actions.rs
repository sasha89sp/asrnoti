use crate::github_client::{auth_req, build_gh_client, clean_repo_slug, gh_get_json};
use std::io::{Cursor, Read};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubWorkflowRun {
    pub id: u64,
    pub name: String,
    pub status: String,
    pub conclusion: String,
    pub head_branch: String,
    pub html_url: String,
    pub created_at: String,
}

/// Lists recent GitHub Actions workflow runs for `repo` (optionally filtered by branch).
pub fn github_list_workflow_runs(
    repo: &str,
    branch: &str,
    token: &str,
    proxy_url: &str,
) -> Result<Vec<GitHubWorkflowRun>, String> {
    let slug = clean_repo_slug(repo)?;
    let client = build_gh_client(proxy_url, 20)?;
    let mut url = format!("https://api.github.com/repos/{slug}/actions/runs?per_page=10");
    if !branch.trim().is_empty() {
        url.push_str(&format!("&branch={}", branch.trim()));
    }
    let val = gh_get_json(&client, &url, token)?;
    let runs = val
        .get("workflow_runs")
        .and_then(|r| r.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|r| {
                    Some(GitHubWorkflowRun {
                        id: r.get("id")?.as_u64()?,
                        name: r.get("name").and_then(|x| x.as_str()).unwrap_or("Workflow").into(),
                        status: r.get("status").and_then(|x| x.as_str()).unwrap_or("").into(),
                        conclusion: r.get("conclusion").and_then(|x| x.as_str()).unwrap_or("").into(),
                        head_branch: r.get("head_branch").and_then(|x| x.as_str()).unwrap_or("").into(),
                        html_url: r.get("html_url").and_then(|x| x.as_str()).unwrap_or("").into(),
                        created_at: r.get("created_at").and_then(|x| x.as_str()).unwrap_or("").into(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(runs)
}

/// Fetches failed job summary + tail of GitHub Actions logs for a workflow run.
pub fn github_fetch_run_failure_summary(
    repo: &str,
    run_id: u64,
    token: &str,
    proxy_url: &str,
) -> Result<String, String> {
    let slug = clean_repo_slug(repo)?;
    let client = build_gh_client(proxy_url, 30)?;
    let jobs_url = format!("https://api.github.com/repos/{slug}/actions/runs/{run_id}/jobs?per_page=20");
    let jobs_val = gh_get_json(&client, &jobs_url, token)?;
    let mut summary = format!("GitHub Actions Run #{run_id} ({slug}):\n");
    if let Some(jobs) = jobs_val.get("jobs").and_then(|j| j.as_array()) {
        for job in jobs {
            let jname = job.get("name").and_then(|x| x.as_str()).unwrap_or("job");
            let jconcl = job.get("conclusion").and_then(|x| x.as_str()).unwrap_or("running");
            summary.push_str(&format!("- Job «{jname}»: {jconcl}\n"));
            if let Some(steps) = job.get("steps").and_then(|s| s.as_array()) {
                for st in steps {
                    let s_concl = st.get("conclusion").and_then(|x| x.as_str()).unwrap_or("");
                    if s_concl == "failure" {
                        let sname = st.get("name").and_then(|x| x.as_str()).unwrap_or("step");
                        summary.push_str(&format!("  * Упавший шаг: {sname}\n"));
                    }
                }
            }
        }
    }
    if !token.trim().is_empty() {
        let logs_url = format!("https://api.github.com/repos/{slug}/actions/runs/{run_id}/logs");
        if let Ok(resp) = auth_req(client.get(&logs_url), token).send() {
            if resp.status().is_success() {
                if let Ok(bytes) = resp.bytes() {
                    if bytes.len() <= 8 * 1024 * 1024 {
                        if let Some(tail) = extract_actions_log_tail(&bytes) {
                            summary.push_str("\n--- Фрагмент лога сборки ---\n");
                            summary.push_str(&tail);
                        }
                    }
                }
            }
        }
    }
    Ok(summary)
}

fn extract_actions_log_tail(zip_bytes: &[u8]) -> Option<String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).ok()?;
    let mut error_chunks = Vec::new();
    for i in 0..archive.len() {
        let Ok(mut file) = archive.by_index(i) else { continue };
        let name = file.name().to_string();
        if !name.ends_with(".txt") || file.size() > 2 * 1024 * 1024 {
            continue;
        }
        let mut buf = String::new();
        if file.read_to_string(&mut buf).is_err() {
            continue;
        }
        let low = buf.to_ascii_lowercase();
        if low.contains("error[") || low.contains("error:") || low.contains("failed") {
            let lines: Vec<&str> = buf.lines().collect();
            let start = lines.len().saturating_sub(80);
            error_chunks.push(format!("[{name}]\n{}", lines[start..].join("\n")));
        }
        if error_chunks.iter().map(|s| s.len()).sum::<usize>() > 10_000 {
            break;
        }
    }
    (!error_chunks.is_empty()).then(|| error_chunks.join("\n\n").chars().take(12_000).collect())
}
