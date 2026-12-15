use crate::state::AppState;
use std::collections::HashMap;
use std::path::Path;
use voicenote_core::{
    generate_joplin_id, sanitize_rel_project_path, AiContextItem, AiContextItemKind, AiTargetKind,
};
use voicenote_infra::{
    apply_proposed_code_files, read_workspace_file_text, rollback_code_files, scan_workspace_files,
    AiPanelContextMode,
};
use voicenote_ui::AiPickerUiItem;

pub fn remote_cache_key(repo: &str, branch: &str, rel_path: &str) -> String {
    format!("{repo}@{branch}:{rel_path}")
}

/// Scans the configured local workspace directory and updates `s.coding.local_files`.
pub fn refresh_local_workspace_tree(s: &mut AppState) {
    let raw_dir = s.config.ai_coding.workspace_path.trim().to_string();
    if raw_dir.is_empty() {
        s.coding.local_files.clear();
        return;
    }
    match scan_workspace_files(Path::new(&raw_dir), 500) {
        Ok(files) => {
            s.coding.local_files = files;
            s.coding.error_text.clear();
            s.coding.status_text = format!("Локальный проект: найдено файлов {}", s.coding.local_files.len());
        }
        Err(e) => {
            s.coding.local_files.clear();
            s.coding.error_text = e;
        }
    }
}

/// Toggles a local project file (`proj:<rel>`) or GitHub file (`ghfile:<rel>`) in AI Studio context.
pub fn toggle_coding_context_file(s: &mut AppState, is_github: bool, rel_path: &str) {
    let Ok(clean_rel) = sanitize_rel_project_path(rel_path) else {
        return;
    };
    let id = if is_github {
        format!("ghfile:{clean_rel}")
    } else {
        format!("proj:{clean_rel}")
    };
    if let Some(pos) = s.ai_panel.context_items.iter().position(|c| c.id == id) {
        s.ai_panel.context_items.remove(pos);
        crate::ai_studio_context::sync_context_mode_and_default_target(s);
        return;
    }

    if is_github {
        let repo = s.config.ai_coding.github_repo.clone();
        let branch = s.config.ai_coding.github_branch.clone();
        let ck = remote_cache_key(&repo, &branch, &clean_rel);
        let size_est = s
            .coding
            .github_files
            .iter()
            .find(|f| f.path == clean_rel)
            .map(|f| f.size as usize)
            .unwrap_or(800);
        let cached_len = s.coding.remote_cache.get(&ck).map(|t| t.len());
        s.ai_panel.context_items.push(AiContextItem {
            id,
            kind: AiContextItemKind::GitHubFile,
            entity_id: clean_rel.clone(),
            secondary_id: format!("{repo}@{branch}"),
            label: format!("GH: {}", short_file_label(&clean_rel)),
            detail: format!("{repo}@{branch}/{clean_rel}"),
            estimated_chars: cached_len.unwrap_or(size_est).clamp(60, 40_000),
            expected_rev: None,
            sel_start_byte: None,
            sel_end_byte: None,
        });
    } else {
        let root_str = s.config.ai_coding.workspace_path.clone();
        let est = if !root_str.trim().is_empty() {
            read_workspace_file_text(Path::new(&root_str), &clean_rel)
                .map(|t| t.len())
                .unwrap_or(600)
        } else {
            600
        };
        s.ai_panel.context_items.push(AiContextItem {
            id,
            kind: AiContextItemKind::ProjectFile,
            entity_id: clean_rel.clone(),
            secondary_id: root_str,
            label: short_file_label(&clean_rel),
            detail: format!("Локальный файл: {clean_rel}"),
            estimated_chars: est.clamp(60, 40_000),
            expected_rev: None,
            sel_start_byte: None,
            sel_end_byte: None,
        });
    }
    s.ai_panel.context_mode = AiPanelContextMode::Coding;
    s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
}

