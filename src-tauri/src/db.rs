use rusqlite::{params, Connection};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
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
    pub rating: u8,
    pub color_label: String,
    pub tags: Vec<String>,
    pub description: String,
    pub dir_path: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
    pub modified_ms: u64,
    pub exif_checked: bool,
    pub rotation: u16,
    pub flip_h: bool,
    pub flip_v: bool,
    pub from_db: bool,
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
    #[serde(default)]
    pub rating: u8,
    #[serde(default)]
    pub color_label: String,
    pub tags: Vec<String>,
    pub description: String,
    #[serde(default)]
    pub camera: Option<String>,
    #[serde(default)]
    pub lens: Option<String>,
    #[serde(default)]
    pub focal_length: Option<String>,
    #[serde(default)]
    pub date_taken: Option<String>,
    pub modified_ms: u64,
    #[serde(default)]
    pub exif_checked: bool,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
}

fn normalize_rotation_deg(deg: u16) -> u16 {
    match deg % 360 {
        90 | 180 | 270 => deg % 360,
        _ => 0,
    }
}

#[derive(Debug, Clone)]
pub struct ExifCacheUpdate {
    pub id: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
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

    // Non-destructive column migrations for existing .image_select.db files
    let mut existing_cols = HashSet::new();
    if let Ok(mut stmt) = conn.prepare("PRAGMA table_info(media_items)") {
        if let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(1)) {
            for col in rows.flatten() {
                existing_cols.insert(col);
            }
        }
    }
    let extra_cols = [
        ("rating", "INTEGER NOT NULL DEFAULT 0"),
        ("color_label", "TEXT NOT NULL DEFAULT ''"),
        ("camera", "TEXT"),
        ("lens", "TEXT"),
        ("focal_length", "TEXT"),
        ("date_taken", "TEXT"),
        ("exif_checked", "INTEGER NOT NULL DEFAULT 0"),
        ("rotation", "INTEGER NOT NULL DEFAULT 0"),
        ("flip_h", "INTEGER NOT NULL DEFAULT 0"),
        ("flip_v", "INTEGER NOT NULL DEFAULT 0"),
    ];
    for (col_name, col_def) in extra_cols {
        if !existing_cols.contains(col_name) {
            conn.execute(
                &format!("ALTER TABLE media_items ADD COLUMN {} {}", col_name, col_def),
                [],
            )
            .map_err(|e| format!("升级数据库字段 {} 失败: {}", col_name, e))?;
        }
    }

    Ok(conn)
}

