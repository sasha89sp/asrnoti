use rusqlite::{params, Connection};
use voicenote_core::{GlobalSearchResult, GlobalSearchScope};

use crate::sqlite_schema::sanitize_fts_query;
use crate::storage::StorageError;

/// Unified FTS5 search across Notes, Tasks, Table workbooks/sheets/cells, and Trash.
pub fn global_fts_search_sql(
    conn: &Connection,
    query: &str,
    scope: GlobalSearchScope,
) -> Result<Vec<GlobalSearchResult>, StorageError> {
    let fts = sanitize_fts_query(query);
    if fts.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let want_notes_or_tasks = matches!(
        scope,
        GlobalSearchScope::All | GlobalSearchScope::Notes | GlobalSearchScope::Tasks | GlobalSearchScope::Trash
    );
    if want_notes_or_tasks {
        let mut stmt = conn.prepare(
            "SELECT n.id, n.title, n.is_todo, n.is_trashed, n.user_updated_time,
                    snippet(notes_fts, 2, '[', ']', '…', 14)
             FROM notes_fts
             JOIN notes n ON n.id = notes_fts.note_id
             WHERE notes_fts MATCH ?1
             ORDER BY bm25(notes_fts) ASC
             LIMIT 40",
        )?;
        let rows = stmt.query_map(params![fts], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? != 0,
                r.get::<_, i64>(3)? != 0,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        for (id, title, is_todo, is_trashed, updated_ms, snippet) in rows.flatten() {
            let include = match scope {
                GlobalSearchScope::All => !is_trashed,
                GlobalSearchScope::Notes => !is_trashed && !is_todo,
                GlobalSearchScope::Tasks => !is_trashed && is_todo,
                GlobalSearchScope::Trash => is_trashed,
                GlobalSearchScope::Tables => false,
            };
            if !include { continue; }
            let kind = if is_trashed {
                "trash"
            } else if is_todo {
                "task"
            } else {
                "note"
            };
            let subtitle = if is_trashed {
                if is_todo { "Корзина · Задача" } else { "Корзина · Заметка" }
            } else if is_todo {
                "Задача"
            } else {
                "Заметка"
            };
            out.push(GlobalSearchResult {
                kind: kind.into(),
                item_id: id,
                sub_id: String::new(),
                cell_ref: String::new(),
                row: 0,
                col: 0,
                title,
                subtitle: subtitle.into(),
                snippet,
                updated_at: updated_ms.to_string(),
            });
        }
    }

    let want_tables = matches!(
        scope,
        GlobalSearchScope::All | GlobalSearchScope::Tables | GlobalSearchScope::Trash
    );
    if want_tables {
        let mut stmt = conn.prepare(
            "SELECT workbook_id, sheet_id, row_idx, col_idx, cell_ref, is_trashed,
                    workbook_title, sheet_name, snippet(table_cells_fts, 8, '[', ']', '…', 12)
             FROM table_cells_fts
             WHERE table_cells_fts MATCH ?1
             ORDER BY bm25(table_cells_fts) ASC
             LIMIT 50",
        )?;
        let rows = stmt.query_map(params![fts], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?.max(0) as u32,
                r.get::<_, i64>(3)?.max(0) as u16,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)? == "1",
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
            ))
        })?;
        for (wb_id, sheet_id, row, col, cell_ref, is_trashed, wb_title, sheet_name, snippet) in rows.flatten() {
            let include = match scope {
                GlobalSearchScope::Trash => is_trashed,
                GlobalSearchScope::All | GlobalSearchScope::Tables => !is_trashed,
                _ => false,
            };
            if !include { continue; }
            out.push(GlobalSearchResult {
                kind: if is_trashed { "trash" } else { "table" }.into(),
                item_id: wb_id,
                sub_id: sheet_id,
                cell_ref: cell_ref.clone(),
                row,
                col,
                title: format!("{wb_title} · {sheet_name}"),
                subtitle: if is_trashed {
                    format!("Корзина · Таблица · {cell_ref}")
                } else {
                    format!("Таблица · {cell_ref}")
                },
                snippet,
                updated_at: String::new(),
            });
        }
    }
    Ok(out)
}
