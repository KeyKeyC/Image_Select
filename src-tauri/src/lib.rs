mod ai;
mod db;
mod focus;
mod ingest;
mod library;
mod mcp;
mod media;
mod tutorial;
mod video_ai;
mod xmp;

use image::imageops::FilterType;
use image::{ColorType, ImageEncoder};
use serde::{Deserialize, Serialize};
use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Read};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};
use tauri::async_runtime::spawn_blocking;
use tauri::Emitter;
use tokio::sync::Semaphore;
use walkdir::WalkDir;

pub(crate) const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "heic"];
pub(crate) const RAW_EXTS: &[&str] = &[
    "arw", "cr2", "cr3", "nef", "dng", "raf", "orf", "rw2", "pef", "srw", "3fr", "iiq",
];
pub(crate) const VIDEO_EXTS: &[&str] = &["mp4", "mov", "mkv", "avi", "webm", "m4v", "mts"];

static DECODE_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static VIDEO_PREVIEW_SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
static EXTRACT_CANCELLED: AtomicBool = AtomicBool::new(false);
static HIGH_PRIO_DECODES: AtomicUsize = AtomicUsize::new(0);
static PREWARM_SESSION_ID: AtomicU64 = AtomicU64::new(0);
static PATH_CACHE_KEY_MEMO: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn decode_semaphore() -> Arc<Semaphore> {
    DECODE_SEMAPHORE
        .get_or_init(|| {
            let workers = std::thread::available_parallelism()
                .map(|n| n.get().clamp(4, 8))
                .unwrap_or(4);
            Arc::new(Semaphore::new(workers))
        })
        .clone()
}

fn video_preview_semaphore() -> Arc<Semaphore> {
    VIDEO_PREVIEW_SEMAPHORE
        .get_or_init(|| Arc::new(Semaphore::new(2)))
        .clone()
}

