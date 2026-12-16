use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use rusqlite::{params, Connection};
use std::io::{Read, Write};
use voicenote_core::{
    format_cell_ref, AiParsingProfile, Sheet, SheetRevision, Workbook,
};

use crate::storage::StorageError;

pub const MIGRATION_TABLES_V2_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS table_workbooks (
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    active_sheet_id TEXT,
    rev INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE IF NOT EXISTS table_sheets (
    id TEXT PRIMARY KEY,
    workbook_id TEXT NOT NULL,
    name TEXT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    rev INTEGER NOT NULL DEFAULT 1,
    payload_blob BLOB NOT NULL
);

CREATE TABLE IF NOT EXISTS table_revisions (
    id TEXT PRIMARY KEY,
    sheet_id TEXT NOT NULL,
    workbook_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    summary TEXT NOT NULL,
    payload_json TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS ai_parsing_profiles (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    workbook_id TEXT,
    sheet_id TEXT,
    prompt_instructions TEXT NOT NULL,
    column_mapping_json TEXT NOT NULL DEFAULT '{}',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    rev INTEGER NOT NULL DEFAULT 1
);

CREATE VIRTUAL TABLE IF NOT EXISTS table_cells_fts USING fts5(
    workbook_id UNINDEXED,
    sheet_id UNINDEXED,
    row_idx UNINDEXED,
    col_idx UNINDEXED,
    cell_ref UNINDEXED,
    is_trashed UNINDEXED,
    workbook_title,
    sheet_name,
    cell_text,
    tokenize='unicode61'
);

CREATE INDEX IF NOT EXISTS idx_table_sheets_wb ON table_sheets(workbook_id, position ASC);
CREATE INDEX IF NOT EXISTS idx_table_revisions_sheet ON table_revisions(sheet_id, created_at DESC);
"#;

pub fn compress_json_bytes(json_bytes: &[u8]) -> Result<Vec<u8>, StorageError> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(json_bytes)
        .map_err(|e| StorageError::Backend(e.to_string()))?;
    enc.finish()
        .map_err(|e| StorageError::Backend(e.to_string()))
}

pub fn decompress_json_bytes(blob: &[u8]) -> Result<Vec<u8>, StorageError> {
    let mut dec = ZlibDecoder::new(blob);
    let mut out = Vec::new();
    if dec.read_to_end(&mut out).is_ok() && !out.is_empty() {
        return Ok(out);
    }
    Ok(blob.to_vec())
}

pub fn list_workbooks_sql(conn: &Connection) -> Vec<Workbook> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, title, created_at, updated_at, deleted_at, active_sheet_id, rev
         FROM table_workbooks ORDER BY updated_at DESC",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |row| {
        Ok(Workbook {
            id: row.get(0)?,
            title: row.get(1)?,
            created_at: row.get(2)?,
            updated_at: row.get(3)?,
            deleted_at: row.get(4)?,
            active_sheet_id: row.get(5)?,
            rev: row.get::<_, i64>(6)?.max(1) as u64,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

pub fn upsert_workbook_sql(conn: &Connection, wb: &Workbook) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO table_workbooks (id, title, created_at, updated_at, deleted_at, active_sheet_id, rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(id) DO UPDATE SET
           title = excluded.title,
           updated_at = excluded.updated_at,
           deleted_at = excluded.deleted_at,
           active_sheet_id = excluded.active_sheet_id,
           rev = excluded.rev",
        params![
            wb.id,
            wb.title,
            wb.created_at,
            wb.updated_at,
            wb.deleted_at,
            wb.active_sheet_id,
            wb.rev as i64,
        ],
    )?;
    Ok(())
}

pub fn delete_workbook_permanently_sql(conn: &Connection, workbook_id: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM table_cells_fts WHERE workbook_id = ?1", params![workbook_id])?;
    conn.execute("DELETE FROM table_revisions WHERE workbook_id = ?1", params![workbook_id])?;
    conn.execute(
        "DELETE FROM table_undo_history WHERE sheet_id IN (SELECT id FROM table_sheets WHERE workbook_id = ?1)",
        params![workbook_id],
    )?;
    conn.execute("DELETE FROM table_sheets WHERE workbook_id = ?1", params![workbook_id])?;
    conn.execute("DELETE FROM table_workbooks WHERE id = ?1", params![workbook_id])?;
    Ok(())
}

pub fn list_sheets_sql(conn: &Connection, workbook_id: Option<&str>) -> Vec<Sheet> {
    let sql = if workbook_id.is_some() {
        "SELECT payload_blob FROM table_sheets WHERE workbook_id = ?1 ORDER BY position ASC, created_at ASC"
    } else {
        "SELECT payload_blob FROM table_sheets ORDER BY workbook_id ASC, position ASC"
    };
    let Ok(mut stmt) = conn.prepare(sql) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let parse_row = |blob: Vec<u8>| -> Option<Sheet> {
        let plain = decompress_json_bytes(&blob).ok()?;
        serde_json::from_slice::<Sheet>(&plain).ok()
    };
    if let Some(wb_id) = workbook_id {
        if let Ok(rows) = stmt.query_map(params![wb_id], |r| r.get::<_, Vec<u8>>(0)) {
            for blob in rows.flatten() {
                if let Some(s) = parse_row(blob) {
                    out.push(s);
                }
            }
        }
    } else if let Ok(rows) = stmt.query_map([], |r| r.get::<_, Vec<u8>>(0)) {
        for blob in rows.flatten() {
            if let Some(s) = parse_row(blob) {
                out.push(s);
            }
        }
    }
    out
}

/// Atomically persists a single sheet as a zlib-compressed chunk and refreshes its FTS5 cell index.
pub fn upsert_sheet_sql(conn: &Connection, sheet: &Sheet, workbook_title: &str, wb_trashed: bool) -> Result<(), StorageError> {
    upsert_sheet_with_plan_sql(conn, sheet, workbook_title, wb_trashed, None)
}

pub fn upsert_sheet_with_plan_sql(
    conn: &Connection,
    sheet: &Sheet,
    workbook_title: &str,
    wb_trashed: bool,
    plan: Option<crate::sqlite_cache::SheetFtsPlan>,
) -> Result<(), StorageError> {
    use crate::sqlite_cache::SheetFtsPlan;
    let json = serde_json::to_vec(sheet)?;
    let blob = compress_json_bytes(&json)?;
    let is_trashed = wb_trashed || sheet.deleted_at.is_some();
    conn.execute_batch("SAVEPOINT sp_upsert_sheet;")?;
    let res: Result<(), StorageError> = (|| {
        conn.execute(
            "INSERT INTO table_sheets (id, workbook_id, name, position, created_at, updated_at, deleted_at, rev, payload_blob)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
               workbook_id = excluded.workbook_id,
               name = excluded.name,
               position = excluded.position,
               updated_at = excluded.updated_at,
               deleted_at = excluded.deleted_at,
               rev = excluded.rev,
               payload_blob = excluded.payload_blob",
            params![
                sheet.id,
                sheet.workbook_id,
                sheet.name,
                sheet.position,
                sheet.created_at,
                sheet.updated_at,
                sheet.deleted_at,
                sheet.rev as i64,
                blob,
            ],
        )?;
        match plan {
            Some(SheetFtsPlan::NoOp) => Ok(()),
            Some(SheetFtsPlan::Incremental(diffs)) => {
                apply_incremental_sheet_fts_sql(conn, sheet, workbook_title, is_trashed, &diffs)
            }
            Some(SheetFtsPlan::FullRebuild) | None => {
                rebuild_sheet_fts_sql(conn, sheet, workbook_title, is_trashed)
            }
        }
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_upsert_sheet;")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT sp_upsert_sheet; RELEASE SAVEPOINT sp_upsert_sheet;");
            Err(e)
        }
    }
}

fn format_fts_cell_text(cell: &voicenote_core::TableCell) -> String {
    let mut text = cell.raw.trim().to_string();
    if let Some(cv) = &cell.cached_value {
        if !cv.is_empty() && cv != &text {
            text.push(' ');
            text.push_str(cv);
        }
    }
    text
}

fn apply_incremental_sheet_fts_sql(
    conn: &Connection,
    sheet: &Sheet,
    workbook_title: &str,
    is_trashed: bool,
    diffs: &[(u32, u16, Option<voicenote_core::TableCell>)],
) -> Result<(), StorageError> {
    let trashed_flag = if is_trashed { "1" } else { "0" };
    let mut del_stmt = conn.prepare(
        "DELETE FROM table_cells_fts WHERE sheet_id = ?1 AND row_idx = ?2 AND col_idx = ?3",
    )?;
    let mut ins_stmt = conn.prepare(
        "INSERT INTO table_cells_fts (workbook_id, sheet_id, row_idx, col_idx, cell_ref, is_trashed, workbook_title, sheet_name, cell_text)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
    )?;
    for (r, c, cell_opt) in diffs {
        del_stmt.execute(params![sheet.id, *r as i64, *c as i64])?;
        if let Some(cell) = cell_opt {
            let text = format_fts_cell_text(cell);
            if !text.is_empty() {
                let cref = format_cell_ref(*r, *c);
                ins_stmt.execute(params![
                    sheet.workbook_id,
                    sheet.id,
                    *r as i64,
                    *c as i64,
                    cref,
                    trashed_flag,
                    workbook_title,
                    sheet.name,
                    text,
                ])?;
            }
        }
    }
    Ok(())
}

pub fn rebuild_sheet_fts_sql(
    conn: &Connection,
    sheet: &Sheet,
    workbook_title: &str,
    is_trashed: bool,
) -> Result<(), StorageError> {
    conn.execute_batch("SAVEPOINT sp_rebuild_sheet_fts;")?;
    let res: Result<(), StorageError> = (|| {
        conn.execute("DELETE FROM table_cells_fts WHERE sheet_id = ?1", params![sheet.id])?;
        let trashed_flag = if is_trashed { "1" } else { "0" };
        let mut stmt = conn.prepare(
            "INSERT INTO table_cells_fts (workbook_id, sheet_id, row_idx, col_idx, cell_ref, is_trashed, workbook_title, sheet_name, cell_text)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        stmt.execute(params![
            sheet.workbook_id,
            sheet.id,
            -1i64,
            -1i64,
            "A1",
            trashed_flag,
            workbook_title,
            sheet.name,
            format!("{} {}", workbook_title, sheet.name),
        ])?;
        for (&r, cols) in &sheet.cells {
            for (&c, cell) in cols {
                let text = format_fts_cell_text(cell);
                if text.is_empty() {
                    continue;
                }
                let cref = format_cell_ref(r, c);
                stmt.execute(params![
                    sheet.workbook_id,
                    sheet.id,
                    r as i64,
                    c as i64,
                    cref,
                    trashed_flag,
                    workbook_title,
                    sheet.name,
                    text,
                ])?;
            }
        }
        Ok(())
    })();
    match res {
        Ok(()) => {
            conn.execute_batch("RELEASE SAVEPOINT sp_rebuild_sheet_fts;")?;
            Ok(())
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO SAVEPOINT sp_rebuild_sheet_fts; RELEASE SAVEPOINT sp_rebuild_sheet_fts;");
            Err(e)
        }
    }
}

