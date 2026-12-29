use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

pub const SYNC_CONFLICT_PREFIX: &str = "__SYNC_CONFLICT__:";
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
    pub source_key: String,
    pub review_edited: bool,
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
    pub source_key: String,
    pub id: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
}

type DbOpenLockMap = HashMap<String, Arc<Mutex<()>>>;
static DB_OPEN_LOCKS: OnceLock<Mutex<DbOpenLockMap>> = OnceLock::new();

fn db_open_lock_for(db_path: &Path) -> Arc<Mutex<()>> {
    let key = norm_path_for_cmp(&db_path.to_string_lossy());
    let locks = DB_OPEN_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = locks.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() > 512 {
        guard.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Arc::clone(guard.entry(key).or_default())
}

fn is_sqlite_busy_err(e: &rusqlite::Error) -> bool {
    if matches!(
        e.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy)
    ) {
        return true;
    }
    let msg = e.to_string().to_ascii_lowercase();
    msg.contains("database is locked")
        || msg.contains("database table is locked")
        || msg.contains("database schema is locked")
}

pub fn open_db(root_dir: &Path) -> Result<Connection, String> {
    let db_path = root_dir.join(DB_FILENAME);
    let db_lock = db_open_lock_for(&db_path);
    let _init_guard = db_lock.lock().unwrap_or_else(|e| e.into_inner());

    let mut conn = Connection::open(&db_path).map_err(|e| format!("打开 SQLite 失败: {}", e))?;
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(|e| format!("设置 SQLite 忙等待超时失败: {}", e))?;

    for attempt in 0u64..20 {
        let mode_res = conn.query_row("PRAGMA journal_mode;", [], |r| r.get::<_, String>(0));
        let pragmas_res = match mode_res {
            Ok(mode) if mode.eq_ignore_ascii_case("wal") => conn.execute_batch(
                "PRAGMA synchronous = NORMAL;
                 PRAGMA foreign_keys = ON;",
            ),
            Ok(_) => conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 PRAGMA synchronous = NORMAL;
                 PRAGMA foreign_keys = ON;",
            ),
            Err(e) => Err(e),
        };
        match pragmas_res {
            Ok(()) => break,
            Err(e) if is_sqlite_busy_err(&e) && attempt < 19 => {
                std::thread::sleep(std::time::Duration::from_millis(25 * (attempt + 1).min(8)));
            }
            Err(e) => return Err(format!("设置数据库参数失败: {}", e)),
        }
    }
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| format!("开启数据库结构事务失败: {}", e))?;

    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS media_items (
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
    {
        let mut stmt = tx
            .prepare("PRAGMA table_info(media_items)")
            .map_err(|e| format!("检查数据库结构失败: {}", e))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| format!("读取数据库字段失败: {}", e))?;
        for col_res in rows {
            existing_cols.insert(col_res.map_err(|e| format!("读取数据库字段失败: {}", e))?);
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
        ("source_key", "TEXT NOT NULL DEFAULT ''"),
        ("review_edited", "INTEGER NOT NULL DEFAULT 0"),
        ("rotation", "INTEGER NOT NULL DEFAULT 0"),
        ("flip_h", "INTEGER NOT NULL DEFAULT 0"),
        ("flip_v", "INTEGER NOT NULL DEFAULT 0"),
    ];
    for (col_name, col_def) in extra_cols {
        if !existing_cols.contains(col_name) {
            if let Err(e) = tx.execute(
                &format!("ALTER TABLE media_items ADD COLUMN {} {}", col_name, col_def),
                [],
            ) {
                let msg = e.to_string();
                if !msg.to_ascii_lowercase().contains("duplicate column name") {
                    return Err(format!("升级数据库字段 {} 失败: {}", col_name, msg));
                }
            }
        }
    }
    tx.commit()
        .map_err(|e| format!("提交数据库初始化事务失败: {}", e))?;

    Ok(conn)
}

fn load_saved_map_in_conn(conn: &Connection) -> Result<HashMap<String, SavedItemMeta>, String> {
    let mut map: HashMap<String, SavedItemMeta> = HashMap::new();

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, status, description, dir_path, jpg_path, raw_path, video_path, modified_ms,
                        rating, color_label, camera, lens, focal_length, date_taken, exif_checked,
                        rotation, flip_h, flip_v, source_key, review_edited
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
                    row.get::<_, i64>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<String>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                    row.get::<_, i64>(14)?,
                    row.get::<_, i64>(15)?,
                    row.get::<_, i64>(16)?,
                    row.get::<_, i64>(17)?,
                    row.get::<_, String>(18)?,
                    row.get::<_, bool>(19)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        for row_res in rows {
            let row = row_res.map_err(|e| format!("读取审片记录行失败: {}", e))?;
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
                    source_key: row.18,
                    review_edited: row.19,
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

        for row_res in rows {
            let row = row_res.map_err(|e| format!("读取标签关联失败: {}", e))?;
            if let Some(entry) = map.get_mut(&row.0) {
                entry.tags.push(row.1);
            }
        }
    }

    Ok(map)
}