struct ActiveCountGuard(&'static AtomicUsize);

impl ActiveCountGuard {
    fn enter(counter: &'static AtomicUsize) -> Self {
        counter.fetch_add(1, Ordering::Relaxed);
        Self(counter)
    }
}

impl Drop for ActiveCountGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItem {
    pub id: String,
    pub root_dir: String,
    pub dir_path: String,
    pub base_name: String,
    pub media_type: String, // "image" | "video"
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    pub status: String, // "pending" | "keep" | "reject"
    pub rating: u8,
    pub color_label: String,
    pub tags: Vec<String>,
    pub description: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
    pub file_size: u64,
    pub modified_ms: u64,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ScopedItemChange {
    #[serde(default)]
    pub root_dir: String,
    #[serde(flatten)]
    pub change: db::ItemChange,
}

#[derive(Debug, Clone, Serialize)]
pub struct DropTarget {
    pub dir_path: String,
    pub focus_file: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExtractProgress {
    pub current: usize,
    pub total: usize,
    pub file_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractItem {
    #[serde(default)]
    pub root_dir: String,
    pub dir_path: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheStats {
    pub total_bytes: u64,
    pub file_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractResult {
    pub extracted_images: usize,
    pub extracted_raws: usize,
    pub extracted_videos: usize,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScanProgress {
    pub session_id: u64,
    pub scanned_files: usize,
    pub dir_name: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PrewarmItem {
    pub id: String,
    pub root_dir: String,
    pub media_type: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
    #[serde(default)]
    pub needs_exif: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PrewarmProgressPayload {
    pub session_id: u64,
    pub loaded: usize,
    pub total: usize,
    pub done: bool,
    pub thumb_entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoPreviewBatchPayload {
    pub session_id: u64,
    pub entries: Vec<(String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExifPatchPayload {
    pub id: String,
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub focal_length: Option<String>,
    pub date_taken: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExifBatchPayload {
    pub session_id: u64,
    pub patches: Vec<ExifPatchPayload>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubdirEntry {
    pub path: String,
    pub rel_path: String,
    pub name: String,
    pub depth: usize,
    pub direct_count: usize,
    pub total_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelocateInspectResult {
    pub exists: bool,
    pub has_db: bool,
    pub media_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelocateFolderResult {
    pub old_path: String,
    pub new_path: String,
    pub migrated_db_rows: usize,
    pub updated_library: library::LibraryStore,
}

pub(crate) fn is_ext_in(ext: &str, list: &[&str]) -> bool {
    list.iter().any(|&e| e.eq_ignore_ascii_case(ext))
}

fn meta_size_mtime(meta: &fs::Metadata) -> (u64, u64) {
    let size = meta.len();
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    (size, modified)
}

fn file_meta(path: &Path) -> (u64, u64) {
    match fs::metadata(path) {
        Ok(meta) => meta_size_mtime(&meta),
        Err(_) => (0, 0),
    }
}

fn hash_key(text: &str) -> String {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

fn path_cache_memo() -> &'static Mutex<HashMap<String, String>> {
    PATH_CACHE_KEY_MEMO.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_path_cache_key(path: &str, size: u64, modified_ms: u64) {
    let key = hash_key(&format!("{}|{}|{}", path, size, modified_ms));
    if let Ok(mut guard) = path_cache_memo().lock() {
        if guard.len() > 25_000 {
            guard.clear();
        }
        guard.insert(path.to_string(), key);
    }
}

fn cache_key_for_file(path: &str) -> String {
    if let Ok(guard) = path_cache_memo().lock() {
        if let Some(cached) = guard.get(path) {
            return cached.clone();
        }
    }
    let (size, modified_ms) = file_meta(Path::new(path));
    let key = hash_key(&format!("{}|{}|{}", path, size, modified_ms));
    if let Ok(mut guard) = path_cache_memo().lock() {
        if guard.len() > 25_000 {
            guard.clear();
        }
        guard.insert(path.to_string(), key.clone());
    }
    key
}

#[tauri::command]
async fn resolve_drop_path(path: String) -> Result<DropTarget, String> {
    spawn_blocking(move || {
        let p = Path::new(&path);
        if !p.exists() {
            return Err("拖入路径不存在".to_string());
        }
        if p.is_dir() {
            Ok(DropTarget {
                dir_path: path,
                focus_file: None,
            })
        } else {
            let parent = p
                .parent()
                .ok_or_else(|| "无法获取文件所在文件夹".to_string())?
                .to_string_lossy()
                .to_string();
            Ok(DropTarget {
                dir_path: parent,
                focus_file: Some(path),
            })
        }
    })
    .await
    .map_err(|e| format!("解析拖放路径异常: {}", e))?
}

fn natural_cmp_str(a: &str, b: &str) -> std::cmp::Ordering {
    let al = a.to_lowercase();
    let bl = b.to_lowercase();
    let ac: Vec<char> = al.chars().collect();
    let bc: Vec<char> = bl.chars().collect();
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < ac.len() && ib < bc.len() {
        if ac[ia].is_ascii_digit() && bc[ib].is_ascii_digit() {
            let sa = ia;
            while ia < ac.len() && ac[ia].is_ascii_digit() {
                ia += 1;
            }
            let sb = ib;
            while ib < bc.len() && bc[ib].is_ascii_digit() {
                ib += 1;
            }
            let na = &ac[sa..ia];
            let nb = &bc[sb..ib];
            let za = na.iter().position(|&c| c != '0').unwrap_or(na.len());
            let zb = nb.iter().position(|&c| c != '0').unwrap_or(nb.len());
            let ta = &na[za..];
            let tb = &nb[zb..];
            let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            // Tie-break on leading zero count so equal values remain deterministic
            let zord = za.cmp(&zb);
            if zord != std::cmp::Ordering::Equal {
                return zord;
            }
        } else {
            let ord = ac[ia].cmp(&bc[ib]);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            ia += 1;
            ib += 1;
        }
    }
    ac.len().cmp(&bc.len())
}

fn is_ignored_subdir_name(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("$RECYCLE.BIN")
        || name.eq_ignore_ascii_case("System Volume Information")
        || name.eq_ignore_ascii_case("@eaDir")
        || name.eq_ignore_ascii_case("node_modules")
        || name.eq_ignore_ascii_case("__MACOSX")
}

fn is_unreviewed_meta(
    status: &str,
    rating: u8,
    color_label: &str,
    tags: &[String],
    description: &str,
) -> bool {
    status == "pending"
        && rating == 0
        && color_label.is_empty()
        && tags.is_empty()
        && description.trim().is_empty()
}

fn norm_slash_key(raw: &str) -> String {
    let unified = raw.trim().replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if cfg!(target_os = "windows") {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn is_path_equal_or_inside(child: &str, parent: &str) -> bool {
    let c = norm_slash_key(child);
    let p = norm_slash_key(parent);
    if c.is_empty() || p.is_empty() {
        return false;
    }
    c == p || c.starts_with(&format!("{}/", p))
}

pub(crate) fn list_media_subdirectories_sync(dir_path: &str) -> Result<Vec<SubdirEntry>, String> {
    let root = Path::new(dir_path);
    if !root.exists() || !root.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", dir_path));
    }

    let mut direct_images: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    let mut direct_videos: HashMap<PathBuf, usize> = HashMap::new();

    let walker = WalkDir::new(root)
        .min_depth(1)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| {
            !(e.file_type().is_dir()
                && e.file_name()
                    .to_str()
                    .map(is_ignored_subdir_name)
                    .unwrap_or(false))
        });

    for entry in walker.filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        if parent == root {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()) else {
            continue;
        };
        if is_ext_in(&ext, IMAGE_EXTS) || is_ext_in(&ext, RAW_EXTS) {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                direct_images
                    .entry(parent.to_path_buf())
                    .or_default()
                    .insert(stem.to_lowercase());
            }
        } else if is_ext_in(&ext, VIDEO_EXTS) {
            *direct_videos.entry(parent.to_path_buf()).or_insert(0) += 1;
        }
    }

    let mut direct_counts: HashMap<PathBuf, usize> = HashMap::new();
    for (dir, stems) in direct_images {
        *direct_counts.entry(dir).or_insert(0) += stems.len();
    }
    for (dir, vcount) in direct_videos {
        *direct_counts.entry(dir).or_insert(0) += vcount;
    }

    let mut total_counts: HashMap<PathBuf, usize> = HashMap::new();
    for (dir, &count) in &direct_counts {
        if count == 0 {
            continue;
        }
        let mut cur: &Path = dir.as_path();
        while cur != root {
            *total_counts.entry(cur.to_path_buf()).or_insert(0) += count;
            match cur.parent() {
                Some(p) if cur.starts_with(root) => cur = p,
                _ => break,
            }
        }
    }

    let mut out: Vec<SubdirEntry> = Vec::with_capacity(total_counts.len());
    for (dir, total_count) in total_counts {
        if total_count == 0 {
            continue;
        }
        let Ok(rel) = dir.strip_prefix(root) else {
            continue;
        };
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_string()))
            .collect();
        if parts.is_empty() {
            continue;
        }
        let name = parts.last().cloned().unwrap_or_default();
        let rel_path = parts.join("/");
        let direct_count = direct_counts.get(&dir).copied().unwrap_or(0);
        out.push(SubdirEntry {
            path: dir.to_string_lossy().to_string(),
            rel_path,
            name,
            depth: parts.len(),
            direct_count,
            total_count,
        });
    }

    out.sort_by(|a, b| {
        let mut ai = a.rel_path.split('/');
        let mut bi = b.rel_path.split('/');
        loop {
            match (ai.next(), bi.next()) {
                (Some(ap), Some(bp)) => {
                    let ord = natural_cmp_str(ap, bp);
                    if ord != std::cmp::Ordering::Equal {
                        return ord;
                    }
                }
                (None, Some(_)) => return std::cmp::Ordering::Less,
                (Some(_), None) => return std::cmp::Ordering::Greater,
                (None, None) => return std::cmp::Ordering::Equal,
            }
        }
    });

    Ok(out)
}

#[tauri::command]
async fn list_subdirectories_batch(
    paths: Vec<String>,
) -> Result<HashMap<String, Vec<SubdirEntry>>, String> {
    spawn_blocking(move || {
        let mut cache: HashMap<String, Vec<SubdirEntry>> = HashMap::new();
        let mut out: HashMap<String, Vec<SubdirEntry>> = HashMap::new();
        for raw in paths {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let key = norm_slash_key(trimmed);
            let list = if let Some(cached) = cache.get(&key) {
                cached.clone()
            } else {
                let res = list_media_subdirectories_sync(trimmed).unwrap_or_default();
                cache.insert(key, res.clone());
                res
            };
            out.insert(raw, list);
        }
        Ok(out)
    })
    .await
    .map_err(|e| format!("扫描子目录异常: {}", e))?
}

pub(crate) fn scan_single_directory_internal(
    dir_path: &str,
    recursive: bool,
    defer_exif: bool,
    app: Option<&tauri::AppHandle>,
    session_id: u64,
) -> Result<Vec<MediaItem>, String> {
    let root = Path::new(dir_path);
    if !root.exists() || !root.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", dir_path));
    }

    // Automatic fallback if user directly opened or dropped a moved folder
    let _ = db::migrate_root_path(root, None);
    let saved_map = db::load_saved_map(root).unwrap_or_default();

    // Inherit review/EXIF records from ancestor DBs (up to 4 levels) when opening a child subfolder directly
    let mut ancestor_saved: HashMap<String, db::SavedItemMeta> = HashMap::new();
    let mut cur_anc = root.parent();
    for _ in 0..4 {
        let Some(anc) = cur_anc else { break };
        if anc.join(".image_select.db").is_file() {
            if let Ok(anc_map) = db::load_saved_map(anc) {
                for (id, meta) in anc_map {
                    if is_path_equal_or_inside(&meta.dir_path, dir_path) {
                        ancestor_saved.entry(id).or_insert(meta);
                    }
                }
            }
        }
        cur_anc = anc.parent();
    }

    let mut image_groups: HashMap<(String, String), MediaItem> = HashMap::new();
    let mut videos: Vec<MediaItem> = Vec::new();
    let mut xmp_files: HashSet<String> = HashSet::new();
    let mut child_db_dirs: Vec<PathBuf> = Vec::new();
    let mut seen_child_db_dirs: HashSet<PathBuf> = HashSet::new();

    let dir_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(dir_path)
        .to_string();
    let mut scanned_media_files = 0usize;

    let walker = if recursive {
        WalkDir::new(root)
    } else {
        WalkDir::new(root).max_depth(1)
    };

    for entry in walker.into_iter().filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if recursive && file_name == ".image_select.db" {
            if let Some(parent) = path.parent() {
                if parent != root && seen_child_db_dirs.insert(parent.to_path_buf()) {
                    child_db_dirs.push(parent.to_path_buf());
                }
            }
            continue;
        }
        if file_name.starts_with('.') {
            continue;
        }

        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => e.to_lowercase(),
            None => continue,
        };

        if ext == "xmp" {
            xmp_files.insert(norm_dedup_key(&path.to_string_lossy()));
            continue;
        }

        let is_img = is_ext_in(&ext, IMAGE_EXTS);
        let is_raw = !is_img && is_ext_in(&ext, RAW_EXTS);
        let is_vid = !is_img && !is_raw && is_ext_in(&ext, VIDEO_EXTS);
        if !is_img && !is_raw && !is_vid {
            continue;
        }

        let parent = path
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| dir_path.to_string());
        let stem = match path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let path_str = path.to_string_lossy().to_string();
        let (size, modified_ms) = entry
            .metadata()
            .map(|m| meta_size_mtime(&m))
            .unwrap_or_else(|_| file_meta(path));
        record_path_cache_key(&path_str, size, modified_ms);

        scanned_media_files += 1;
        if let Some(app_h) = app {
            if scanned_media_files % 64 == 0 {
                let _ = app_h.emit(
                    "scan-progress",
                    ScanProgress {
                        session_id,
                        scanned_files: scanned_media_files,
                        dir_name: dir_name.clone(),
                    },
                );
            }
        }

        if is_img || is_raw {
            let key = (parent.clone(), stem.to_lowercase());
            let id = format!("{}|{}", parent, stem.to_lowercase());
            let saved = saved_map.get(&id);

            let item = image_groups.entry(key).or_insert_with(|| MediaItem {
                id,
                root_dir: dir_path.to_string(),
                dir_path: parent.clone(),
                base_name: stem.clone(),
                media_type: "image".to_string(),
                jpg_path: None,
                raw_path: None,
                video_path: None,
                status: saved
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| "pending".to_string()),
                rating: saved.map(|s| s.rating).unwrap_or(0),
                color_label: saved.map(|s| s.color_label.clone()).unwrap_or_default(),
                tags: saved.map(|s| s.tags.clone()).unwrap_or_default(),
                description: saved.map(|s| s.description.clone()).unwrap_or_default(),
                camera: saved.and_then(|s| s.camera.clone()),
                lens: saved.and_then(|s| s.lens.clone()),
                focal_length: saved.and_then(|s| s.focal_length.clone()),
                date_taken: saved.and_then(|s| s.date_taken.clone()),
                file_size: 0,
                modified_ms,
                rotation: saved.map(|s| s.rotation).unwrap_or(0),
                flip_h: saved.map(|s| s.flip_h).unwrap_or(false),
                flip_v: saved.map(|s| s.flip_v).unwrap_or(false),
            });

            if is_img {
                item.jpg_path = Some(path_str);
            } else {
                item.raw_path = Some(path_str);
            }
            item.file_size += size;
            if modified_ms > item.modified_ms {
                item.modified_ms = modified_ms;
            }
        } else if is_vid {
            let id = format!("{}|{}|{}", parent, stem.to_lowercase(), ext);
            let saved = saved_map.get(&id);
            let mut cam = saved.and_then(|s| s.camera.clone());
            let mut dt = saved.and_then(|s| s.date_taken.clone());
            if !defer_exif && (cam.is_none() || dt.is_none()) {
                let vmeta = video_ai::read_video_metadata_fast(&path);
                if cam.is_none() {
                    cam = vmeta.camera;
                }
                if dt.is_none() {
                    dt = vmeta.date_taken;
                }
            }
            videos.push(MediaItem {
                id,
                root_dir: dir_path.to_string(),
                dir_path: parent,
                base_name: format!("{}.{}", stem, ext),
                media_type: "video".to_string(),
                jpg_path: None,
                raw_path: None,
                video_path: Some(path_str),
                status: saved
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| "pending".to_string()),
                rating: saved.map(|s| s.rating).unwrap_or(0),
                color_label: saved.map(|s| s.color_label.clone()).unwrap_or_default(),
                tags: saved.map(|s| s.tags.clone()).unwrap_or_default(),
                description: saved.map(|s| s.description.clone()).unwrap_or_default(),
                camera: cam,
                lens: saved.and_then(|s| s.lens.clone()),
                focal_length: saved.and_then(|s| s.focal_length.clone()),
                date_taken: dt,
                file_size: size,
                modified_ms,
                rotation: saved.map(|s| s.rotation).unwrap_or(0),
                flip_h: saved.map(|s| s.flip_h).unwrap_or(false),
                flip_v: saved.map(|s| s.flip_v).unwrap_or(false),
            });
        }
    }

    if let Some(app_h) = app {
        if scanned_media_files > 0 {
            let _ = app_h.emit(
                "scan-progress",
                ScanProgress {
                    session_id,
                    scanned_files: scanned_media_files,
                    dir_name,
                },
            );
        }
    }

    let mut items: Vec<MediaItem> = image_groups.into_values().collect();
    items.extend(videos);

    // Inherit review states / EXIF from child DBs (when opening parent recursively) and ancestor DBs (when opening child directly)
    let mut fallback_meta_map: HashMap<String, db::SavedItemMeta> = HashMap::new();
    let mut fallback_meta_lower: HashMap<String, db::SavedItemMeta> = HashMap::new();
    if !child_db_dirs.is_empty() {
        for cdir in &child_db_dirs {
            if let Ok(cmap) = db::load_saved_map(cdir) {
                for (id, meta) in cmap {
                    let meta_reviewed = !is_unreviewed_meta(
                        &meta.status,
                        meta.rating,
                        &meta.color_label,
                        &meta.tags,
                        &meta.description,
                    );
                    if cfg!(target_os = "windows") {
                        let lid = id.to_lowercase();
                        match fallback_meta_lower.get_mut(&lid) {
                            Some(existing) => {
                                if is_unreviewed_meta(
                                    &existing.status,
                                    existing.rating,
                                    &existing.color_label,
                                    &existing.tags,
                                    &existing.description,
                                ) && meta_reviewed
                                {
                                    *existing = meta.clone();
                                }
                            }
                            None => {
                                fallback_meta_lower.insert(lid, meta.clone());
                            }
                        }
                    }
                    match fallback_meta_map.get_mut(&id) {
                        Some(existing) => {
                            if is_unreviewed_meta(
                                &existing.status,
                                existing.rating,
                                &existing.color_label,
                                &existing.tags,
                                &existing.description,
                            ) && meta_reviewed
                            {
                                *existing = meta;
                            }
                        }
                        None => {
                            fallback_meta_map.insert(id, meta);
                        }
                    }
                }
            }
        }
    }
    for (id, meta) in ancestor_saved {
        let meta_reviewed = !is_unreviewed_meta(
            &meta.status,
            meta.rating,
            &meta.color_label,
            &meta.tags,
            &meta.description,
        );
        if cfg!(target_os = "windows") {
            let lid = id.to_lowercase();
            match fallback_meta_lower.get_mut(&lid) {
                Some(existing) => {
                    if is_unreviewed_meta(
                        &existing.status,
                        existing.rating,
                        &existing.color_label,
                        &existing.tags,
                        &existing.description,
                    ) && meta_reviewed
                    {
                        *existing = meta.clone();
                    }
                }
                None => {
                    fallback_meta_lower.insert(lid, meta.clone());
                }
            }
        }
        match fallback_meta_map.get_mut(&id) {
            Some(existing) => {
                if is_unreviewed_meta(
                    &existing.status,
                    existing.rating,
                    &existing.color_label,
                    &existing.tags,
                    &existing.description,
                ) && meta_reviewed
                {
                    *existing = meta;
                }
            }
            None => {
                fallback_meta_map.insert(id, meta);
            }
        }
    }

    let mut inherited_exif_ids: HashSet<String> = HashSet::new();
    if !fallback_meta_map.is_empty() {
        for item in &mut items {
            let fb = fallback_meta_map.get(&item.id).or_else(|| {
                if cfg!(target_os = "windows") {
                    fallback_meta_lower.get(&item.id.to_lowercase())
                } else {
                    None
                }
            });
            if let Some(m) = fb {
                if is_unreviewed_meta(
                    &item.status,
                    item.rating,
                    &item.color_label,
                    &item.tags,
                    &item.description,
                ) && !is_unreviewed_meta(
                    &m.status,
                    m.rating,
                    &m.color_label,
                    &m.tags,
                    &m.description,
                ) {
                    item.status = m.status.clone();
                    item.rating = m.rating;
                    item.color_label = m.color_label.clone();
                    item.tags = m.tags.clone();
                    item.description = m.description.clone();
                }
                if item.media_type == "image"
                    && item.camera.is_none()
                    && item.lens.is_none()
                    && item.focal_length.is_none()
                    && item.date_taken.is_none()
                    && m.modified_ms == item.modified_ms
                    && m.exif_checked
                {
                    item.camera = m.camera.clone();
                    item.lens = m.lens.clone();
                    item.focal_length = m.focal_length.clone();
                    item.date_taken = m.date_taken.clone();
                    inherited_exif_ids.insert(item.id.clone());
                }
                if item.rotation == 0
                    && !item.flip_h
                    && !item.flip_v
                    && (m.rotation != 0 || m.flip_h || m.flip_v)
                {
                    item.rotation = m.rotation;
                    item.flip_h = m.flip_h;
                    item.flip_v = m.flip_v;
                }
            }
        }
    }

    // Import metadata from existing XMP sidecars when DB has no record yet (zero stat syscalls via collected xmp_files set)
    if !xmp_files.is_empty() {
        for item in &mut items {
            if item.status == "pending"
                && item.rating == 0
                && item.color_label.is_empty()
                && item.tags.is_empty()
                && item.description.is_empty()
            {
                if let Some(xmp_path) = xmp::xmp_path_for(
                    item.jpg_path.as_deref(),
                    item.raw_path.as_deref(),
                    item.video_path.as_deref(),
                ) {
                    if xmp_files.contains(&norm_dedup_key(&xmp_path.to_string_lossy())) {
                        if let Some(xmp_data) = xmp::read_xmp(&xmp_path) {
                            if let Some(s) = xmp_data.status {
                                item.status = s;
                            }
                            if let Some(r) = xmp_data.rating {
                                item.rating = r;
                            }
                            if let Some(c) = xmp_data.color_label {
                                item.color_label = c;
                            }
                            if !xmp_data.tags.is_empty() {
                                item.tags = xmp_data.tags;
                            }
                            if let Some(d) = xmp_data.description {
                                item.description = d;
                            }
                        }
                    }
                }
            }
        }
    }

    let mut exif_checked_ids: HashSet<String> = HashSet::new();
    let mut uncached_targets: Vec<(usize, String)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if item.media_type != "image" {
            continue;
        }
        let saved = saved_map.get(&item.id);
        let has_cached_exif = saved.map_or(false, |s| {
            s.modified_ms == item.modified_ms
                && (s.exif_checked
                    || s.camera.is_some()
                    || s.lens.is_some()
                    || s.focal_length.is_some()
                    || s.date_taken.is_some())
        });
        if has_cached_exif || inherited_exif_ids.contains(&item.id) {
            exif_checked_ids.insert(item.id.clone());
        } else if !defer_exif {
            if let Some(src_path) = item.jpg_path.as_deref().or(item.raw_path.as_deref()) {
                uncached_targets.push((idx, src_path.to_string()));
            }
        }
    }

    if !defer_exif && !uncached_targets.is_empty() {
        let worker_count = 4usize.min(uncached_targets.len()).max(1);
        let chunk_size = (uncached_targets.len() + worker_count - 1) / worker_count;
        let parsed: Vec<(usize, media::ExifInfo)> = std::thread::scope(|scope| {
            let handles: Vec<_> = uncached_targets
                .chunks(chunk_size)
                .map(|chunk| {
                    scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|(idx, p)| (*idx, media::read_exif_header_fast(p)))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            let mut out = Vec::with_capacity(uncached_targets.len());
            for h in handles {
                if let Ok(part) = h.join() {
                    out.extend(part);
                }
            }
            out
        });
        for (idx, info) in parsed {
            let item = &mut items[idx];
            item.camera = info.camera.or(item.camera.take());
            item.lens = info.lens.or(item.lens.take());
            item.focal_length = info.focal_length.or(item.focal_length.take());
            item.date_taken = info.date_taken.or(item.date_taken.take());
            exif_checked_ids.insert(item.id.clone());
        }
    }

    items.sort_by(|a, b| {
        a.dir_path
            .cmp(&b.dir_path)
            .then_with(|| a.base_name.to_lowercase().cmp(&b.base_name.to_lowercase()))
    });

    // Sync scanned metadata into SQLite + FTS5 index
    let db_rows: Vec<db::ItemChange> = items
        .iter()
        .map(|i| db::ItemChange {
            id: i.id.clone(),
            dir_path: i.dir_path.clone(),
            base_name: i.base_name.clone(),
            media_type: i.media_type.clone(),
            jpg_path: i.jpg_path.clone(),
            raw_path: i.raw_path.clone(),
            video_path: i.video_path.clone(),
            status: i.status.clone(),
            rating: i.rating,
            color_label: i.color_label.clone(),
            tags: i.tags.clone(),
            description: i.description.clone(),
            camera: i.camera.clone(),
            lens: i.lens.clone(),
            focal_length: i.focal_length.clone(),
            date_taken: i.date_taken.clone(),
            modified_ms: i.modified_ms,
            exif_checked: exif_checked_ids.contains(&i.id),
            rotation: i.rotation,
            flip_h: i.flip_h,
            flip_v: i.flip_v,
        })
        .collect();
    let _ = db::sync_scanned_items(root, &db_rows, &saved_map, recursive);

    Ok(items)
}

pub(crate) fn scan_single_directory_sync(dir_path: &str, recursive: bool) -> Result<Vec<MediaItem>, String> {
    scan_single_directory_internal(dir_path, recursive, false, None, 0)
}

fn norm_dedup_key(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if cfg!(target_os = "windows") {
        trimmed.to_lowercase()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn scan_folders_internal(
    dir_paths: &[String],
    recursive: bool,
    defer_exif: bool,
    app: Option<&tauri::AppHandle>,
    session_id: u64,
) -> Result<Vec<MediaItem>, String> {
    let mut seen_dirs = HashSet::new();
    let mut seen_ids = HashSet::new();
    let mut merged = Vec::new();

    for raw_dir in dir_paths {
        let trimmed = raw_dir.trim();
        if trimmed.is_empty() {
            continue;
        }
        let norm = norm_dedup_key(trimmed);
        if !seen_dirs.insert(norm) {
            continue;
        }
        let items = scan_single_directory_internal(trimmed, recursive, defer_exif, app, session_id)?;
        for item in items {
            let id_key = if cfg!(target_os = "windows") {
                item.id.to_lowercase()
            } else {
                item.id.clone()
            };
            if seen_ids.insert(id_key) {
                merged.push(item);
            }
        }
    }

    merged.sort_by(|a, b| {
        a.dir_path
            .cmp(&b.dir_path)
            .then_with(|| a.base_name.to_lowercase().cmp(&b.base_name.to_lowercase()))
    });

    Ok(merged)
}

pub(crate) fn scan_folders_sync(dir_paths: &[String], recursive: bool) -> Result<Vec<MediaItem>, String> {
    scan_folders_internal(dir_paths, recursive, false, None, 0)
}

#[tauri::command]
async fn scan_directory(dir_path: String, recursive: bool) -> Result<Vec<MediaItem>, String> {
    spawn_blocking(move || scan_single_directory_sync(&dir_path, recursive))
        .await
        .map_err(|e| format!("扫描任务异常: {}", e))?
}

#[tauri::command]
async fn scan_folders(
    app: tauri::AppHandle,
    dir_paths: Vec<String>,
    recursive: bool,
    session_id: Option<u64>,
) -> Result<Vec<MediaItem>, String> {
    let sid = session_id.unwrap_or(0);
    spawn_blocking(move || scan_folders_internal(&dir_paths, recursive, true, Some(&app), sid))
        .await
        .map_err(|e| format!("扫描任务异常: {}", e))?
}

pub(crate) fn save_item_changes_sync(
    dir_path: Option<&str>,
    changes: &[ScopedItemChange],
    sync_xmp: bool,
) -> Result<(), String> {
    let mut grouped: std::collections::HashMap<String, Vec<db::ItemChange>> =
        std::collections::HashMap::new();
    for sc in changes {
        let root = if !sc.root_dir.is_empty() {
            sc.root_dir.clone()
        } else {
            dir_path
                .map(|s| s.to_string())
                .unwrap_or_else(|| sc.change.dir_path.clone())
        };
        grouped.entry(root).or_default().push(sc.change.clone());
    }

    for (root_str, group_changes) in &grouped {
        db::save_changes(Path::new(root_str), group_changes)?;
    }

    if sync_xmp {
        for sc in changes {
            let item = &sc.change;
            if let Some(xmp_path) = xmp::xmp_path_for(
                item.jpg_path.as_deref(),
                item.raw_path.as_deref(),
                item.video_path.as_deref(),
            ) {
                let has_data = item.status != "pending"
                    || item.rating > 0
                    || !item.color_label.is_empty()
                    || !item.tags.is_empty()
                    || !item.description.trim().is_empty();
                if has_data || xmp_path.exists() {
                    xmp::write_xmp(
                        &xmp_path,
                        &item.status,
                        item.rating,
                        &item.color_label,
                        &item.tags,
                        &item.description,
                    )?;
                }
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn save_item_changes(
    dir_path: Option<String>,
    changes: Vec<ScopedItemChange>,
    sync_xmp: bool,
) -> Result<(), String> {
    spawn_blocking(move || save_item_changes_sync(dir_path.as_deref(), &changes, sync_xmp))
        .await
        .map_err(|e| format!("保存更改异常: {}", e))?
}

#[tauri::command]
async fn search_fts(dir_paths: Vec<String>, query: String) -> Result<Vec<String>, String> {
    spawn_blocking(move || {
        let mut all_ids = Vec::new();
        for dp in dir_paths {
            let p = Path::new(&dp);
            if p.is_dir() {
                if let Ok(mut found) = db::search_fts(p, &query) {
                    all_ids.append(&mut found);
                }
            }
        }
        Ok(all_ids)
    })
    .await
    .map_err(|e| format!("搜索任务异常: {}", e))?
}

#[tauri::command]
async fn load_library(app: tauri::AppHandle) -> Result<library::LibraryStore, String> {
    spawn_blocking(move || library::load_library_sync(&app))
        .await
        .map_err(|e| format!("加载项目库异常: {}", e))?
}

#[tauri::command]
async fn save_library(
    app: tauri::AppHandle,
    store: library::LibraryStore,
) -> Result<(), String> {
    spawn_blocking(move || library::save_library_sync(&app, &store))
        .await
        .map_err(|e| format!("保存项目库异常: {}", e))?
}

#[tauri::command]
async fn ensure_tutorial_samples(
    app: tauri::AppHandle,
    reset_state: Option<bool>,
) -> Result<String, String> {
    spawn_blocking(move || {
        let dir_str = tutorial::ensure_tutorial_samples_sync(&app)?;
        if reset_state.unwrap_or(false) {
            let dir = Path::new(&dir_str);
            for suffix in ["", "-wal", "-shm"] {
                let db_f = dir.join(format!(".image_select.db{}", suffix));
                if db_f.exists() {
                    let _ = fs::remove_file(db_f);
                }
            }
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("xmp")).unwrap_or(false) {
                    let _ = fs::remove_file(p);
                }
            }
        }
        Ok(dir_str)
    })
    .await
    .map_err(|e| format!("生成示例图库异常: {}", e))?
}

#[tauri::command]
async fn get_raw_preview(raw_path: String) -> Result<String, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || ensure_raw_preview_sync(&raw_path))
        .await
        .map_err(|e| format!("RAW 预览任务异常: {}", e))?
}

fn thumb_cache_file(thumb_dir: &Path, path: &str, is_raw: bool) -> PathBuf {
    let key = cache_key_for_file(path);
    if is_raw {
        thumb_dir.join(format!("v3_raw_{}.jpg", key))
    } else {
        thumb_dir.join(format!("v2_{}.jpg", key))
    }
}

fn resolve_raw_orientation(raw_path: &str, jpeg_slice: &[u8]) -> u32 {
    if let Some(orient) = media::read_exif_orientation_from_bytes(jpeg_slice) {
        if (2..=8).contains(&orient) {
            return orient;
        }
    }
    media::read_exif_orientation_from_path(Path::new(raw_path))
        .filter(|o| (2..=8).contains(o))
        .unwrap_or(1)
}

pub(crate) fn ensure_raw_preview_sync(raw_path: &str) -> Result<String, String> {
    let cache_dir = std::env::temp_dir().join("image_select_cache").join("previews");
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;

    let cache_file = cache_dir.join(format!("v2_{}.jpg", cache_key_for_file(raw_path)));
    if cache_file.exists() {
        return Ok(cache_file.to_string_lossy().to_string());
    }

    let bytes = fs::read(raw_path).map_err(|e| format!("读取 RAW 失败: {}", e))?;
    if let Some(jpeg_slice) = extract_largest_embedded_jpeg(&bytes) {
        let orient = resolve_raw_orientation(raw_path, jpeg_slice);
        if (2..=8).contains(&orient) {
            if let Ok(decoded) = image::load_from_memory(jpeg_slice) {
                let oriented = media::apply_orientation_code(decoded, orient);
                let rgb = oriented.to_rgb8();
                let mut out = Vec::with_capacity(jpeg_slice.len().min(512 * 1024));
                let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90);
                if encoder
                    .write_image(rgb.as_raw(), rgb.width(), rgb.height(), ColorType::Rgb8.into())
                    .is_ok()
                {
                    fs::write(&cache_file, out).map_err(|e| format!("写入预览缓存失败: {}", e))?;
                    return Ok(cache_file.to_string_lossy().to_string());
                }
            }
        }
        fs::write(&cache_file, jpeg_slice).map_err(|e| format!("写入预览缓存失败: {}", e))?;
        return Ok(cache_file.to_string_lossy().to_string());
    }

    // Fallback to Windows Shell thumbnail if RAW has no standard embedded JPEG stream
    media::extract_shell_thumbnail(Path::new(raw_path), &cache_file)?;
    Ok(cache_file.to_string_lossy().to_string())
}

fn ensure_video_thumb_sync(path: &str, thumb_dir: &Path, thumb_file: &Path) -> Result<String, String> {
    if thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    fs::create_dir_all(thumb_dir).map_err(|e| e.to_string())?;
    if media::extract_shell_thumbnail(Path::new(path), thumb_file).is_ok() && thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    if let Ok(jpg) = video_ai::extract_video_first_frame_jpeg(Path::new(path), 420) {
        if fs::write(thumb_file, jpg).is_ok() && thumb_file.exists() {
            return Ok(thumb_file.to_string_lossy().to_string());
        }
    }
    let ffmpeg_bin = video_ai::find_tool_executable("ffmpeg")
        .unwrap_or_else(|| PathBuf::from("ffmpeg"));
    let mut cmd = std::process::Command::new(ffmpeg_bin);
    cmd.args([
        "-y",
        "-ss",
        "00:00:00",
        "-i",
        path,
        "-vframes",
        "1",
        "-vf",
        "scale=420:-1",
        &thumb_file.to_string_lossy(),
    ]);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(0x08000000);
    if cmd.status().map(|s| s.success()).unwrap_or(false) && thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    Err("无法生成视频缩略图".to_string())
}

fn read_prefix_bytes(path: &str, max_bytes: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let cap = (max_bytes as usize).min(6 * 1024 * 1024);
    let mut buf = Vec::with_capacity(cap.min(512 * 1024));
    file.take(max_bytes).read_to_end(&mut buf).ok()?;
    Some(buf)
}

fn ensure_thumbnail_sync(path: &str, is_raw: bool, is_video: bool) -> Result<String, String> {
    let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
    let thumb_file = thumb_cache_file(&thumb_dir, path, is_raw);
    if thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    fs::create_dir_all(&thumb_dir).map_err(|e| e.to_string())?;

    if is_video {
        return ensure_video_thumb_sync(path, &thumb_dir, &thumb_file);
    }

    // Fast path: Windows Shell WIC / macOS sips subsampled decoder (~7x faster & honors EXIF orientation)
    if !is_raw {
        if media::extract_shell_thumbnail(Path::new(path), &thumb_file).is_ok() {
            return Ok(thumb_file.to_string_lossy().to_string());
        }
        if let Ok(meta) = fs::metadata(path) {
            if meta.len() <= 180_000 {
                return Ok(path.to_string());
            }
        }
    }

    let source_bytes = if is_raw {
        // Fast header prefix read first (6MB) to avoid slurping full 40-80MB RAWs for embedded JPEGs
        if let Some(med) = read_prefix_bytes(path, 6 * 1024 * 1024)
            .and_then(|prefix| extract_medium_embedded_jpeg(&prefix).map(|s| s.to_vec()))
        {
            med
        } else if media::extract_shell_thumbnail(Path::new(path), &thumb_file).is_ok()
            && thumb_file.exists()
        {
            return Ok(thumb_file.to_string_lossy().to_string());
        } else {
            let raw_bytes = fs::read(path).map_err(|e| e.to_string())?;
            if let Some(med) = extract_medium_embedded_jpeg(&raw_bytes) {
                med.to_vec()
            } else {
                let preview_path = ensure_raw_preview_sync(path)?;
                fs::read(&preview_path).map_err(|e| e.to_string())?
            }
        }
    } else {
        fs::read(path).map_err(|e| e.to_string())?
    };

    let decoded = image::load_from_memory(&source_bytes)
        .map_err(|e| format!("解码图片失败: {}", e))?;
    let oriented = if is_raw {
        let orient = resolve_raw_orientation(path, &source_bytes);
        media::apply_orientation_code(decoded, orient)
    } else {
        media::apply_exif_orientation(decoded, &source_bytes)
    };

    let thumb = if oriented.width() > 420 || oriented.height() > 420 {
        oriented.resize(420, 420, FilterType::Triangle)
    } else {
        oriented
    };

    let mut out = Cursor::new(Vec::with_capacity(32_768));
    thumb
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .map_err(|e| format!("编码缩略图失败: {}", e))?;

    fs::write(&thumb_file, out.into_inner()).map_err(|e| format!("写入缩略图失败: {}", e))?;
    Ok(thumb_file.to_string_lossy().to_string())
}

#[tauri::command]
async fn get_thumbnail(path: String, is_raw: bool, is_video: bool) -> Result<String, String> {
    let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
    let thumb_file = thumb_cache_file(&thumb_dir, &path, is_raw);
    if thumb_file.exists() {
        return Ok(thumb_file.to_string_lossy().to_string());
    }

    let _prio = ActiveCountGuard::enter(&HIGH_PRIO_DECODES);
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || ensure_thumbnail_sync(&path, is_raw, is_video))
        .await
        .map_err(|e| format!("缩略图任务异常: {}", e))?
}

fn video_hover_preview_cache_file(cache_dir: &Path, path: &str) -> PathBuf {
    cache_dir.join(format!("v1_{}.mp4", cache_key_for_file(path)))
}

fn ensure_video_hover_preview_sync(path: &str) -> Result<String, String> {
    let cache_dir = std::env::temp_dir()
        .join("image_select_cache")
        .join("video_previews");
    let preview_file = video_hover_preview_cache_file(&cache_dir, path);
    if preview_file.is_file() {
        return Ok(preview_file.to_string_lossy().to_string());
    }
    let out = video_ai::generate_hover_video_proxy(Path::new(path), &preview_file)?;
    Ok(out.to_string_lossy().to_string())
}

#[tauri::command]
async fn get_video_hover_preview(path: String) -> Result<String, String> {
    let cache_dir = std::env::temp_dir()
        .join("image_select_cache")
        .join("video_previews");
    let preview_file = video_hover_preview_cache_file(&cache_dir, &path);
    if preview_file.is_file() {
        return Ok(preview_file.to_string_lossy().to_string());
    }

    let _permit = video_preview_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || ensure_video_hover_preview_sync(&path))
        .await
        .map_err(|e| format!("视频悬停预览生成异常: {}", e))?
}

fn collect_exif_batches(
    pending: &mut Vec<(String, db::ExifCacheUpdate, ExifPatchPayload)>,
) -> (HashMap<String, Vec<db::ExifCacheUpdate>>, Vec<ExifPatchPayload>) {
    let mut by_root: HashMap<String, Vec<db::ExifCacheUpdate>> = HashMap::new();
    let mut patches: Vec<ExifPatchPayload> = Vec::with_capacity(pending.len());
    for (root, upd, patch) in pending.drain(..) {
        by_root.entry(root).or_default().push(upd);
        patches.push(patch);
    }
    (by_root, patches)
}

async fn flush_exif_updates_by_root_async(
    app: &tauri::AppHandle,
    session_id: u64,
    pending: &mut Vec<(String, db::ExifCacheUpdate, ExifPatchPayload)>,
) {
    if pending.is_empty() {
        return;
    }
    let (by_root, patches) = collect_exif_batches(pending);
    if !patches.is_empty() && PREWARM_SESSION_ID.load(Ordering::Relaxed) == session_id {
        let _ = app.emit("exif-batch-ready", ExifBatchPayload { session_id, patches });
    }
    let _ = spawn_blocking(move || {
        for (root, list) in by_root {
            let _ = db::update_exif_cache(Path::new(&root), &list);
        }
    })
    .await;
}

#[tauri::command]
fn cancel_folder_prewarm() {
    PREWARM_SESSION_ID.fetch_add(1, Ordering::SeqCst);
}

#[tauri::command]
async fn start_folder_prewarm(
    app: tauri::AppHandle,
    session_id: u64,
    items: Vec<PrewarmItem>,
) -> Result<(), String> {
    PREWARM_SESSION_ID.store(session_id, Ordering::SeqCst);

    tauri::async_runtime::spawn(async move {
        let total = items.len();
        if total == 0 {
            if PREWARM_SESSION_ID.load(Ordering::Relaxed) == session_id {
                let _ = app.emit(
                    "prewarm-progress",
                    PrewarmProgressPayload {
                        session_id,
                        loaded: 0,
                        total: 0,
                        done: true,
                        thumb_entries: Vec::new(),
                    },
                );
            }
            return;
        }

        let partition_res = spawn_blocking(move || {
            let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
            let video_preview_dir = std::env::temp_dir()
                .join("image_select_cache")
                .join("video_previews");
            let mut cached_thumbs: Vec<(String, String)> = Vec::new();
            let mut cached_video_previews: Vec<(String, String)> = Vec::new();
            let mut pending_video_previews: Vec<String> = Vec::new();
            let mut work_items: Vec<(PrewarmItem, Option<String>, bool, bool, bool)> = Vec::new();
            let mut pending_thumb_total = 0usize;

            for item in items {
                if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                    return None;
                }
                let is_video = item.media_type == "video";
                let src_opt = if is_video {
                    item.video_path.clone()
                } else {
                    item.jpg_path.clone().or_else(|| item.raw_path.clone())
                };
                let is_raw = !is_video && item.jpg_path.is_none() && item.raw_path.is_some();

                let mut thumb_cached = false;
                if let Some(ref src) = src_opt {
                    let thumb_file = thumb_cache_file(&thumb_dir, src, is_raw);
                    if thumb_file.exists() {
                        thumb_cached = true;
                        cached_thumbs.push((src.clone(), thumb_file.to_string_lossy().to_string()));
                    }
                    if is_video {
                        let vp_file = video_hover_preview_cache_file(&video_preview_dir, src);
                        if vp_file.is_file() {
                            cached_video_previews
                                .push((src.clone(), vp_file.to_string_lossy().to_string()));
                        } else {
                            pending_video_previews.push(src.clone());
                        }
                    }
                } else {
                    thumb_cached = true;
                }

                if !thumb_cached {
                    pending_thumb_total += 1;
                }
                if !thumb_cached || (item.needs_exif && src_opt.is_some()) {
                    work_items.push((item, src_opt, is_raw, is_video, thumb_cached));
                }
            }

            Some((
                cached_thumbs,
                work_items,
                pending_thumb_total,
                cached_video_previews,
                pending_video_previews,
            ))
        })
        .await;

        let Some((
            cached_thumbs,
            work_items,
            pending_thumb_total,
            cached_video_previews,
            pending_video_previews,
        )) = partition_res.ok().flatten()
        else {
            return;
        };

        if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
            return;
        }

        if !cached_video_previews.is_empty() {
            for chunk in cached_video_previews.chunks(200) {
                if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                    return;
                }
                let _ = app.emit(
                    "video-preview-ready",
                    VideoPreviewBatchPayload {
                        session_id,
                        entries: chunk.to_vec(),
                    },
                );
            }
        }

        if !pending_video_previews.is_empty() {
            let app_video = app.clone();
            tauri::async_runtime::spawn(async move {
                for src in pending_video_previews {
                    if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                        return;
                    }
                    for _ in 0..8 {
                        if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                            return;
                        }
                        if HIGH_PRIO_DECODES.load(Ordering::Relaxed) == 0 {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(40)).await;
                    }
                    if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                        return;
                    }
                    let Ok(permit) = video_preview_semaphore().clone().acquire_owned().await else {
                        return;
                    };
                    if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                        drop(permit);
                        return;
                    }
                    let src_cloned = src.clone();
                    let out = spawn_blocking(move || ensure_video_hover_preview_sync(&src_cloned)).await;
                    drop(permit);
                    if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                        return;
                    }
                    if let Ok(Ok(preview_path)) = out {
                        let _ = app_video.emit(
                            "video-preview-ready",
                            VideoPreviewBatchPayload {
                                session_id,
                                entries: vec![(src, preview_path)],
                            },
                        );
                    }
                }
            });
        }

        let mut loaded_count = 0usize;
        if cached_thumbs.is_empty() {
            let _ = app.emit(
                "prewarm-progress",
                PrewarmProgressPayload {
                    session_id,
                    loaded: 0,
                    total: pending_thumb_total,
                    done: pending_thumb_total == 0,
                    thumb_entries: Vec::new(),
                },
            );
        } else {
            let chunks: Vec<Vec<(String, String)>> =
                cached_thumbs.chunks(300).map(|c| c.to_vec()).collect();
            let last_idx = chunks.len().saturating_sub(1);
            for (ci, chunk) in chunks.into_iter().enumerate() {
                if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                    return;
                }
                let _ = app.emit(
                    "prewarm-progress",
                    PrewarmProgressPayload {
                        session_id,
                        loaded: 0,
                        total: pending_thumb_total,
                        done: pending_thumb_total == 0 && ci == last_idx,
                        thumb_entries: chunk,
                    },
                );
            }
        }

        if work_items.is_empty() {
            return;
        }

        let workers = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 4))
            .unwrap_or(2);
        let bg_sem = Arc::new(Semaphore::new(workers));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(
            bool,
            Option<(String, String)>,
            Option<(String, db::ExifCacheUpdate, ExifPatchPayload)>,
        )>();

        // Decouple producer from consumer so rx.recv() streams real-time progress immediately
        let producer_tx = tx.clone();
        drop(tx);
        tauri::async_runtime::spawn(async move {
            for (item, src_opt, is_raw, is_video, already_thumb_cached) in work_items {
                if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                    break;
                }
                let Ok(permit) = bg_sem.clone().acquire_owned().await else {
                    break;
                };
                if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                    drop(permit);
                    break;
                }

                let worker_tx = producer_tx.clone();
                tauri::async_runtime::spawn(async move {
                    let _p = permit;
                    for _ in 0..5 {
                        if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                            return;
                        }
                        if HIGH_PRIO_DECODES.load(Ordering::Relaxed) == 0 {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(12)).await;
                    }
                    if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                        return;
                    }

                    let res = spawn_blocking(move || {
                        let thumb_pair = if !already_thumb_cached {
                            if let Some(ref src) = src_opt {
                                ensure_thumbnail_sync(src, is_raw, is_video)
                                    .ok()
                                    .map(|tp| (src.clone(), tp))
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        let exif_out = if item.needs_exif {
                            if let Some(ref src) = src_opt {
                                if is_video {
                                    let vmeta = video_ai::read_video_metadata_fast(Path::new(src));
                                    if vmeta.camera.is_some() || vmeta.date_taken.is_some() {
                                        let upd = db::ExifCacheUpdate {
                                            id: item.id.clone(),
                                            camera: vmeta.camera.clone(),
                                            lens: None,
                                            focal_length: None,
                                            date_taken: vmeta.date_taken.clone(),
                                        };
                                        let patch = ExifPatchPayload {
                                            id: item.id,
                                            camera: vmeta.camera,
                                            lens: None,
                                            focal_length: None,
                                            date_taken: vmeta.date_taken,
                                        };
                                        Some((item.root_dir, upd, patch))
                                    } else {
                                        None
                                    }
                                } else {
                                    let info = media::read_exif_header_fast(src);
                                    let upd = db::ExifCacheUpdate {
                                        id: item.id.clone(),
                                        camera: info.camera.clone(),
                                        lens: info.lens.clone(),
                                        focal_length: info.focal_length.clone(),
                                        date_taken: info.date_taken.clone(),
                                    };
                                    let patch = ExifPatchPayload {
                                        id: item.id,
                                        camera: info.camera,
                                        lens: info.lens,
                                        focal_length: info.focal_length,
                                        date_taken: info.date_taken,
                                    };
                                    Some((item.root_dir, upd, patch))
                                }
                            } else {
                                None
                            }
                        } else {
                            None
                        };

                        (!already_thumb_cached, thumb_pair, exif_out)
                    })
                    .await;

                    if let Ok(payload) = res {
                        let _ = worker_tx.send(payload);
                    } else if !already_thumb_cached {
                        let _ = worker_tx.send((true, None, None));
                    }
                });
            }
            drop(producer_tx);
        });

        let mut pending_thumbs: Vec<(String, String)> = Vec::new();
        let mut pending_exif: Vec<(String, db::ExifCacheUpdate, ExifPatchPayload)> = Vec::new();
        let mut since_last_emit = 0usize;
        let mut first_tick_emitted = false;
        let mut last_emit = Instant::now();
        let mut last_exif_flush = Instant::now();

        while let Some((counts_for_thumb, thumb_pair, exif_out)) = rx.recv().await {
            if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
                return;
            }
            if counts_for_thumb && pending_thumb_total > 0 {
                loaded_count = (loaded_count + 1).min(pending_thumb_total);
                since_last_emit += 1;
            }
            if let Some(tp) = thumb_pair {
                pending_thumbs.push(tp);
            }
            if let Some(ex) = exif_out {
                pending_exif.push(ex);
            }

            if pending_exif.len() >= 48
                || (!pending_exif.is_empty() && last_exif_flush.elapsed() >= Duration::from_millis(600))
            {
                flush_exif_updates_by_root_async(&app, session_id, &mut pending_exif).await;
                last_exif_flush = Instant::now();
            }
            if pending_thumb_total > 0 {
                let should_emit = (!first_tick_emitted
                    && (since_last_emit > 0 || !pending_thumbs.is_empty()))
                    || since_last_emit >= 12
                    || pending_thumbs.len() >= 12
                    || ((since_last_emit > 0 || !pending_thumbs.is_empty())
                        && last_emit.elapsed() >= Duration::from_millis(120));
                if should_emit {
                    let batch = std::mem::take(&mut pending_thumbs);
                    let _ = app.emit(
                        "prewarm-progress",
                        PrewarmProgressPayload {
                            session_id,
                            loaded: loaded_count,
                            total: pending_thumb_total,
                            done: false,
                            thumb_entries: batch,
                        },
                    );
                    since_last_emit = 0;
                    first_tick_emitted = true;
                    last_emit = Instant::now();
                }
            }
        }

        if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
            return;
        }
        flush_exif_updates_by_root_async(&app, session_id, &mut pending_exif).await;
        if PREWARM_SESSION_ID.load(Ordering::Relaxed) != session_id {
            return;
        }
        if pending_thumb_total > 0 {
            let _ = app.emit(
                "prewarm-progress",
                PrewarmProgressPayload {
                    session_id,
                    loaded: pending_thumb_total,
                    total: pending_thumb_total,
                    done: true,
                    thumb_entries: std::mem::take(&mut pending_thumbs),
                },
            );
        }
    });

    Ok(())
}