pub fn load_saved_map(root_dir: &Path) -> Result<HashMap<String, SavedItemMeta>, String> {
    let conn = open_db(root_dir)?;
    let mut map: HashMap<String, SavedItemMeta> = HashMap::new();

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, status, description, dir_path, jpg_path, raw_path, video_path, modified_ms,
                        rating, color_label, camera, lens, focal_length, date_taken, exif_checked,
                        rotation, flip_h, flip_v
                 FROM media_items",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i64>(8).unwrap_or(0),
                    row.get::<_, String>(9).unwrap_or_default(),
                    row.get::<_, Option<String>>(10).unwrap_or(None),
                    row.get::<_, Option<String>>(11).unwrap_or(None),
                    row.get::<_, Option<String>>(12).unwrap_or(None),
                    row.get::<_, Option<String>>(13).unwrap_or(None),
                    row.get::<_, i64>(14).unwrap_or(0),
                    row.get::<_, i64>(15).unwrap_or(0),
                    row.get::<_, i64>(16).unwrap_or(0),
                    row.get::<_, i64>(17).unwrap_or(0),
                ))
            })
            .map_err(|e| e.to_string())?;

        for row in rows.flatten() {
            let rot = normalize_rotation_deg(row.15.max(0) as u16);
            map.insert(
                row.0,
                SavedItemMeta {
                    status: row.1,
                    rating: row.8.clamp(0, 5) as u8,
                    color_label: row.9,
                    tags: Vec::new(),
                    description: row.2,
                    dir_path: row.3,
                    jpg_path: row.4,
                    raw_path: row.5,
                    video_path: row.6,
                    camera: row.10,
                    lens: row.11,
                    focal_length: row.12,
                    date_taken: row.13,
                    modified_ms: row.7.max(0) as u64,
                    exif_checked: row.14 != 0,
                    rotation: rot,
                    flip_h: row.16 != 0,
                    flip_v: row.17 != 0,
                    from_db: true,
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
                    fn ensure_legacy(
                        m: &mut HashMap<String, SavedItemMeta>,
                        id: String,
                    ) -> &mut SavedItemMeta {
                        m.entry(id).or_insert_with(|| SavedItemMeta {
                            status: "pending".to_string(),
                            rating: 0,
                            color_label: String::new(),
                            tags: Vec::new(),
                            description: String::new(),
                            dir_path: String::new(),
                            jpg_path: None,
                            raw_path: None,
                            video_path: None,
                            camera: None,
                            lens: None,
                            focal_length: None,
                            date_taken: None,
                            modified_ms: 0,
                            exif_checked: false,
                            rotation: 0,
                            flip_h: false,
                            flip_v: false,
                            from_db: false,
                        })
                    }
                    for (id, status) in legacy.statuses {
                        ensure_legacy(&mut map, id).status = status;
                    }
                    for (id, tags) in legacy.tags {
                        ensure_legacy(&mut map, id).tags = tags;
                    }
                    for (id, desc) in legacy.descriptions {
                        ensure_legacy(&mut map, id).description = desc;
                    }
                }
            }
        }
    }

    Ok(map)
}

fn upsert_single_item(tx: &rusqlite::Transaction<'_>, item: &ItemChange) -> Result<(), String> {
    let norm_rot = normalize_rotation_deg(item.rotation) as i64;
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO media_items (
                     id, dir_path, base_name, media_type, jpg_path, raw_path, video_path,
                     status, rating, color_label, description,
                     camera, lens, focal_length, date_taken, modified_ms, exif_checked,
                     rotation, flip_h, flip_v, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, CURRENT_TIMESTAMP)
                 ON CONFLICT(id) DO UPDATE SET
                   dir_path = excluded.dir_path,
                   base_name = excluded.base_name,
                   media_type = excluded.media_type,
                   jpg_path = excluded.jpg_path,
                   raw_path = excluded.raw_path,
                   video_path = excluded.video_path,
                   status = excluded.status,
                   rating = excluded.rating,
                   color_label = excluded.color_label,
                   description = excluded.description,
                   camera = COALESCE(excluded.camera, media_items.camera),
                   lens = COALESCE(excluded.lens, media_items.lens),
                   focal_length = COALESCE(excluded.focal_length, media_items.focal_length),
                   date_taken = COALESCE(excluded.date_taken, media_items.date_taken),
                   modified_ms = excluded.modified_ms,
                   exif_checked = MAX(media_items.exif_checked, excluded.exif_checked),
                   rotation = excluded.rotation,
                   flip_h = excluded.flip_h,
                   flip_v = excluded.flip_v,
                   updated_at = CURRENT_TIMESTAMP",
            )
            .map_err(|e| format!("准备写入语句失败: {}", e))?;
        stmt.execute(params![
            item.id,
            item.dir_path,
            item.base_name,
            item.media_type,
            item.jpg_path,
            item.raw_path,
            item.video_path,
            item.status,
            item.rating.min(5) as i64,
            item.color_label,
            item.description,
            item.camera,
            item.lens,
            item.focal_length,
            item.date_taken,
            item.modified_ms as i64,
            if item.exif_checked { 1i64 } else { 0i64 },
            norm_rot,
            if item.flip_h { 1i64 } else { 0i64 },
            if item.flip_v { 1i64 } else { 0i64 }
        ])
        .map_err(|e| format!("写入 media_items 失败: {}", e))?;
    }

    {
        let mut stmt = tx
            .prepare_cached("DELETE FROM media_tags WHERE media_id = ?1")
            .map_err(|e| e.to_string())?;
        stmt.execute(params![item.id]).map_err(|e| e.to_string())?;
    }

    for tag in &item.tags {
        let clean = tag.trim();
        if clean.is_empty() {
            continue;
        }
        {
            let mut stmt = tx
                .prepare_cached("INSERT OR IGNORE INTO tags (name) VALUES (?1)")
                .map_err(|e| e.to_string())?;
            stmt.execute(params![clean]).map_err(|e| e.to_string())?;
        }
        let tag_id: i64 = {
            let mut stmt = tx
                .prepare_cached("SELECT id FROM tags WHERE name = ?1")
                .map_err(|e| e.to_string())?;
            stmt.query_row(params![clean], |r| r.get(0))
                .map_err(|e| e.to_string())?
        };
        {
            let mut stmt = tx
                .prepare_cached("INSERT OR IGNORE INTO media_tags (media_id, tag_id) VALUES (?1, ?2)")
                .map_err(|e| e.to_string())?;
            stmt.execute(params![item.id, tag_id])
                .map_err(|e| e.to_string())?;
        }
    }

    {
        let mut stmt = tx
            .prepare_cached("DELETE FROM media_search WHERE media_id = ?1")
            .map_err(|e| e.to_string())?;
        stmt.execute(params![item.id]).map_err(|e| e.to_string())?;
    }

    let tags_text = item.tags.join(" ");
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO media_search (media_id, base_name, tags_text, description) VALUES (?1, ?2, ?3, ?4)",
            )
            .map_err(|e| format!("准备 FTS5 语句失败: {}", e))?;
        stmt.execute(params![item.id, item.base_name, tags_text, item.description])
            .map_err(|e| format!("更新 FTS5 索引失败: {}", e))?;
    }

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

