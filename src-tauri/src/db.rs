use rusqlite::{params, Connection};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

const DB_FILENAME: &str = ".image_select.db";
const LEGACY_JSON_FILENAME: &str = ".image_select_state.json";

#[derive(Debug, Default, Deserialize)]
struct LegacySavedState {
    #[serde(default)]
    statuses: HashMap<String, String>,
    #[serde(default)]
    tags: HashMap<String, Vec<String>>,
    #[serde(default)]
    descriptions: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct SavedItemMeta {
    pub status: String,
    pub tags: Vec<String>,
    pub description: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ItemChange {
    pub id: String,
    pub dir_path: String,
    pub base_name: String,
    pub media_type: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    pub status: String,
    pub tags: Vec<String>,
    pub description: String,
    pub modified_ms: u64,
}

pub fn open_db(root_dir: &Path) -> Result<Connection, String> {
    let db_path = root_dir.join(DB_FILENAME);
    let conn = Connection::open(&db_path).map_err(|e| format!("打开 SQLite 失败: {}", e))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;
         CREATE TABLE IF NOT EXISTS media_items (
             id TEXT PRIMARY KEY,
             dir_path TEXT NOT NULL,
             base_name TEXT NOT NULL,
             media_type TEXT NOT NULL,
             jpg_path TEXT,
             raw_path TEXT,
             video_path TEXT,
             status TEXT NOT NULL DEFAULT 'pending',
             description TEXT NOT NULL DEFAULT '',
             modified_ms INTEGER NOT NULL DEFAULT 0,
             updated_at DATETIME DEFAULT CURRENT_TIMESTAMP
         );
         CREATE TABLE IF NOT EXISTS tags (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             name TEXT UNIQUE NOT NULL
         );
         CREATE TABLE IF NOT EXISTS media_tags (
             media_id TEXT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
             tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
             PRIMARY KEY (media_id, tag_id)
         );
         CREATE VIRTUAL TABLE IF NOT EXISTS media_search USING fts5(
             media_id UNINDEXED,
             base_name,
             tags_text,
             description
         );",
    )
    .map_err(|e| format!("初始化数据库结构失败: {}", e))?;
    Ok(conn)
}

pub fn load_saved_map(root_dir: &Path) -> Result<HashMap<String, SavedItemMeta>, String> {
    let conn = open_db(root_dir)?;
    let mut map: HashMap<String, SavedItemMeta> = HashMap::new();

    {
        let mut stmt = conn
            .prepare("SELECT id, status, description FROM media_items")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows.flatten() {
            map.insert(
                row.0,
                SavedItemMeta {
                    status: row.1,
                    tags: Vec::new(),
                    description: row.2,
                },
            );
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT mt.media_id, t.name
                 FROM media_tags mt
                 JOIN tags t ON t.id = mt.tag_id
                 ORDER BY t.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        for row in rows.flatten() {
            if let Some(entry) = map.get_mut(&row.0) {
                entry.tags.push(row.1);
            }
        }
    }

    // One-time import from legacy .image_select_state.json if DB has no entries yet
    if map.is_empty() {
        let legacy_path = root_dir.join(LEGACY_JSON_FILENAME);
        if legacy_path.exists() {
            if let Ok(text) = fs::read_to_string(&legacy_path) {
                if let Ok(legacy) = serde_json::from_str::<LegacySavedState>(&text) {
                    for (id, status) in legacy.statuses {
                        let entry = map.entry(id).or_insert_with(|| SavedItemMeta {
                            status: "pending".to_string(),
                            tags: Vec::new(),
                            description: String::new(),
                        });
                        entry.status = status;
                    }
                    for (id, tags) in legacy.tags {
                        let entry = map.entry(id).or_insert_with(|| SavedItemMeta {
                            status: "pending".to_string(),
                            tags: Vec::new(),
                            description: String::new(),
                        });
                        entry.tags = tags;
                    }
                    for (id, desc) in legacy.descriptions {
                        let entry = map.entry(id).or_insert_with(|| SavedItemMeta {
                            status: "pending".to_string(),
                            tags: Vec::new(),
                            description: String::new(),
                        });
                        entry.description = desc;
                    }
                }
            }
        }
    }

    Ok(map)
}

fn upsert_single_item(tx: &rusqlite::Transaction<'_>, item: &ItemChange) -> Result<(), String> {
    tx.execute(
        "INSERT INTO media_items (id, dir_path, base_name, media_type, jpg_path, raw_path, video_path, status, description, modified_ms, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, CURRENT_TIMESTAMP)
         ON CONFLICT(id) DO UPDATE SET
           dir_path = excluded.dir_path,
           base_name = excluded.base_name,
           media_type = excluded.media_type,
           jpg_path = excluded.jpg_path,
           raw_path = excluded.raw_path,
           video_path = excluded.video_path,
           status = excluded.status,
           description = excluded.description,
           modified_ms = excluded.modified_ms,
           updated_at = CURRENT_TIMESTAMP",
        params![
            item.id,
            item.dir_path,
            item.base_name,
            item.media_type,
            item.jpg_path,
            item.raw_path,
            item.video_path,
            item.status,
            item.description,
            item.modified_ms as i64
        ],
    )
    .map_err(|e| format!("写入 media_items 失败: {}", e))?;

    tx.execute("DELETE FROM media_tags WHERE media_id = ?1", params![item.id])
        .map_err(|e| e.to_string())?;

    for tag in &item.tags {
        let clean = tag.trim();
        if clean.is_empty() {
            continue;
        }
        tx.execute(
            "INSERT OR IGNORE INTO tags (name) VALUES (?1)",
            params![clean],
        )
        .map_err(|e| e.to_string())?;
        let tag_id: i64 = tx
            .query_row("SELECT id FROM tags WHERE name = ?1", params![clean], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT OR IGNORE INTO media_tags (media_id, tag_id) VALUES (?1, ?2)",
            params![item.id, tag_id],
        )
        .map_err(|e| e.to_string())?;
    }

    tx.execute(
        "DELETE FROM media_search WHERE media_id = ?1",
        params![item.id],
    )
    .map_err(|e| e.to_string())?;

    let tags_text = item.tags.join(" ");
    tx.execute(
        "INSERT INTO media_search (media_id, base_name, tags_text, description) VALUES (?1, ?2, ?3, ?4)",
        params![item.id, item.base_name, tags_text, item.description],
    )
    .map_err(|e| format!("更新 FTS5 索引失败: {}", e))?;

    Ok(())
}

pub fn save_changes(root_dir: &Path, changes: &[ItemChange]) -> Result<(), String> {
    if changes.is_empty() {
        return Ok(());
    }
    let mut conn = open_db(root_dir)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for item in changes {
        upsert_single_item(&tx, item)?;
    }
    tx.commit().map_err(|e| format!("提交事务失败: {}", e))
}

pub fn sync_scanned_items(root_dir: &Path, items: &[ItemChange]) -> Result<(), String> {
    let mut conn = open_db(root_dir)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for item in items {
        upsert_single_item(&tx, item)?;
    }
    tx.commit().map_err(|e| format!("同步扫描索引失败: {}", e))
}

pub fn search_fts(root_dir: &Path, query: &str) -> Result<Vec<String>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let conn = open_db(root_dir)?;

    // Build prefix query tokens for FTS5 (e.g. "夕阳 人像" -> "\"夕阳\"* \"人像\"*")
    let fts_query = q
        .split_whitespace()
        .map(|tok| format!("\"{}\"*", tok.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" ");

    let mut matched = Vec::new();
    if let Ok(mut stmt) = conn.prepare(
        "SELECT media_id FROM media_search WHERE media_search MATCH ?1 ORDER BY rank",
    ) {
        if let Ok(rows) = stmt.query_map(params![fts_query], |row| row.get::<_, String>(0)) {
            for r in rows.flatten() {
                matched.push(r);
            }
        }
    }

    // Fallback substring match (covers CJK partial queries or special characters)
    if matched.is_empty() {
        let like_pat = format!("%{}%", q);
        let mut stmt = conn
            .prepare(
                "SELECT media_id FROM media_search
                 WHERE base_name LIKE ?1 OR tags_text LIKE ?1 OR description LIKE ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![like_pat], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?;
        for r in rows.flatten() {
            matched.push(r);
        }
    }

    Ok(matched)
}