#[tauri::command]
async fn check_paths_exist(paths: Vec<String>) -> Result<HashMap<String, bool>, String> {
    spawn_blocking(move || {
        let mut out = HashMap::new();
        for p in paths {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                out.insert(p.clone(), Path::new(trimmed).is_dir());
            }
        }
        out
    })
    .await
    .map_err(|e| format!("检查路径异常: {}", e))
}

#[tauri::command]
async fn inspect_relocate_target(new_path: String) -> Result<RelocateInspectResult, String> {
    spawn_blocking(move || {
        let root = Path::new(new_path.trim());
        if !root.is_dir() {
            return Ok(RelocateInspectResult {
                exists: false,
                has_db: false,
                media_count: 0,
            });
        }
        let has_db = root.join(".image_select.db").exists();
        let mut media_count = 0usize;
        for entry in WalkDir::new(root).max_depth(2).into_iter().filter_map(|e| e.ok()) {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            if let Some(ext) = p.extension().and_then(|e| e.to_str()) {
                if is_ext_in(ext, IMAGE_EXTS) || is_ext_in(ext, RAW_EXTS) || is_ext_in(ext, VIDEO_EXTS) {
                    media_count += 1;
                }
            }
        }
        Ok(RelocateInspectResult {
            exists: true,
            has_db,
            media_count,
        })
    })
    .await
    .map_err(|e| format!("检测目标目录异常: {}", e))?
}