pub fn load_saved_map(root_dir: &Path) -> Result<HashMap<String, SavedItemMeta>, String> {
    let conn = open_db(root_dir)?;
    let mut map = load_saved_map_in_conn(&conn)?;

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
                            source_key: String::new(),
                            review_edited: false,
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

// Only scans set the file version. Saving review edits must not roll back
// EXIF fields that finished loading after the edit was queued.
fn upsert_single_item(
    tx: &rusqlite::Transaction<'_>,
    item: &ItemChange,
    source_key: Option<&str>,
) -> Result<(), String> {
    let norm_rot = normalize_rotation_deg(item.rotation) as i64;
    {
        let mut stmt = tx
            .prepare_cached(
                "INSERT INTO media_items (
                     id, dir_path, base_name, media_type, jpg_path, raw_path, video_path,
                     status, rating, color_label, description,
                     camera, lens, focal_length, date_taken, modified_ms, exif_checked,
                     rotation, flip_h, flip_v, source_key, review_edited, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, COALESCE(?21, ''), ?21 IS NULL, CURRENT_TIMESTAMP)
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
                   camera = CASE WHEN ?21 IS NULL THEN media_items.camera ELSE excluded.camera END,
                   lens = CASE WHEN ?21 IS NULL THEN media_items.lens ELSE excluded.lens END,
                   focal_length = CASE WHEN ?21 IS NULL THEN media_items.focal_length ELSE excluded.focal_length END,
                   date_taken = CASE WHEN ?21 IS NULL THEN media_items.date_taken ELSE excluded.date_taken END,
                   modified_ms = excluded.modified_ms,
                   source_key = COALESCE(?21, media_items.source_key),
                   review_edited = CASE WHEN ?21 IS NULL THEN 1 ELSE media_items.review_edited END,
                   exif_checked = CASE WHEN ?21 IS NULL THEN media_items.exif_checked ELSE excluded.exif_checked END,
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
            if item.flip_v { 1i64 } else { 0i64 },
            source_key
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
        upsert_single_item(&tx, item, None)?;
    }
    tx.commit().map_err(|e| format!("提交事务失败: {}", e))
}

pub(crate) fn norm_path_for_cmp(raw: &str) -> String {
    let unified = raw.trim().replace('\\', "/");
    let cleaned = if unified == "/" {
        "/".to_string()
    } else {
        unified.trim_end_matches('/').to_string()
    };
    if cfg!(target_os = "windows") {
        cleaned.to_lowercase()
    } else {
        cleaned
    }
}

pub(crate) fn norm_id_key(id: &str) -> String {
    if let Some((dir, rest)) = id.split_once('|') {
        format!("{}|{}", norm_path_for_cmp(dir), rest.to_lowercase())
    } else {
        norm_path_for_cmp(id)
    }
}

fn is_same_dir(dir_a: &str, dir_b: &str) -> bool {
    norm_path_for_cmp(dir_a) == norm_path_for_cmp(dir_b)
}

fn is_dir_equal_or_inside(child: &str, parent: &str) -> bool {
    let c = norm_path_for_cmp(child);
    let p = norm_path_for_cmp(parent);
    if c.is_empty() || p.is_empty() {
        return false;
    }
    if c == p {
        return true;
    }
    if p == "/" {
        return c.starts_with('/');
    }
    c.strip_prefix(&p).is_some_and(|rest| rest.starts_with('/'))
}

pub fn sync_scanned_items(
    root_dir: &Path,
    items: &[(&str, ItemChange)],
    saved_map: &HashMap<String, SavedItemMeta>,
    recursive: bool,
) -> Result<(), String> {
    let active_keys: HashSet<String> = items.iter().map(|(_, i)| norm_id_key(&i.id)).collect();
    let root_str = root_dir.to_string_lossy();

    let stale_ids: Vec<&String> = saved_map
        .iter()
        .filter(|(id, meta)| {
            meta.from_db
                && !active_keys.contains(&norm_id_key(id))
                && if recursive {
                    is_dir_equal_or_inside(&meta.dir_path, &root_str)
                } else {
                    is_same_dir(&meta.dir_path, &root_str)
                }
        })
        .map(|(id, _)| id)
        .collect();

    let mut saved_by_norm: HashMap<String, (&String, &SavedItemMeta)> =
        HashMap::with_capacity(saved_map.len());
    for (id, meta) in saved_map {
        saved_by_norm.entry(norm_id_key(id)).or_insert((id, meta));
    }

    let mut obsolete_case_ids: Vec<&String> = Vec::new();
    let mut to_upsert = Vec::new();
    for &(source_key, ref item) in items {
        let found = saved_map
            .get(&item.id)
            .map(|m| (&item.id, m))
            .or_else(|| saved_by_norm.get(&norm_id_key(&item.id)).copied());
        let Some((prev_id, prev)) = found else {
            to_upsert.push((source_key, item));
            continue;
        };
        if prev_id != &item.id {
            obsolete_case_ids.push(prev_id);
            to_upsert.push((source_key, item));
            continue;
        }
        let changed = !prev.from_db
            || prev.source_key != source_key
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
            || prev.flip_v != item.flip_v;
        if changed {
            to_upsert.push((source_key, item));
        }
    }

    let has_writes =
        !stale_ids.is_empty() || !obsolete_case_ids.is_empty() || !to_upsert.is_empty();

    let snapshots_match = |cur: &SavedItemMeta, prev: &SavedItemMeta| -> bool {
        cur.status == prev.status
            && cur.rating == prev.rating
            && cur.color_label == prev.color_label
            && cur.description == prev.description
            && cur.tags == prev.tags
            && cur.dir_path == prev.dir_path
            && cur.jpg_path == prev.jpg_path
            && cur.raw_path == prev.raw_path
            && cur.video_path == prev.video_path
            && cur.modified_ms == prev.modified_ms
            && cur.rotation == prev.rotation
            && cur.flip_h == prev.flip_h
            && cur.flip_v == prev.flip_v
            && cur.source_key == prev.source_key
            && cur.review_edited == prev.review_edited
    };
    let in_scope = |dir_path: &str| -> bool {
        if recursive {
            is_dir_equal_or_inside(dir_path, &root_str)
        } else {
            is_same_dir(dir_path, &root_str)
        }
    };

    let mut conn = open_db(root_dir)?;
    let behavior = if has_writes {
        rusqlite::TransactionBehavior::Immediate
    } else {
        rusqlite::TransactionBehavior::Deferred
    };
    let tx = conn
        .transaction_with_behavior(behavior)
        .map_err(|e| e.to_string())?;

    // Verify ALL in-scope rows AND ALL returned items (even when file metadata did not change
    // and has_writes is false) so a concurrent rating/tag update or new insert can never be
    // hidden behind a stale scan snapshot or deleted during a retry.
    let current_map = load_saved_map_in_conn(&tx)?;
    for (id, prev) in saved_map {
        if !prev.from_db || !in_scope(&prev.dir_path) {
            continue;
        }
        match current_map.get(id) {
            Some(c) if snapshots_match(c, prev) => {}
            _ => {
                return Err(format!(
                    "{SYNC_CONFLICT_PREFIX} 审片记录在扫描期间发生变化，已中止返回或覆盖旧状态: {id}"
                ));
            }
        }
    }
    for (id, cur) in &current_map {
        if !in_scope(&cur.dir_path) {
            continue;
        }
        match saved_map.get(id) {
            Some(prev) if prev.from_db => {}
            _ => {
                return Err(format!(
                    "{SYNC_CONFLICT_PREFIX} 扫描期间出现了新的审片记录，需要重新扫描: {id}"
                ));
            }
        }
    }
    for (_, item) in items {
        let found = saved_map
            .get(&item.id)
            .map(|m| (&item.id, m))
            .or_else(|| saved_by_norm.get(&norm_id_key(&item.id)).copied());
        let cur = current_map.get(&item.id);
        match found {
            Some((prev_id, prev)) if prev_id == &item.id && prev.from_db => match cur {
                Some(c) if snapshots_match(c, prev) => {}
                _ => {
                    return Err(format!(
                        "{SYNC_CONFLICT_PREFIX} 审片记录在扫描期间已更新，需要重新扫描: {}",
                        item.id
                    ));
                }
            },
            _ => {
                if cur.is_some() {
                    return Err(format!(
                        "{SYNC_CONFLICT_PREFIX} 扫描期间出现了新写入的审片记录，需要重新扫描: {}",
                        item.id
                    ));
                }
            }
        }
    }

    if !has_writes {
        return Ok(());
    }

    for id in stale_ids.into_iter().chain(obsolete_case_ids) {
        tx.execute("DELETE FROM media_items WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM media_search WHERE media_id = ?1", params![id])
            .map_err(|e| e.to_string())?;
    }
    for (source_key, item) in to_upsert {
        upsert_single_item(&tx, item, Some(source_key))?;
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

pub(crate) fn matches_media_query(
    base_name: &str,
    tags_text: &str,
    description: &str,
    camera: Option<&str>,
    lens: Option<&str>,
    date_taken: Option<&str>,
    query_trimmed: &str,
) -> bool {
    let q_low = query_trimmed.trim().to_lowercase();
    if q_low.is_empty() {
        return true;
    }
    let base_low = base_name.to_lowercase();
    let tags_low = tags_text.to_lowercase();
    let desc_low = description.to_lowercase();
    let full_hay = format!("{} {} {}", base_low, tags_low, desc_low);
    if full_hay.contains(&q_low) {
        return true;
    }
    let cam_low = camera.unwrap_or("").to_lowercase();
    let lens_low = lens.unwrap_or("").to_lowercase();
    let date_low = date_taken.unwrap_or("").to_lowercase();
    q_low.split_whitespace().all(|tok| {
        base_low.contains(tok)
            || tags_low.contains(tok)
            || desc_low.contains(tok)
            || cam_low.contains(tok)
            || lens_low.contains(tok)
            || date_low.contains(tok)
    })
}

pub fn search_fts(root_dir: &Path, query: &str) -> Result<Vec<String>, String> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let conn = open_db(root_dir)?;

    // Build prefix query tokens for FTS5 purely for relevance ranking order.
    // Final inclusion is strictly calibrated via matches_media_query so FTS tokenization
    // quirks (e.g. IMG_1 matching IMG-1 or unbalanced quotes) never diverge from memory search.
    let fts_tokens: Vec<String> = q
        .split_whitespace()
        .map(|tok| tok.replace('"', ""))
        .filter(|tok| !tok.is_empty())
        .map(|tok| format!("\"{}\"*", tok))
        .collect();
    let fts_query = fts_tokens.join(" ");

    let mut fts_rank: HashMap<String, usize> = HashMap::new();
    if !fts_query.is_empty() {
        if let Ok(mut stmt) = conn.prepare(
            "SELECT media_id FROM media_search WHERE media_search MATCH ?1 ORDER BY rank",
        ) {
            if let Ok(rows) = stmt.query_map(params![fts_query], |row| row.get::<_, String>(0)) {
                for (rank_idx, r_res) in rows.enumerate() {
                    let id = r_res.map_err(|e| format!("读取 FTS 搜索结果失败: {}", e))?;
                    fts_rank.entry(id).or_insert(rank_idx);
                }
            }
        }
    }

    // Strictly linear O(N) scan: avoid joining media_items onto FTS5 UNINDEXED media_id
    // (which degrades to O(N^2) full virtual-table scans per media_items row).
    let mut search_rows: HashMap<String, (String, String)> = HashMap::new();
    {
        let mut stmt = conn
            .prepare("SELECT media_id, tags_text, description FROM media_search")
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
        for r_res in rows {
            let (id, tags_text, description) =
                r_res.map_err(|e| format!("读取搜索索引行失败: {}", e))?;
            search_rows.insert(id, (tags_text, description));
        }
    }

    let mut matched: Vec<(Option<usize>, String)> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT id, base_name, camera, lens, date_taken FROM media_items")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for r_res in rows {
            let (id, base_name, camera, lens, date_taken) =
                r_res.map_err(|e| format!("读取媒体搜索字段失败: {}", e))?;
            let (tags_text, description) = search_rows
                .get(&id)
                .map(|(t, d)| (t.as_str(), d.as_str()))
                .unwrap_or(("", ""));
            if matches_media_query(
                &base_name,
                tags_text,
                description,
                camera.as_deref(),
                lens.as_deref(),
                date_taken.as_deref(),
                q,
            ) {
                matched.push((fts_rank.get(&id).copied(), id));
            }
        }
    }

    matched.sort_by(|a, b| match (a.0, b.0) {
        (Some(ra), Some(rb)) => ra.cmp(&rb).then_with(|| a.1.cmp(&b.1)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.1.cmp(&b.1),
    });

    Ok(matched.into_iter().map(|(_, id)| id).collect())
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
                 WHERE id = ?1 AND source_key = ?6 AND source_key <> ''",
            )
            .map_err(|e| format!("准备 EXIF 更新语句失败: {}", e))?;
        for u in updates {
            stmt.execute(params![u.id, u.camera, u.lens, u.focal_length, u.date_taken, u.source_key])
                .map_err(|e| format!("更新 EXIF 缓存失败: {}", e))?;
        }
    }
    tx.commit().map_err(|e| format!("提交 EXIF 缓存失败: {}", e))
}