/// Attaches a GitHub Actions workflow failure summary/log to AI Studio context.
pub fn attach_github_log_to_context(s: &mut AppState, run_id: u64, title: &str, summary: String) {
    let key = format!("run:{run_id}");
    let chars = summary.len().clamp(80, 30_000);
    s.coding.remote_cache.insert(key.clone(), summary);
    let ctx_id = format!("ghlog:{run_id}");
    s.ai_panel.context_items.retain(|c| c.id != ctx_id);
    s.ai_panel.context_items.push(AiContextItem {
        id: ctx_id,
        kind: AiContextItemKind::GitHubLog,
        entity_id: key,
        secondary_id: s.config.ai_coding.github_repo.clone(),
        label: format!("CI #{run_id}"),
        detail: format!("GitHub Actions: {title}"),
        estimated_chars: chars,
        expected_rev: None,
        sel_start_byte: None,
        sel_end_byte: None,
    });
    s.ai_panel.context_mode = AiPanelContextMode::Coding;
    s.ai_panel.active_target = AiTargetKind::CodingWorkspace;
}

/// Appends the textual content of a Coding context item into the LLM prompt block.
pub fn append_coding_context_item(s: &AppState, item: &AiContextItem, block: &mut String) {
    match item.kind {
        AiContextItemKind::ProjectFile => {
            let root = s.config.ai_coding.workspace_path.trim();
            if root.is_empty() {
                return;
            }
            match read_workspace_file_text(Path::new(root), &item.entity_id) {
                Ok(text) => block.push_str(&format!("\n### Файл проекта `{}`\n```\n{}\n```\n", item.entity_id, text)),
                Err(err) => block.push_str(&format!("\n### Файл `{}` (ошибка чтения: {err})\n", item.entity_id)),
            }
        }
        AiContextItemKind::GitHubFile => {
            let ck = remote_cache_key(
                &s.config.ai_coding.github_repo,
                &s.config.ai_coding.github_branch,
                &item.entity_id,
            );
            if let Some(text) = s.coding.remote_cache.get(&ck) {
                block.push_str(&format!("\n### GitHub файл `{}` ({})\n```\n{}\n```\n", item.entity_id, item.secondary_id, text));
            } else {
                block.push_str(&format!("\n### GitHub файл `{}` (содержимое будет подгружено агентом)\n", item.entity_id));
            }
        }
        AiContextItemKind::GitHubLog => {
            if let Some(log) = s.coding.remote_cache.get(&item.entity_id) {
                block.push_str(&format!("\n### Лог GitHub Actions ({})\n{}\n", item.detail, log));
            }
        }
        _ => {}
    }
}

/// Builds repo-tree summary string (bounded) so the coding AI always sees the project structure.
pub fn build_repo_tree_summary(s: &AppState) -> String {
    if !s.config.ai_coding.auto_include_tree {
        return String::new();
    }
    let mut out = String::new();
    if !s.config.ai_coding.workspace_path.trim().is_empty() && !s.coding.local_files.is_empty() {
        out.push_str(&format!("Локальная папка: {}\nФайлы ({}):\n", s.config.ai_coding.workspace_path, s.coding.local_files.len()));
        for f in s.coding.local_files.iter().take(120) {
            out.push_str(&format!("- {} ({} B)\n", f.rel_path, f.size_bytes));
        }
    }
    if !s.config.ai_coding.github_repo.trim().is_empty() && !s.coding.github_files.is_empty() {
        out.push_str(&format!(
            "GitHub: {}@{}\nФайлы ({}):\n",
            s.config.ai_coding.github_repo,
            s.config.ai_coding.github_branch,
            s.coding.github_files.len()
        ));
        for f in s.coding.github_files.iter().take(120) {
            out.push_str(&format!("- {}\n", f.path));
        }
    }
    out
}