pub(crate) fn relocate_library_paths(store: &mut library::LibraryStore, old_path: &str, new_path: &str) {
    let old_key = norm_dedup_key(old_path);
    let new_key = norm_dedup_key(new_path);
    if old_key.is_empty() || new_key.is_empty() || old_key == new_key {
        return;
    }

    // Relocate history entries with dedup/merge if new_path already exists
    let mut old_hist_idx: Option<usize> = None;
    let mut new_hist_idx: Option<usize> = None;
    for (idx, h) in store.history.iter().enumerate() {
        let k = norm_dedup_key(&h.path);
        if k == old_key && old_hist_idx.is_none() {
            old_hist_idx = Some(idx);
        } else if k == new_key && new_hist_idx.is_none() {
            new_hist_idx = Some(idx);
        }
    }
    let rewrite_opt_id = |opt: &Option<String>| -> Option<String> {
        opt.as_ref().map(|id| {
            db::rewrite_path_prefix(id, old_path, new_path).unwrap_or_else(|| id.clone())
        })
    };

    match (old_hist_idx, new_hist_idx) {
        (Some(oi), Some(ni)) => {
            let old_entry = store.history[oi].clone();
            let target = &mut store.history[ni];
            if target.note.trim().is_empty() && !old_entry.note.trim().is_empty() {
                target.note = old_entry.note;
            }
            target.last_opened_ms = target.last_opened_ms.max(old_entry.last_opened_ms);
            if target.total == 0 && old_entry.total > 0 {
                target.total = old_entry.total;
                target.reviewed = old_entry.reviewed;
                target.kept = old_entry.kept;
            }
            if target.last_item_id.is_none() && old_entry.last_item_id.is_some() {
                target.last_item_id = rewrite_opt_id(&old_entry.last_item_id);
                target.last_item_name = old_entry.last_item_name;
            }
            store.history.remove(oi);
        }
        (Some(oi), None) => {
            store.history[oi].path = new_path.to_string();
            store.history[oi].last_item_id = rewrite_opt_id(&store.history[oi].last_item_id);
        }
        _ => {}
    }

    // Relocate all matching folder references across every project
    for proj in &mut store.projects {
        proj.last_item_id = rewrite_opt_id(&proj.last_item_id);
        let mut seen_new = false;
        let mut carried_note = String::new();
        for f in &proj.folders {
            let k = norm_dedup_key(&f.path);
            if k == new_key {
                seen_new = true;
            } else if k == old_key && !f.note.trim().is_empty() {
                carried_note = f.note.clone();
            }
        }
        if seen_new {
            if !carried_note.is_empty() {
                for f in &mut proj.folders {
                    if norm_dedup_key(&f.path) == new_key && f.note.trim().is_empty() {
                        f.note = carried_note.clone();
                    }
                }
            }
            proj.folders.retain(|f| norm_dedup_key(&f.path) != old_key);
        } else {
            for f in &mut proj.folders {
                if norm_dedup_key(&f.path) == old_key {
                    f.path = new_path.to_string();
                }
            }
        }
    }
}

#[tauri::command]
async fn relocate_folder_path(
    app: tauri::AppHandle,
    old_path: String,
    new_path: String,
) -> Result<RelocateFolderResult, String> {
    let new_trimmed = new_path.trim().to_string();
    let old_trimmed = old_path.trim().to_string();
    let root = Path::new(&new_trimmed);
    if !root.is_dir() {
        return Err(format!("所选重定向目标不是有效文件夹: {}", new_trimmed));
    }

    let old_for_db = old_trimmed.clone();
    let new_for_db = new_trimmed.clone();
    let migrated_db_rows = spawn_blocking(move || {
        db::migrate_root_path(Path::new(&new_for_db), Some(&old_for_db))
    })
    .await
    .map_err(|e| format!("迁移目录数据库异常: {}", e))??;

    let old_for_lib = old_trimmed.clone();
    let new_for_lib = new_trimmed.clone();
    let updated_library = spawn_blocking(move || {
        let mut store = library::load_library_sync(&app)?;
        relocate_library_paths(&mut store, &old_for_lib, &new_for_lib);
        library::save_library_sync(&app, &store)?;
        Ok::<library::LibraryStore, String>(store)
    })
    .await
    .map_err(|e| format!("更新项目库路径异常: {}", e))??;

    Ok(RelocateFolderResult {
        old_path: old_trimmed,
        new_path: new_trimmed,
        migrated_db_rows,
        updated_library,
    })
}

pub(crate) fn get_media_details_sync(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
    video_path: Option<&str>,
) -> Result<media::MediaDetails, String> {
    if let Some(vid) = video_path {
        let thumb_dir = std::env::temp_dir().join("image_select_cache").join("thumbs");
        let thumb_file = thumb_dir.join(format!("v2_{}.jpg", cache_key_for_file(vid)));
        let thumb_src = if thumb_file.exists() {
            Some(thumb_file.to_string_lossy().to_string())
        } else {
            ensure_video_thumb_sync(vid, &thumb_dir, &thumb_file).ok()
        };
        let histogram = thumb_src
            .as_deref()
            .and_then(media::compute_histogram_from_path);
        let vmeta = video_ai::read_video_metadata_full(Path::new(vid));
        let mut exif = media::ExifInfo::default();
        exif.camera = vmeta.camera;
        exif.date_taken = vmeta.date_taken;
        exif.dimensions = match (vmeta.width, vmeta.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{} × {}", w, h)),
            _ => None,
        };
        return Ok(media::MediaDetails {
            exif,
            histogram,
            focus: None,
        });
    }

    let exif_src = jpg_path.or(raw_path);
    let exif = exif_src.map(media::read_exif_info).unwrap_or_default();
    let focus = focus::extract_focus_overlay(jpg_path, raw_path);

    // Compute histogram from cached thumbnail/preview for speed
    let hist_src = if let Some(jpg) = jpg_path {
        let thumb_file = std::env::temp_dir()
            .join("image_select_cache")
            .join("thumbs")
            .join(format!("v2_{}.jpg", cache_key_for_file(jpg)));
        if thumb_file.exists() {
            Some(thumb_file.to_string_lossy().to_string())
        } else {
            Some(jpg.to_string())
        }
    } else if let Some(raw) = raw_path {
        ensure_raw_preview_sync(raw).ok()
    } else {
        None
    };

    let histogram = hist_src
        .as_deref()
        .and_then(media::compute_histogram_from_path);

    Ok(media::MediaDetails {
        exif,
        histogram,
        focus,
    })
}

#[tauri::command]
async fn get_media_details(
    jpg_path: Option<String>,
    raw_path: Option<String>,
    video_path: Option<String>,
) -> Result<media::MediaDetails, String> {
    spawn_blocking(move || {
        get_media_details_sync(
            jpg_path.as_deref(),
            raw_path.as_deref(),
            video_path.as_deref(),
        )
    })
    .await
    .map_err(|e| format!("读取媒体信息异常: {}", e))?
}

/// Scans a RAW binary buffer for embedded JPEG streams (SOI FF D8 FF ... EOI FF D9).
/// When `prefer_medium` is true, prefers a medium stream (~80KB-1.5MB) ideal for thumbnails.
fn extract_embedded_jpeg(data: &[u8], prefer_medium: bool) -> Option<&[u8]> {
    let mut medium: Option<&[u8]> = None;
    let mut largest: Option<&[u8]> = None;
    let mut i = 0;
    let len = data.len();

    while i + 3 < len {
        if let Some(pos) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
            let start = i + pos;
            if start + 3 < len && matches!(data[start + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xFE) {
                if let Some(end_rel) = data[start + 4..].windows(2).position(|w| w == [0xFF, 0xD9]) {
                    let end = start + 4 + end_rel + 2;
                    let candidate = &data[start..end];
                    if candidate.len() >= 30_000 {
                        if largest.map_or(true, |b| candidate.len() > b.len()) {
                            largest = Some(candidate);
                        }
                        if prefer_medium && (80_000..=1_500_000).contains(&candidate.len()) {
                            if medium.map_or(true, |m| candidate.len() > m.len()) {
                                medium = Some(candidate);
                            }
                        }
                    }
                    i = end;
                    continue;
                } else {
                    break;
                }
            }
            i = start + 3;
        } else {
            break;
        }
    }

    if prefer_medium {
        medium.or(largest)
    } else {
        largest
    }
}

fn extract_medium_embedded_jpeg(data: &[u8]) -> Option<&[u8]> {
    extract_embedded_jpeg(data, true)
}

fn extract_largest_embedded_jpeg(data: &[u8]) -> Option<&[u8]> {
    extract_embedded_jpeg(data, false)
}

pub(crate) fn unique_dest_path(dest_dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }

    let p = Path::new(file_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");

    for idx in 1..10000 {
        let new_name = if ext.is_empty() {
            format!("{}_{}", stem, idx)
        } else {
            format!("{}_{}.{}", stem, idx, ext)
        };
        let next = dest_dir.join(new_name);
        if !next.exists() {
            return next;
        }
    }
    candidate
}

fn transfer_file(src: &Path, dest_dir: &Path, is_move: bool) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目录失败: {}", e))?;
    let file_name = src.file_name().ok_or_else(|| "无效文件名".to_string())?;
    let dest = unique_dest_path(dest_dir, file_name);

    if is_move {
        if fs::rename(src, &dest).is_err() {
            fs::copy(src, &dest).map_err(|e| format!("复制失败: {}", e))?;
            fs::remove_file(src).map_err(|e| format!("删除原文件失败: {}", e))?;
        }
    } else {
        fs::copy(src, &dest).map_err(|e| format!("复制失败: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
fn cancel_extract() {
    EXTRACT_CANCELLED.store(true, Ordering::SeqCst);
}

pub(crate) fn sanitize_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "未分类".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_extract_dest(
    target_root: &Path,
    root_dir: &str,
    item: &ExtractItem,
    folder_layout: &str,
    type_subdir: &str,
    prefix_root_name: bool,
) -> PathBuf {
    match folder_layout {
        "by_type" => target_root.join(type_subdir),
        "by_tag" => {
            let folder = item
                .tags
                .first()
                .map(|t| sanitize_folder_name(t))
                .unwrap_or_else(|| "未打标签".to_string());
            target_root.join(folder)
        }
        "preserve_rel" => {
            let base_root = if prefix_root_name {
                let root_name = Path::new(root_dir)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(sanitize_folder_name)
                    .unwrap_or_else(|| "Folder".to_string());
                target_root.join(root_name)
            } else {
                target_root.to_path_buf()
            };
            if let Ok(rel) = Path::new(&item.dir_path).strip_prefix(Path::new(root_dir)) {
                if !rel.as_os_str().is_empty() {
                    return base_root.join(rel);
                }
            }
            base_root
        }
        _ => target_root.to_path_buf(),
    }
}

pub(crate) fn extract_kept_files_sync(
    app: Option<&tauri::AppHandle>,
    items: Vec<ExtractItem>,
    root_dir: &str,
    target_dir: &str,
    mode: &str,
    raw_option: &str,
    folder_layout: &str,
) -> Result<ExtractResult, String> {
    let target_root = Path::new(target_dir);
    fs::create_dir_all(target_root).map_err(|e| format!("无法创建目标目录: {}", e))?;

    let is_move = mode == "move";
    let total = items.len();
    let multi_root = {
        let mut roots = std::collections::HashSet::new();
        for it in &items {
            let r = if it.root_dir.is_empty() {
                root_dir
            } else {
                it.root_dir.as_str()
            };
            if !r.is_empty() {
                roots.insert(r.trim_end_matches(['/', '\\']).to_lowercase());
            }
        }
        roots.len() > 1
    };

    let mut result = ExtractResult {
        extracted_images: 0,
        extracted_raws: 0,
        extracted_videos: 0,
        cancelled: false,
        errors: Vec::new(),
    };

    for (idx, item) in items.into_iter().enumerate() {
        if EXTRACT_CANCELLED.load(Ordering::SeqCst) {
            result.cancelled = true;
            break;
        }

        let item_root = if item.root_dir.is_empty() {
            root_dir
        } else {
            item.root_dir.as_str()
        };

        let display_path = item
            .jpg_path
            .as_deref()
            .or(item.raw_path.as_deref())
            .or(item.video_path.as_deref())
            .unwrap_or("");
        let file_name = Path::new(display_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();

        if let Some(handle) = app {
            let _ = handle.emit(
                "extract-progress",
                ExtractProgress {
                    current: idx + 1,
                    total,
                    file_name,
                },
            );
        }

        if let Some(jpg) = &item.jpg_path {
            if raw_option != "raw_only" {
                let dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    "JPG",
                    multi_root,
                );
                match transfer_file(Path::new(jpg), &dest_dir, is_move) {
                    Ok(_) => result.extracted_images += 1,
                    Err(e) => result.errors.push(format!("{}: {}", jpg, e)),
                }
            }
        }

        if let Some(raw) = &item.raw_path {
            if raw_option != "jpg_only" {
                let dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    "RAW",
                    multi_root,
                );
                match transfer_file(Path::new(raw), &dest_dir, is_move) {
                    Ok(_) => result.extracted_raws += 1,
                    Err(e) => result.errors.push(format!("{}: {}", raw, e)),
                }
            }
        }

        if let Some(vid) = &item.video_path {
            let dest_dir = resolve_extract_dest(
                target_root,
                item_root,
                &item,
                folder_layout,
                "Video",
                multi_root,
            );
            match transfer_file(Path::new(vid), &dest_dir, is_move) {
                Ok(_) => result.extracted_videos += 1,
                Err(e) => result.errors.push(format!("{}: {}", vid, e)),
            }
        }

        if let Some(xmp_src) = xmp::xmp_path_for(
            item.jpg_path.as_deref(),
            item.raw_path.as_deref(),
            item.video_path.as_deref(),
        ) {
            if xmp_src.exists() {
                let type_sub = if item.raw_path.is_some() && raw_option != "jpg_only" {
                    "RAW"
                } else if item.jpg_path.is_some() {
                    "JPG"
                } else {
                    "Video"
                };
                let xmp_dest_dir = resolve_extract_dest(
                    target_root,
                    item_root,
                    &item,
                    folder_layout,
                    type_sub,
                    multi_root,
                );
                let _ = transfer_file(&xmp_src, &xmp_dest_dir, is_move);
            }
        }
    }

    Ok(result)
}

#[tauri::command]
async fn extract_kept_files(
    app: tauri::AppHandle,
    items: Vec<ExtractItem>,
    root_dir: String,
    target_dir: String,
    mode: String,
    raw_option: String,
    folder_layout: String,
) -> Result<ExtractResult, String> {
    EXTRACT_CANCELLED.store(false, Ordering::SeqCst);

    spawn_blocking(move || {
        extract_kept_files_sync(
            Some(&app),
            items,
            &root_dir,
            &target_dir,
            &mode,
            &raw_option,
            &folder_layout,
        )
    })
    .await
    .map_err(|e| format!("提取任务异常: {}", e))?
}

#[tauri::command]
async fn prefetch_raw_previews(paths: Vec<String>) -> Result<(), String> {
    for p in paths.into_iter().take(12) {
        let permit = match decode_semaphore().clone().acquire_owned().await {
            Ok(perm) => perm,
            Err(_) => break,
        };
        tauri::async_runtime::spawn_blocking(move || {
            let _p = permit;
            let _ = ensure_raw_preview_sync(&p);
        });
    }
    Ok(())
}

#[tauri::command]
async fn get_cache_stats() -> Result<CacheStats, String> {
    spawn_blocking(|| {
        let cache_root = std::env::temp_dir().join("image_select_cache");
        if !cache_root.exists() {
            return Ok(CacheStats {
                total_bytes: 0,
                file_count: 0,
            });
        }
        let mut total_bytes = 0u64;
        let mut file_count = 0usize;
        for entry in WalkDir::new(&cache_root).into_iter().filter_map(|e| e.ok()) {
            if entry.path().is_file() {
                if let Ok(meta) = entry.metadata() {
                    total_bytes += meta.len();
                    file_count += 1;
                }
            }
        }
        Ok(CacheStats {
            total_bytes,
            file_count,
        })
    })
    .await
    .map_err(|e| format!("读取缓存信息失败: {}", e))?
}

#[tauri::command]
async fn clear_cache() -> Result<(), String> {
    spawn_blocking(|| {
        let cache_root = std::env::temp_dir().join("image_select_cache");
        if cache_root.exists() {
            fs::remove_dir_all(&cache_root).map_err(|e| format!("清理缓存失败: {}", e))?;
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("清理缓存异常: {}", e))?
}

#[allow(dead_code)]
pub(crate) fn encode_ps_utf16le_base64(script: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::with_capacity(script.len() * 2);
    for unit in script.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 { chunk[1] as usize } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as usize } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 { TABLE[(triple >> 6) & 0x3F] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[triple & 0x3F] as char } else { '=' });
    }
    out
}

#[cfg(target_os = "windows")]
fn open_win32_dialog(
    owner: Option<isize>,
    title: &str,
    pick_folders: bool,
    filters: &[(&str, &str)],
) -> Result<Option<String>, String> {
    use std::ffi::c_void;
    use windows::core::{HRESULT, PCWSTR};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    unsafe {
        let hr_init = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = hr_init.is_ok();

        let res = (|| -> Result<Option<String>, String> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
                .map_err(|e| format!("打开系统选择器失败: {}", e))?;

            let mut flags = FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
            if pick_folders {
                flags |= FOS_PICKFOLDERS;
            } else {
                flags |= FOS_FILEMUSTEXIST;
            }
            let opts = dialog.GetOptions().unwrap_or_default();
            let _ = dialog.SetOptions(opts | flags);

            // Keep wide buffers alive through dialog.Show()
            let owned_pairs: Vec<(Vec<u16>, Vec<u16>)> = filters
                .iter()
                .map(|(n, s)| {
                    (
                        n.encode_utf16().chain(std::iter::once(0)).collect(),
                        s.encode_utf16().chain(std::iter::once(0)).collect(),
                    )
                })
                .collect();
            if !owned_pairs.is_empty() {
                let specs: Vec<COMDLG_FILTERSPEC> = owned_pairs
                    .iter()
                    .map(|(n, s)| COMDLG_FILTERSPEC {
                        pszName: PCWSTR(n.as_ptr()),
                        pszSpec: PCWSTR(s.as_ptr()),
                    })
                    .collect();
                let _ = dialog.SetFileTypes(&specs);
                let _ = dialog.SetFileTypeIndex(1);
            }

            let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = dialog.SetTitle(PCWSTR(title_wide.as_ptr()));

            let owner_hwnd = owner
                .filter(|&h| h != 0)
                .map(|h| HWND(h as *mut c_void));

            let cancelled_hr = HRESULT::from_win32(ERROR_CANCELLED.0);
            match dialog.Show(owner_hwnd) {
                Ok(()) => {
                    let item = dialog
                        .GetResult()
                        .map_err(|e| format!("获取所选路径失败: {}", e))?;
                    let pwstr = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| format!("读取路径失败: {}", e))?;
                    let path_str = pwstr.to_string().unwrap_or_default();
                    CoTaskMemFree(Some(pwstr.0 as *const c_void));
                    let trimmed = path_str.trim().to_string();
                    if trimmed.is_empty() {
                        Ok(None)
                    } else {
                        Ok(Some(trimmed))
                    }
                }
                Err(e) if e.code() == cancelled_hr => Ok(None),
                Err(e) => Err(format!("文件选择框异常: {}", e)),
            }
        })();

        if should_uninit {
            CoUninitialize();
        }
        res
    }
}