pub fn delete_sheet_permanently_sql(conn: &Connection, sheet_id: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM table_cells_fts WHERE sheet_id = ?1", params![sheet_id])?;
    conn.execute("DELETE FROM table_revisions WHERE sheet_id = ?1", params![sheet_id])?;
    conn.execute("DELETE FROM table_sheets WHERE id = ?1", params![sheet_id])?;
    Ok(())
}

pub fn list_sheet_revisions_sql(conn: &Connection, sheet_id: &str) -> Vec<SheetRevision> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, sheet_id, workbook_id, created_at, summary, payload_json
         FROM table_revisions WHERE sheet_id = ?1 ORDER BY created_at DESC LIMIT 30",
    ) else {
        return Vec::new();
    };
    stmt.query_map(params![sheet_id], |r| {
        Ok(SheetRevision {
            id: r.get(0)?,
            sheet_id: r.get(1)?,
            workbook_id: r.get(2)?,
            created_at: r.get(3)?,
            summary: r.get(4)?,
            payload_json: r.get(5)?,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

pub fn add_sheet_revision_sql(conn: &Connection, rev: &SheetRevision) -> Result<(), StorageError> {
    conn.execute(
        "INSERT OR REPLACE INTO table_revisions (id, sheet_id, workbook_id, created_at, summary, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![rev.id, rev.sheet_id, rev.workbook_id, rev.created_at, rev.summary, rev.payload_json],
    )?;
    Ok(())
}

pub fn list_ai_profiles_sql(conn: &Connection) -> Vec<AiParsingProfile> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT id, name, workbook_id, sheet_id, prompt_instructions, column_mapping_json, created_at, updated_at, deleted_at, rev
         FROM ai_parsing_profiles WHERE deleted_at IS NULL ORDER BY updated_at DESC",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |r| {
        Ok(AiParsingProfile {
            id: r.get(0)?,
            name: r.get(1)?,
            workbook_id: r.get(2)?,
            sheet_id: r.get(3)?,
            prompt_instructions: r.get(4)?,
            column_mapping_json: r.get(5)?,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
            deleted_at: r.get(8)?,
            rev: r.get::<_, i64>(9)?.max(1) as u64,
        })
    })
    .map(|rows| rows.filter_map(Result::ok).collect())
    .unwrap_or_default()
}

pub fn upsert_ai_profile_sql(conn: &Connection, p: &AiParsingProfile) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO ai_parsing_profiles (id, name, workbook_id, sheet_id, prompt_instructions, column_mapping_json, created_at, updated_at, deleted_at, rev)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
           name = excluded.name,
           workbook_id = excluded.workbook_id,
           sheet_id = excluded.sheet_id,
           prompt_instructions = excluded.prompt_instructions,
           column_mapping_json = excluded.column_mapping_json,
           updated_at = excluded.updated_at,
           deleted_at = excluded.deleted_at,
           rev = excluded.rev",
        params![
            p.id, p.name, p.workbook_id, p.sheet_id, p.prompt_instructions,
            p.column_mapping_json, p.created_at, p.updated_at, p.deleted_at, p.rev as i64,
        ],
    )?;
    Ok(())
}

pub fn delete_ai_profile_sql(conn: &Connection, profile_id: &str) -> Result<(), StorageError> {
    conn.execute("DELETE FROM ai_parsing_profiles WHERE id = ?1", params![profile_id])?;
    Ok(())
}