fn is_win_drive_root_str(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/')
}

fn is_fs_root_clean(clean: &str) -> bool {
    clean == "/" || is_win_drive_root_str(clean)
}

fn clean_root_str(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.chars().all(|c| c == '/') {
        return "/".to_string();
    }
    let b = trimmed.as_bytes();
    if b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b[2..].iter().all(|&c| c == b'\\' || c == b'/')
        && (b.len() >= 3 || cfg!(target_os = "windows"))
    {
        let drive = trimmed.chars().next().unwrap_or('C');
        return format!("{}:\\", drive);
    }
    trimmed.trim_end_matches(['/', '\\']).to_string()
}

pub(crate) fn rewrite_path_prefix(value: &str, old_root: &str, new_root: &str) -> Option<String> {
    let old_clean = clean_root_str(old_root);
    let new_clean = clean_root_str(new_root);
    if old_clean.is_empty() || new_clean.is_empty() {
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

    let old_is_root = is_fs_root_clean(&old_clean);
    let new_is_root = is_fs_root_clean(&new_clean);

    let rewritten = if suffix.is_empty() || suffix.starts_with('|') {
        format!("{}{}", new_clean, suffix)
    } else if old_is_root || suffix.starts_with('\\') || suffix.starts_with('/') {
        let rel = suffix.trim_start_matches(['/', '\\']);
        if rel.is_empty() {
            new_clean
        } else if new_is_root {
            format!("{}{}", new_clean, rel)
        } else {
            let sep = if !new_clean.starts_with('/')
                && (new_clean.contains('\\') || cfg!(target_os = "windows"))
            {
                '\\'
            } else {
                '/'
            };
            format!("{}{}{}", new_clean, sep, rel)
        }
    } else {
        return None;
    };

    if rewritten == value {
        None
    } else {
        Some(rewritten)
    }
}

pub fn migrate_root_path(new_root: &Path, old_root_hint: Option<&str>) -> Result<usize, String> {
    if !new_root.join(DB_FILENAME).exists() {
        return Ok(0);
    }
    let new_root_owned = {
        let root_lossy = new_root.to_string_lossy();
        let cleaned = clean_root_str(&root_lossy);
        if cfg!(target_os = "windows") {
            cleaned.replace('/', "\\")
        } else {
            cleaned.to_string()
        }
    };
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
        review_edited: bool,
        source_key: String,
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
        for tr_res in trows {
            let (mid, tname) = tr_res.map_err(|e| format!("迁移读取标签失败: {}", e))?;
            tag_names_map.entry(mid).or_default().push(tname);
        }
    }

    {
        let mut stmt = conn
            .prepare(
                "SELECT id, dir_path, base_name, media_type, jpg_path, raw_path, video_path,
                        status, rating, color_label, description,
                        camera, lens, focal_length, date_taken, modified_ms, exif_checked,
                        rotation, flip_h, flip_v, review_edited, source_key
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
                    rating: r.get(8)?,
                    color_label: r.get(9)?,
                    description: r.get(10)?,
                    camera: r.get(11)?,
                    lens: r.get(12)?,
                    focal_length: r.get(13)?,
                    date_taken: r.get(14)?,
                    modified_ms: r.get(15)?,
                    exif_checked: r.get(16)?,
                    rotation: r.get(17)?,
                    flip_h: r.get(18)?,
                    flip_v: r.get(19)?,
                    review_edited: r.get(20)?,
                    source_key: r.get(21)?,
                })
            })
            .map_err(|e| e.to_string())?;
        for row_res in rows {
            let mut row = row_res.map_err(|e| format!("迁移读取审片行失败: {}", e))?;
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
                rewrite_path_prefix(&r.dir_path, &cleaned, &new_root_owned).is_some()
                    || rewrite_path_prefix(&r.id, &cleaned, &new_root_owned).is_some()
            })
    };

    let prefix_exact = |val: &str, root: &str| -> bool {
        if is_fs_root_clean(root) {
            val.starts_with(root)
        } else {
            val.strip_prefix(root).is_some_and(|rest| {
                rest.is_empty()
                    || rest.starts_with('\\')
                    || rest.starts_with('/')
                    || rest.starts_with('|')
            })
        }
    };

    let all_exact = rows_vec.iter().all(|r| {
        prefix_exact(&r.dir_path, &new_root_owned)
            && prefix_exact(&r.id, &new_root_owned)
            && (!cfg!(target_os = "windows")
                || (!r.dir_path.contains('/') && !r.id.contains('/')))
    });
    if all_exact && old_root_hint.is_none() {
        return Ok(0);
    }

    let has_win_norm_rows = cfg!(target_os = "windows")
        && rows_vec.iter().any(|r| {
            is_dir_equal_or_inside(&r.dir_path, &new_root_owned)
                && (!prefix_exact(&r.dir_path, &new_root_owned)
                    || !prefix_exact(&r.id, &new_root_owned)
                    || r.dir_path.contains('/')
                    || r.id.contains('/')
                    || r.jpg_path.as_deref().is_some_and(|p| p.contains('/'))
                    || r.raw_path.as_deref().is_some_and(|p| p.contains('/'))
                    || r.video_path.as_deref().is_some_and(|p| p.contains('/')))
        });

    let detected_old_root: Option<String> = if let Some(h) = old_root_hint.filter(|s| hint_matches(s)) {
        Some(clean_root_str(h))
    } else {
        let unmigrated_rows: Vec<&RawDbRow> = rows_vec
            .iter()
            .filter(|r| !is_dir_equal_or_inside(&r.dir_path, &new_root_owned))
            .collect();

        if unmigrated_rows.is_empty() {
            None
        } else {
            // Group unmigrated rows by normalized dir_path so candidate scoring runs cleanly without a 512-row cap
            let mut dir_group_map: HashMap<String, (String, Vec<&RawDbRow>)> = HashMap::new();
            for r in &unmigrated_rows {
                let cleaned_dir = clean_root_str(&r.dir_path);
                let norm_dir = if cfg!(target_os = "windows") {
                    cleaned_dir.replace('/', "\\")
                } else {
                    cleaned_dir
                };
                if norm_dir.is_empty() {
                    continue;
                }
                let cmp_key = norm_path_for_cmp(&norm_dir);
                dir_group_map
                    .entry(cmp_key)
                    .or_insert_with(|| (norm_dir, Vec::new()))
                    .1
                    .push(*r);
            }

            let mut candidate_seen: HashSet<String> = HashSet::new();
            let mut candidates: Vec<String> = Vec::new();
            let new_root_cmp = norm_path_for_cmp(&new_root_owned);

            for (dir_str, _) in dir_group_map.values() {
                for cand in Path::new(dir_str).ancestors().take(16) {
                    let cand_clean = clean_root_str(&cand.to_string_lossy());
                    if cand_clean.is_empty() {
                        continue;
                    }
                    let cand_cmp = norm_path_for_cmp(&cand_clean);
                    if cand_cmp == new_root_cmp {
                        continue;
                    }
                    if candidate_seen.insert(cand_cmp) {
                        candidates.push(cand_clean);
                    }
                }
            }

            let dir_groups: Vec<(String, Vec<&RawDbRow>)> = dir_group_map.into_values().collect();
            let mut dir_cache: HashMap<String, Option<HashSet<String>>> = HashMap::new();
            let ensure_dir_cached = |cache: &mut HashMap<String, Option<HashSet<String>>>,
                                     dir: &Path|
             -> bool {
                let dir_key = norm_path_for_cmp(&dir.to_string_lossy());
                cache
                    .entry(dir_key)
                    .or_insert_with(|| {
                        let rd = fs::read_dir(dir).ok()?;
                        let mut set = HashSet::new();
                        for ent in rd.flatten() {
                            if let Some(name) = ent.file_name().to_str() {
                                set.insert(if cfg!(target_os = "windows") {
                                    name.to_lowercase()
                                } else {
                                    name.to_string()
                                });
                            }
                        }
                        Some(set)
                    })
                    .is_some()
            };
            let check_rewritten_exists =
                |cache: &mut HashMap<String, Option<HashSet<String>>>, np: &str| -> bool {
                    let norm_np = if cfg!(target_os = "windows") {
                        np.replace('/', "\\")
                    } else {
                        np.to_string()
                    };
                    let p = Path::new(&norm_np);
                    let Some(parent) = p.parent() else {
                        return p.exists();
                    };
                    let Some(fname) = p.file_name().and_then(|n| n.to_str()) else {
                        return p.exists();
                    };
                    if !ensure_dir_cached(cache, parent) {
                        return false;
                    }
                    let parent_key = norm_path_for_cmp(&parent.to_string_lossy());
                    match cache.get(&parent_key).and_then(|o| o.as_ref()) {
                        None => false,
                        Some(set) => {
                            let key = if cfg!(target_os = "windows") {
                                fname.to_lowercase()
                            } else {
                                fname.to_string()
                            };
                            if set.contains(&key) {
                                true
                            } else if cfg!(target_os = "macos") {
                                // Case-insensitive APFS fallback if DB filename casing differs from disk
                                p.exists()
                            } else {
                                false
                            }
                        }
                    }
                };

            let mut best_cand: Option<((usize, usize, usize), String)> = None;
            for cand_str in candidates {
                let mut matched_rows = 0usize;
                let mut disk_hits = 0usize;

                for (dir_str, group_rows) in &dir_groups {
                    let Some(rewritten_dir) =
                        rewrite_path_prefix(dir_str, &cand_str, &new_root_owned)
                    else {
                        // Also check row.id directly in case dir_path was malformed
                        for r in group_rows {
                            if rewrite_path_prefix(&r.id, &cand_str, &new_root_owned).is_some() {
                                matched_rows += 1;
                                let hit = [&r.jpg_path, &r.raw_path, &r.video_path]
                                    .into_iter()
                                    .flatten()
                                    .any(|p| {
                                        rewrite_path_prefix(p, &cand_str, &new_root_owned)
                                            .is_some_and(|np| {
                                                check_rewritten_exists(&mut dir_cache, &np)
                                            })
                                    });
                                if hit {
                                    disk_hits += 1;
                                }
                            }
                        }
                        continue;
                    };

                    matched_rows += group_rows.len();
                    let norm_rewritten_dir = if cfg!(target_os = "windows") {
                        rewritten_dir.replace('/', "\\")
                    } else {
                        rewritten_dir
                    };
                    if !ensure_dir_cached(&mut dir_cache, Path::new(&norm_rewritten_dir)) {
                        continue;
                    }

                    for r in group_rows {
                        let hit = [&r.jpg_path, &r.raw_path, &r.video_path]
                            .into_iter()
                            .flatten()
                            .any(|p| {
                                rewrite_path_prefix(p, &cand_str, &new_root_owned)
                                    .is_some_and(|np| check_rewritten_exists(&mut dir_cache, &np))
                            });
                        if hit {
                            disk_hits += 1;
                        }
                    }
                }

                if disk_hits > 0 {
                    let score = (disk_hits, matched_rows, cand_str.len());
                    let is_better = match &best_cand {
                        None => true,
                        Some((best_score, best_str)) => {
                            score > *best_score || (score == *best_score && cand_str < *best_str)
                        }
                    };
                    if is_better {
                        best_cand = Some((score, cand_str));
                    }
                }
            }

            best_cand.map(|(_, cand)| cand)
        }
    };

    if detected_old_root.is_none() && !has_win_norm_rows {
        return Ok(0);
    }

    let row_has_user_data = |status: &str, rating: i64, color: &str, desc: &str, has_tags: bool| {
        status != "pending" || rating > 0 || !color.is_empty() || !desc.trim().is_empty() || has_tags
    };

    let normalize_migrated_str = |s: String| -> String {
        if cfg!(target_os = "windows") {
            s.replace('/', "\\")
        } else {
            s
        }
    };

    let mut migrated = 0usize;
    let tx = conn
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    for row in &rows_vec {
        let active_old_root = match detected_old_root.as_deref() {
            Some(old_r)
                if rewrite_path_prefix(&row.id, old_r, &new_root_owned).is_some()
                    || rewrite_path_prefix(&row.dir_path, old_r, &new_root_owned).is_some() =>
            {
                old_r
            }
            _ if cfg!(target_os = "windows")
                && is_dir_equal_or_inside(&row.dir_path, &new_root_owned) =>
            {
                &new_root_owned
            }
            _ => continue,
        };
        let id_matched = rewrite_path_prefix(&row.id, active_old_root, &new_root_owned);
        let suffix_has_slash = cfg!(target_os = "windows")
            && is_dir_equal_or_inside(&row.dir_path, &new_root_owned)
            && (row.id.contains('/')
                || row.dir_path.contains('/')
                || row.jpg_path.as_deref().is_some_and(|p| p.contains('/'))
                || row.raw_path.as_deref().is_some_and(|p| p.contains('/'))
                || row.video_path.as_deref().is_some_and(|p| p.contains('/')));
        if id_matched.is_none() && !suffix_has_slash {
            continue;
        }
        let new_id = normalize_migrated_str(id_matched.unwrap_or_else(|| row.id.clone()));
        let new_dir = normalize_migrated_str(
            rewrite_path_prefix(&row.dir_path, active_old_root, &new_root_owned)
                .unwrap_or_else(|| row.dir_path.clone()),
        );
        let new_jpg = row.jpg_path.as_deref().map(|p| {
            normalize_migrated_str(
                rewrite_path_prefix(p, active_old_root, &new_root_owned)
                    .unwrap_or_else(|| p.to_string()),
            )
        });
        let new_raw = row.raw_path.as_deref().map(|p| {
            normalize_migrated_str(
                rewrite_path_prefix(p, active_old_root, &new_root_owned)
                    .unwrap_or_else(|| p.to_string()),
            )
        });
        let new_video = row.video_path.as_deref().map(|p| {
            normalize_migrated_str(
                rewrite_path_prefix(p, active_old_root, &new_root_owned)
                    .unwrap_or_else(|| p.to_string()),
            )
        });

        if new_id == row.id {
            if new_dir != row.dir_path
                || new_jpg != row.jpg_path
                || new_raw != row.raw_path
                || new_video != row.video_path
            {
                tx.execute(
                    "UPDATE media_items
                     SET dir_path = ?2, jpg_path = ?3, raw_path = ?4, video_path = ?5, updated_at = CURRENT_TIMESTAMP
                     WHERE id = ?1",
                    params![row.id, new_dir, new_jpg, new_raw, new_video],
                )
                .map_err(|e| format!("更新目录字段失败: {}", e))?;
                migrated += 1;
            }
            continue;
        }

        let existing_target = tx
            .query_row(
                "SELECT status, rating, color_label, description FROM media_items WHERE id = ?1",
                params![new_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("检查迁移目标记录失败 ({}): {}", new_id, e))?;

        let should_write_new = match existing_target {
            None => true,
            Some((es, er, ec, ed)) => {
                let target_has_tags: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM media_tags WHERE media_id = ?1",
                        params![new_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| format!("检查迁移目标标签失败 ({}): {}", new_id, e))?;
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
                     rotation, flip_h, flip_v, review_edited, source_key, updated_at
                 )
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, CURRENT_TIMESTAMP)",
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
                    row.flip_v,
                    row.review_edited,
                    row.source_key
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(id: &str, dir_path: &str, base_name: &str, desc: &str, tags: Vec<&str>) -> ItemChange {
        ItemChange {
            id: id.to_string(),
            dir_path: dir_path.to_string(),
            base_name: base_name.to_string(),
            media_type: "image".to_string(),
            jpg_path: Some(format!("{}{}{}.JPG", dir_path, std::path::MAIN_SEPARATOR, base_name)),
            raw_path: None,
            video_path: None,
            status: "keep".to_string(),
            rating: 4,
            color_label: "green".to_string(),
            tags: tags.into_iter().map(|s| s.to_string()).collect(),
            description: desc.to_string(),
            camera: None,
            lens: None,
            focal_length: None,
            date_taken: None,
            modified_ms: 1000,
            exif_checked: true,
            rotation: 0,
            flip_h: false,
            flip_v: false,
        }
    }

    #[test]
    fn test_fts5_quotes_and_like_wildcard_escape() {
        let dir = std::env::temp_dir().join(format!("image_select_db_fts_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ds = dir.to_string_lossy().to_string();

        save_changes(
            &dir,
            &[
                mk_item(&format!("{}|a", ds), &ds, "A_1", "100% sunset beach", vec!["sunset"]),
                mk_item(&format!("{}|b", ds), &ds, "B2", "plain sunset portrait", vec!["quote\"tag"]),
                mk_item(&format!("{}|c", ds), &ds, "C\\3", "other photo", vec![]),
            ],
        )
        .unwrap();

        // Quote-only or broken quote tokens must not fail FTS5 or crash, and must match literal tokens.
        let quote_hits = search_fts(&dir, "\"").unwrap();
        assert_eq!(quote_hits, vec![format!("{}|b", ds)]);

        let broken_quote_hits = search_fts(&dir, "sunset \" beach").unwrap();
        assert!(broken_quote_hits.is_empty(), "literal quote token absent in a: {broken_quote_hits:?}");

        let multi_hits = search_fts(&dir, "sunset beach").unwrap();
        assert_eq!(multi_hits, vec![format!("{}|a", ds)]);

        // LIKE fallback must escape %, _, and \ instead of matching everything
        let underscore_hits = search_fts(&dir, "_").unwrap();
        assert_eq!(underscore_hits, vec![format!("{}|a", ds)]);

        let pct_hits = search_fts(&dir, "100%").unwrap();
        assert_eq!(pct_hits, vec![format!("{}|a", ds)]);

        let slash_hits = search_fts(&dir, "\\").unwrap();
        assert_eq!(slash_hits, vec![format!("{}|c", ds)]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_sync_scanned_items_guards_out_of_root_rows() {
        let dir = std::env::temp_dir().join(format!("image_select_db_guard_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ds = dir.to_string_lossy().to_string();
        let outside = std::env::temp_dir().join("image_select_outside_dir_xyz");
        let os_str = outside.to_string_lossy().to_string();

        let in_item = mk_item(&format!("{}|in1", ds), &ds, "IN1", "inside", vec![]);
        let out_item = mk_item(&format!("{}|out1", os_str), &os_str, "OUT1", "outside", vec![]);
        save_changes(&dir, &[in_item.clone(), out_item.clone()]).unwrap();

        let saved = load_saved_map(&dir).unwrap();
        // Rescan root with empty active items recursively: in_item is pruned, out_item MUST remain!
        sync_scanned_items(&dir, &[], &saved, true).unwrap();
        let after = load_saved_map(&dir).unwrap();
        assert!(!after.contains_key(&in_item.id));
        assert!(after.contains_key(&out_item.id));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_open_db_concurrent_migration_and_busy_timeout() {
        let dir = std::env::temp_dir().join(format!("image_select_db_conc_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        {
            let conn = Connection::open(dir.join(DB_FILENAME)).unwrap();
            conn.execute_batch(
                "CREATE TABLE media_items (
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
                );",
            )
            .unwrap();
        }

        let handles: Vec<_> = (0..6)
            .map(|_| {
                let d = dir.clone();
                std::thread::spawn(move || -> Result<(), String> {
                    let conn = open_db(&d)?;
                    let mode: String = conn
                        .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
                        .map_err(|e| e.to_string())?;
                    if !mode.eq_ignore_ascii_case("wal") {
                        return Err(format!("expected WAL journal mode, got {}", mode));
                    }
                    Ok(())
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap().unwrap();
        }
        let check = open_db(&dir).unwrap();
        check
            .prepare("SELECT rating, color_label, rotation, flip_h, flip_v FROM media_items LIMIT 0")
            .unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_clean_root_and_rewrite_path_prefix_preserves_drive_and_unix_roots() {
        assert_eq!(clean_root_str("/"), "/");
        assert_eq!(clean_root_str("D:\\"), "D:\\");
        assert_eq!(clean_root_str("D:/"), "D:\\");
        assert_eq!(clean_root_str("D:\\\\"), "D:\\");
        assert_eq!(clean_root_str("D:\\Photos\\"), "D:\\Photos");

        // Windows drive root <-> subfolder
        assert_eq!(
            rewrite_path_prefix("D:\\", "D:\\", "E:\\Photos"),
            Some("E:\\Photos".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\|img", "D:\\", "E:\\Photos"),
            Some("E:\\Photos|img".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Sub\\A.JPG", "D:\\", "E:\\Photos"),
            Some("E:\\Photos\\Sub\\A.JPG".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Sub|img", "D:\\", "E:\\Photos"),
            Some("E:\\Photos\\Sub|img".to_string())
        );

        assert_eq!(
            rewrite_path_prefix("D:\\Photos", "D:\\Photos", "E:\\"),
            Some("E:\\".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Photos|img", "D:\\Photos", "E:\\"),
            Some("E:\\|img".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Photos\\Sub\\A.JPG", "D:\\Photos", "E:\\"),
            Some("E:\\Sub\\A.JPG".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Photos\\Sub|img", "D:\\Photos", "E:\\"),
            Some("E:\\Sub|img".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("D:\\Photos2\\A.JPG", "D:\\Photos", "E:\\"),
            None
        );

        // Unix "/" <-> "/Photos"
        assert_eq!(
            rewrite_path_prefix("/|img", "/", "/Photos"),
            Some("/Photos|img".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("/Sub/A.JPG", "/", "/Photos"),
            Some("/Photos/Sub/A.JPG".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("/Photos|img", "/Photos", "/"),
            Some("/|img".to_string())
        );
        assert_eq!(
            rewrite_path_prefix("/Photos/Sub/A.JPG", "/Photos", "/"),
            Some("/Sub/A.JPG".to_string())
        );
    }

    #[test]
    fn test_migrate_root_path_mixed_out_of_root_already_migrated_and_over_512_rows() {
        let base = std::env::temp_dir().join(format!(
            "image_select_db_migrate_mixed_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let new_root = base.join("NewShoot");
        let new_sub = new_root.join("Sub");
        fs::create_dir_all(&new_sub).unwrap();

        let old_root = base.join("OldShoot");
        let old_sub = old_root.join("Sub");
        let old_str = old_root.to_string_lossy().to_string();
        let old_sub_str = old_sub.to_string_lossy().to_string();
        let new_str = new_root.to_string_lossy().to_string();
        let outside_str = base.join("OutsideRoot").to_string_lossy().to_string();

        // Create actual target files only for rows 550..560 (past any 512-row cap!)
        for idx in 550..560usize {
            fs::write(new_sub.join(format!("HIT_{:04}.JPG", idx)), b"jpg").unwrap();
        }
        fs::write(new_root.join("ALREADY.JPG"), b"jpg").unwrap();

        // Put out-of-root row and already-migrated row first
        let mut changes = vec![
            mk_item(
                &format!("{}|out1", outside_str),
                &outside_str,
                "OUT1",
                "outside-keep",
                vec!["out"],
            ),
            mk_item(
                &format!("{}|already", new_str),
                &new_str,
                "ALREADY",
                "already-in-new",
                vec!["new"],
            ),
        ];
        // 550 missing/stale rows under old_root before the disk hits
        for idx in 0..550usize {
            let bname = format!("MISS_{:04}", idx);
            changes.push(mk_item(
                &format!("{}|miss_{:04}", old_str, idx),
                &old_str,
                &bname,
                "stale",
                vec![],
            ));
        }
        // 10 rows in Sub whose files exist under new_root/Sub
        for idx in 550..560usize {
            let bname = format!("HIT_{:04}", idx);
            changes.push(mk_item(
                &format!("{}|hit_{:04}", old_sub_str, idx),
                &old_sub_str,
                &bname,
                "moved-hit",
                vec!["hit"],
            ));
        }

        save_changes(&new_root, &changes).unwrap();
        let migrated = migrate_root_path(&new_root, None).unwrap();
        assert_eq!(migrated, 560);

        let after = load_saved_map(&new_root).unwrap();
        assert!(after.contains_key(&format!("{}|out1", outside_str)));
        assert!(after.contains_key(&format!("{}|already", new_str)));
        let migrated_hit = after
            .get(&format!("{}|hit_0555", new_sub.to_string_lossy()))
            .expect("hit_0555 must migrate past 512 stale rows");
        assert_eq!(migrated_hit.description, "moved-hit");
        assert_eq!(migrated_hit.tags, vec!["hit".to_string()]);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b5_corrupt_column_types_abort_load_and_migrate_without_overwriting() {
        let base = std::env::temp_dir().join(format!("image_select_db_b5_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let old_root = base.join("old_shoot");
        let new_root = base.join("new_shoot");
        fs::create_dir_all(&new_root).unwrap();
        fs::write(new_root.join("SHOT1.JPG"), b"jpg").unwrap();
        let old_str = old_root.to_string_lossy().to_string();
        let old_id = format!("{}|shot1", old_str);
        let item = ItemChange {
            id: old_id.clone(),
            dir_path: old_str.clone(),
            base_name: "SHOT1.JPG".into(),
            media_type: "image".into(),
            jpg_path: Some(old_root.join("SHOT1.JPG").to_string_lossy().into()),
            raw_path: None,
            video_path: None,
            status: "keep".into(),
            rating: 5,
            color_label: "red".into(),
            tags: vec!["海边".into()],
            description: "keep me".into(),
            camera: None, lens: None, focal_length: None, date_taken: None,
            modified_ms: 100, exif_checked: false, rotation: 0, flip_h: false, flip_v: false,
        };
        save_changes(&new_root, &[item]).unwrap();
        let conn = Connection::open(new_root.join(DB_FILENAME)).unwrap();
        conn.execute(
            "UPDATE media_items SET source_key = 'sk_orig_123' WHERE id = ?1",
            params![old_id],
        )
        .unwrap();
        drop(conn);

        let assert_row_and_fts_intact = |id: &str| {
            let c = Connection::open(new_root.join(DB_FILENAME)).unwrap();
            let count: i64 = c.query_row("SELECT COUNT(*) FROM media_items", [], |r| r.get(0)).unwrap();
            assert_eq!(count, 1);
            let (rid, desc): (String, String) = c
                .query_row("SELECT id, description FROM media_items LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(rid, id);
            assert_eq!(desc, "keep me");
            let (fts_id, fts_desc): (String, String) = c
                .query_row("SELECT media_id, description FROM media_search LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?)))
                .unwrap();
            assert_eq!(fts_id, id);
            assert_eq!(fts_desc, "keep me");
        };

        // 1. Corrupt source_key BLOB -> both load and REAL root migration must fail without touching row/FTS.
        let conn = Connection::open(new_root.join(DB_FILENAME)).unwrap();
        conn.execute("UPDATE media_items SET source_key = X'DEADBEEF' WHERE id = ?1", params![old_id]).unwrap();
        drop(conn);
        assert!(load_saved_map(&new_root).is_err());
        assert!(migrate_root_path(&new_root, Some(&old_str)).is_err());
        assert_row_and_fts_intact(&old_id);

        // 2. Restore source_key, corrupt rating -> both load and REAL migration must fail.
        let conn = Connection::open(new_root.join(DB_FILENAME)).unwrap();
        conn.execute("UPDATE media_items SET source_key = 'sk_orig_123', rating = 'not_an_int' WHERE id = ?1", params![old_id]).unwrap();
        drop(conn);
        assert!(load_saved_map(&new_root).is_err());
        assert!(migrate_root_path(&new_root, Some(&old_str)).is_err());
        assert_row_and_fts_intact(&old_id);

        // 3. Restore rating, corrupt tag name -> both load and REAL migration must fail BEFORE restoring.
        let conn = Connection::open(new_root.join(DB_FILENAME)).unwrap();
        conn.execute("UPDATE media_items SET rating = 5 WHERE id = ?1", params![old_id]).unwrap();
        conn.execute("UPDATE tags SET name = X'0102' WHERE name = '海边'", []).unwrap();
        drop(conn);
        assert!(load_saved_map(&new_root).is_err());
        assert!(migrate_root_path(&new_root, Some(&old_str)).is_err());
        assert_row_and_fts_intact(&old_id);

        // 4. Restore tag name -> real root migration succeeds and preserves source_key, rating, tags, description & FTS.
        let conn = Connection::open(new_root.join(DB_FILENAME)).unwrap();
        conn.execute("UPDATE tags SET name = '海边' WHERE typeof(name) = 'blob'", []).unwrap();
        drop(conn);
        let migrated = migrate_root_path(&new_root, Some(&old_str)).unwrap();
        assert_eq!(migrated, 1);

        let new_id = format!("{}|shot1", new_root.to_string_lossy());
        let restored = load_saved_map(&new_root).unwrap();
        let entry = restored.get(&new_id).expect("migrated id must exist");
        assert_eq!(entry.rating, 5);
        assert_eq!(entry.tags, vec!["海边".to_string()]);
        assert_eq!(entry.source_key, "sk_orig_123");
        assert_eq!(entry.description, "keep me");
        assert_row_and_fts_intact(&new_id);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b13_search_fts_matches_exif_and_cjk_infixes() {
        let dir = std::env::temp_dir().join(format!("image_select_db_b13_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ds = dir.to_string_lossy().to_string();

        let mut a = mk_item(&format!("{}|a", ds), &ds, "IMG_1024.JPG", "黄金时刻", vec!["海边"]);
        a.camera = Some("Sony A7M4".into());
        a.lens = Some("35mm F1.4".into());
        a.date_taken = Some("2026:12:21 10:00:00".into());

        let b = mk_item(&format!("{}|b", ds), &ds, "IMG_2048.JPG", "日落", vec!["去海边"]);
        let c = mk_item(&format!("{}|c", ds), &ds, "IMG_1.JPG", "underscore", vec![]);
        let d = mk_item(&format!("{}|d", ds), &ds, "IMG-1.JPG", "dash", vec![]);
        save_changes(&dir, &[a.clone(), b.clone(), c.clone(), d.clone()]).unwrap();

        let mut exif_hits = search_fts(&dir, "Sony 黄金时刻").unwrap();
        exif_hits.sort();
        assert_eq!(exif_hits, vec![a.id.clone()]);

        let mut infix_hits = search_fts(&dir, "海边").unwrap();
        infix_hits.sort();
        let mut expected = vec![a.id.clone(), b.id.clone()];
        expected.sort();
        assert_eq!(infix_hits, expected);

        // Literal calibration: FTS punctuation stripping must NOT let IMG_1 match IMG-1.
        // Note item `a` is IMG_1024.JPG so it legitimately matches prefix substring "IMG_1".
        let mut punct_hits = search_fts(&dir, "IMG_1").unwrap();
        punct_hits.sort();
        let mut expected_punct = vec![a.id.clone(), c.id.clone()];
        expected_punct.sort();
        assert_eq!(punct_hits, expected_punct, "IMG_1 must not hit IMG-1: {punct_hits:?}");
        assert!(!punct_hits.contains(&d.id));

        // Confirm linear query plans (no nested virtual-table LEFT-JOIN) and fast 1,000-row scan.
        let mut bulk = Vec::with_capacity(1000);
        for idx in 0..1000usize {
            let mut it = mk_item(
                &format!("{}|bulk_{idx}", ds),
                &ds,
                &format!("DSC_{idx:04}.JPG"),
                if idx == 999 { "目标黄金时刻" } else { "普通照片" },
                if idx == 999 { vec!["去海边"] } else { vec!["日常"] },
            );
            if idx == 999 {
                it.camera = Some("Sony A1".into());
            }
            bulk.push(it);
        }
        save_changes(&dir, &bulk).unwrap();

        let conn = open_db(&dir).unwrap();
        for sql in [
            "EXPLAIN QUERY PLAN SELECT media_id, tags_text, description FROM media_search",
            "EXPLAIN QUERY PLAN SELECT id, base_name, camera, lens, date_taken FROM media_items",
        ] {
            let mut stmt = conn.prepare(sql).unwrap();
            let details: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .map(|r| r.unwrap())
                .collect();
            assert_eq!(details.len(), 1, "expected single linear scan for {sql}: {details:?}");
            for line in &details {
                assert!(
                    !line.to_ascii_uppercase().contains("LEFT-JOIN"),
                    "unexpected nested join plan for {sql}: {details:?}"
                );
            }
        }
        drop(conn);

        let t0 = std::time::Instant::now();
        let bulk_hits = search_fts(&dir, "Sony 目标黄金时刻").unwrap();
        let elapsed = t0.elapsed();
        println!("b13_1000_row_search_elapsed_ms={:.2}", elapsed.as_secs_f64() * 1000.0);
        assert_eq!(bulk_hits, vec![format!("{}|bulk_999", ds)]);
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "1000-row linear search too slow: {elapsed:?}"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn b6_sync_scanned_items_rejects_stale_snapshot_and_concurrent_insert() {
        let base = std::env::temp_dir().join(format!("image_select_db_b6_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let id1 = format!("{}|a", base.to_string_lossy());
        let id2 = format!("{}|b", base.to_string_lossy());

        let base_item = |id: &str, name: &str, rating: u8, tags: Vec<String>| ItemChange {
            id: id.into(),
            dir_path: base.to_string_lossy().into(),
            base_name: name.into(),
            media_type: "image".into(),
            jpg_path: Some(base.join(name).to_string_lossy().into()),
            raw_path: None, video_path: None,
            status: "pending".into(), rating, color_label: String::new(),
            tags, description: String::new(),
            camera: None, lens: None, focal_length: None, date_taken: None,
            modified_ms: 100, exif_checked: false, rotation: 0, flip_h: false, flip_v: false,
        };
        save_changes(&base, &[base_item(&id1, "A.JPG", 1, vec![])]).unwrap();
        let stale_map = load_saved_map(&base).unwrap();

        // Concurrent user edits id1 to 5 stars + tag and inserts id2.
        save_changes(&base, &[
            base_item(&id1, "A.JPG", 5, vec!["精选".into()]),
            base_item(&id2, "B.JPG", 4, vec!["新插".into()]),
        ]).unwrap();

        // Stale sync trying to rewrite id1 with modified_ms=200 must abort with conflict prefix.
        let mut stale_a = base_item(&id1, "A.JPG", 1, vec![]);
        stale_a.modified_ms = 200;
        let err1 = sync_scanned_items(&base, &[("k1", stale_a)], &stale_map, false).unwrap_err();
        assert!(err1.starts_with(SYNC_CONFLICT_PREFIX), "err1={err1}");

        // Stale sync trying to insert id2 as "brand new" must abort because id2 already exists in DB.
        let err2 = sync_scanned_items(&base, &[("k2", base_item(&id2, "B.JPG", 0, vec![]))], &stale_map, false).unwrap_err();
        assert!(err2.starts_with(SYNC_CONFLICT_PREFIX), "err2={err2}");

        let final_map = load_saved_map(&base).unwrap();
        assert_eq!(final_map.get(&id1).unwrap().rating, 5);
        assert_eq!(final_map.get(&id1).unwrap().tags, vec!["精选".to_string()]);
        assert_eq!(final_map.get(&id2).unwrap().rating, 4);
        assert_eq!(final_map.get(&id2).unwrap().tags, vec!["新插".to_string()]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b6_no_metadata_change_sync_detects_review_edit_and_new_row_insert() {
        let base = std::env::temp_dir().join(format!("image_select_db_b6_nometa_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let id_a = format!("{}|a", base.to_string_lossy());
        let id_c = format!("{}|c", base.to_string_lossy());
        let mk = |id: &str, name: &str, rating: u8, tags: Vec<String>| ItemChange {
            id: id.into(),
            dir_path: base.to_string_lossy().into(),
            base_name: name.into(),
            media_type: "image".into(),
            jpg_path: Some(base.join(name).to_string_lossy().into()),
            raw_path: None, video_path: None,
            status: "pending".into(), rating, color_label: String::new(),
            tags, description: String::new(),
            camera: None, lens: None, focal_length: None, date_taken: None,
            modified_ms: 100, exif_checked: false, rotation: 0, flip_h: false, flip_v: false,
        };
        save_changes(&base, &[mk(&id_a, "A.JPG", 1, vec![])]).unwrap();
        let old_map = load_saved_map(&base).unwrap();
        let old_a = old_map.get(&id_a).unwrap();
        let source_key = old_a.source_key.clone();

        // Concurrent request updates rating & tags while file metadata stays unchanged.
        save_changes(&base, &[mk(&id_a, "A.JPG", 5, vec!["新标签".into()])]).unwrap();
        let err_noop = sync_scanned_items(
            &base,
            &[(source_key.as_str(), mk(&id_a, "A.JPG", 1, vec![]))],
            &old_map,
            false,
        )
        .unwrap_err();
        assert!(err_noop.starts_with(SYNC_CONFLICT_PREFIX), "err_noop={err_noop}");

        // Restore A, insert brand-new row C that old_map and old scanned list didn't contain.
        save_changes(&base, &[
            mk(&id_a, "A.JPG", 1, vec![]),
            mk(&id_c, "C.JPG", 4, vec!["刚新增".into()]),
        ]).unwrap();
        let err_new = sync_scanned_items(
            &base,
            &[(source_key.as_str(), mk(&id_a, "A.JPG", 1, vec![]))],
            &old_map,
            false,
        )
        .unwrap_err();
        assert!(err_new.starts_with(SYNC_CONFLICT_PREFIX), "err_new={err_new}");
        let kept = load_saved_map(&base).unwrap();
        assert!(kept.contains_key(&id_c), "concurrently added C must never be deleted");
        assert_eq!(kept.get(&id_c).unwrap().rating, 4);

        // Concurrent delete of A must also trigger conflict instead of returning stale A.
        delete_items(&base, std::slice::from_ref(&id_a)).unwrap();
        let err_del = sync_scanned_items(
            &base,
            &[(source_key.as_str(), mk(&id_a, "A.JPG", 1, vec![]))],
            &old_map,
            false,
        )
        .unwrap_err();
        assert!(err_del.starts_with(SYNC_CONFLICT_PREFIX), "err_del={err_del}");

        let _ = fs::remove_dir_all(&base);
    }
}