#[cfg(target_os = "macos")]
fn pick_scope_file_macos(title: &str) -> Result<Option<String>, String> {
    let script = "on run argv\ntry\nreturn POSIX path of (choose file with prompt (item 1 of argv) of type {\"org.openxmlformats.wordprocessingml.document\", \"public.plain-text\", \"net.daringfireball.markdown\", \"public.comma-separated-values-text\"})\non error number -128\nreturn \"\"\nend try\nend run";
    let output = std::process::Command::new("osascript")
        .args(["-e", script, title])
        .output()
        .map_err(|e| format!("打开 macOS 文件选择器失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("选择文件失败: {}", stderr.trim()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        Ok(None)
    } else {
        Ok(Some(raw))
    }
}

#[tauri::command]
async fn pick_scope_file(window: tauri::Window, title: String) -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let owner = window.hwnd().ok().map(|h| h.0 as isize);
        spawn_blocking(move || {
            open_win32_dialog(
                owner,
                &title,
                false,
                &[
                    ("标签范围文档 (Word / TXT / MD / CSV)", "*.docx;*.txt;*.md;*.csv"),
                    ("所有文件", "*.*"),
                ],
            )
        })
        .await
        .map_err(|e| format!("选择文件异常: {}", e))?
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        spawn_blocking(move || pick_scope_file_macos(&title))
            .await
            .map_err(|e| format!("选择文件异常: {}", e))?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, title);
        Err("当前系统暂不支持文件选择框".to_string())
    }
}

#[cfg(target_os = "macos")]
fn pick_folder_macos(title: &str) -> Result<Option<String>, String> {
    let script = "on run argv\ntry\nreturn POSIX path of (choose folder with prompt (item 1 of argv))\non error number -128\nreturn \"\"\nend try\nend run";
    let output = std::process::Command::new("osascript")
        .args(["-e", script, title])
        .output()
        .map_err(|e| format!("打开 macOS 文件夹选择器失败: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("选择文件夹失败: {}", stderr.trim()));
    }
    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return Ok(None);
    }
    let cleaned = if raw == "/" {
        raw
    } else {
        raw.trim_end_matches('/').to_string()
    };
    Ok(Some(cleaned))
}

#[tauri::command]
async fn pick_folder(window: tauri::Window, title: String) -> Result<Option<String>, String> {
    #[cfg(target_os = "windows")]
    {
        let owner = window.hwnd().ok().map(|h| h.0 as isize);
        spawn_blocking(move || open_win32_dialog(owner, &title, true, &[]))
            .await
            .map_err(|e| format!("选择文件夹异常: {}", e))?
    }
    #[cfg(target_os = "macos")]
    {
        let _ = window;
        spawn_blocking(move || pick_folder_macos(&title))
            .await
            .map_err(|e| format!("选择文件夹异常: {}", e))?
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, title);
        Err("当前系统暂不支持目录选择框".to_string())
    }
}

#[tauri::command]
async fn copy_files_to_clipboard(paths: Vec<String>) -> Result<(), String> {
    if paths.is_empty() {
        return Err("没有可复制的文件".to_string());
    }
    spawn_blocking(move || {
        #[cfg(target_os = "windows")]
        {
            let joined: Vec<String> = paths
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .map(|p| format!("'{}'", p.replace('\'', "''")))
                .collect();
            if joined.is_empty() {
                return Err("目标文件不存在".to_string());
            }
            let script = format!(
                "Add-Type -AssemblyName System.Windows.Forms; $c = New-Object System.Collections.Specialized.StringCollection; @({}) | ForEach-Object {{ [void]$c.Add($_) }}; [System.Windows.Forms.Clipboard]::SetFileDropList($c)",
                joined.join(",")
            );
            let encoded = encode_ps_utf16le_base64(&script);
            let mut cmd = std::process::Command::new("powershell");
            cmd.args(["-NoProfile", "-STA", "-EncodedCommand", &encoded]);
            cmd.creation_flags(0x08000000);
            let status = cmd
                .status()
                .map_err(|e| format!("调用剪贴板失败: {}", e))?;
            if status.success() {
                Ok(())
            } else {
                Err("写入剪贴板失败".to_string())
            }
        }
        #[cfg(target_os = "macos")]
        {
            let valid: Vec<String> = paths
                .into_iter()
                .filter(|p| Path::new(p).exists())
                .collect();
            if valid.is_empty() {
                return Err("目标文件不存在".to_string());
            }
            let jxa = "ObjC.import('AppKit'); function run(argv) { const arr = $.NSMutableArray.alloc.init; for (let i = 0; i < argv.length; i++) { arr.addObject($.NSURL.fileURLWithPath($(argv[i]))); } const pb = $.NSPasteboard.generalPasteboard; pb.clearContents; pb.writeObjects(arr); }";
            let status = std::process::Command::new("osascript")
                .args(["-l", "JavaScript", "-e", jxa])
                .args(&valid)
                .status()
                .map_err(|e| format!("调用 macOS 剪贴板失败: {}", e))?;
            if status.success() {
                Ok(())
            } else {
                Err("写入 macOS 剪贴板失败".to_string())
            }
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let _ = paths;
            Err("当前系统暂不支持复制文件到剪贴板".to_string())
        }
    })
    .await
    .map_err(|e| format!("剪贴板任务异常: {}", e))?
}

#[tauri::command]
fn reveal_in_explorer(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let normalized = path.replace('/', "\\");
        std::process::Command::new("explorer")
            .args(["/select,", &normalized])
            .spawn()
            .map_err(|e| format!("打开文件管理器失败: {}", e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", &path])
            .spawn()
            .map_err(|e| format!("在访达中显示失败: {}", e))?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
    }
    Ok(())
}

#[tauri::command]
fn open_with_default_app(path: String) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let normalized = path.replace('/', "\\");
        std::process::Command::new("explorer")
            .arg(&normalized)
            .spawn()
            .map_err(|e| format!("打开默认应用失败: {}", e))?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("打开默认应用失败: {}", e))?;
    }
    Ok(())
}

#[tauri::command]
async fn list_card_drives() -> Result<Vec<ingest::CardDriveInfo>, String> {
    spawn_blocking(ingest::list_removable_drives_sync)
        .await
        .map_err(|e| format!("读取存储卡列表异常: {}", e))
}

#[tauri::command]
async fn scan_ingest_source(source_dir: String) -> Result<ingest::IngestScanSummary, String> {
    spawn_blocking(move || ingest::scan_ingest_source_sync(&source_dir))
        .await
        .map_err(|e| format!("扫描源目录异常: {}", e))?
}

#[tauri::command]
async fn start_card_ingest(
    app: tauri::AppHandle,
    req: ingest::IngestRequest,
) -> Result<ingest::IngestResult, String> {
    spawn_blocking(move || ingest::run_ingest_sync(Some(&app), req))
        .await
        .map_err(|e| format!("拷卡任务异常: {}", e))?
}

#[tauri::command]
fn cancel_card_ingest() {
    ingest::INGEST_CANCELLED.store(true, Ordering::SeqCst);
}

#[tauri::command]
async fn eject_card_drive(path: String) -> Result<(), String> {
    spawn_blocking(move || ingest::eject_drive_sync(&path))
        .await
        .map_err(|e| format!("弹出存储卡异常: {}", e))?
}

pub(crate) fn decode_oriented_display_image(
    jpg_path: Option<&str>,
    raw_path: Option<&str>,
) -> Result<image::DynamicImage, String> {
    if let Some(jpg) = jpg_path {
        let bytes = fs::read(jpg).map_err(|e| format!("读取图片失败: {}", e))?;
        match image::load_from_memory(&bytes) {
            Ok(im) => Ok(media::apply_exif_orientation(im, &bytes)),
            Err(_) => {
                let fallback = std::env::temp_dir()
                    .join("image_select_cache")
                    .join("peaking_tmp")
                    .join(format!("{}.jpg", cache_key_for_file(jpg)));
                if !fallback.exists() {
                    if let Some(p) = fallback.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    media::extract_shell_thumbnail(Path::new(jpg), &fallback)
                        .map_err(|_| "该图片格式暂不支持像素分析".to_string())?;
                }
                image::open(&fallback).map_err(|e| format!("解码图片失败: {}", e))
            }
        }
    } else if let Some(raw) = raw_path {
        let preview_path = ensure_raw_preview_sync(raw)?;
        image::open(&preview_path).map_err(|e| format!("解码RAW预览失败: {}", e))
    } else {
        Err("未提供可分析的图片路径".to_string())
    }
}

#[tauri::command]
async fn get_focus_peaking_map(
    jpg_path: Option<String>,
    raw_path: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let decoded = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let payload = focus::compute_peaking_payload_from_image(decoded);
        Ok(tauri::ipc::Response::new(payload))
    })
    .await
    .map_err(|e| format!("峰值对焦计算异常: {}", e))?
}

#[tauri::command]
async fn get_exposure_clipping_map(
    jpg_path: Option<String>,
    raw_path: Option<String>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let decoded = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let payload = focus::compute_clipping_payload_from_image(decoded);
        Ok(tauri::ipc::Response::new(payload))
    })
    .await
    .map_err(|e| format!("曝光斑马纹计算异常: {}", e))?
}

#[derive(Debug, Clone, Deserialize)]
pub struct TrashTarget {
    pub id: String,
    #[serde(default)]
    pub root_dir: String,
    pub dir_path: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
    pub video_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TrashResult {
    pub trashed_ids: Vec<String>,
    pub trashed_files: usize,
    pub errors: Vec<String>,
}

fn collect_item_trash_paths(target: &TrashTarget) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for opt in [&target.jpg_path, &target.raw_path, &target.video_path] {
        if let Some(p_str) = opt {
            let p = PathBuf::from(p_str);
            if p.exists() && seen.insert(p_str.to_lowercase()) {
                paths.push(p.clone());
            }
            let xmp = p.with_extension("xmp");
            if xmp.exists() {
                let xs = xmp.to_string_lossy().to_lowercase();
                if seen.insert(xs) {
                    paths.push(xmp);
                }
            }
            let xmp_upper = p.with_extension("XMP");
            if xmp_upper.exists() {
                let xs = xmp_upper.to_string_lossy().to_lowercase();
                if seen.insert(xs) {
                    paths.push(xmp_upper);
                }
            }
        }
    }
    paths
}

#[cfg(target_os = "windows")]
fn move_paths_to_system_trash(paths: &[PathBuf]) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{
        SHFileOperationW, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        FO_DELETE, SHFILEOPSTRUCTW,
    };

    if paths.is_empty() {
        return Ok(());
    }

    let mut from_utf16: Vec<u16> = Vec::new();
    for p in paths {
        let abs = fs::canonicalize(p).unwrap_or_else(|_| p.clone());
        let s = abs.to_string_lossy();
        let clean = s.strip_prefix(r"\\?\").unwrap_or(&s);
        from_utf16.extend(clean.encode_utf16());
        from_utf16.push(0);
    }
    from_utf16.push(0);

    let mut op = SHFILEOPSTRUCTW {
        hwnd: Default::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from_utf16.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        fAnyOperationsAborted: false.into(),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };

    let code = unsafe { SHFileOperationW(&mut op) };
    if code == 0 && !op.fAnyOperationsAborted.as_bool() {
        Ok(())
    } else {
        Err(format!("移入回收站失败 (错误码 {})", code))
    }
}