pub fn sync_scanned_items(
    root_dir: &Path,
    items: &[ItemChange],
    saved_map: &HashMap<String, SavedItemMeta>,
    recursive: bool,
) -> Result<(), String> {
    let active_ids: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let root_str = root_dir.to_string_lossy();

    let is_same_dir = |dir_a: &str, dir_b: &str| -> bool {
        let a = dir_a.trim_end_matches(['/', '\\']);
        let b = dir_b.trim_end_matches(['/', '\\']);
        if cfg!(target_os = "windows") {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };

    let stale_ids: Vec<&String> = saved_map
        .iter()
        .filter(|(id, meta)| {
            meta.from_db
                && !active_ids.contains(id.as_str())
                && (recursive || is_same_dir(&meta.dir_path, &root_str))
        })
        .map(|(id, _)| id)
        .collect();

    let to_upsert: Vec<&ItemChange> = items
        .iter()
        .filter(|item| {
            let Some(prev) = saved_map.get(&item.id) else {
                return true;
            };
            !prev.from_db
                || prev.status != item.status
                || prev.rating != item.rating
                || prev.color_label != item.color_label
                || prev.description != item.description
                || prev.tags != item.tags
                || prev.dir_path != item.dir_path
                || prev.jpg_path != item.jpg_path
                || prev.raw_path != item.raw_path
                || prev.video_path != item.video_path
                || prev.camera != item.camera
                || prev.lens != item.lens
                || prev.focal_length != item.focal_length
                || prev.date_taken != item.date_taken
                || prev.modified_ms != item.modified_ms
                || prev.exif_checked != item.exif_checked
                || prev.rotation != normalize_rotation_deg(item.rotation)
                || prev.flip_h != item.flip_h
                || prev.flip_v != item.flip_v
        })
        .collect();

    if stale_ids.is_empty() && to_upsert.is_empty() {
        return Ok(());
    }

    let mut conn = open_db(root_dir)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for id in stale_ids {
        tx.execute("DELETE FROM media_items WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![id])
            .map_err(|e| e.to_string())?;
    }
    for item in to_upsert {
        upsert_single_item(&tx, item)?;
    }
    tx.commit().map_err(|e| format!("同步扫描索引失败: {}", e))
}

pub fn delete_items(root_dir: &Path, ids: &[String]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut conn = open_db(root_dir)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for id in ids {
        tx.execute("DELETE FROM media_items WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![id])
            .map_err(|e| e.to_string())?;
    }
    tx.commit().map_err(|e| format!("删除数据库条目失败: {}", e))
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

pub fn update_exif_cache(root_dir: &Path, updates: &[ExifCacheUpdate]) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    let mut conn = open_db(root_dir)?;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    {
        let mut stmt = tx
            .prepare_cached(
                "UPDATE media_items
                 SET camera = COALESCE(?2, camera),
                     lens = COALESCE(?3, lens),
                     focal_length = COALESCE(?4, focal_length),
                     date_taken = COALESCE(?5, date_taken),
                     exif_checked = 1,
                     updated_at = CURRENT_TIMESTAMP
                 WHERE id = ?1",
            )
            .map_err(|e| format!("准备 EXIF 更新语句失败: {}", e))?;
        for u in updates {
            stmt.execute(params![u.id, u.camera, u.lens, u.focal_length, u.date_taken])
                .map_err(|e| format!("更新 EXIF 缓存失败: {}", e))?;
        }
    }
    tx.commit().map_err(|e| format!("提交 EXIF 缓存失败: {}", e))
}

fn clean_root_str(raw: &str) -> &str {
    raw.trim().trim_end_matches(['/', '\\'])
}

pub(crate) fn rewrite_path_prefix(value: &str, old_root: &str, new_root: &str) -> Option<String> {
    let old_clean = clean_root_str(old_root);
    let new_clean = clean_root_str(new_root);
    if old_clean.is_empty() {
        return None;
    }
    let same = if cfg!(target_os = "windows") {
        old_clean.eq_ignore_ascii_case(new_clean)
    } else {
        old_clean == new_clean
    };
    if same {
        return None;
    }

    let mut val_chars = value.char_indices();
    for oc in old_clean.chars() {
        let (_, vc) = val_chars.next()?;
        let matched = if cfg!(target_os = "windows") {
            if oc.is_ascii() && vc.is_ascii() {
                oc.eq_ignore_ascii_case(&vc)
                    || ((oc == '/' || oc == '\\') && (vc == '/' || vc == '\\'))
            } else {
                oc == vc
            }
        } else {
            oc == vc
        };
        if !matched {
            return None;
        }
    }

    let suffix = match val_chars.next() {
        Some((idx, _)) => &value[idx..],
        None => "",
    };
    if suffix.is_empty()
        || suffix.starts_with('\\')
        || suffix.starts_with('/')
        || suffix.starts_with('|')
    {
        Some(format!("{}{}", new_clean, suffix))
    } else {
        None
    }
}

pub fn migrate_root_path(new_root: &Path, old_root_hint: Option<&str>) -> Result<usize, String> {
    if !new_root.join(DB_FILENAME).exists() {
        return Ok(0);
    }
    let new_root_owned = clean_root_str(&new_root.to_string_lossy()).to_string();
    let mut conn = open_db(new_root)?;

    #[derive(Clone)]
    struct RawDbRow {
        id: String,
        dir_path: String,
        base_name: String,
        media_type: String,
        jpg_path: Option<String>,
        raw_path: Option<String>,
        video_path: Option<String>,
        status: String,
        rating: i64,
        color_label: String,
        description: String,
        camera: Option<String>,
        lens: Option<String>,
        focal_length: Option<String>,
        date_taken: Option<String>,
        modified_ms: i64,
        exif_checked: i64,
        rotation: i64,
        flip_h: i64,
        flip_v: i64,
        tags_text: String,
    }

    let mut rows_vec: Vec<RawDbRow> = Vec::new();
    let mut tag_names_map: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut tstmt = conn
            .prepare(
                "SELECT mt.media_id, t.name
                 FROM media_tags mt
                 JOIN tags t ON t.id = mt.tag_id
                 ORDER BY t.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let trows = tstmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
            .map_err(|e| e.to_string())?;
        for (mid, tname) in trows.flatten() {
            tag_names_map.entry(mid).or_default().push(tname);
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, dir_path, base_name, media_type, jpg_path, raw_path, video_path,
                        status, rating, color_label, description,
                        camera, lens, focal_length, date_taken, modified_ms, exif_checked,
                        rotation, flip_h, flip_v
                 FROM media_items",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let id: String = r.get(0)?;
                Ok(RawDbRow {
                    tags_text: String::new(),
                    id,
                    dir_path: r.get(1)?,
                    base_name: r.get(2)?,
                    media_type: r.get(3)?,
                    jpg_path: r.get(4)?,
                    raw_path: r.get(5)?,
                    video_path: r.get(6)?,
                    status: r.get(7)?,
                    rating: r.get(8).unwrap_or(0),
                    color_label: r.get(9).unwrap_or_default(),
                    description: r.get(10).unwrap_or_default(),
                    camera: r.get(11).unwrap_or(None),
                    lens: r.get(12).unwrap_or(None),
                    focal_length: r.get(13).unwrap_or(None),
                    date_taken: r.get(14).unwrap_or(None),
                    modified_ms: r.get(15).unwrap_or(0),
                    exif_checked: r.get(16).unwrap_or(0),
                    rotation: r.get(17).unwrap_or(0),
                    flip_h: r.get(18).unwrap_or(0),
                    flip_v: r.get(19).unwrap_or(0),
                })
            })
            .map_err(|e| e.to_string())?;
        for mut row in rows.flatten() {
            if let Some(tlist) = tag_names_map.get(&row.id) {
                row.tags_text = tlist.join(" ");
            }
            rows_vec.push(row);
        }
    }

    if rows_vec.is_empty() {
        return Ok(0);
    }

    let hint_matches = |hint: &str| -> bool {
        let cleaned = clean_root_str(hint);
        !cleaned.is_empty()
            && rows_vec.iter().any(|r| {
                rewrite_path_prefix(&r.dir_path, cleaned, &new_root_owned).is_some()
                    || rewrite_path_prefix(&r.id, cleaned, &new_root_owned).is_some()
            })
    };

    let detected_old_root: String = if let Some(h) = old_root_hint.filter(|s| hint_matches(s)) {
        clean_root_str(h).to_string()
    } else {
        let already_matches_new = rows_vec.iter().any(|r| {
            let dp = clean_root_str(&r.dir_path);
            (if cfg!(target_os = "windows") {
                dp.eq_ignore_ascii_case(&new_root_owned)
            } else {
                dp == new_root_owned
            }) || rewrite_path_prefix(&r.dir_path, &new_root_owned, "__probe__").is_some()
        });
        if already_matches_new && old_root_hint.is_none() {
            return Ok(0);
        }
        let Some(candidate_row) = rows_vec.iter().min_by_key(|r| r.dir_path.len()) else {
            return Ok(0);
        };
        let candidate = clean_root_str(&candidate_row.dir_path).to_string();
        if candidate.is_empty() {
            return Ok(0);
        }
        let all_match_candidate = rows_vec.iter().all(|r| {
            rewrite_path_prefix(&r.dir_path, &candidate, &new_root_owned).is_some()
                || rewrite_path_prefix(&r.id, &candidate, &new_root_owned).is_some()
        });
        if !all_match_candidate {
            return Ok(0);
        }
        let any_disk_hit = rows_vec.iter().take(64).any(|r| {
            r.jpg_path
                .as_deref()
                .or(r.raw_path.as_deref())
                .or(r.video_path.as_deref())
                .and_then(|p| rewrite_path_prefix(p, &candidate, &new_root_owned))
                .map(|np| Path::new(&np).exists())
                .unwrap_or(false)
        });
        if !any_disk_hit {
            return Ok(0);
        }
        candidate
    };

    let row_has_user_data = |status: &str, rating: i64, color: &str, desc: &str, has_tags: bool| {
        status != "pending" || rating > 0 || !color.is_empty() || !desc.trim().is_empty() || has_tags
    };

    let mut migrated = 0usize;
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    for row in &rows_vec {
        let Some(new_id) = rewrite_path_prefix(&row.id, &detected_old_root, &new_root_owned) else {
            continue;
        };
        if new_id == row.id {
            continue;
        }
        let new_dir = rewrite_path_prefix(&row.dir_path, &detected_old_root, &new_root_owned)
            .unwrap_or_else(|| row.dir_path.clone());
        let new_jpg = row
            .jpg_path
            .as_deref()
            .map(|p| rewrite_path_prefix(p, &detected_old_root, &new_root_owned).unwrap_or_else(|| p.to_string()));
        let new_raw = row
            .raw_path
            .as_deref()
            .map(|p| rewrite_path_prefix(p, &detected_old_root, &new_root_owned).unwrap_or_else(|| p.to_string()));
        let new_video = row
            .video_path
            .as_deref()
            .map(|p| rewrite_path_prefix(p, &detected_old_root, &new_root_owned).unwrap_or_else(|| p.to_string()));

        let existing_target = tx
            .query_row(
                "SELECT status, rating, color_label, description FROM media_items WHERE id = ?1",
                params![new_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1).unwrap_or(0),
                        r.get::<_, String>(2).unwrap_or_default(),
                        r.get::<_, String>(3).unwrap_or_default(),
                    ))
                },
            )
            .ok();

        let should_write_new = match existing_target {
            None => true,
            Some((es, er, ec, ed)) => {
                let target_has_tags: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM media_tags WHERE media_id = ?1",
                        params![new_id],
                        |r| r.get(0),
                    )
                    .unwrap_or(0);
                let target_has_data = row_has_user_data(&es, er, &ec, &ed, target_has_tags > 0);
                let source_has_data = row_has_user_data(
                    &row.status,
                    row.rating,
                    &row.color_label,
                    &row.description,
                    !row.tags_text.is_empty(),
                );
                if !target_has_data && source_has_data {
                    tx.execute("DELETE FROM media_items WHERE id = ?1", params![new_id])
                        .map_err(|e| e.to_string())?;
                    tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![new_id])
                        .map_err(|e| e.to_string())?;
                    true
                } else {
                    false
                }
            }
        };

        if should_write_new {
            tx.execute(
                "INSERT INTO media_items (
                     id, dir_path, base_name, media_type, jpg_path, raw_path, video_path,
                     status, rating, color_label, description,
                     camera, lens, focal_length, date_taken, modified_ms, exif_checked,
                     rotation, flip_h, flip_v, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, CURRENT_TIMESTAMP)",
                params![
                    new_id,
                    new_dir,
                    row.base_name,
                    row.media_type,
                    new_jpg,
                    new_raw,
                    new_video,
                    row.status,
                    row.rating,
                    row.color_label,
                    row.description,
                    row.camera,
                    row.lens,
                    row.focal_length,
                    row.date_taken,
                    row.modified_ms,
                    row.exif_checked,
                    row.rotation,
                    row.flip_h,
                    row.flip_v
                ],
            )
            .map_err(|e| format!("迁移目录条目失败: {}", e))?;

            tx.execute(
                "INSERT OR IGNORE INTO media_tags (media_id, tag_id)
                 SELECT ?1, tag_id FROM media_tags WHERE media_id = ?2",
                params![new_id, row.id],
            )
            .map_err(|e| e.to_string())?;

            tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![new_id])
                .map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO media_search (media_id, base_name, tags_text, description) VALUES (?1, ?2, ?3, ?4)",
                params![new_id, row.base_name, row.tags_text, row.description],
            )
            .map_err(|e| e.to_string())?;
            migrated += 1;
        }

        tx.execute("DELETE FROM media_items WHERE id = ?1", params![row.id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![row.id])
            .map_err(|e| e.to_string())?;
    }

    tx.commit().map_err(|e| format!("提交目录迁移失败: {}", e))?;
    Ok(migrated)
}