/// Builds `"project"` picker items inside the existing AI Studio picker modal.
pub fn build_coding_picker_items(s: &AppState, q: &str) -> Vec<AiPickerUiItem> {
    let mut items = Vec::new();
    for f in s.coding.local_files.iter().take(200) {
        if !q.is_empty() && !f.rel_path.to_lowercase().contains(q) {
            continue;
        }
        let id = format!("proj:{}", f.rel_path);
        let checked = s.ai_panel.context_items.iter().any(|c| c.id == id);
        items.push(AiPickerUiItem {
            id: id.into(),
            kind: "project".into(),
            title: f.rel_path.clone().into(),
            subtitle: format!("Локальный файл · {} строк · {} Б", f.line_count, f.size_bytes).into(),
            is_checked: checked,
        });
    }
    for f in s.coding.github_files.iter().take(200) {
        if !q.is_empty() && !f.path.to_lowercase().contains(q) {
            continue;
        }
        let id = format!("ghfile:{}", f.path);
        let checked = s.ai_panel.context_items.iter().any(|c| c.id == id);
        items.push(AiPickerUiItem {
            id: id.into(),
            kind: "project".into(),
            title: format!("GH: {}", f.path).into(),
            subtitle: format!("GitHub {} · {} Б", s.config.ai_coding.github_repo, f.size).into(),
            is_checked: checked,
        });
    }
    items
}

/// Builds a fast lookup of cached remote file contents by relative path for `before_snippet` diffs.
pub fn build_remote_rel_cache(s: &AppState) -> HashMap<String, String> {
    let prefix = format!(
        "{}@{}:",
        s.config.ai_coding.github_repo, s.config.ai_coding.github_branch
    );
    s.coding
        .remote_cache
        .iter()
        .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|rel| (rel.to_string(), v.clone())))
        .collect()
}

/// Applies `s.coding.pending_plan` selected files to the configured local workspace folder with rollback support.
pub fn apply_pending_code_plan_local(s: &mut AppState) -> bool {
    let root = s.config.ai_coding.workspace_path.trim().to_string();
    if root.is_empty() {
        s.coding.error_text = "Укажите локальную папку проекта в «Проект / GitHub», чтобы применить файлы на диск.".into();
        s.set_toast("Сначала выберите локальную папку проекта", None);
        return false;
    }
    let Some(plan) = s.coding.pending_plan.clone() else {
        return false;
    };
    let batch_id = generate_joplin_id();
    match apply_proposed_code_files(Path::new(&root), &plan.files, &batch_id) {
        Ok(batch) => {
            let msg = format!("{} (доступна Отмена)", batch.summary);
            s.coding.rollback_batches.push(batch);
            s.coding.error_text.clear();
            s.coding.status_text = msg.clone();
            refresh_local_workspace_tree(s);
            let active_mid = s.ai_panel.active_preview_msg_id.clone();
            if let Some(m) = s.ai_panel.messages.iter_mut().find(|x| x.id == active_mid) {
                m.tool_status = "applied".into();
            }
            s.set_toast(msg, None);
            true
        }
        Err(err) => {
            s.coding.error_text = err.clone();
            s.set_toast(err, None);
            false
        }
    }
}

/// Rolls back the most recent local code modification batch.
pub fn undo_last_local_code_batch(s: &mut AppState) {
    let root = s.config.ai_coding.workspace_path.trim().to_string();
    let Some(batch) = s.coding.rollback_batches.pop() else {
        return;
    };
    if root.is_empty() {
        return;
    }
    match rollback_code_files(Path::new(&root), &batch) {
        Ok(n) => {
            refresh_local_workspace_tree(s);
            s.coding.error_text.clear();
            let msg = format!("Откат локальных правок выполнен (файлов: {n})");
            s.coding.status_text = msg.clone();
            s.set_toast(msg, None);
        }
        Err(err) => {
            s.coding.rollback_batches.push(batch);
            s.coding.error_text = err.clone();
            s.set_toast(err, None);
        }
    }
}

fn short_file_label(rel: &str) -> String {
    rel.rsplit('/').next().unwrap_or(rel).to_string()
}