#[cfg(target_os = "macos")]
fn move_paths_to_system_trash(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let jxa = "ObjC.import('Foundation'); function run(argv) { const fm = $.NSFileManager.defaultManager; for (let i = 0; i < argv.length; i++) { const u = $.NSURL.fileURLWithPath($(argv[i])); if (!fm.trashItemAtURLResultingItemURLError(u, null, null)) { throw new Error('trash failed: ' + argv[i]); } } }";
    let args: Vec<String> = paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect();
    let status = std::process::Command::new("osascript")
        .args(["-l", "JavaScript", "-e", jxa])
        .args(&args)
        .status()
        .map_err(|e| format!("调用 macOS 废纸篓失败: {}", e))?;
    if status.success() {
        Ok(())
    } else {
        Err("移入 macOS 废纸篓失败".to_string())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn move_paths_to_system_trash(_paths: &[PathBuf]) -> Result<(), String> {
    Err("当前系统暂不支持移入系统回收站".to_string())
}

#[tauri::command]
async fn move_items_to_trash(targets: Vec<TrashTarget>) -> Result<TrashResult, String> {
    spawn_blocking(move || {
        let mut trashed_ids = Vec::new();
        let mut trashed_files = 0usize;
        let mut errors = Vec::new();
        let mut deleted_by_root: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();

        for target in targets {
            let paths = collect_item_trash_paths(&target);
            if paths.is_empty() {
                // Already missing on disk — clean DB record
                let root = if !target.root_dir.is_empty() {
                    target.root_dir.clone()
                } else {
                    target.dir_path.clone()
                };
                deleted_by_root.entry(root).or_default().push(target.id.clone());
                trashed_ids.push(target.id);
                continue;
            }
            match move_paths_to_system_trash(&paths) {
                Ok(()) => {
                    trashed_files += paths.len();
                    let root = if !target.root_dir.is_empty() {
                        target.root_dir.clone()
                    } else {
                        target.dir_path.clone()
                    };
                    deleted_by_root.entry(root).or_default().push(target.id.clone());
                    trashed_ids.push(target.id);
                }
                Err(e) => errors.push(format!("{}: {}", target.id, e)),
            }
        }

        for (root, ids) in &deleted_by_root {
            if let Err(e) = db::delete_items(Path::new(root), ids) {
                errors.push(format!("清理索引失败 ({}): {}", root, e));
            }
        }

        Ok(TrashResult {
            trashed_ids,
            trashed_files,
            errors,
        })
    })
    .await
    .map_err(|e| format!("移入回收站任务异常: {}", e))?
}

#[derive(Debug, Clone, Deserialize)]
pub struct SharpnessTarget {
    pub id: String,
    pub jpg_path: Option<String>,
    pub raw_path: Option<String>,
}

pub(crate) fn analyze_sharpness_batch_sync(
    items: &[SharpnessTarget],
) -> Result<Vec<focus::SharpnessScore>, String> {
    let mut results = Vec::with_capacity(items.len());
    for target in items {
        let Ok(img) = decode_oriented_display_image(
            target.jpg_path.as_deref(),
            target.raw_path.as_deref(),
        ) else {
            continue;
        };
        let focus_meta =
            focus::extract_focus_overlay(target.jpg_path.as_deref(), target.raw_path.as_deref());
        let af_boxes = focus_meta.as_ref().map(|m| m.boxes.as_slice());
        let (score, hx, hy) = focus::compute_sharpness_and_hotspot(&img, af_boxes);
        results.push(focus::SharpnessScore {
            id: target.id.clone(),
            score,
            hotspot_x: hx,
            hotspot_y: hy,
        });
    }
    Ok(results)
}

#[tauri::command]
async fn analyze_sharpness_batch(
    items: Vec<SharpnessTarget>,
) -> Result<Vec<focus::SharpnessScore>, String> {
    spawn_blocking(move || analyze_sharpness_batch_sync(&items))
        .await
        .map_err(|e| format!("锐度分析任务异常: {}", e))?
}

#[tauri::command]
async fn get_focus_crop_preview(
    jpg_path: Option<String>,
    raw_path: Option<String>,
    norm_x: Option<f32>,
    norm_y: Option<f32>,
    crop_size: Option<u32>,
) -> Result<tauri::ipc::Response, String> {
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || -> Result<tauri::ipc::Response, String> {
        let img = decode_oriented_display_image(jpg_path.as_deref(), raw_path.as_deref())?;
        let (hx, hy) = if let (Some(x), Some(y)) = (norm_x, norm_y) {
            (x, y)
        } else {
            let focus_meta =
                focus::extract_focus_overlay(jpg_path.as_deref(), raw_path.as_deref());
            let af_boxes = focus_meta.as_ref().map(|m| m.boxes.as_slice());
            let (_, auto_x, auto_y) = focus::compute_sharpness_and_hotspot(&img, af_boxes);
            (auto_x, auto_y)
        };
        let jpeg = focus::extract_focus_crop_jpeg(&img, hx, hy, crop_size.unwrap_or(320))?;
        Ok(tauri::ipc::Response::new(jpeg))
    })
    .await
    .map_err(|e| format!("生成 1:1 焦点特写失败: {}", e))?
}

pub fn run_mcp_stdio() {
    mcp::run_mcp_stdio();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let bridge_state = mcp::new_bridge_state();
    let bridge_for_setup = Arc::clone(&bridge_state);
    let bridge_for_exit = Arc::clone(&bridge_state);

    tauri::Builder::default()
        .manage(bridge_state)
        .setup(move |app| {
            mcp::start_ui_bridge(app.handle().clone(), bridge_for_setup);
            Ok(())
        })
        .on_window_event(move |_window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                let port = bridge_for_exit.port.lock().ok().map(|p| *p).filter(|&p| p > 0);
                mcp::cleanup_bridge_file(port);
            }
        })
        .invoke_handler(tauri::generate_handler![
            pick_folder,
            pick_scope_file,
            resolve_drop_path,
            scan_directory,
            scan_folders,
            save_item_changes,
            search_fts,
            load_library,
            save_library,
            ensure_tutorial_samples,
            reveal_in_explorer,
            open_with_default_app,
            copy_files_to_clipboard,
            get_raw_preview,
            get_thumbnail,
            get_video_hover_preview,
            get_media_details,
            get_focus_peaking_map,
            get_exposure_clipping_map,
            analyze_sharpness_batch,
            get_focus_crop_preview,
            move_items_to_trash,
            prefetch_raw_previews,
            start_folder_prewarm,
            cancel_folder_prewarm,
            check_paths_exist,
            list_subdirectories_batch,
            inspect_relocate_target,
            relocate_folder_path,
            get_cache_stats,
            clear_cache,
            extract_kept_files,
            cancel_extract,
            list_card_drives,
            scan_ingest_source,
            start_card_ingest,
            cancel_card_ingest,
            eject_card_drive,
            ai::test_ai_connection,
            ai::ai_review_batch,
            ai::cancel_ai_review,
            ai::ai_pick_best_in_burst,
            video_ai::import_tag_scope_file,
            video_ai::probe_ai_video_env,
            mcp::mcp_bridge_reply
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn test_real_dataset_pipeline() {
        let Some(env_path) = std::env::var_os("IMAGE_SELECT_TEST_DATASET") else {
            println!("IMAGE_SELECT_TEST_DATASET not set, skipping optional dataset benchmark");
            return;
        };
        let dataset = PathBuf::from(env_path);
        if !dataset.exists() {
            println!("Dataset missing, skipping");
            return;
        }

        let jpg_sample = dataset.join("DSC00453.JPG");
        let arw_sample = dataset.join("DSC00453.ARW");
        let mp4_sample = dataset.join("C0564.MP4");
        let xmp_sample = dataset.join("DSC00455.xmp");

        // 1. Test XMP read
        let xmp_res = xmp::read_xmp(&xmp_sample).expect("read DSC00455.xmp");
        println!("XMP DSC00455 => status={:?}, tags={:?}", xmp_res.status, xmp_res.tags);
        assert_eq!(xmp_res.status.as_deref(), Some("keep"));
        assert!(xmp_res.tags.contains(&"背影".to_string()));

        // 2. Test EXIF read on 25MB JPG & 44MB ARW
        let t0 = Instant::now();
        let exif_jpg = media::read_exif_info(jpg_sample.to_str().unwrap());
        println!("EXIF JPG ({:?}): {:?}", t0.elapsed(), exif_jpg);
        assert!(exif_jpg.camera.is_some());

        let t1 = Instant::now();
        let exif_arw = media::read_exif_info(arw_sample.to_str().unwrap());
        println!("EXIF ARW ({:?}): {:?}", t1.elapsed(), exif_arw);
        assert_eq!(exif_arw.dimensions.as_deref(), Some("7008 × 4672"));

        // 3. Test RAW embedded JPEG extraction speed (full & medium)
        let t2 = Instant::now();
        let raw_bytes = fs::read(&arw_sample).unwrap();
        let embedded = extract_largest_embedded_jpeg(&raw_bytes).expect("ARW embedded JPEG");
        let med_embedded = extract_medium_embedded_jpeg(&raw_bytes).expect("ARW medium JPEG");
        println!(
            "ARW full={} bytes, medium={} bytes in {:?}",
            embedded.len(),
            med_embedded.len(),
            t2.elapsed()
        );
        assert!(embedded.len() >= 30_000);
        assert_eq!(med_embedded.len(), 540138);

        // 4. Compare JPG thumbnail: Shell vs image crate decode
        let tmp_dir = std::env::temp_dir().join("image_select_test_tmp");
        let _ = fs::create_dir_all(&tmp_dir);

        let shell_jpg_out = tmp_dir.join("shell_jpg.jpg");
        let t3 = Instant::now();
        let shell_jpg_res = media::extract_shell_thumbnail(&jpg_sample, &shell_jpg_out);
        println!("Shell JPG thumb ({:?}): {:?}", t3.elapsed(), shell_jpg_res);

        let image_jpg_out = tmp_dir.join("image_jpg.jpg");
        let t4 = Instant::now();
        let jpg_bytes = fs::read(&jpg_sample).unwrap();
        let img = image::load_from_memory(&jpg_bytes).unwrap();
        let thumb = img.resize(420, 420, FilterType::Triangle);
        thumb.save(&image_jpg_out).unwrap();
        println!("image-rs 61MP JPG thumb ({:?})", t4.elapsed());

        // 5. Test Video Shell thumbnail on MP4
        let shell_mp4_out = tmp_dir.join("shell_mp4.jpg");
        let t5 = Instant::now();
        let shell_mp4_res = media::extract_shell_thumbnail(&mp4_sample, &shell_mp4_out);
        println!(
            "Shell MP4 thumb ({:?}): {:?}, exists={}",
            t5.elapsed(),
            shell_mp4_res,
            shell_mp4_out.exists()
        );

        // 6. Test Histogram on generated thumbnail
        let t6 = Instant::now();
        let hist = media::compute_histogram_from_path(image_jpg_out.to_str().unwrap())
            .expect("histogram");
        println!(
            "Histogram ({:?}): bins={}, luma_peak={:?}",
            t6.elapsed(),
            hist.luma.len(),
            hist.luma.iter().max()
        );
        assert_eq!(hist.luma.len(), 64);

        // 7. Test SQLite DB + FTS5 in temp dir
        let db_dir = tmp_dir.join("db_test");
        let _ = fs::create_dir_all(&db_dir);
        let legacy_copy = db_dir.join(".image_select_state.json");
        fs::copy(dataset.join(".image_select_state.json"), &legacy_copy).unwrap();
        let loaded = db::load_saved_map(&db_dir).unwrap();
        println!("Legacy JSON migrated entries: {}", loaded.len());
        assert_eq!(loaded.len(), 18);

        let sample_change = db::ItemChange {
            id: "test|dsc00455".to_string(),
            dir_path: db_dir.to_string_lossy().to_string(),
            base_name: "DSC00455".to_string(),
            media_type: "image".to_string(),
            jpg_path: Some(jpg_sample.to_string_lossy().to_string()),
            raw_path: Some(arw_sample.to_string_lossy().to_string()),
            video_path: None,
            status: "keep".to_string(),
            rating: 4,
            color_label: "green".to_string(),
            tags: vec!["背影".to_string()],
            description: "测试背影照片".to_string(),
            camera: None,
            lens: None,
            focal_length: None,
            date_taken: None,
            modified_ms: 123456,
            exif_checked: false,
            rotation: 0,
            flip_h: false,
            flip_v: false,
        };
        db::save_changes(&db_dir, &[sample_change]).unwrap();
        let fts_hits = db::search_fts(&db_dir, "背影").unwrap();
        println!("FTS5 hits for '背影': {:?}", fts_hits);
        assert_eq!(fts_hits, vec!["test|dsc00455".to_string()]);

        // 8. Probe embedded thumbnails & orientations in real dataset
        let jpg_head = fs::read(&jpg_sample).unwrap();
        let jpg_embeds = find_all_embedded_jpegs(&jpg_head[..jpg_head.len().min(512 * 1024)]);
        println!(
            "JPG header embedded JPEGs: {:?}",
            jpg_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let arw_embeds = find_all_embedded_jpegs(&raw_bytes);
        println!(
            "ARW embedded JPEGs: {:?}",
            arw_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let mp4_bytes = fs::read(&mp4_sample).unwrap();
        let mp4_embeds = find_all_embedded_jpegs(&mp4_bytes[..mp4_bytes.len().min(2 * 1024 * 1024)]);
        let tail_start = mp4_bytes.len().saturating_sub(2 * 1024 * 1024);
        let mp4_tail_embeds = find_all_embedded_jpegs(&mp4_bytes[tail_start..]);
        println!(
            "MP4 head embeds: {:?}, tail embeds: {:?}",
            mp4_embeds.iter().map(|s| s.len()).collect::<Vec<_>>(),
            mp4_tail_embeds.iter().map(|s| s.len()).collect::<Vec<_>>()
        );
        let mut rotated_sample = None;
        let mut rotated_count = 0;
        for entry in fs::read_dir(dataset).unwrap().flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("jpg")).unwrap_or(false) {
                if let Ok(f) = std::fs::File::open(&p) {
                    let mut r = std::io::BufReader::new(f);
                    if let Ok(ex) = exif::Reader::new().read_from_container(&mut r) {
                        if let Some(field) = ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY) {
                            if let Some(v) = field.value.get_uint(0) {
                                if v != 1 {
                                    rotated_count += 1;
                                    if rotated_sample.is_none() {
                                        rotated_sample = Some((p.clone(), v));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        println!("Rotated (non-1 Orientation) JPG count: {}", rotated_count);
        if let Some((rp, orient)) = rotated_sample {
            let rot_out = tmp_dir.join("rot_shell.jpg");
            let _ = media::extract_shell_thumbnail(&rp, &rot_out);
            let dims = image::image_dimensions(&rot_out).ok();
            println!("Rotated sample {:?} orient={} => Shell thumb dims={:?}", rp.file_name(), orient, dims);
            if let Some((w, h)) = dims {
                assert!(h > w, "Expected portrait thumbnail height > width");
            }
            let r_bytes = fs::read(&rp).unwrap();
            let decoded = image::load_from_memory(&r_bytes).unwrap();
            let fixed = media::apply_exif_orientation(decoded, &r_bytes);
            assert!(fixed.height() > fixed.width(), "Expected EXIF orientation fix height > width");
        }

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_multi_folder_scan_and_scoped_db() {
        let base = std::env::temp_dir().join("image_select_multi_folder_test");
        let _ = fs::remove_dir_all(&base);
        let dir_a = base.join("Day1");
        let dir_b = base.join("Day2");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();

        fs::write(dir_a.join("DSC0001.JPG"), b"jpg_a").unwrap();
        fs::write(dir_a.join("DSC0001.ARW"), b"raw_a").unwrap();
        fs::write(dir_b.join("DSC0002.JPG"), b"jpg_b").unwrap();

        let paths = vec![
            dir_a.to_string_lossy().to_string(),
            dir_b.to_string_lossy().to_string(),
            dir_a.to_string_lossy().to_string(), // duplicate should be deduplicated
        ];
        let items = scan_folders_sync(&paths, false).unwrap();
        assert_eq!(items.len(), 2);
        let item_a = items.iter().find(|i| i.base_name == "DSC0001").unwrap();
        let item_b = items.iter().find(|i| i.base_name == "DSC0002").unwrap();
        assert_eq!(item_a.root_dir, dir_a.to_string_lossy().to_string());
        assert_eq!(item_b.root_dir, dir_b.to_string_lossy().to_string());

        // Verify per-folder DB saves independently even when opened together
        let change_a = db::ItemChange {
            id: item_a.id.clone(),
            dir_path: item_a.dir_path.clone(),
            base_name: item_a.base_name.clone(),
            media_type: item_a.media_type.clone(),
            jpg_path: item_a.jpg_path.clone(),
            raw_path: item_a.raw_path.clone(),
            video_path: item_a.video_path.clone(),
            status: "keep".to_string(),
            rating: 5,
            color_label: "blue".to_string(),
            tags: vec!["精选".to_string()],
            description: "sunset".to_string(),
            camera: item_a.camera.clone(),
            lens: item_a.lens.clone(),
            focal_length: item_a.focal_length.clone(),
            date_taken: item_a.date_taken.clone(),
            modified_ms: item_a.modified_ms,
            exif_checked: true,
            rotation: 0,
            flip_h: false,
            flip_v: false,
        };
        db::save_changes(&dir_a, &[change_a]).unwrap();

        let re_scanned = scan_folders_sync(&paths, false).unwrap();
        let re_a = re_scanned.iter().find(|i| i.base_name == "DSC0001").unwrap();
        let re_b = re_scanned.iter().find(|i| i.base_name == "DSC0002").unwrap();
        assert_eq!(re_a.status, "keep");
        assert_eq!(re_a.tags, vec!["精选".to_string()]);
        assert_eq!(re_b.status, "pending");

        let fts_hits = db::search_fts(&dir_a, "sunset").unwrap();
        assert_eq!(fts_hits, vec![item_a.id.clone()]);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_chinese_path_full_pipeline() {
        let base = std::env::temp_dir().join("image_select_中文目录 测试_2026");
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("人像外拍 第一天");
        let out_dir = base.join("导出精选 目录");
        let seed_dir = base.join("seed");
        fs::create_dir_all(&sub).unwrap();
        tutorial::ensure_samples_in_dir(&seed_dir).unwrap();

        let jpg_dest = sub.join("测试人像_001.JPG");
        let arw_dest = sub.join("测试人像_001.ARW");
        fs::copy(seed_dir.join("01_金色山峦_成对示例.JPG"), &jpg_dest).unwrap();
        fs::copy(seed_dir.join("01_金色山峦_成对示例.ARW"), &arw_dest).unwrap();
        let _ = fs::remove_dir_all(&seed_dir);

        // 1. Scan directory with Chinese & space characters (recursive = true)
        let items = scan_folders_sync(&[base.to_string_lossy().to_string()], true).unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.base_name, "测试人像_001");
        assert!(item.jpg_path.as_deref().unwrap().contains("人像外拍 第一天"));
        assert!(item.raw_path.is_some());

        // 2. DB save, load, and FTS5 Chinese search
        let change = db::ItemChange {
            id: item.id.clone(),
            dir_path: item.dir_path.clone(),
            base_name: item.base_name.clone(),
            media_type: item.media_type.clone(),
            jpg_path: item.jpg_path.clone(),
            raw_path: item.raw_path.clone(),
            video_path: item.video_path.clone(),
            status: "keep".to_string(),
            rating: 5,
            color_label: "red".to_string(),
            tags: vec!["逆光".to_string(), "糖水".to_string()],
            description: "广州塔日落合影".to_string(),
            camera: item.camera.clone(),
            lens: item.lens.clone(),
            focal_length: item.focal_length.clone(),
            date_taken: item.date_taken.clone(),
            modified_ms: item.modified_ms,
            exif_checked: true,
            rotation: 0,
            flip_h: false,
            flip_v: false,
        };
        db::save_changes(&base, &[change]).unwrap();
        let saved = db::load_saved_map(&base).unwrap();
        assert_eq!(saved.get(&item.id).unwrap().status, "keep");
        let fts_hits = db::search_fts(&base, "日落").unwrap();
        assert_eq!(fts_hits, vec![item.id.clone()]);

        // 3. XMP sidecar write + read on Chinese path
        let xmp_p = xmp::xmp_path_for(
            item.jpg_path.as_deref(),
            item.raw_path.as_deref(),
            None,
        )
        .unwrap();
        xmp::write_xmp(
            &xmp_p,
            "keep",
            5,
            "red",
            &["逆光".to_string()],
            "广州塔日落合影",
        )
        .unwrap();
        let xmp_read = xmp::read_xmp(&xmp_p).unwrap();
        assert_eq!(xmp_read.status.as_deref(), Some("keep"));
        assert!(xmp_read.tags.contains(&"逆光".to_string()));

        // 4. EXIF & Shell thumbnail extraction on Chinese JPG/ARW path
        let exif = media::read_exif_info(jpg_dest.to_str().unwrap());
        assert!(exif.camera.is_some());

        let thumb_out = base.join("中文缩略图.jpg");
        media::extract_shell_thumbnail(&jpg_dest, &thumb_out).unwrap();
        assert!(thumb_out.exists());

        let raw_preview = ensure_raw_preview_sync(arw_dest.to_str().unwrap()).unwrap();
        assert!(Path::new(&raw_preview).exists());

        // 5. Extract destination & transfer into Chinese output folder
        let ext_item = ExtractItem {
            root_dir: base.to_string_lossy().to_string(),
            dir_path: item.dir_path.clone(),
            jpg_path: item.jpg_path.clone(),
            raw_path: item.raw_path.clone(),
            video_path: None,
            tags: vec!["逆光".to_string()],
        };
        let dest = resolve_extract_dest(&out_dir, &ext_item.root_dir, &ext_item, "preserve_rel", "JPG", false);
        assert!(dest.ends_with("人像外拍 第一天"));
        transfer_file(&jpg_dest, &dest, false).unwrap();
        assert!(dest.join("测试人像_001.JPG").exists());

        // 6. UTF-16LE Base64 PowerShell command encoding check
        let encoded = encode_ps_utf16le_base64("Write-Output '中文测试'");
        assert!(!encoded.is_empty());

        // 7. Verify Win32 COM IFileOpenDialog instantiates and accepts Chinese UTF-16 title
        #[cfg(target_os = "windows")]
        unsafe {
            use windows::core::PCWSTR;
            use windows::Win32::System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL,
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
            };
            use windows::Win32::UI::Shell::{
                FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST,
                FOS_PICKFOLDERS,
            };
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).unwrap();
            let opts = dialog.GetOptions().unwrap();
            dialog
                .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST)
                .unwrap();
            let title_wide: Vec<u16> = "选择中文测试目录"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            dialog.SetTitle(PCWSTR(title_wide.as_ptr())).unwrap();
            if hr.is_ok() {
                CoUninitialize();
            }
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_tutorial_samples_generation() {
        let dir = std::env::temp_dir().join("image_select_tutorial_gen_test");
        let _ = fs::remove_dir_all(&dir);

        tutorial::ensure_samples_in_dir(&dir).unwrap();
        let items = scan_folders_sync(&[dir.to_string_lossy().to_string()], false).unwrap();
        assert_eq!(items.len(), 6);

        let paired = items.iter().find(|i| i.base_name == "01_金色山峦_成对示例").unwrap();
        assert!(paired.jpg_path.is_some());
        assert!(paired.raw_path.is_some());

        let dng_only = items.iter().find(|i| i.base_name == "05_夜景光斑_纯RAW").unwrap();
        assert!(dng_only.jpg_path.is_none());
        assert!(dng_only.raw_path.is_some());

        let raw_preview = ensure_raw_preview_sync(dng_only.raw_path.as_deref().unwrap()).unwrap();
        assert!(Path::new(&raw_preview).exists());

        let exif = media::read_exif_info(paired.jpg_path.as_deref().unwrap());
        assert_eq!(exif.camera.as_deref(), Some("ImageSelect Lab Demo Camera M1"));
        assert_eq!(exif.focal_length.as_deref(), Some("35 mm"));
        assert_eq!(exif.iso.as_deref(), Some("ISO 100"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_db_prunes_deleted_files_and_exif_orientation_dims() {
        let base = std::env::temp_dir().join("image_select_prune_exif_test");
        let _ = fs::remove_dir_all(&base);
        let sub = base.join("sub");
        fs::create_dir_all(&sub).unwrap();

        // Build a 40x20 JPEG with EXIF Orientation = 6 (90 deg CW -> visual 20 x 40)
        let img = image::DynamicImage::new_rgb8(40, 20);
        let mut raw_jpg = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut raw_jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let app1_exif: [u8; 36] = [
            0xFF, 0xE1, 0x00, 0x22, // APP1 length 34
            b'E', b'x', b'i', b'f', 0x00, 0x00, // Exif\0\0
            b'I', b'I', 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00, // TIFF LE IFD0 @ 8
            0x01, 0x00, // 1 entry
            0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, // Orientation = 6
            0x00, 0x00, 0x00, 0x00, // next IFD = 0
        ];
        let mut rotated_jpg = Vec::with_capacity(raw_jpg.len() + app1_exif.len());
        rotated_jpg.extend_from_slice(&raw_jpg[..2]);
        rotated_jpg.extend_from_slice(&app1_exif);
        rotated_jpg.extend_from_slice(&raw_jpg[2..]);

        let rot_path = base.join("ROT.JPG");
        let keep_path = base.join("KEEP.JPG");
        let sub_path = sub.join("NESTED.JPG");
        fs::write(&rot_path, &rotated_jpg).unwrap();
        fs::write(&keep_path, &raw_jpg).unwrap();
        fs::write(&sub_path, &raw_jpg).unwrap();

        let exif = media::read_exif_info(rot_path.to_str().unwrap());
        assert_eq!(exif.dimensions.as_deref(), Some("20 × 40"));

        // Initial recursive scan populates root + sub items in DB
        let rec_items = scan_folders_sync(&[base.to_string_lossy().to_string()], true).unwrap();
        assert_eq!(rec_items.len(), 3);
        let rot_item = rec_items.iter().find(|i| i.base_name == "ROT").unwrap();
        let sub_item = rec_items.iter().find(|i| i.base_name == "NESTED").unwrap();
        db::save_changes(
            &base,
            &[
                db::ItemChange {
                    id: rot_item.id.clone(),
                    dir_path: rot_item.dir_path.clone(),
                    base_name: rot_item.base_name.clone(),
                    media_type: rot_item.media_type.clone(),
                    jpg_path: rot_item.jpg_path.clone(),
                    raw_path: rot_item.raw_path.clone(),
                    video_path: rot_item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 3,
                    color_label: "yellow".to_string(),
                    tags: vec!["测试标签".to_string()],
                    description: "deleted-soon".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: rot_item.modified_ms,
                    exif_checked: false,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
                db::ItemChange {
                    id: sub_item.id.clone(),
                    dir_path: sub_item.dir_path.clone(),
                    base_name: sub_item.base_name.clone(),
                    media_type: sub_item.media_type.clone(),
                    jpg_path: sub_item.jpg_path.clone(),
                    raw_path: sub_item.raw_path.clone(),
                    video_path: sub_item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 0,
                    color_label: String::new(),
                    tags: vec![],
                    description: "nested-stay".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: sub_item.modified_ms,
                    exif_checked: false,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            ],
        )
        .unwrap();

        // Delete ROT.JPG from root, then rescan NON-recursively:
        // ROT must be pruned from DB & FTS, while NESTED (in subfolder) must NOT be wrongly pruned!
        fs::remove_file(&rot_path).unwrap();
        let top_items = scan_folders_sync(&[base.to_string_lossy().to_string()], false).unwrap();
        assert_eq!(top_items.len(), 1);
        assert_eq!(top_items[0].base_name, "KEEP");

        let saved = db::load_saved_map(&base).unwrap();
        assert!(!saved.contains_key(&rot_item.id));
        assert!(saved.contains_key(&sub_item.id));
        assert!(db::search_fts(&base, "deleted").unwrap().is_empty());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_card_ingest_incremental_verify_and_backup() {
        let base = std::env::temp_dir().join("image_select_ingest_test");
        let _ = fs::remove_dir_all(&base);
        let card = base.join("SD_CARD").join("DCIM").join("100MSDCF");
        let dest = base.join("PC_DEST");
        let backup = base.join("NAS_BACKUP");
        fs::create_dir_all(&card).unwrap();

        fs::write(card.join("DSC0010.JPG"), b"jpg_data_0010").unwrap();
        fs::write(card.join("DSC0010.ARW"), b"raw_data_0010_xyz").unwrap();
        fs::write(card.join("DSC0010.xmp"), b"<xmp>test</xmp>").unwrap();
        fs::write(card.join("CLIP01.MP4"), b"video_bytes_1234").unwrap();

        let _drives = ingest::list_removable_drives_sync();
        let card_root = base.join("SD_CARD");
        let summary = ingest::scan_ingest_source_sync(card_root.to_str().unwrap()).unwrap();
        assert_eq!(summary.images, 1);
        assert_eq!(summary.raws, 1);
        assert_eq!(summary.videos, 1);
        assert_eq!(summary.total_files, 3);

        let req = ingest::IngestRequest {
            source_dir: card_root.to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "外拍人像".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: true,
            backup_dir: backup.to_string_lossy().to_string(),
            enable_backup: true,
            today_ymd: "2026-12-05".to_string(),
            tz_offset_minutes: 480,
            rename_template: "keep_original".to_string(),
            creator: String::new(),
            rights: String::new(),
            headline: String::new(),
        };
        let res1 = ingest::run_ingest_sync(None, req.clone()).unwrap();
        assert_eq!(res1.copied_files, 3);
        assert_eq!(res1.verified_files, 3);
        assert_eq!(res1.backup_copied_files, 3);
        assert!(res1.errors.is_empty());

        let expected_dir = dest.join("2026-12-05_外拍人像");
        assert!(expected_dir.join("DSC0010.JPG").exists());
        assert!(expected_dir.join("DSC0010.ARW").exists());
        assert!(expected_dir.join("DSC0010.xmp").exists());
        assert!(!expected_dir.join("DSC0010_1.xmp").exists());
        assert!(backup.join("2026-12-05_外拍人像").join("CLIP01.MP4").exists());

        // Second ingest with incremental_skip=true + 1 new shot on card
        fs::write(card.join("DSC0011.JPG"), b"new_shot_0011").unwrap();
        let res2 = ingest::run_ingest_sync(None, req).unwrap();
        assert_eq!(res2.copied_files, 1);
        assert_eq!(res2.skipped_files, 3);
        assert_eq!(res2.backup_copied_files, 1);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_cycle1_rating_color_xmp_db_migration_clipping_and_delete() {
        let base = std::env::temp_dir().join("image_select_cycle1_test");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // 1. Simulate a pre-Cycle-1 SQLite DB without rating/color/camera/lens columns and verify migration
        let db_path = base.join(".image_select.db");
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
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
                );
                INSERT INTO media_items (id, dir_path, base_name, media_type, status, description, modified_ms)
                VALUES ('old|1', 'C:\\\\old', 'OLD_01', 'image', 'keep', 'legacy-note', 999);",
            )
            .unwrap();
        }
        let migrated = db::load_saved_map(&base).unwrap();
        let old = migrated.get("old|1").unwrap();
        assert_eq!(old.status, "keep");
        assert_eq!(old.rating, 0);
        assert_eq!(old.color_label, "");
        assert_eq!(old.description, "legacy-note");

        // 2. Save new rating + color_label + EXIF index + delete_items
        let ch = db::ItemChange {
            id: "new|1".to_string(),
            dir_path: base.to_string_lossy().to_string(),
            base_name: "DSC_9001".to_string(),
            media_type: "image".to_string(),
            jpg_path: None,
            raw_path: None,
            video_path: None,
            status: "keep".to_string(),
            rating: 4,
            color_label: "purple".to_string(),
            tags: vec!["星空".to_string()],
            description: "galactic core".to_string(),
            camera: Some("SONY ILCE-7M4".to_string()),
            lens: Some("FE 35mm F1.4 GM".to_string()),
            focal_length: Some("35 mm".to_string()),
            date_taken: Some("2026-12-06 02:15:00".to_string()),
            modified_ms: 4242,
            exif_checked: true,
            rotation: 0,
            flip_h: false,
            flip_v: false,
        };
        db::save_changes(&base, &[ch]).unwrap();
        let reloaded = db::load_saved_map(&base).unwrap();
        let n = reloaded.get("new|1").unwrap();
        assert_eq!(n.rating, 4);
        assert_eq!(n.color_label, "purple");
        assert_eq!(n.camera.as_deref(), Some("SONY ILCE-7M4"));
        assert_eq!(n.lens.as_deref(), Some("FE 35mm F1.4 GM"));

        db::delete_items(&base, &["old|1".to_string()]).unwrap();
        let after_del = db::load_saved_map(&base).unwrap();
        assert!(!after_del.contains_key("old|1"));
        assert!(after_del.contains_key("new|1"));

        // 3. XMP rating & color round-trip + IPTC creator/rights/headline
        let xmp_file = base.join("DSC_9001.xmp");
        xmp::write_xmp_with_meta(
            &xmp_file,
            "keep",
            4,
            "purple",
            &["星空".to_string()],
            "galactic core",
            Some("Test Photographer"),
            Some("© 2026 Studio"),
            Some("Night Shoot"),
        )
        .unwrap();
        let parsed = xmp::read_xmp(&xmp_file).unwrap();
        assert_eq!(parsed.rating, Some(4));
        assert_eq!(parsed.color_label.as_deref(), Some("purple"));
        let raw_xml = fs::read_to_string(&xmp_file).unwrap();
        assert!(raw_xml.contains("Test Photographer"));
        assert!(raw_xml.contains("Night Shoot"));

        // 4. Exposure clipping binary payload (highlight >=251 -> 1, shadow <=4 -> 2, mid -> 0)
        let mut clip_img = image::RgbImage::new(3, 1);
        clip_img.put_pixel(0, 0, image::Rgb([255, 254, 255]));
        clip_img.put_pixel(1, 0, image::Rgb([128, 128, 128]));
        clip_img.put_pixel(2, 0, image::Rgb([2, 3, 1]));
        let clip_buf = focus::compute_clipping_payload_from_image(image::DynamicImage::ImageRgb8(clip_img));
        assert_eq!(&clip_buf[8..], &[1u8, 0u8, 2u8]);

        // 5. collect_item_trash_paths gathers paired JPG + RAW + XMP cleanly
        let p_jpg = base.join("PAIR_01.JPG");
        let p_raw = base.join("PAIR_01.ARW");
        let p_xmp = base.join("PAIR_01.xmp");
        fs::write(&p_jpg, b"j").unwrap();
        fs::write(&p_raw, b"r").unwrap();
        fs::write(&p_xmp, b"x").unwrap();
        let trash_paths = collect_item_trash_paths(&TrashTarget {
            id: "t|1".to_string(),
            root_dir: base.to_string_lossy().to_string(),
            dir_path: base.to_string_lossy().to_string(),
            jpg_path: Some(p_jpg.to_string_lossy().to_string()),
            raw_path: Some(p_raw.to_string_lossy().to_string()),
            video_path: None,
        });
        assert_eq!(trash_paths.len(), 3);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_cycle2_ingest_rename_paired_and_sharpness_crop() {
        let base = std::env::temp_dir().join("image_select_cycle2_test");
        let _ = fs::remove_dir_all(&base);
        let card = base.join("CARD").join("DCIM").join("100SONY");
        let dest = base.join("DEST");
        fs::create_dir_all(&card).unwrap();

        fs::write(card.join("DSC0001.JPG"), b"jpg_shot_1").unwrap();
        fs::write(card.join("DSC0001.ARW"), b"raw_shot_1").unwrap();
        fs::write(card.join("DSC0001.xmp"), b"<xmp>orig</xmp>").unwrap();
        fs::write(card.join("DSC0002.JPG"), b"jpg_shot_2").unwrap();

        let req = ingest::IngestRequest {
            source_dir: base.join("CARD").to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "婚礼跟拍".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-06".to_string(),
            tz_offset_minutes: 480,
            rename_template: "date_project_seq".to_string(),
            creator: "Photographer A".to_string(),
            rights: "© 2026 Studio".to_string(),
            headline: "Wedding Day".to_string(),
        };
        let res = ingest::run_ingest_sync(None, req).unwrap();
        assert_eq!(res.copied_files, 3);
        assert!(res.errors.is_empty());

        let out_dir = PathBuf::from(&res.primary_dest_dir);
        let renamed_stems: Vec<String> = fs::read_dir(&out_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
            .collect();
        // Verify paired JPG + ARW + XMP received the EXACT same *_0001 stem!
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.JPG")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.ARW")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0001.xmp")));
        assert!(renamed_stems.iter().any(|n| n.ends_with("_婚礼跟拍_0002.JPG")));

        let xmp_name = renamed_stems
            .iter()
            .find(|n| n.ends_with("_0001.xmp"))
            .unwrap();
        let xmp_xml = fs::read_to_string(out_dir.join(xmp_name)).unwrap();
        assert!(xmp_xml.contains("Photographer A"));
        assert!(xmp_xml.contains("Wedding Day"));

        // Verify sharpness ranking: crisp checkerboard beats soft blurred image, hotspot sits on sharp quadrant
        let mut sharp = image::RgbImage::new(200, 200);
        for y in 0..200 {
            for x in 0..200 {
                let v = if x >= 120 && y < 80 && ((x + y) % 2 == 0) {
                    245
                } else {
                    100
                };
                sharp.put_pixel(x, y, image::Rgb([v, v, v]));
            }
        }
        let sharp_dyn = image::DynamicImage::ImageRgb8(sharp);
        let soft_dyn = sharp_dyn.blur(3.5);
        let (sharp_score, hx, hy) = focus::compute_sharpness_and_hotspot(&sharp_dyn, None);
        let (soft_score, _, _) = focus::compute_sharpness_and_hotspot(&soft_dyn, None);
        assert!(sharp_score > soft_score * 2.0, "sharp={} soft={}", sharp_score, soft_score);
        assert!(hx > 0.5 && hy < 0.5, "hx={} hy={}", hx, hy);

        let crop_bytes = focus::extract_focus_crop_jpeg(&sharp_dyn, hx, hy, 96).unwrap();
        assert!(crop_bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_fast_scan_exif_checked_and_race_free_exif_cache() {
        let base = std::env::temp_dir().join("image_select_fast_exif_test_2026");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let seed = base.join("seed");
        tutorial::ensure_samples_in_dir(&seed).unwrap();
        fs::copy(seed.join("01_金色山峦_成对示例.JPG"), base.join("WITH_EXIF.jpg")).unwrap();
        let _ = fs::remove_dir_all(&seed);

        let no_exif_img = image::RgbImage::from_pixel(32, 32, image::Rgb([120, 140, 160]));
        no_exif_img.save(base.join("NO_EXIF.png")).unwrap();

        let base_str = base.to_string_lossy().to_string();
        let items = scan_single_directory_internal(&base_str, false, true, None, 1).unwrap();
        assert_eq!(items.len(), 2);

        let no_exif_item = items.iter().find(|i| i.base_name == "NO_EXIF").unwrap();
        assert!(no_exif_item.camera.is_none());

        // Simulate user culling immediately after instant list open, before background EXIF finishes
        save_item_changes_sync(
            Some(&base_str),
            &[ScopedItemChange {
                root_dir: base_str.clone(),
                change: db::ItemChange {
                    id: no_exif_item.id.clone(),
                    dir_path: no_exif_item.dir_path.clone(),
                    base_name: no_exif_item.base_name.clone(),
                    media_type: no_exif_item.media_type.clone(),
                    jpg_path: no_exif_item.jpg_path.clone(),
                    raw_path: no_exif_item.raw_path.clone(),
                    video_path: no_exif_item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 5,
                    color_label: "green".to_string(),
                    tags: vec!["静物".to_string()],
                    description: "race-safe".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: no_exif_item.modified_ms,
                    exif_checked: false,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            }],
            false,
        )
        .unwrap();

        // Background EXIF completes for EXIF-less PNG -> marks exif_checked=1 WITHOUT overwriting cull state
        db::update_exif_cache(
            &base,
            &[db::ExifCacheUpdate {
                id: no_exif_item.id.clone(),
                camera: None,
                lens: None,
                focal_length: None,
                date_taken: None,
            }],
        )
        .unwrap();

        let saved = db::load_saved_map(&base).unwrap();
        let meta = saved.get(&no_exif_item.id).unwrap();
        assert!(meta.exif_checked, "EXIF-less image must be cached as checked");
        assert_eq!(meta.status, "keep");
        assert_eq!(meta.rating, 5);
        assert_eq!(meta.color_label, "green");
        assert_eq!(meta.tags, vec!["静物".to_string()]);
        assert_eq!(meta.description, "race-safe");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_relocate_folder_migrates_db_tags_fts_and_library_refs() {
        let base = std::env::temp_dir().join("image_select_relocate_test_2026");
        let _ = fs::remove_dir_all(&base);
        let old_dir = base.join("Shoot");
        let old_sub = old_dir.join("Day2");
        let new_dir = base.join("Moved").join("Shoot_Archive");
        let third_dir = base.join("Final_Spot");
        fs::create_dir_all(&old_sub).unwrap();
        fs::create_dir_all(new_dir.parent().unwrap()).unwrap();

        // Prefix boundary sanity check: "Shoot" must NOT match "Shoot2"
        assert!(db::rewrite_path_prefix(
            &format!("{}\\a.jpg", old_dir.to_string_lossy()),
            &old_dir.to_string_lossy(),
            &new_dir.to_string_lossy()
        )
        .is_some());
        assert!(db::rewrite_path_prefix(
            &format!("{}2\\a.jpg", old_dir.to_string_lossy()),
            &old_dir.to_string_lossy(),
            &new_dir.to_string_lossy()
        )
        .is_none());

        let px = image::RgbImage::from_pixel(24, 24, image::Rgb([200, 180, 160]));
        px.save(old_dir.join("A.jpg")).unwrap();
        px.save(old_sub.join("B.jpg")).unwrap();

        let old_str = old_dir.to_string_lossy().to_string();
        let initial = scan_single_directory_sync(&old_str, true).unwrap();
        assert_eq!(initial.len(), 2);
        let item_a = initial.iter().find(|i| i.base_name == "A").unwrap();
        let item_b = initial.iter().find(|i| i.base_name == "B").unwrap();

        save_item_changes_sync(
            Some(&old_str),
            &[
                ScopedItemChange {
                    root_dir: old_str.clone(),
                    change: db::ItemChange {
                        id: item_a.id.clone(),
                        dir_path: item_a.dir_path.clone(),
                        base_name: item_a.base_name.clone(),
                        media_type: item_a.media_type.clone(),
                        jpg_path: item_a.jpg_path.clone(),
                        raw_path: item_a.raw_path.clone(),
                        video_path: item_a.video_path.clone(),
                        status: "keep".to_string(),
                        rating: 5,
                        color_label: "green".to_string(),
                        tags: vec!["人像".to_string(), "精选".to_string()],
                        description: "婚礼主摄影".to_string(),
                        camera: item_a.camera.clone(),
                        lens: item_a.lens.clone(),
                        focal_length: item_a.focal_length.clone(),
                        date_taken: item_a.date_taken.clone(),
                        modified_ms: item_a.modified_ms,
                        exif_checked: true,
                        rotation: 0,
                        flip_h: false,
                        flip_v: false,
                    },
                },
                ScopedItemChange {
                    root_dir: old_str.clone(),
                    change: db::ItemChange {
                        id: item_b.id.clone(),
                        dir_path: item_b.dir_path.clone(),
                        base_name: item_b.base_name.clone(),
                        media_type: item_b.media_type.clone(),
                        jpg_path: item_b.jpg_path.clone(),
                        raw_path: item_b.raw_path.clone(),
                        video_path: item_b.video_path.clone(),
                        status: "reject".to_string(),
                        rating: 1,
                        color_label: "red".to_string(),
                        tags: vec!["闭眼".to_string()],
                        description: "眨眼废片".to_string(),
                        camera: item_b.camera.clone(),
                        lens: item_b.lens.clone(),
                        focal_length: item_b.focal_length.clone(),
                        date_taken: item_b.date_taken.clone(),
                        modified_ms: item_b.modified_ms,
                        exif_checked: true,
                        rotation: 0,
                        flip_h: false,
                        flip_v: false,
                    },
                },
            ],
            false,
        )
        .unwrap();

        assert_eq!(db::search_fts(&old_dir, "婚礼").unwrap(), vec![item_a.id.clone()]);

        // Move folder on disk to new_dir
        fs::rename(&old_dir, &new_dir).unwrap();
        let new_str = new_dir.to_string_lossy().to_string();

        let migrated_count = db::migrate_root_path(&new_dir, Some(&old_str)).unwrap();
        assert_eq!(migrated_count, 2);

        let after_move = scan_single_directory_sync(&new_str, true).unwrap();
        assert_eq!(after_move.len(), 2);
        let moved_a = after_move.iter().find(|i| i.base_name == "A").unwrap();
        let moved_b = after_move.iter().find(|i| i.base_name == "B").unwrap();
        assert!(moved_a.id.contains(&new_str));
        assert_eq!(moved_a.status, "keep");
        assert_eq!(moved_a.rating, 5);
        assert_eq!(moved_a.color_label, "green");
        assert_eq!(moved_a.tags, vec!["人像".to_string(), "精选".to_string()]);
        assert_eq!(moved_a.description, "婚礼主摄影");
        assert_eq!(moved_b.status, "reject");
        assert_eq!(moved_b.rating, 1);
        assert_eq!(moved_b.tags, vec!["闭眼".to_string()]);

        assert_eq!(db::search_fts(&new_dir, "婚礼").unwrap(), vec![moved_a.id.clone()]);

        // Auto-detect fallback: move again to third_dir and scan directly without explicit hint
        fs::rename(&new_dir, &third_dir).unwrap();
        let third_str = third_dir.to_string_lossy().to_string();
        let auto_moved = scan_single_directory_sync(&third_str, true).unwrap();
        let auto_a = auto_moved.iter().find(|i| i.base_name == "A").unwrap();
        assert_eq!(auto_a.status, "keep");
        assert_eq!(auto_a.rating, 5);
        assert_eq!(auto_a.tags, vec!["人像".to_string(), "精选".to_string()]);

        // Verify LibraryStore path updates, last_item_id rewrite, deduplication, and legacy JSON compat
        let legacy_json = r#"{"history":[{"path":"C:\\old","note":"","total":1,"reviewed":1,"kept":1,"last_opened_ms":5}],"projects":[]}"#;
        let legacy_store: library::LibraryStore = serde_json::from_str(legacy_json).unwrap();
        assert!(legacy_store.history[0].last_item_id.is_none());

        let mut store = library::LibraryStore::default();
        store.history.push(library::HistoryEntry {
            path: old_str.clone(),
            note: "外景备注".to_string(),
            total: 2,
            reviewed: 2,
            kept: 1,
            last_opened_ms: 1000,
            last_item_id: Some(item_a.id.clone()),
            last_item_name: Some("A".to_string()),
        });
        store.projects.push(library::Project {
            id: "p1".to_string(),
            name: "Project 1".to_string(),
            note: String::new(),
            folders: vec![library::ProjectFolder {
                path: old_str.clone(),
                note: "主目录".to_string(),
            }],
            created_ms: 100,
            last_item_id: Some(item_b.id.clone()),
            last_item_name: Some("B".to_string()),
        });
        store.projects.push(library::Project {
            id: "p2".to_string(),
            name: "Project 2".to_string(),
            note: String::new(),
            folders: vec![
                library::ProjectFolder {
                    path: old_str.clone(),
                    note: "待合并备注".to_string(),
                },
                library::ProjectFolder {
                    path: new_str.clone(),
                    note: String::new(),
                },
            ],
            created_ms: 200,
            last_item_id: None,
            last_item_name: None,
        });

        relocate_library_paths(&mut store, &old_str, &new_str);
        assert_eq!(store.history.len(), 1);
        assert_eq!(store.history[0].path, new_str);
        assert_eq!(store.history[0].note, "外景备注");
        assert_eq!(store.history[0].last_item_id.as_deref(), Some(moved_a.id.as_str()));
        assert_eq!(store.history[0].last_item_name.as_deref(), Some("A"));
        assert_eq!(store.projects[0].folders.len(), 1);
        assert_eq!(store.projects[0].folders[0].path, new_str);
        assert_eq!(store.projects[0].folders[0].note, "主目录");
        assert_eq!(store.projects[0].last_item_id.as_deref(), Some(moved_b.id.as_str()));
        assert_eq!(store.projects[0].last_item_name.as_deref(), Some("B"));
        assert_eq!(store.projects[1].folders.len(), 1);
        assert_eq!(store.projects[1].folders[0].path, new_str);
        assert_eq!(store.projects[1].folders[0].note, "待合并备注");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_prewarm_progress_streams_incrementally() {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let sem = Arc::new(Semaphore::new(2));
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<usize>();
            let producer_done = Arc::new(AtomicBool::new(false));
            let producer_done_flag = Arc::clone(&producer_done);

            let producer_tx = tx.clone();
            drop(tx);
            tokio::spawn(async move {
                for idx in 0..12usize {
                    let Ok(permit) = sem.clone().acquire_owned().await else {
                        break;
                    };
                    let worker_tx = producer_tx.clone();
                    tokio::spawn(async move {
                        let _p = permit;
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        let _ = worker_tx.send(idx);
                    });
                }
                // Wait long enough before returning only in the sense that producer loop itself took multiple batches;
                // once last permit acquired there may still be 2 workers running, or even earlier:
                producer_done_flag.store(true, Ordering::SeqCst);
                drop(producer_tx);
            });

            let mut received_before_producer_done = 0usize;
            let mut total_received = 0usize;
            while let Some(_item) = rx.recv().await {
                if !producer_done.load(Ordering::SeqCst) {
                    received_before_producer_done += 1;
                }
                total_received += 1;
            }
            assert_eq!(total_received, 12);
            assert!(
                received_before_producer_done > 0,
                "consumer must receive items while producer is still acquiring permits (got {})",
                received_before_producer_done
            );
        });
    }

    #[test]
    fn test_list_media_subdirectories_tree_and_counts() {
        let base = std::env::temp_dir().join("image_select_subdirs_tree_test_2026");
        let _ = fs::remove_dir_all(&base);

        let d1 = base.join("Day1");
        let d2 = base.join("Day2");
        let d10 = base.join("Day10");
        let d2_a = d2.join("CameraA");
        let d2_b = d2.join("CameraB");
        let empty_dir = base.join("EmptyFolder");
        let hidden_dir = base.join(".hidden_cache");

        fs::create_dir_all(&d1).unwrap();
        fs::create_dir_all(&d2_a).unwrap();
        fs::create_dir_all(&d2_b).unwrap();
        fs::create_dir_all(&d10).unwrap();
        fs::create_dir_all(&empty_dir).unwrap();
        fs::create_dir_all(&hidden_dir).unwrap();

        // Root direct photo should not appear as a subdirectory entry
        fs::write(base.join("ROOT_ONLY.JPG"), b"jpg").unwrap();
        // Day1: paired JPG+RAW counts as 1 + 1 MP4 = 2
        fs::write(d1.join("IMG_001.JPG"), b"jpg").unwrap();
        fs::write(d1.join("IMG_001.NEF"), b"raw").unwrap();
        fs::write(d1.join("CLIP_01.MP4"), b"mp4").unwrap();
        // Day2/CameraA: 2 images, Day2/CameraB: 1 image -> Day2 total_count = 3, direct_count = 0
        fs::write(d2_a.join("A1.JPG"), b"jpg").unwrap();
        fs::write(d2_a.join("A2.ARW"), b"raw").unwrap();
        fs::write(d2_b.join("B1.JPG"), b"jpg").unwrap();
        // Day10: 1 image (natural order places Day1, Day2, Day10)
        fs::write(d10.join("Z1.JPG"), b"jpg").unwrap();
        // Ignored / non-media
        fs::write(empty_dir.join("notes.txt"), b"txt").unwrap();
        fs::write(hidden_dir.join("IGNORED.JPG"), b"jpg").unwrap();

        let entries = list_media_subdirectories_sync(&base.to_string_lossy()).unwrap();
        let summary: Vec<(&str, usize, usize, usize)> = entries
            .iter()
            .map(|e| (e.rel_path.as_str(), e.depth, e.direct_count, e.total_count))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("Day1", 1, 2, 2),
                ("Day2", 1, 0, 3),
                ("Day2/CameraA", 2, 2, 2),
                ("Day2/CameraB", 2, 1, 1),
                ("Day10", 1, 1, 1),
            ]
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_parent_child_db_review_inheritance() {
        let base = std::env::temp_dir().join("image_select_parent_child_db_test_2026");
        let _ = fs::remove_dir_all(&base);
        let parent = base.join("Wedding");
        let child_a = parent.join("CamA");
        let child_b = parent.join("CamB");
        fs::create_dir_all(&child_a).unwrap();
        fs::create_dir_all(&child_b).unwrap();

        fs::write(child_a.join("A_001.JPG"), b"jpg_a").unwrap();
        fs::write(child_b.join("B_001.JPG"), b"jpg_b").unwrap();

        let parent_str = parent.to_string_lossy().to_string();
        let child_a_str = child_a.to_string_lossy().to_string();
        let child_b_str = child_b.to_string_lossy().to_string();

        // 1. Open parent recursively and review A_001 -> open child_a directly -> must inherit keep/rating/tags
        let parent_items = scan_single_directory_internal(&parent_str, true, false, None, 0).unwrap();
        assert_eq!(parent_items.len(), 2);
        let item_a = parent_items.iter().find(|i| i.base_name == "A_001").unwrap();
        save_item_changes_sync(
            Some(&parent_str),
            &[ScopedItemChange {
                root_dir: parent_str.clone(),
                change: db::ItemChange {
                    id: item_a.id.clone(),
                    dir_path: item_a.dir_path.clone(),
                    base_name: item_a.base_name.clone(),
                    media_type: item_a.media_type.clone(),
                    jpg_path: item_a.jpg_path.clone(),
                    raw_path: item_a.raw_path.clone(),
                    video_path: item_a.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 5,
                    color_label: "green".to_string(),
                    tags: vec!["主摄".to_string()],
                    description: "from parent".to_string(),
                    camera: item_a.camera.clone(),
                    lens: item_a.lens.clone(),
                    focal_length: item_a.focal_length.clone(),
                    date_taken: item_a.date_taken.clone(),
                    modified_ms: item_a.modified_ms,
                    exif_checked: true,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            }],
            false,
        )
        .unwrap();

        let child_a_items = scan_single_directory_internal(&child_a_str, true, false, None, 0).unwrap();
        assert_eq!(child_a_items.len(), 1);
        assert_eq!(child_a_items[0].status, "keep");
        assert_eq!(child_a_items[0].rating, 5);
        assert_eq!(child_a_items[0].color_label, "green");
        assert_eq!(child_a_items[0].tags, vec!["主摄".to_string()]);
        assert_eq!(child_a_items[0].description, "from parent");

        // 2. Review B_001 directly inside child_b -> reopen parent recursively -> must inherit reject/rating/tags
        let child_b_items = scan_single_directory_internal(&child_b_str, true, false, None, 0).unwrap();
        assert_eq!(child_b_items.len(), 1);
        let item_b = &child_b_items[0];
        save_item_changes_sync(
            Some(&child_b_str),
            &[ScopedItemChange {
                root_dir: child_b_str.clone(),
                change: db::ItemChange {
                    id: item_b.id.clone(),
                    dir_path: item_b.dir_path.clone(),
                    base_name: item_b.base_name.clone(),
                    media_type: item_b.media_type.clone(),
                    jpg_path: item_b.jpg_path.clone(),
                    raw_path: item_b.raw_path.clone(),
                    video_path: item_b.video_path.clone(),
                    status: "reject".to_string(),
                    rating: 2,
                    color_label: "red".to_string(),
                    tags: vec!["虚焦".to_string()],
                    description: "from child".to_string(),
                    camera: item_b.camera.clone(),
                    lens: item_b.lens.clone(),
                    focal_length: item_b.focal_length.clone(),
                    date_taken: item_b.date_taken.clone(),
                    modified_ms: item_b.modified_ms,
                    exif_checked: true,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            }],
            false,
        )
        .unwrap();

        let parent_reopened = scan_single_directory_internal(&parent_str, true, false, None, 0).unwrap();
        let reopened_b = parent_reopened.iter().find(|i| i.base_name == "B_001").unwrap();
        assert_eq!(reopened_b.status, "reject");
        assert_eq!(reopened_b.rating, 2);
        assert_eq!(reopened_b.color_label, "red");
        assert_eq!(reopened_b.tags, vec!["虚焦".to_string()]);
        assert_eq!(reopened_b.description, "from child");

        let _ = fs::remove_dir_all(&base);
    }

    fn find_all_embedded_jpegs(data: &[u8]) -> Vec<&[u8]> {
        let mut list = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if let Some(pos) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
                let start = i + pos;
                if start + 3 < data.len() && matches!(data[start + 3], 0xE0 | 0xE1 | 0xDB | 0xC0 | 0xFE) {
                    if let Some(end_rel) = data[start + 4..].windows(2).position(|w| w == [0xFF, 0xD9]) {
                        let end = start + 4 + end_rel + 2;
                        list.push(&data[start..end]);
                        i = end;
                        continue;
                    } else {
                        break;
                    }
                }
                i = start + 3;
            } else {
                break;
            }
        }
        list
    }

    #[test]
    fn test_raw_outer_exif_orientation_fixes_thumb_and_preview() {
        let base = std::env::temp_dir().join(format!(
            "image_select_test_raw_orient_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // Construct a 640x320 landscape embedded JPEG (>30KB so embedded extractor picks it) without EXIF orientation
        let landscape_img = image::RgbImage::from_fn(640, 320, |x, y| {
            let mut h = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263));
            h = (h ^ (h >> 13)).wrapping_mul(1274126177);
            let r = (h & 0xFF) as u8;
            let g = ((h >> 8) & 0xFF) as u8;
            let b = ((h >> 16) & 0xFF) as u8;
            image::Rgb([r, g, b])
        });
        let mut embedded_jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(landscape_img)
            .write_to(
                &mut std::io::Cursor::new(&mut embedded_jpeg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        assert!(embedded_jpeg.len() >= 30_000, "embedded len={}", embedded_jpeg.len());

        // Wrap in minimal little-endian TIFF container (.arw) with IFD0 Orientation = 6 (CW 90 deg portrait)
        let mut arw_bytes = Vec::new();
        arw_bytes.extend_from_slice(b"II");
        arw_bytes.extend_from_slice(&42u16.to_le_bytes());
        arw_bytes.extend_from_slice(&8u32.to_le_bytes());
        arw_bytes.extend_from_slice(&1u16.to_le_bytes()); // IFD0 entry count = 1
        arw_bytes.extend_from_slice(&0x0112u16.to_le_bytes()); // Tag: Orientation
        arw_bytes.extend_from_slice(&3u16.to_le_bytes()); // Type: SHORT
        arw_bytes.extend_from_slice(&1u32.to_le_bytes()); // Count: 1
        arw_bytes.extend_from_slice(&6u16.to_le_bytes()); // Value: 6 (Rotate 90 CW)
        arw_bytes.extend_from_slice(&0u16.to_le_bytes()); // padding
        arw_bytes.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        arw_bytes.extend_from_slice(&embedded_jpeg);

        let raw_path = base.join("DSC_PORTRAIT.ARW");
        fs::write(&raw_path, &arw_bytes).unwrap();
        let raw_str = raw_path.to_string_lossy().to_string();

        assert_eq!(media::read_exif_orientation_from_path(&raw_path), Some(6));

        let preview_file = ensure_raw_preview_sync(&raw_str).unwrap();
        let preview_dims = image::image_dimensions(&preview_file).unwrap();
        assert!(
            preview_dims.1 > preview_dims.0,
            "expected portrait RAW preview, got {}x{}",
            preview_dims.0,
            preview_dims.1
        );

        let thumb_file = ensure_thumbnail_sync(&raw_str, true, false).unwrap();
        let thumb_dims = image::image_dimensions(&thumb_file).unwrap();
        assert!(
            thumb_dims.1 > thumb_dims.0,
            "expected portrait RAW thumb, got {}x{}",
            thumb_dims.0,
            thumb_dims.1
        );

        let _ = fs::remove_file(&preview_file);
        let _ = fs::remove_file(&thumb_file);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_rotation_flip_persists_in_db() {
        let base = std::env::temp_dir().join(format!(
            "image_select_test_rot_flip_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let img = image::RgbImage::from_fn(120, 80, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
        });
        let jpg_path = base.join("SHOT_001.JPG");
        img.save(&jpg_path).unwrap();

        let base_str = base.to_string_lossy().to_string();
        let items = scan_single_directory_internal(&base_str, false, false, None, 0).unwrap();
        assert_eq!(items.len(), 1);
        let item = &items[0];
        assert_eq!(item.rotation, 0);
        assert!(!item.flip_h);
        assert!(!item.flip_v);

        save_item_changes_sync(
            Some(&base_str),
            &[ScopedItemChange {
                root_dir: base_str.clone(),
                change: db::ItemChange {
                    id: item.id.clone(),
                    dir_path: item.dir_path.clone(),
                    base_name: item.base_name.clone(),
                    media_type: item.media_type.clone(),
                    jpg_path: item.jpg_path.clone(),
                    raw_path: item.raw_path.clone(),
                    video_path: item.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 4,
                    color_label: "blue".to_string(),
                    tags: vec!["竖拍".to_string()],
                    description: "rot90".to_string(),
                    camera: item.camera.clone(),
                    lens: item.lens.clone(),
                    focal_length: item.focal_length.clone(),
                    date_taken: item.date_taken.clone(),
                    modified_ms: item.modified_ms,
                    exif_checked: true,
                    rotation: 90,
                    flip_h: true,
                    flip_v: false,
                },
            }],
            false,
        )
        .unwrap();

        let reloaded = scan_single_directory_internal(&base_str, false, false, None, 0).unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].rotation, 90);
        assert!(reloaded[0].flip_h);
        assert!(!reloaded[0].flip_v);

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_video_first_frame_and_hover_proxy() {
        let base = std::env::temp_dir().join(format!(
            "image_select_test_video_hover_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let src_mp4 = base.join("CLIP_001.MP4");
        video_ai::win_mf::synth_test_h264_mp4(&src_mp4, 640, 360, 4).unwrap();
        let src_str = src_mp4.to_string_lossy().to_string();

        let thumb_file = ensure_thumbnail_sync(&src_str, false, true).unwrap();
        let thumb_dims = image::image_dimensions(&thumb_file).unwrap();
        assert!(thumb_dims.0 > 0 && thumb_dims.1 > 0);

        let first_frame = video_ai::extract_video_first_frame_jpeg(&src_mp4, 480).unwrap();
        assert!(first_frame.starts_with(&[0xFF, 0xD8]));

        let hover_mp4 = base.join("hover_preview.mp4");
        let generated = video_ai::generate_hover_video_proxy(&src_mp4, &hover_mp4).unwrap();
        assert!(generated.exists());
        let probed = video_ai::probe_video_item(&generated);
        assert!(probed.width.unwrap_or(0) > 0);
        assert!(probed.height.unwrap_or(0) > 0);

        let _ = fs::remove_file(&thumb_file);
        let _ = fs::remove_dir_all(&base);
    }
}
