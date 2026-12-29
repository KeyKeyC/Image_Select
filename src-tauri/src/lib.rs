mod ai;
mod db;
mod focus;
mod ingest;
mod library;
mod matches;
mod mcp;
mod media;
mod media_version;
mod output_names;
mod proofs;
mod tutorial;
mod video_ai;
mod xmp;

use image::imageops::FilterType;
use image::{ColorType, ImageEncoder};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, File};
use media_version::{cache_key_for_file, FileVersions};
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
pub(crate) struct TaskCancelGuard {
    registry: &'static TaskCancelRegistry,
    key: String,
}

impl Drop for TaskCancelGuard {
    fn drop(&mut self) {
        self.registry.finish(&self.key);
    }
}

pub(crate) struct TaskCancelRegistry {
    state: Mutex<TaskCancelState>,
    seq: AtomicU64,
}

struct TaskCancelState {
    active: HashMap<String, Arc<AtomicBool>>,
    cancelled_recent: VecDeque<String>,
}

impl TaskCancelRegistry {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(TaskCancelState {
                active: HashMap::new(),
                cancelled_recent: VecDeque::new(),
            }),
            seq: AtomicU64::new(1),
        }
    }

    pub(crate) fn register(&'static self, task_id: Option<String>) -> (Arc<AtomicBool>, TaskCancelGuard) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = task_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("__anon_{}", self.seq.fetch_add(1, Ordering::Relaxed)));
        let already_cancelled = st.cancelled_recent.iter().any(|k| k == &key);
        let token = if let Some(existing) = st.active.get(&key) {
            if already_cancelled {
                existing.store(true, Ordering::SeqCst);
            }
            existing.clone()
        } else {
            let t = Arc::new(AtomicBool::new(already_cancelled));
            st.active.insert(key.clone(), t.clone());
            t
        };
        (
            token,
            TaskCancelGuard {
                registry: self,
                key,
            },
        )
    }

    pub(crate) fn cancel(&self, task_id: Option<&str>) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(raw_id) = task_id.map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(tok) = st.active.get(raw_id) {
                tok.store(true, Ordering::SeqCst);
            }
            if !st.cancelled_recent.iter().any(|k| k == raw_id) {
                if st.cancelled_recent.len() >= 64 {
                    st.cancelled_recent.pop_front();
                }
                st.cancelled_recent.push_back(raw_id.to_string());
            }
        } else {
            for tok in st.active.values() {
                tok.store(true, Ordering::SeqCst);
            }
        }
    }

    fn finish(&self, key: &str) {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.active.remove(key);
    }
}

static EXTRACT_CANCEL_REGISTRY: OnceLock<TaskCancelRegistry> = OnceLock::new();
static ROOT_WRITE_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();

fn extract_cancel_registry() -> &'static TaskCancelRegistry {
    EXTRACT_CANCEL_REGISTRY.get_or_init(TaskCancelRegistry::new)
}

pub(crate) fn with_sorted_root_locks<T>(roots: &[String], f: impl FnOnce() -> T) -> T {
    let mut keys: Vec<String> = roots
        .iter()
        .map(|r| norm_slash_key(&canonicalize_best_effort(Path::new(r))))
        .filter(|k| !k.is_empty())
        .collect();
    keys.sort();
    keys.dedup();

    let locks: Vec<Arc<Mutex<()>>> = {
        let mut map = ROOT_WRITE_LOCKS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        keys.into_iter()
            .map(|k| map.entry(k).or_insert_with(|| Arc::new(Mutex::new(()))).clone())
            .collect()
    };

    let mut guards = Vec::with_capacity(locks.len());
    for lk in &locks {
        guards.push(lk.lock().unwrap_or_else(|e| e.into_inner()));
    }
    f()
}

pub(crate) fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return true;
        }
    }
    false
}

pub(crate) fn resolve_dir_with_reparse_check(path: &Path, label: &str) -> Result<String, String> {
    resolve_dir_with_reparse_check_inner(path, label, false)
}

fn resolve_dir_with_reparse_check_inner(
    path: &Path,
    label: &str,
    allow_regular_file: bool,
) -> Result<String, String> {
    if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
        return Err(format!("{label}不能为空"));
    }
    let abs = std::path::absolute(path).map_err(|e| format!("无法解析{label}: {e}"))?;
    let mut cur = abs.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let resolved = loop {
        match fs::symlink_metadata(cur) {
            Ok(meta) => {
                if is_reparse_or_symlink(&meta) {
                    let mut base = fs::canonicalize(cur)
                        .map_err(|e| format!("无法解析{label} ({}): {e}", cur.display()))?;
                    for seg in tail.into_iter().rev() {
                        base.push(seg);
                    }
                    break base;
                }
                if !meta.is_dir() {
                    if allow_regular_file {
                        // Regular file blocking a derived subdirectory: let create_dir_all fail per-item
                        // so partial_move preserves source XMP and sibling transfers cleanly.
                        if let Some(name) = cur.file_name() {
                            tail.push(name.to_os_string());
                            if let Some(parent) = cur.parent() {
                                cur = parent;
                                continue;
                            }
                        }
                    }
                    return Err(format!("{label}不是有效目录: {}", cur.display()));
                }
                let mut base = fs::canonicalize(cur)
                    .map_err(|e| format!("无法解析{label} ({}): {e}", cur.display()))?;
                for seg in tail.into_iter().rev() {
                    base.push(seg);
                }
                break base;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if let Some(name) = cur.file_name() {
                    tail.push(name.to_os_string());
                    if let Some(parent) = cur.parent() {
                        cur = parent;
                        continue;
                    }
                } else if cur.components().any(|c| c == std::path::Component::ParentDir) {
                    return Err(format!("{label}包含非法父目录跳转: {}", path.display()));
                }
                return Err(format!("无法定位{label}的父目录: {}", path.display()));
            }
            Err(e) => {
                return Err(format!("无法检查{label} ({}): {e}", cur.display()));
            }
        }
    };
    if tail_has_non_normal(&resolved) {
        return Err(format!("{label}包含非法路径段: {}", path.display()));
    }
    Ok(strip_win_extended_prefix(resolved))
}

fn tail_has_non_normal(p: &Path) -> bool {
    p.components().any(|c| matches!(c, std::path::Component::ParentDir))
}

pub(crate) fn validate_output_dir_within_root(
    root: &Path,
    candidate: &Path,
    forbidden_roots: &[(&str, &str)],
    label: &str,
) -> Result<String, String> {
    let resolved_root = resolve_dir_with_reparse_check(root, label)?;
    let abs_cand = std::path::absolute(candidate)
        .map_err(|e| format!("无法解析{label}: {e}"))?;
    let abs_root = std::path::absolute(root)
        .map_err(|e| format!("无法解析{label}根目录: {e}"))?;

    // Check non-existent tail components from abs_root down to abs_cand are strictly Normal.
    if let Ok(rel) = abs_cand.strip_prefix(&abs_root) {
        if !rel
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
        {
            return Err(format!("{label}包含非法子目录路径段: {}", candidate.display()));
        }
        // Check every existing segment inside root is not a symlink/reparse point.
        let mut probe = abs_root.clone();
        for seg in rel.components() {
            probe.push(seg);
            match fs::symlink_metadata(&probe) {
                Ok(meta) => {
                    if is_reparse_or_symlink(&meta) {
                        return Err(format!(
                            "{label}包含符号链接或重解析点，已拒绝: {}",
                            probe.display()
                        ));
                    }
                    if !meta.is_dir() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
                Err(e) => return Err(format!("无法检查{label} ({}): {e}", probe.display())),
            }
        }
    } else if abs_cand.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(format!("{label}包含非法父目录跳转: {}", candidate.display()));
    }

    let resolved_cand = resolve_dir_with_reparse_check_inner(&abs_cand, label, true)?;
    if !is_path_equal_or_inside(&resolved_cand, &resolved_root) {
        return Err(format!(
            "{label}超出所选根目录边界 ({} -> {})",
            candidate.display(),
            resolved_cand
        ));
    }
    for &(forb_label, forb_path) in forbidden_roots {
        if is_path_equal_or_inside(&resolved_cand, forb_path)
            || is_path_equal_or_inside(forb_path, &resolved_cand)
        {
            return Err(format!(
                "{label}不能与{forb_label}相同或互相包含 ({} <-> {})",
                resolved_cand, forb_path
            ));
        }
    }
    Ok(resolved_cand)
}

pub(crate) fn validate_file_for_destructive_op_checked(
    path: &Path,
    expected_parent: Option<&Path>,
    expected_root: Option<&Path>,
    trusted_canonical_root: Option<&str>,
) -> Result<Option<fs::Metadata>, String> {
    let trusted_root = trusted_canonical_root
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Validate expected root and trusted canonical root BEFORE treating a missing file as NotFound,
    // so swapping a root (or ancestor) to a directory without the file still aborts before DB cleanup.
    let exp_root_canon = if let Some(exp_root) = expected_root {
        let exp_root_meta = fs::symlink_metadata(exp_root)
            .map_err(|e| format!("无法检查根目录 ({}): {e}", exp_root.display()))?;
        if !exp_root_meta.is_dir() {
            return Err(format!("根目录无效: {}", exp_root.display()));
        }
        if is_reparse_or_symlink(&exp_root_meta) {
            return Err(format!(
                "根目录是符号链接或重解析点，拒绝破坏性操作: {}",
                exp_root.display()
            ));
        }
        let canon = strip_win_extended_prefix(
            fs::canonicalize(exp_root)
                .map_err(|e| format!("无法解析根目录 ({}): {e}", exp_root.display()))?,
        );
        if let Some(trusted) = trusted_root {
            if norm_slash_key(&canon) != norm_slash_key(trusted) {
                return Err(format!(
                    "根目录实际位置与扫描时不一致，拒绝破坏性操作 ({} != {})",
                    canon, trusted
                ));
            }
        }
        Some(canon)
    } else {
        None
    };

    let parent = path
        .parent()
        .ok_or_else(|| format!("无法确定父目录: {}", path.display()))?;
    let parent_meta = match fs::symlink_metadata(parent) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Root (and trusted canonical root, if any) has already been verified untouched.
            return Ok(None);
        }
        Err(e) => return Err(format!("无法检查父目录 ({}): {e}", parent.display())),
    };
    if !parent_meta.is_dir() {
        return Err(format!("父路径不是目录: {}", parent.display()));
    }
    if is_reparse_or_symlink(&parent_meta) {
        return Err(format!(
            "父目录是符号链接或重解析点，拒绝破坏性操作: {}",
            parent.display()
        ));
    }
    let parent_canon = strip_win_extended_prefix(
        fs::canonicalize(parent).map_err(|e| format!("无法解析父目录 ({}): {e}", parent.display()))?,
    );

    if let Some(exp_parent) = expected_parent {
        let exp_parent_meta = fs::symlink_metadata(exp_parent)
            .map_err(|e| format!("无法检查预期目录 ({}): {e}", exp_parent.display()))?;
        if !exp_parent_meta.is_dir() {
            return Err(format!("预期目录无效: {}", exp_parent.display()));
        }
        if is_reparse_or_symlink(&exp_parent_meta) {
            return Err(format!(
                "预期目录是符号链接或重解析点，拒绝破坏性操作: {}",
                exp_parent.display()
            ));
        }
        let exp_parent_canon = strip_win_extended_prefix(
            fs::canonicalize(exp_parent)
                .map_err(|e| format!("无法解析预期目录 ({}): {e}", exp_parent.display()))?,
        );
        if norm_slash_key(&parent_canon) != norm_slash_key(&exp_parent_canon) {
            return Err(format!(
                "文件父目录与预期目录不一致 ({} != {})",
                parent_canon, exp_parent_canon
            ));
        }
    }

    if let (Some(exp_root), Some(ref root_canon)) = (expected_root, &exp_root_canon) {
        if !is_path_equal_or_inside(&parent_canon, root_canon) {
            return Err(format!(
                "文件路径超出所属根目录 ({} 不在 {} 内)",
                parent_canon, root_canon
            ));
        }
        // Reject any symlink/reparse directory segment between exp_root and parent.
        let abs_parent = std::path::absolute(parent).unwrap_or_else(|_| parent.to_path_buf());
        let abs_root = std::path::absolute(exp_root).unwrap_or_else(|_| exp_root.to_path_buf());
        if let Ok(rel) = abs_parent.strip_prefix(&abs_root) {
            let mut probe = abs_root;
            for seg in rel.components() {
                probe.push(seg);
                let seg_meta = fs::symlink_metadata(&probe)
                    .map_err(|e| format!("无法检查子目录 ({}): {e}", probe.display()))?;
                if is_reparse_or_symlink(&seg_meta) {
                    return Err(format!(
                        "路径包含符号链接或重解析点目录，拒绝破坏性操作: {}",
                        probe.display()
                    ));
                }
            }
        }
    } else if let Some(trusted) = trusted_root {
        if !is_path_equal_or_inside(&parent_canon, trusted) {
            return Err(format!(
                "文件路径超出扫描时的实际根目录 ({} 不在 {} 内)",
                parent_canon, trusted
            ));
        }
    }

    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("无法检查文件状态 ({}): {e}", path.display())),
    };
    if is_reparse_or_symlink(&meta) {
        return Err(format!("拒绝操作符号链接或重解析点: {}", path.display()));
    }
    if !meta.is_file() {
        return Err(format!("拒绝操作非普通文件（如目录）: {}", path.display()));
    }

    Ok(Some(meta))
}
static HIGH_PRIO_DECODES: AtomicUsize = AtomicUsize::new(0);
static PREWARM_SESSION_ID: AtomicU64 = AtomicU64::new(0);
static CACHE_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
static CACHE_GEN_LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
const BROWSER_NATIVE_IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "webp"];

fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

fn unique_temp_path_in_same_dir(dest: &Path, prefix: &str, ext: &str) -> PathBuf {
    let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let stem = dest.file_stem().and_then(|s| s.to_str()).unwrap_or("tmp");
    let ext_part = if ext.is_empty() {
        String::new()
    } else {
        format!(".{}", ext)
    };
    parent.join(format!(
        ".{}_{}_{}_{}{}",
        prefix,
        stem,
        std::process::id(),
        seq,
        ext_part
    ))
}

fn atomic_rename_cache_tmp(tmp: &Path, dest: &Path) -> Result<(), String> {
    if !is_non_empty_file(tmp) {
        let _ = fs::remove_file(tmp);
        return Err("生成的缓存文件为空".to_string());
    }
    match fs::rename(tmp, dest) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(tmp);
            if is_non_empty_file(dest) {
                Ok(())
            } else {
                Err(format!("写入缓存失败: {}", e))
            }
        }
    }
}

fn atomic_write_cache_bytes(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("缓存数据为空".to_string());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("创建缓存目录失败: {}", e))?;
    }
    let ext = dest.extension().and_then(|e| e.to_str()).unwrap_or("tmp");
    let tmp = unique_temp_path_in_same_dir(dest, "cache_tmp", ext);
    if let Err(e) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("写入缓存失败: {}", e));
    }
    atomic_rename_cache_tmp(&tmp, dest)
}

fn with_cache_key_lock<T, F>(key: &str, f: F) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String>,
{
    let lock = {
        let map_mutex = CACHE_GEN_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut map = map_mutex.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 8192 {
            map.retain(|_, v| Arc::strong_count(v) > 1);
        }
        Arc::clone(
            map.entry(key.to_string())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    };
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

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
    #[serde(default)]
    pub canonical_root: Option<String>,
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
    pub source_key: String,
    #[serde(default)]
    pub pair_key: Option<String>,
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub flip_h: bool,
    #[serde(default)]
    pub flip_v: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ScopedItemChange {
    #[serde(flatten)]
    pub(crate) versions: FileVersions,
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
    #[serde(flatten)]
    pub(crate) versions: FileVersions,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub root_dir: String,
    #[serde(default)]
    pub canonical_root: Option<String>,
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
    #[serde(default)]
    pub source_key: String,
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

pub(crate) fn norm_slash_key(raw: &str) -> String {
    let unified = raw.trim().replace('\\', "/");
    let trimmed = if unified == "/" {
        "/"
    } else {
        unified.trim_end_matches('/')
    };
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
    if c == p {
        return true;
    }
    if p == "/" {
        return c.starts_with('/');
    }
    c.starts_with(&format!("{}/", p))
}

pub(crate) fn list_media_subdirectories_sync(dir_path: &str) -> Result<Vec<SubdirEntry>, String> {
    let root = Path::new(dir_path);
    if !root.exists() || !root.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", dir_path));
    }

    let mut direct_images: HashMap<PathBuf, HashMap<String, [usize; 2]>> = HashMap::new();
    let mut direct_videos: HashMap<PathBuf, usize> = HashMap::new();

    let walker = WalkDir::new(root)
        .min_depth(1)
        .max_depth(6)
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir()
                    && e.file_name()
                        .to_str()
                        .is_some_and(is_ignored_subdir_name))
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
                let counts = direct_images.entry(parent.to_path_buf()).or_default()
                    .entry(stem.to_lowercase()).or_default();
                counts[usize::from(is_ext_in(&ext, RAW_EXTS))] += 1;
            }
        } else if is_ext_in(&ext, VIDEO_EXTS) {
            *direct_videos.entry(parent.to_path_buf()).or_insert(0) += 1;
        }
    }

    let mut direct_counts: HashMap<PathBuf, usize> = HashMap::new();
    for (dir, stems) in direct_images {
        *direct_counts.entry(dir).or_insert(0) += stems.values()
            .map(|[images, raws]| images + raws - usize::from(*images > 0 && *raws > 0))
            .sum::<usize>();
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
    let normalized_root_str: String = {
        let trimmed = dir_path.trim();
        if cfg!(target_os = "windows") {
            let slashed = trimmed.replace('/', "\\");
            let no_trail = slashed.trim_end_matches('\\');
            if no_trail.len() == 2 && no_trail.as_bytes()[1] == b':' {
                format!("{}\\", no_trail)
            } else {
                no_trail.to_string()
            }
        } else if trimmed == "/" {
            "/".to_string()
        } else {
            trimmed.trim_end_matches('/').to_string()
        }
    };
    let root = Path::new(&normalized_root_str);
    if !root.exists() || !root.is_dir() {
        return Err(format!("所选路径不是有效文件夹: {}", dir_path));
    }

    const MAX_RESCANS: usize = 3;
    let mut attempt = 0usize;
    loop {
        let walker = if recursive {
            WalkDir::new(root)
        } else {
            WalkDir::new(root).max_depth(1)
        };
        let iter = walker.into_iter().filter_entry(|e| {
            e.depth() == 0
                || !(e.file_type().is_dir()
                    && e.file_name()
                        .to_str()
                        .is_some_and(is_ignored_subdir_name))
        });

        match scan_directory_entries(normalized_root_str.clone(), recursive, defer_exif, app, session_id, iter) {
            Ok(items) => return Ok(items),
            Err(e) if e.starts_with(db::SYNC_CONFLICT_PREFIX) && attempt + 1 < MAX_RESCANS => {
                attempt += 1;
                continue;
            }
            Err(e) => return Err(e),
        }
    }
}

fn scan_directory_entries(
    normalized_root_str: String,
    recursive: bool,
    defer_exif: bool,
    app: Option<&tauri::AppHandle>,
    session_id: u64,
    iter: impl Iterator<Item = walkdir::Result<walkdir::DirEntry>>,
) -> Result<Vec<MediaItem>, String> {
    let root = Path::new(&normalized_root_str);
    let root_canonical: Option<String> = fs::canonicalize(root).ok().map(strip_win_extended_prefix);
    // Automatic fallback if user directly opened or dropped a moved folder
    if let Err(e) = db::migrate_root_path(root, None) {
        if root.join(".image_select.db").try_exists().unwrap_or(true) {
            return Err(format!("无法迁移已有审片记录，已停止同步: {e}"));
        }
    }
    // A failed read must never be followed by upserting default review states.
    let (saved_map, can_sync) = match db::load_saved_map(root) {
        Ok(map) => (map, true),
        Err(_) if !root.join(".image_select.db").try_exists().unwrap_or(true) =>
            (HashMap::new(), false), // Allow browsing a read-only card without a database.
        Err(e) => return Err(format!("无法读取已有审片记录，已停止同步: {e}")),
    };
    let mut saved_lookup: HashMap<String, &db::SavedItemMeta> =
        HashMap::with_capacity(saved_map.len());
    for (k, v) in &saved_map {
        saved_lookup.entry(db::norm_id_key(k)).or_insert(v);
    }

    // Inherit review/EXIF records from ancestor DBs (up to 4 levels) when opening a child subfolder directly
    let mut ancestor_saved: HashMap<String, db::SavedItemMeta> = HashMap::new();
    let mut cur_anc = root.parent();
    for _ in 0..4 {
        let Some(anc) = cur_anc else { break };
        if anc.join(".image_select.db").is_file() {
            if let Ok(anc_map) = db::load_saved_map(anc) {
                for (id, meta) in anc_map {
                    if is_path_equal_or_inside(&meta.dir_path, &normalized_root_str) {
                        ancestor_saved.entry(id).or_insert(meta);
                    }
                }
            }
        }
        cur_anc = anc.parent();
    }

    struct ScannedImage {
        path: String,
        ext: String,
        stem: String,
        raw: bool,
        size: u64,
        modified: u64,
    }
    let mut image_groups: HashMap<(String, String), Vec<ScannedImage>> = HashMap::new();
    let mut videos: Vec<MediaItem> = Vec::new();
    let mut xmp_files_by_stem: HashMap<String, PathBuf> = HashMap::new();
    let mut child_db_dirs: Vec<PathBuf> = Vec::new();
    let mut seen_child_db_dirs: HashSet<PathBuf> = HashSet::new();

    let dir_name = root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&normalized_root_str)
        .to_string();
    let mut scanned_media_files = 0usize;

    // Never prune the catalog using a partial directory listing.
    for entry in iter {
        let entry = entry.map_err(|e| format!("目录扫描不完整，已保留原索引: {e}"))?;
        let path = entry.path();
        if entry.file_type().is_dir() {
            continue;
        }
        if !entry.file_type().is_file() && !fs::metadata(path)
            .map_err(|e| format!("无法检查 {}，已保留原索引: {e}", path.display()))?.is_file() {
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
        if file_name.starts_with('.') || (recursive && proofs::nested_sheet(root, path, file_name)) {
            continue;
        }

        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => e.to_lowercase(),
            None => continue,
        };

        if ext == "xmp" {
            let parent_s = path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(|| normalized_root_str.clone());
            if let Some(stem_s) = path.file_stem().and_then(|s| s.to_str()) {
                let stem_key = db::norm_id_key(&format!("{}|{}", parent_s, stem_s.to_lowercase()));
                xmp_files_by_stem.entry(stem_key).or_insert_with(|| path.to_path_buf());
            }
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
            .map(|p| {
                let s = p.to_string_lossy().to_string();
                if cfg!(target_os = "windows") {
                    s.replace('/', "\\")
                } else {
                    s
                }
            })
            .unwrap_or_else(|| normalized_root_str.clone());
        let stem = match path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };
        let path_str = {
            let s = path.to_string_lossy().to_string();
            if cfg!(target_os = "windows") {
                s.replace('/', "\\")
            } else {
                s
            }
        };
        let metadata = fs::metadata(path)
            .map_err(|e| format!("无法读取 {}，已保留原索引: {e}", path.display()))?;
        let (size, modified_ms) = meta_size_mtime(&metadata);

        scanned_media_files += 1;
        if let Some(app_h) = app {
            if scanned_media_files.is_multiple_of(64) {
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
            image_groups.entry((parent, stem.to_lowercase())).or_default().push(ScannedImage {
                path: path_str, ext, stem, raw: is_raw, size, modified: modified_ms,
            });
        } else if is_vid {
            let id = format!("{}|{}|{}", parent, stem.to_lowercase(), ext);
            let saved = saved_map
                .get(&id)
                .or_else(|| saved_lookup.get(&db::norm_id_key(&id)).copied());
            let source_key = cache_key_for_file(&path_str).unwrap_or_default();
            let cached = saved.filter(|s| !source_key.is_empty() && s.source_key == source_key);
            let mut cam = cached.and_then(|s| s.camera.clone());
            let mut dt = cached.and_then(|s| s.date_taken.clone());
            if !defer_exif && (cam.is_none() || dt.is_none()) {
                let vmeta = video_ai::read_video_metadata_fast(path);
                if cam.is_none() {
                    cam = vmeta.camera;
                }
                if dt.is_none() {
                    dt = vmeta.date_taken;
                }
            }
            videos.push(MediaItem {
                id,
                root_dir: normalized_root_str.clone(),
                canonical_root: root_canonical.clone(),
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
                lens: cached.and_then(|s| s.lens.clone()),
                focal_length: cached.and_then(|s| s.focal_length.clone()),
                date_taken: dt,
                source_key,
                pair_key: None,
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

    let mut items = Vec::with_capacity(image_groups.len() + videos.len());
    for ((parent, stem_key), mut files) in image_groups {
        let primary_id = format!("{parent}|{stem_key}");
        // Keep existing identities across rescans. Prefer JPEG for a new RAW pair.
        let previous = saved_lookup.get(&db::norm_id_key(&primary_id));
        files.sort_by_cached_key(|f| {
            let known = previous.is_some_and(|meta| {
                let old = if f.raw { &meta.raw_path } else { &meta.jpg_path };
                old.as_deref().is_some_and(|p| norm_slash_key(p) == norm_slash_key(&f.path))
            });
            let priority = if f.raw { RAW_EXTS } else { IMAGE_EXTS };
            (!known, priority.iter().position(|&e| e == f.ext), f.path.clone())
        });
        let mut primary_image = None;
        let mut primary_raw = None;
        let mut emit = |id: String, image: Option<ScannedImage>, raw: Option<ScannedImage>| {
            let first = image.as_ref().or(raw.as_ref()).unwrap();
            let base_name = if id == primary_id {
                first.stem.clone()
            } else {
                format!("{}.{}", first.stem, first.ext)
            };
            let file_size = image.iter().chain(&raw).map(|f| f.size).sum();
            let modified_ms = image.iter().chain(&raw).map(|f| f.modified).max().unwrap();
            let source_key = cache_key_for_file(&first.path).unwrap_or_default();
            let pair_key = image.as_ref().and(raw.as_ref())
                .map(|f| cache_key_for_file(&f.path).unwrap_or_default());
            let jpg_path = image.map(|f| f.path);
            let raw_path = raw.map(|f| f.path);
            let saved = saved_map
                .get(&id)
                .or_else(|| saved_lookup.get(&db::norm_id_key(&id)).copied());

            let cached = saved.filter(|s| !source_key.is_empty() && s.source_key == source_key);
            items.push(MediaItem {
                id,
                source_key,
                pair_key,
                root_dir: normalized_root_str.clone(),
                canonical_root: root_canonical.clone(),
                dir_path: parent.clone(),
                base_name,
                media_type: "image".to_string(),
                jpg_path,
                raw_path,
                video_path: None,
                status: saved
                    .map(|s| s.status.clone())
                    .unwrap_or_else(|| "pending".to_string()),
                rating: saved.map(|s| s.rating).unwrap_or(0),
                color_label: saved.map(|s| s.color_label.clone()).unwrap_or_default(),
                tags: saved.map(|s| s.tags.clone()).unwrap_or_default(),
                description: saved.map(|s| s.description.clone()).unwrap_or_default(),
                camera: cached.and_then(|s| s.camera.clone()),
                lens: cached.and_then(|s| s.lens.clone()),
                focal_length: cached.and_then(|s| s.focal_length.clone()),
                date_taken: cached.and_then(|s| s.date_taken.clone()),
                file_size,
                modified_ms,
                rotation: saved.map(|s| s.rotation).unwrap_or(0),
                flip_h: saved.map(|s| s.flip_h).unwrap_or(false),
                flip_v: saved.map(|s| s.flip_v).unwrap_or(false),
            });
        };
        for file in files {
            let slot = if file.raw { &mut primary_raw } else { &mut primary_image };
            let alt_id = format!("{}|alt:{}", primary_id, file.ext);
            if slot.is_none() && !saved_lookup.contains_key(&db::norm_id_key(&alt_id)) {
                *slot = Some(file);
            } else if file.raw {
                emit(alt_id, None, Some(file));
            } else {
                emit(alt_id, Some(file), None);
            }
        }
        if primary_image.is_some() || primary_raw.is_some() {
            emit(primary_id.clone(), primary_image, primary_raw);
        }
    }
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
                        let lid = db::norm_id_key(&id);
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
            let lid = db::norm_id_key(&id);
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

    // An explicit reset saved only to the library is still a review decision.
    // Do not resurrect older labels from another database or an unchanged XMP.
    let mut edited_ids: HashSet<String> = saved_map.iter()
        .filter(|(_, meta)| meta.review_edited)
        .map(|(id, _)| db::norm_id_key(id))
        .collect();
    let mut inherited_exif_ids: HashSet<String> = HashSet::new();
    if !fallback_meta_map.is_empty() {
        for item in &mut items {
            let fb = fallback_meta_map.get(&item.id).or_else(|| {
                if cfg!(target_os = "windows") {
                    fallback_meta_lower.get(&db::norm_id_key(&item.id))
                } else {
                    None
                }
            });
            if let Some(m) = fb {
                let edited = edited_ids.contains(&db::norm_id_key(&item.id));
                if m.review_edited {
                    edited_ids.insert(db::norm_id_key(&item.id));
                }
                if !edited && is_unreviewed_meta(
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
                    && !item.source_key.is_empty()
                    && m.source_key == item.source_key
                    && m.exif_checked
                {
                    item.camera = m.camera.clone();
                    item.lens = m.lens.clone();
                    item.focal_length = m.focal_length.clone();
                    item.date_taken = m.date_taken.clone();
                    inherited_exif_ids.insert(item.id.clone());
                }
                if !edited && item.rotation == 0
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

    // Import metadata from existing XMP sidecars when DB has no record yet (zero stat syscalls via collected xmp_files_by_stem map)
    if !xmp_files_by_stem.is_empty() {
        for item in &mut items {
            if item.status == "pending"
                && !edited_ids.contains(&db::norm_id_key(&item.id))
                && item.rating == 0
                && item.color_label.is_empty()
                && item.tags.is_empty()
                && item.description.is_empty()
            {
                let xmp_candidate = [
                    item.raw_path.as_deref(),
                    item.jpg_path.as_deref(),
                    item.video_path.as_deref(),
                ]
                .into_iter()
                .flatten()
                .find_map(|base| {
                    let p = Path::new(base);
                    let parent_s = p
                        .parent()
                        .map(|pp| pp.to_string_lossy().to_string())
                        .unwrap_or_else(|| item.dir_path.clone());
                    let lookup = |name: &std::ffi::OsStr| {
                        let key = db::norm_id_key(&format!("{}|{}", parent_s, name.to_string_lossy().to_lowercase()));
                        xmp_files_by_stem.get(&key)
                    };
                    let named = lookup(p.file_name()?);
                    if xmp::is_alternate(&item.id) {
                        return named;
                    }
                    let standard = lookup(p.file_stem()?);
                    if item.video_path.is_some() {
                        named.or_else(|| standard.filter(|_| !xmp::video_shares_stem(p)))
                    } else {
                        standard.or(named)
                    }
                });
                if let Some(xmp_path) = xmp_candidate {
                    if let Some(xmp_data) = xmp::read_xmp(xmp_path) {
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

    let mut exif_checked_ids: HashSet<String> = HashSet::new();
    let mut uncached_targets: Vec<(usize, String)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        if item.media_type != "image" {
            continue;
        }
        let saved = saved_map
            .get(&item.id)
            .or_else(|| saved_lookup.get(&db::norm_id_key(&item.id)).copied());
        let has_cached_exif = saved.is_some_and(|s| {
            !item.source_key.is_empty() && s.source_key == item.source_key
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
        let worker_count = uncached_targets.len().clamp(1, 4);
        let chunk_size = uncached_targets.len().div_ceil(worker_count);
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
            item.camera = info.camera;
            item.lens = info.lens;
            item.focal_length = info.focal_length;
            item.date_taken = info.date_taken;
            exif_checked_ids.insert(item.id.clone());
        }
    }

    items.sort_by(|a, b| {
        a.dir_path
            .cmp(&b.dir_path)
            .then_with(|| a.base_name.to_lowercase().cmp(&b.base_name.to_lowercase()))
    });

    if can_sync {
        let db_rows: Vec<(&str, db::ItemChange)> = items
            .iter()
            .map(|i| (i.source_key.as_str(), db::ItemChange {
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
            }))
            .collect();
        // Propagate SYNC_CONFLICT_PREFIX so scan_single_directory_internal performs a full re-scan
        // rather than reusing an old file list with a newer DB snapshot (which could delete new rows).
        db::sync_scanned_items(root, &db_rows, &saved_map, recursive)?;
    }

    Ok(items)
}

pub(crate) fn scan_single_directory_sync(dir_path: &str, recursive: bool) -> Result<Vec<MediaItem>, String> {
    scan_single_directory_internal(dir_path, recursive, false, None, 0)
}

fn norm_dedup_key(raw: &str) -> String {
    norm_slash_key(raw)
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
            let id_key = db::norm_id_key(&item.id);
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
        if sync_xmp {
            sc.versions.check(
                sc.change.jpg_path.as_deref(), sc.change.raw_path.as_deref(), sc.change.video_path.as_deref(),
            ).map_err(|e| format!("原片不可用或已更换，本批次未写入 XMP。请检查原片后重试。{e}"))?;
        }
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
            if let Some(xmp_path) = xmp::item_sidecar(&item.id,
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
                    sc.versions.check(
                        item.jpg_path.as_deref(), item.raw_path.as_deref(), item.video_path.as_deref(),
                    )?;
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
                let mut found = db::search_fts(p, &query)?;
                all_ids.append(&mut found);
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
                if p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
                {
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

fn thumb_cache_file(thumb_dir: &Path, key: &str, is_raw: bool) -> PathBuf {
    if is_raw {
        thumb_dir.join(format!("v3_raw_{}.jpg", key))
    } else {
        thumb_dir.join(format!("v2_{}.jpg", key))
    }
}

fn resolve_raw_orientation(raw_path: &str, jpeg_slice: &[u8]) -> u32 {
    if let Some(orient) = media::read_exif_orientation_from_bytes(jpeg_slice) {
        if (1..=8).contains(&orient) {
            return orient;
        }
    }
    media::read_exif_orientation_from_path(Path::new(raw_path))
        .filter(|o| (1..=8).contains(o))
        .unwrap_or(1)
}

pub(crate) fn ensure_raw_preview_sync(raw_path: &str) -> Result<String, String> {
    let cache_dir = std::env::temp_dir().join("image_select_cache").join("previews");
    fs::create_dir_all(&cache_dir).map_err(|e| e.to_string())?;

    let cache_file = cache_dir.join(format!("v2_{}.jpg", cache_key_for_file(raw_path)?));
    if is_non_empty_file(&cache_file) {
        return Ok(cache_file.to_string_lossy().to_string());
    }

    let lock_key = format!("preview:{}", cache_file.to_string_lossy());
    with_cache_key_lock(&lock_key, || {
        if is_non_empty_file(&cache_file) {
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
                        atomic_write_cache_bytes(&cache_file, &out)?;
                        return Ok(cache_file.to_string_lossy().to_string());
                    }
                }
            }
            atomic_write_cache_bytes(&cache_file, jpeg_slice)?;
            return Ok(cache_file.to_string_lossy().to_string());
        }

        // Fallback to Shell thumbnail if RAW has no standard embedded JPEG stream
        media::extract_shell_thumbnail(Path::new(raw_path), &cache_file)?;
        if is_non_empty_file(&cache_file) {
            Ok(cache_file.to_string_lossy().to_string())
        } else {
            Err("RAW 预览生成失败".to_string())
        }
    })
}

fn ensure_video_thumb_sync(path: &str, thumb_dir: &Path, thumb_file: &Path) -> Result<String, String> {
    if is_non_empty_file(thumb_file) {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    fs::create_dir_all(thumb_dir).map_err(|e| e.to_string())?;

    let lock_key = format!("thumb:{}", thumb_file.to_string_lossy());
    with_cache_key_lock(&lock_key, || {
        if is_non_empty_file(thumb_file) {
            return Ok(thumb_file.to_string_lossy().to_string());
        }
        if media::extract_shell_thumbnail(Path::new(path), thumb_file).is_ok()
            && is_non_empty_file(thumb_file)
        {
            return Ok(thumb_file.to_string_lossy().to_string());
        }
        if let Ok(jpg) = video_ai::extract_video_first_frame_jpeg(Path::new(path), 420) {
            if !jpg.is_empty() && atomic_write_cache_bytes(thumb_file, &jpg).is_ok() {
                return Ok(thumb_file.to_string_lossy().to_string());
            }
        }
        let ffmpeg_bin = video_ai::find_tool_executable("ffmpeg")
            .unwrap_or_else(|| PathBuf::from("ffmpeg"));
        let tmp_thumb = unique_temp_path_in_same_dir(thumb_file, "vthumb", "jpg");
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
            &tmp_thumb.to_string_lossy(),
        ]);
        #[cfg(target_os = "windows")]
        cmd.creation_flags(0x08000000);
        if cmd.status().map(|s| s.success()).unwrap_or(false) && is_non_empty_file(&tmp_thumb) {
            atomic_rename_cache_tmp(&tmp_thumb, thumb_file)?;
            return Ok(thumb_file.to_string_lossy().to_string());
        }
        let _ = fs::remove_file(&tmp_thumb);
        Err("无法生成视频缩略图".to_string())
    })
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
    let thumb_file = thumb_cache_file(&thumb_dir, &cache_key_for_file(path)?, is_raw);
    if is_non_empty_file(&thumb_file) {
        return Ok(thumb_file.to_string_lossy().to_string());
    }
    fs::create_dir_all(&thumb_dir).map_err(|e| e.to_string())?;

    if is_video {
        return ensure_video_thumb_sync(path, &thumb_dir, &thumb_file);
    }

    let lock_key = format!("thumb:{}", thumb_file.to_string_lossy());
    with_cache_key_lock(&lock_key, || {
        if is_non_empty_file(&thumb_file) {
            return Ok(thumb_file.to_string_lossy().to_string());
        }

        // Fast path: Windows Shell WIC / macOS sips subsampled decoder (~7x faster & honors EXIF orientation)
        if !is_raw {
            if media::extract_shell_thumbnail(Path::new(path), &thumb_file).is_ok()
                && is_non_empty_file(&thumb_file)
            {
                return Ok(thumb_file.to_string_lossy().to_string());
            }
            let is_browser_native = Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| is_ext_in(ext, BROWSER_NATIVE_IMAGE_EXTS));
            if is_browser_native {
                if let Ok(meta) = fs::metadata(path) {
                    if meta.len() > 0 && meta.len() <= 180_000 {
                        return Ok(path.to_string());
                    }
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
                && is_non_empty_file(&thumb_file)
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

        atomic_write_cache_bytes(&thumb_file, &out.into_inner())?;
        Ok(thumb_file.to_string_lossy().to_string())
    })
}

#[tauri::command]
async fn get_thumbnail(path: String, is_raw: bool, is_video: bool) -> Result<String, String> {
    let _prio = ActiveCountGuard::enter(&HIGH_PRIO_DECODES);
    let _permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;

    spawn_blocking(move || ensure_thumbnail_sync(&path, is_raw, is_video))
        .await
        .map_err(|e| format!("缩略图任务异常: {}", e))?
}

fn video_hover_preview_cache_file(cache_dir: &Path, key: &str) -> PathBuf {
    cache_dir.join(format!("v1_{key}.mp4"))
}

fn ensure_video_hover_preview_sync(path: &str) -> Result<String, String> {
    let cache_dir = std::env::temp_dir()
        .join("image_select_cache")
        .join("video_previews");
    let preview_file = video_hover_preview_cache_file(&cache_dir, &cache_key_for_file(path)?);
    if is_non_empty_file(&preview_file) {
        return Ok(preview_file.to_string_lossy().to_string());
    }
    let lock_key = format!("vprev:{}", preview_file.to_string_lossy());
    with_cache_key_lock(&lock_key, || {
        if is_non_empty_file(&preview_file) {
            return Ok(preview_file.to_string_lossy().to_string());
        }
        let out = video_ai::generate_hover_video_proxy(Path::new(path), &preview_file)?;
        Ok(out.to_string_lossy().to_string())
    })
}

#[tauri::command]
async fn get_video_hover_preview(path: String) -> Result<String, String> {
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
                    let thumb_file = thumb_cache_file(&thumb_dir, &item.source_key, is_raw);
                    if !item.source_key.is_empty() && is_non_empty_file(&thumb_file) {
                        thumb_cached = true;
                        cached_thumbs.push((src.clone(), thumb_file.to_string_lossy().to_string()));
                    }
                    if is_video {
                        let vp_file = video_hover_preview_cache_file(&video_preview_dir, &item.source_key);
                        if !item.source_key.is_empty() && is_non_empty_file(&vp_file) {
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
                    let Ok(permit) = video_preview_semaphore().acquire_owned().await else {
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
        type PrewarmWorkerMsg = (
            bool,
            Option<(String, String)>,
            Option<(String, db::ExifCacheUpdate, ExifPatchPayload)>,
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PrewarmWorkerMsg>();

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
                                            source_key: item.source_key.clone(),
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
                                        source_key: item.source_key.clone(),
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
        let thumb_file = thumb_dir.join(format!("v2_{}.jpg", cache_key_for_file(vid)?));
        let thumb_src = if is_non_empty_file(&thumb_file) {
            Some(thumb_file.to_string_lossy().to_string())
        } else {
            ensure_video_thumb_sync(vid, &thumb_dir, &thumb_file).ok()
        };
        let histogram = thumb_src
            .as_deref()
            .and_then(media::compute_histogram_from_path);
        let vmeta = video_ai::read_video_metadata_full(Path::new(vid));
        let exif = media::ExifInfo {
            camera: vmeta.camera,
            date_taken: vmeta.date_taken,
            dimensions: match (vmeta.width, vmeta.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{} × {}", w, h)),
                _ => None,
            },
            ..Default::default()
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
            .join(format!("v2_{}.jpg", cache_key_for_file(jpg)?));
        if is_non_empty_file(&thumb_file) {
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

fn find_jpeg_eoi(data: &[u8], start: usize) -> Option<usize> {
    let len = data.len();
    if start + 4 > len || data[start] != 0xFF || data[start + 1] != 0xD8 {
        return None;
    }
    let mut pos = start + 2;
    while pos < len {
        if data[pos] != 0xFF {
            return None;
        }
        while pos < len && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= len {
            return None;
        }
        let marker = data[pos];
        pos += 1;

        if marker == 0x00 || marker == 0xD8 {
            return None;
        }
        if marker == 0xD9 {
            return Some(pos);
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if pos + 2 > len {
            return None;
        }
        let seg_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }
        let next_pos = pos.checked_add(seg_len)?;
        if next_pos > len {
            return None;
        }
        pos = next_pos;

        if marker == 0xDA {
            while pos < len {
                let rel = data[pos..].iter().position(|&b| b == 0xFF)?;
                pos += rel;
                let mut ff_end = pos + 1;
                while ff_end < len && data[ff_end] == 0xFF {
                    ff_end += 1;
                }
                if ff_end >= len {
                    return None;
                }
                let next_marker = data[ff_end];
                if next_marker == 0x00 || (0xD0..=0xD7).contains(&next_marker) {
                    pos = ff_end + 1;
                    continue;
                }
                if next_marker == 0xD9 {
                    return Some(ff_end + 1);
                }
                pos = ff_end - 1;
                break;
            }
        }
    }
    None
}

/// Scans a RAW binary buffer for embedded JPEG streams (SOI FF D8 FF ... EOI FF D9).
/// Walks JPEG marker segments by length so nested EXIF APP1 thumbnails never truncate the stream.
/// When `prefer_medium` is true, prefers a medium stream (~80KB-1.5MB) ideal for thumbnails.
fn extract_embedded_jpeg(data: &[u8], prefer_medium: bool) -> Option<&[u8]> {
    let mut medium: Option<&[u8]> = None;
    let mut largest: Option<&[u8]> = None;
    let mut i = 0;
    let len = data.len();

    while i + 3 < len {
        if let Some(pos) = data[i..].windows(3).position(|w| w == [0xFF, 0xD8, 0xFF]) {
            let start = i + pos;
            if start + 3 < len
                && matches!(
                    data[start + 3],
                    0xE0 | 0xE1 | 0xE2 | 0xDB | 0xC0 | 0xC2 | 0xC4 | 0xFE
                )
            {
                if let Some(end) = find_jpeg_eoi(data, start) {
                    let candidate = &data[start..end];
                    if candidate.len() >= 30_000 {
                        if largest.is_none() || largest.is_some_and(|b| candidate.len() > b.len()) {
                            largest = Some(candidate);
                        }
                        if prefer_medium
                            && (80_000..=1_500_000).contains(&candidate.len())
                            && (medium.is_none()
                                || medium.is_some_and(|m| candidate.len() > m.len()))
                        {
                            medium = Some(candidate);
                        }
                    }
                    i = end;
                    continue;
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

#[cfg(test)]
pub(crate) fn unique_dest_path(dest_dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let candidate = dest_dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }

    let p = Path::new(file_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");

    for idx in 1..100_000 {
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
    loop {
        let seq = CACHE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let new_name = if ext.is_empty() {
            format!("{}_{}_{}", stem, std::process::id(), seq)
        } else {
            format!("{}_{}_{}.{}", stem, std::process::id(), seq, ext)
        };
        let next = dest_dir.join(new_name);
        if !next.exists() {
            return next;
        }
    }
}

// Finalize an import or extraction without replacing a file that appeared
// after destination planning. Callers handle cross-volume copies separately.
fn rename_new(src: &Path, dest: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
        // SAFETY: HSTRING holds both terminated paths through the call. Zero
        // flags disallow replacement and implicit cross-volume copies.
        unsafe {
            MoveFileExW(&HSTRING::from(src), &HSTRING::from(dest), MOVE_FILE_FLAGS(0))
                .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let from = CString::new(src.as_os_str().as_bytes())?;
        let to = CString::new(dest.as_os_str().as_bytes())?;
        // SAFETY: both C strings stay alive until the operation finishes.
        if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) } == 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error())
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        fs::hard_link(src, dest)?;
        fs::remove_file(src)
    }
}

fn copy_file_atomic(src: &Path, dest: &Path, expected_key: Option<&str>) -> Result<(), String> {
    use std::io::Write;
    let dest_dir = dest
        .parent()
        .ok_or_else(|| "无效目标目录".to_string())?;
    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目录失败: {}", e))?;
    let src_meta = fs::metadata(src).map_err(|e| format!("读取源文件失败: {}", e))?;
    let src_name = src.to_str().ok_or("源文件路径无法识别")?;
    let before = cache_key_for_file(src_name)?;
    if expected_key.is_some_and(|key| key != before) {
        return Err(format!("复制前素材已变更，请重新扫描目录。{src_name}"));
    }
    let src_len = src_meta.len();
    let src_mtime = src_meta.modified().ok();

    let ext = dest.extension().and_then(|e| e.to_str()).unwrap_or("tmp");
    let tmp = unique_temp_path_in_same_dir(dest, "extract_tmp", ext);
    let tmp_file = File::create_new(&tmp).map_err(|e| format!("创建临时目标文件失败: {e}"))?;
    let copy_res = (|| -> Result<u64, String> {
        let mut reader = File::open(src).map_err(|e| format!("打开源文件失败: {}", e))?;
        let mut writer = tmp_file;
        let copied = std::io::copy(&mut reader, &mut writer)
            .map_err(|e| format!("复制失败: {}", e))?;
        writer.flush().map_err(|e| format!("刷新缓冲区失败: {}", e))?;
        writer.sync_all().map_err(|e| format!("同步目标文件失败: {}", e))?;
        if let Some(mt) = src_mtime {
            let _ = writer.set_modified(mt);
        }
        Ok(copied)
    })();

    let copied = match copy_res {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if copied != src_len {
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "文件复制不完整 (期望 {} 字节，实际 {} 字节)",
            src_len, copied
        ));
    }
    if let Err(e) = media_version::check_key(src_name, &before) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    rename_new(&tmp, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("提交目标文件失败: {}", e)
    })
}

// Hold both handles through readback and source removal on Windows. Another
// writer must not invalidate bytes that have already been compared. The source
// handle shares delete access for our own remove_file below.
#[cfg(windows)]
fn guard_move_readback(src: &Path, dest: &Path) -> Result<(File, File), String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    let guard = |path: &Path, sharing| {
        File::options().read(true).share_mode(sharing).open(path)
            .map_err(|e| format!("无法保护跨盘移动文件，已保留源文件。{}: {e}", path.display()))
    };
    Ok((
        guard(src, FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)?,
        guard(dest, FILE_SHARE_READ.0)?,
    ))
}

fn verify_cross_volume_copy(src: &Path, dest: &Path, before: &str) -> Result<String, String> {
    let name = src.to_str().ok_or("源文件路径无法识别")?;
    let copy = dest.to_str().ok_or("目标文件路径无法识别")?;
    media_version::check_key(name, before)?;
    let copied_version = cache_key_for_file(copy)?;
    let len = fs::metadata(src).map_err(|e| format!("无法检查源文件: {e}"))?.len();
    let equal = ingest::same_contents(src, dest, len, &AtomicBool::new(false))
        .map_err(|e| format!("跨盘移动回读失败，已保留源文件。{e}"))?;
    if !equal {
        return Err("跨盘移动回读不一致，已保留源文件".into());
    }
    media_version::check_key(name, before)?;
    media_version::check_key(copy, &copied_version)
        .map_err(|e| format!("跨盘回读期间目标已变更，已保留源文件。{e}"))?;
    Ok(copied_version)
}

fn transfer_file_to_dest(
    src: &Path,
    dest: &Path,
    is_move: bool,
    expected_parent: Option<&Path>,
    expected_root: Option<&Path>,
    trusted_root: Option<&str>,
    expected_key: Option<&str>,
) -> Result<(), String> {
    if validate_file_for_destructive_op_checked(src, expected_parent, expected_root, trusted_root)?.is_none() {
        return Err(format!("源文件不存在: {}", src.display()));
    }
    match fs::symlink_metadata(dest) {
        Ok(m) => {
            if is_reparse_or_symlink(&m) {
                return Err(format!("目标路径是链接或重解析点，未覆盖: {}", dest.display()));
            }
            return Err(format!("目标文件已存在，未覆盖 {}", dest.display()));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("无法检查目标文件: {e}")),
    }
    if let Some(dest_dir) = dest.parent() {
        fs::create_dir_all(dest_dir).map_err(|e| format!("创建目录失败: {}", e))?;
        let dest_dir_meta = fs::symlink_metadata(dest_dir)
            .map_err(|e| format!("无法检查目标目录: {e}"))?;
        if is_reparse_or_symlink(&dest_dir_meta) || !dest_dir_meta.is_dir() {
            return Err(format!("目标目录是链接或无效目录: {}", dest_dir.display()));
        }
    }
    let src_name = src.to_str().ok_or("源文件路径无法识别")?;
    if is_move {
        if validate_file_for_destructive_op_checked(src, expected_parent, expected_root, trusted_root)?.is_none() {
            return Err(format!("源文件已不存在: {}", src.display()));
        }
        let before = match expected_key {
            Some(key) => {
                media_version::check_key(src_name, key)?;
                key.to_owned()
            }
            None => cache_key_for_file(src_name)?,
        };
        match rename_new(src, dest) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(format!("移动失败，已保留源文件。{e}")),
        }
        copy_file_atomic(src, dest, Some(&before))?;
        #[cfg(windows)]
        let _guards = guard_move_readback(src, dest)?;
        let copied_version = verify_cross_volume_copy(src, dest, &before)?;
        // Re-verify before deleting source after cross-device copy.
        if validate_file_for_destructive_op_checked(src, expected_parent, expected_root, trusted_root)?.is_none() {
            return Err(format!("删除前源文件已不存在: {}", src.display()));
        }
        media_version::check_key(dest.to_str().ok_or("目标文件路径无法识别")?, &copied_version)
            .map_err(|e| format!("跨盘移动目标已变更，已保留源文件。{e}"))?;
        media_version::check_key(src_name, &before)?;
        fs::remove_file(src).map_err(|e| format!("删除原文件失败: {}", e))?;
    } else {
        copy_file_atomic(src, dest, expected_key)?;
    }
    Ok(())
}

#[cfg(test)]
fn transfer_file(src: &Path, dest_dir: &Path, is_move: bool) -> Result<(), String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目录失败: {}", e))?;
    let file_name = src.file_name().ok_or_else(|| "无效文件名".to_string())?;
    let dest = unique_dest_path(dest_dir, file_name);
    transfer_file_to_dest(src, &dest, is_move, src.parent(), None, None, None)
}

#[tauri::command]
fn cancel_extract(task_id: Option<String>) {
    extract_cancel_registry().cancel(task_id.as_deref());
}

fn is_windows_reserved_name(stem: &str) -> bool {
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub(crate) fn sanitize_folder_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
                )
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '.') {
        return "未分类".to_string();
    }
    let stem_part = trimmed.split('.').next().unwrap_or(trimmed);
    if is_windows_reserved_name(stem_part) {
        format!("_{}", trimmed)
    } else {
        trimmed.to_string()
    }
}

fn split_clean_segments(raw: &str) -> Vec<&str> {
    raw.trim()
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect()
}

fn strip_root_relative_components(dir_path: &str, root_dir: &str) -> Option<PathBuf> {
    let dir_norm = norm_slash_key(dir_path);
    let root_norm = norm_slash_key(root_dir);
    if dir_norm.is_empty() || root_norm.is_empty() {
        return None;
    }
    let rel_norm = if dir_norm == root_norm {
        ""
    } else if root_norm == "/" {
        dir_norm.strip_prefix('/')?
    } else {
        dir_norm.strip_prefix(&format!("{}/", root_norm))?
    };
    if rel_norm.is_empty() {
        return None;
    }

    let root_segs = split_clean_segments(root_dir);
    let dir_segs = split_clean_segments(dir_path);
    if root_segs.iter().any(|&s| s == "." || s == "..") || dir_segs.len() <= root_segs.len() {
        return None;
    }
    let mut out = PathBuf::new();
    for &seg in &dir_segs[root_segs.len()..] {
        if seg.is_empty() || seg == "." || seg == ".." {
            return None;
        }
        out.push(seg);
    }
    if out.as_os_str().is_empty()
        || !out
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
    {
        None
    } else {
        Some(out)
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
            if let Some(rel) = strip_root_relative_components(&item.dir_path, root_dir) {
                return base_root.join(rel);
            }
            base_root
        }
        _ => target_root.to_path_buf(),
    }
}

fn strip_win_extended_prefix(p: PathBuf) -> String {
    let s = p.to_string_lossy().to_string();
    #[cfg(target_os = "windows")]
    {
        let slashed = s.replace('/', "\\");
        if let Some(unc) = slashed
            .strip_prefix(r"\\?\UNC\")
            .or_else(|| slashed.strip_prefix(r"\\?\unc\"))
        {
            return format!(r"\\{}", unc);
        }
        if let Some(local) = slashed.strip_prefix(r"\\?\") {
            return local.to_string();
        }
        slashed
    }
    #[cfg(not(target_os = "windows"))]
    {
        s
    }
}

fn canonicalize_best_effort(path: &Path) -> String {
    if let Ok(canon) = fs::canonicalize(path) {
        return strip_win_extended_prefix(canon);
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = Some(path);
    while let Some(c) = cur {
        if c.exists() {
            if let Ok(mut base) = fs::canonicalize(c) {
                for comp in tail.into_iter().rev() {
                    base.push(comp);
                }
                return strip_win_extended_prefix(base);
            }
        }
        if let Some(name) = c.file_name() {
            tail.push(name.to_os_string());
            cur = c.parent();
        } else {
            break;
        }
    }
    strip_win_extended_prefix(path.to_path_buf())
}

pub(crate) fn validate_extract_options(
    items: &[ExtractItem],
    root_dir: &str,
    target_dir: &str,
    mode: &str,
    raw_option: &str,
    folder_layout: &str,
) -> Result<(), String> {
    if target_dir.trim().is_empty() {
        return Err("目标目录不能为空".to_string());
    }
    if !matches!(mode, "copy" | "move") {
        return Err(format!("无效的提取模式: {} (仅支持 copy / move)", mode));
    }
    if !matches!(raw_option, "both" | "jpg_only" | "raw_only") {
        return Err(format!(
            "无效的 RAW 选项: {} (仅支持 both / jpg_only / raw_only)",
            raw_option
        ));
    }
    if !matches!(
        folder_layout,
        "flat" | "by_type" | "by_tag" | "preserve_rel"
    ) {
        return Err(format!(
            "无效的目录布局: {} (仅支持 flat / by_type / by_tag / preserve_rel)",
            folder_layout
        ));
    }

    let target_root_path = Path::new(target_dir.trim());
    let resolved_target = resolve_dir_with_reparse_check(target_root_path, "目标目录")?;

    let mut forbidden_roots: Vec<(String, String)> = Vec::new();
    if mode == "move" {
        let mut checked_srcs: HashSet<String> = HashSet::new();
        let mut add_src = |raw: &str| {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                checked_srcs.insert(trimmed.to_string());
            }
        };
        add_src(root_dir);
        for it in items {
            add_src(&it.root_dir);
            add_src(&it.dir_path);
            for p in [&it.jpg_path, &it.raw_path, &it.video_path]
                .into_iter()
                .flatten()
            {
                if let Some(parent) = Path::new(p).parent() {
                    add_src(&parent.to_string_lossy());
                }
            }
        }
        for src in checked_srcs {
            let src_canon = resolve_dir_with_reparse_check(Path::new(&src), "源目录")?;
            if is_path_equal_or_inside(&resolved_target, &src_canon)
                || is_path_equal_or_inside(&src_canon, &resolved_target)
            {
                return Err(format!(
                    "移动模式下目标目录不能与源目录相同或互相包含 ({} <-> {})",
                    target_dir, src
                ));
            }
            forbidden_roots.push((src, src_canon));
        }
    }

    // Validate every unique derived output directory against target_root and forbidden roots.
    let multi_root = {
        let mut roots = HashSet::new();
        for it in items {
            let r = if it.root_dir.is_empty() {
                root_dir
            } else {
                it.root_dir.as_str()
            };
            if !r.is_empty() {
                roots.insert(norm_slash_key(r));
            }
        }
        roots.len() > 1
    };
    let forbidden_refs: Vec<(&str, &str)> = forbidden_roots
        .iter()
        .map(|(lbl, p)| (lbl.as_str(), p.as_str()))
        .collect();
    let mut checked_dirs = HashSet::new();
    for it in items {
        let item_root = if it.root_dir.is_empty() {
            root_dir
        } else {
            it.root_dir.as_str()
        };
        let want_jpg = it.jpg_path.is_some() && raw_option != "raw_only";
        let want_raw = it.raw_path.is_some() && raw_option != "jpg_only";
        let want_vid = it.video_path.is_some();
        for (wanted, sub) in [(want_jpg, "JPG"), (want_raw, "RAW"), (want_vid, "Video")] {
            if !wanted {
                continue;
            }
            let d = resolve_extract_dest(target_root_path, item_root, it, folder_layout, sub, multi_root);
            if checked_dirs.insert(d.clone()) {
                validate_output_dir_within_root(target_root_path, &d, &forbidden_refs, "导出子目录")?;
            }
        }
    }
    Ok(())
}

#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Default)]
pub(crate) struct ExtractDryRunSummary {
    pub would_extract_groups: usize,
    pub would_extract_images: usize,
    pub would_extract_raws: usize,
    pub would_extract_videos: usize,
    pub would_extract_xmps: usize,
}

#[allow(dead_code)]
pub(crate) fn plan_extract_kept_files(
    items: &[ExtractItem],
    root_dir: &str,
    target_dir: &str,
    mode: &str,
    raw_option: &str,
    folder_layout: &str,
) -> Result<ExtractDryRunSummary, String> {
    validate_extract_options(items, root_dir, target_dir, mode, raw_option, folder_layout)?;
    let mut summary = ExtractDryRunSummary::default();
    for it in items {
        let has_jpg = it.jpg_path.is_some() && raw_option != "raw_only";
        let has_raw = it.raw_path.is_some() && raw_option != "jpg_only";
        let has_vid = it.video_path.is_some();
        if !has_jpg && !has_raw && !has_vid {
            continue;
        }
        summary.would_extract_groups += 1;
        if has_jpg {
            summary.would_extract_images += 1;
        }
        if has_raw {
            summary.would_extract_raws += 1;
        }
        if has_vid {
            summary.would_extract_videos += 1;
        }
        if xmp::item_sidecar(&it.id,
            it.jpg_path.as_deref(),
            it.raw_path.as_deref(),
            it.video_path.as_deref(),
        )
        .is_some_and(|p| p.is_file())
        {
            summary.would_extract_xmps += xmp_output_count(folder_layout, has_jpg, has_raw);
        }
    }
    Ok(summary)
}

fn xmp_output_count(layout: &str, has_jpg: bool, has_raw: bool) -> usize {
    if layout == "by_type" && has_jpg && has_raw { 2 } else { 1 }
}

fn allocate_extract_paired_stem(
    dirs: &[&Path],
    base_stem: &str,
    names: &mut output_names::OutputNames,
) -> String {
    let mut stem = base_stem.to_owned();
    let mut suffix = 0usize;
    while dirs.iter().any(|dir| names.at(dir).occupied(&stem)) {
        suffix += 1;
        stem = format!("{base_stem}_{suffix}");
    }
    for dir in dirs {
        names.at(dir).reserve(&stem);
    }
    stem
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
    extract_kept_files_with_cancel(
        app,
        items,
        root_dir,
        target_dir,
        mode,
        raw_option,
        folder_layout,
        Arc::new(AtomicBool::new(false)),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_kept_files_with_cancel(
    app: Option<&tauri::AppHandle>,
    items: Vec<ExtractItem>,
    root_dir: &str,
    target_dir: &str,
    mode: &str,
    raw_option: &str,
    folder_layout: &str,
    cancel: Arc<AtomicBool>,
) -> Result<ExtractResult, String> {
    let mut result = ExtractResult {
        extracted_images: 0,
        extracted_raws: 0,
        extracted_videos: 0,
        cancelled: false,
        errors: Vec::new(),
    };
    if cancel.load(Ordering::SeqCst) {
        result.cancelled = true;
        return Ok(result);
    }

    validate_extract_options(&items, root_dir, target_dir, mode, raw_option, folder_layout)?;

    if cancel.load(Ordering::SeqCst) {
        result.cancelled = true;
        return Ok(result);
    }

    let target_root = Path::new(target_dir);
    fs::create_dir_all(target_root).map_err(|e| format!("无法创建目标目录: {}", e))?;
    // Re-validate after creating target_root.
    validate_extract_options(&items, root_dir, target_dir, mode, raw_option, folder_layout)?;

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
                roots.insert(norm_slash_key(r));
            }
        }
        roots.len() > 1
    };

    let mut forbidden_roots: Vec<(String, String)> = Vec::new();
    if is_move {
        let mut seen = HashSet::new();
        for r in std::iter::once(root_dir).chain(items.iter().flat_map(|it| {
            [it.root_dir.as_str(), it.dir_path.as_str()]
        })) {
            let trimmed = r.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                let canon = resolve_dir_with_reparse_check(Path::new(trimmed), "源目录")?;
                forbidden_roots.push((trimmed.to_string(), canon));
            }
        }
    }
    let forbidden_refs: Vec<(&str, &str)> = forbidden_roots
        .iter()
        .map(|(lbl, p)| (lbl.as_str(), p.as_str()))
        .collect();

    let mut names = output_names::OutputNames::default();

    for (idx, item) in items.into_iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            result.cancelled = true;
            break;
        }

        let item_root = if item.root_dir.is_empty() {
            root_dir
        } else {
            item.root_dir.as_str()
        };
        let exp_parent = (!item.dir_path.trim().is_empty()).then(|| Path::new(item.dir_path.as_str()));
        let exp_root = (!item_root.trim().is_empty()).then(|| Path::new(item_root));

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

        let want_jpg = item.jpg_path.as_deref().filter(|_| raw_option != "raw_only");
        let want_raw = item.raw_path.as_deref().filter(|_| raw_option != "jpg_only");
        let want_vid = item.video_path.as_deref();
        if want_jpg.is_none() && want_raw.is_none() && want_vid.is_none() {
            continue;
        }

        let xmp_src = xmp::item_sidecar(&item.id,
            item.jpg_path.as_deref(),
            item.raw_path.as_deref(),
            item.video_path.as_deref(),
        );

        // Validate the ENTIRE group's media and sidecar BEFORE moving/copying any file in the group.
        let trusted_root = item.canonical_root.as_deref();
        let mut group_err: Option<String> = None;
        for src_p in [&item.jpg_path, &item.raw_path, &item.video_path].into_iter().flatten() {
            match validate_file_for_destructive_op_checked(Path::new(src_p), exp_parent, exp_root, trusted_root) {
                Ok(Some(_)) => continue,
                Ok(None) => group_err = Some(format!("素材文件不存在，已跳过整组。{src_p}")),
                Err(e) => group_err = Some(format!("{src_p}: {e}")),
            }
            break;
        }
        if group_err.is_none() {
            group_err = item.versions.check(
                item.jpg_path.as_deref(), item.raw_path.as_deref(), item.video_path.as_deref(),
            ).err();
        }
        let validated_xmp_src = if group_err.is_none() {
            if let Some(ref xp) = xmp_src {
                match validate_file_for_destructive_op_checked(xp, exp_parent, exp_root, trusted_root) {
                    Ok(Some(_)) => Some(xp.clone()),
                    Ok(None) => None,
                    Err(e) => {
                        group_err = Some(format!("{}: {e}", xp.display()));
                        None
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some(err) = group_err {
            result.errors.push(err);
            continue;
        }

        let jpg_dest_dir = want_jpg.map(|_| {
            resolve_extract_dest(target_root, item_root, &item, folder_layout, "JPG", multi_root)
        });
        let raw_dest_dir = want_raw.map(|_| {
            resolve_extract_dest(target_root, item_root, &item, folder_layout, "RAW", multi_root)
        });
        let vid_dest_dir = want_vid.map(|_| {
            resolve_extract_dest(
                target_root,
                item_root,
                &item,
                folder_layout,
                "Video",
                multi_root,
            )
        });

        let mut dir_err: Option<String> = None;
        for d in [jpg_dest_dir.as_deref(), raw_dest_dir.as_deref(), vid_dest_dir.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Err(e) = validate_output_dir_within_root(target_root, d, &forbidden_refs, "导出子目录") {
                dir_err = Some(e);
                break;
            }
        }
        if let Some(err) = dir_err {
            result.errors.push(err);
            continue;
        }

        let ext_of = |p: &str| -> String {
            Path::new(p)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_string()
        };
        let jpg_ext = want_jpg.map(ext_of).unwrap_or_default();
        let raw_ext = want_raw.map(ext_of).unwrap_or_default();
        let vid_ext = want_vid.map(ext_of).unwrap_or_default();
        let xmp_ext = validated_xmp_src
            .as_ref()
            .and_then(|p| p.extension().and_then(|e| e.to_str()))
            .unwrap_or("xmp")
            .to_string();

        let dirs: Vec<&Path> = [
            jpg_dest_dir.as_deref(), raw_dest_dir.as_deref(), vid_dest_dir.as_deref(),
        ].into_iter().flatten().collect();
        let base_stem = want_raw
            .or(want_jpg)
            .or(want_vid)
            .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
            .filter(|s| !s.is_empty())
            .unwrap_or("file");

        let chosen_stem =
            allocate_extract_paired_stem(&dirs, base_stem, &mut names);

        let build_dest = |dir: &Path, ext: &str| -> PathBuf {
            if ext.is_empty() {
                dir.join(&chosen_stem)
            } else {
                dir.join(format!("{}.{}", chosen_stem, ext))
            }
        };

        let mut completed_dirs = Vec::new();
        let mut all_ok = true;
        for (source, dir, ext, count, key) in [
            (want_jpg, jpg_dest_dir.as_deref(), &jpg_ext, &mut result.extracted_images, item.versions.source_key.as_str()),
            (want_raw, raw_dest_dir.as_deref(), &raw_ext, &mut result.extracted_raws, item.versions.raw_key()),
            (want_vid, vid_dest_dir.as_deref(), &vid_ext, &mut result.extracted_videos, item.versions.source_key.as_str()),
        ] {
            let (Some(source), Some(dir)) = (source, dir) else { continue };
            let transfer_res = fs::create_dir_all(dir)
                .map_err(|e| format!("创建目录失败: {e}"))
                .and_then(|_| validate_output_dir_within_root(target_root, dir, &forbidden_refs, "导出子目录"))
                .and_then(|_| {
                    transfer_file_to_dest(
                        Path::new(source),
                        &build_dest(dir, ext),
                        is_move,
                        exp_parent,
                        exp_root,
                        trusted_root,
                        Some(key),
                    )
                });
            match transfer_res {
                Ok(()) => {
                    *count += 1;
                    if !completed_dirs.contains(&dir) {
                        completed_dirs.push(dir);
                    }
                }
                Err(e) => {
                    all_ok = false;
                    result.errors.push(format!("{source}: {e}"));
                }
            }
        }

        if let Some(xsrc) = validated_xmp_src {
            // Copies split by type each need their own sidecar. Only move the
            // original after every media transfer and preceding copy succeeded.
            let last = completed_dirs.len();
            for (index, dir) in completed_dirs.into_iter().enumerate() {
                let all_media_gone = [&item.jpg_path, &item.raw_path, &item.video_path]
                    .into_iter()
                    .flatten()
                    .all(|p| matches!(fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound));
                let move_sidecar = is_move && all_ok && index + 1 == last && all_media_gone;
                if let Err(e) = validate_output_dir_within_root(target_root, dir, &forbidden_refs, "导出子目录")
                    .and_then(|_| {
                        transfer_file_to_dest(
                            &xsrc,
                            &build_dest(dir, &xmp_ext),
                            move_sidecar,
                            exp_parent,
                            exp_root,
                            trusted_root,
                            None,
                        )
                    })
                {
                    all_ok = false;
                    result.errors.push(format!("{}: {}", xsrc.display(), e));
                }
            }
        }
    }

    Ok(result)
}

#[tauri::command]
#[expect(clippy::too_many_arguments, reason = "Keep the existing named IPC arguments for desktop clients")]
async fn extract_kept_files(
    app: tauri::AppHandle,
    items: Vec<ExtractItem>,
    root_dir: String,
    target_dir: String,
    mode: String,
    raw_option: String,
    folder_layout: String,
    task_id: Option<String>,
) -> Result<ExtractResult, String> {
    // Register task token on command acceptance BEFORE spawn_blocking; never reset to false.
    let (cancel, cancel_guard) = extract_cancel_registry().register(task_id);

    spawn_blocking(move || {
        let _guard = cancel_guard;
        extract_kept_files_with_cancel(
            Some(&app),
            items,
            &root_dir,
            &target_dir,
            &mode,
            &raw_option,
            &folder_layout,
            cancel,
        )
    })
    .await
    .map_err(|e| format!("提取任务异常: {}", e))?
}

#[tauri::command]
async fn prefetch_raw_previews(paths: Vec<String>) -> Result<(), String> {
    for p in paths.into_iter().take(12) {
        let permit = match decode_semaphore().acquire_owned().await {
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
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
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
struct WinComInitGuard;

#[cfg(target_os = "windows")]
impl Drop for WinComInitGuard {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

#[cfg(target_os = "windows")]
fn run_in_win_sta_com<T, F>(
    flags: windows::Win32::System::Com::COINIT,
    f: F,
) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let hr = unsafe { windows::Win32::System::Com::CoInitializeEx(None, flags) };
    if hr.is_ok() {
        let _com_guard = WinComInitGuard;
        f()
    } else if hr == windows::Win32::Foundation::RPC_E_CHANGED_MODE {
        std::thread::spawn(move || {
            let hr_thread = unsafe { windows::Win32::System::Com::CoInitializeEx(None, flags) };
            if hr_thread.is_ok() {
                let _com_guard = WinComInitGuard;
                f()
            } else {
                Err(format!("初始化 STA COM 线程失败: {:?}", hr_thread))
            }
        })
        .join()
        .map_err(|_| "STA COM 线程异常终止".to_string())?
    } else {
        Err(format!("初始化 COM 失败: {:?}", hr))
    }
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
        CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
        COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    };

    let title_owned = title.to_string();
    let filters_owned: Vec<(String, String)> = filters
        .iter()
        .map(|(n, s)| ((*n).to_string(), (*s).to_string()))
        .collect();

    run_in_win_sta_com(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE, move || unsafe {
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
        let owned_pairs: Vec<(Vec<u16>, Vec<u16>)> = filters_owned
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

        let title_wide: Vec<u16> = title_owned.encode_utf16().chain(std::iter::once(0)).collect();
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
    })
}

#[cfg(target_os = "macos")]
fn pick_scope_file_macos(title: &str) -> Result<Option<String>, String> {
    let script = "on run argv\ntry\nreturn POSIX path of (choose file with prompt (item 1 of argv))\non error number -128\nreturn \"\"\nend try\nend run";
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
                .map(|p| {
                    let norm = p.replace('/', "\\");
                    format!("'{}'", norm.replace('\'', "''"))
                })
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
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open")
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
    task_id: Option<String>,
) -> Result<ingest::IngestResult, String> {
    let (cancel, cancel_guard) = ingest::ingest_cancel_registry().register(task_id);
    spawn_blocking(move || {
        let _guard = cancel_guard;
        ingest::run_ingest_sync_with_cancel(Some(&app), req, cancel)
    })
    .await
    .map_err(|e| format!("拷卡任务异常: {}", e))?
}

#[tauri::command]
fn cancel_card_ingest(task_id: Option<String>) {
    ingest::cancel_ingest_task(task_id.as_deref());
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
                    .join(format!("{}.jpg", cache_key_for_file(jpg)?));
                if !is_non_empty_file(&fallback) {
                    let lock_key = format!("peaking:{}", fallback.to_string_lossy());
                    with_cache_key_lock(&lock_key, || {
                        if !is_non_empty_file(&fallback) {
                            if let Some(p) = fallback.parent() {
                                let _ = fs::create_dir_all(p);
                            }
                            media::extract_shell_thumbnail(Path::new(jpg), &fallback)
                                .map_err(|_| "该图片格式暂不支持像素分析".to_string())?;
                        }
                        Ok(())
                    })?;
                }
                let fb_bytes =
                    fs::read(&fallback).map_err(|e| format!("读取临时图片失败: {}", e))?;
                let im = image::load_from_memory(&fb_bytes)
                    .map_err(|e| format!("解码图片失败: {}", e))?;
                Ok(media::apply_exif_orientation(im, &fb_bytes))
            }
        }
    } else if let Some(raw) = raw_path {
        let preview_path = ensure_raw_preview_sync(raw)?;
        let bytes = fs::read(&preview_path).map_err(|e| format!("读取RAW预览失败: {}", e))?;
        let im =
            image::load_from_memory(&bytes).map_err(|e| format!("解码RAW预览失败: {}", e))?;
        Ok(media::apply_exif_orientation(im, &bytes))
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
    #[serde(flatten)]
    pub(crate) versions: FileVersions,
    pub id: String,
    #[serde(default)]
    pub root_dir: String,
    #[serde(default)]
    pub canonical_root: Option<String>,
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

fn collect_item_trash_paths(target: &TrashTarget) -> Result<Vec<PathBuf>, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    #[cfg(unix)]
    let mut seen_inodes: std::collections::HashSet<(u64, u64)> =
        std::collections::HashSet::new();

    let exp_parent = (!target.dir_path.trim().is_empty()).then(|| Path::new(target.dir_path.as_str()));
    let exp_root = (!target.root_dir.trim().is_empty()).then(|| Path::new(target.root_dir.as_str()));
    let trusted_root = target.canonical_root.as_deref();

    let mut push_unique = |path: PathBuf| -> Result<(), String> {
        let key = norm_slash_key(&path.to_string_lossy());
        if !seen.insert(key) {
            return Ok(());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = fs::symlink_metadata(&path)
                .map_err(|e| format!("无法检查文件状态 ({}): {e}", path.display()))?;
            if !seen_inodes.insert((meta.dev(), meta.ino())) {
                return Ok(());
            }
        }
        paths.push(path);
        Ok(())
    };

    for p_str in [&target.jpg_path, &target.raw_path, &target.video_path]
        .into_iter()
        .flatten()
    {
        let p = PathBuf::from(p_str);
        if validate_file_for_destructive_op_checked(&p, exp_parent, exp_root, trusted_root)?.is_some() {
            push_unique(p)?;
        }
    }
    if let Some(sidecar) = xmp::item_sidecar(
        &target.id,
        target.jpg_path.as_deref(),
        target.raw_path.as_deref(),
        target.video_path.as_deref(),
    ) {
        if validate_file_for_destructive_op_checked(&sidecar, exp_parent, exp_root, trusted_root)?.is_some() {
            push_unique(sidecar)?;
        }
    }
    Ok(paths)
}

#[cfg(target_os = "windows")]
pub(crate) fn win_shell_create_item<T: windows::core::Interface>(
    p: &Path,
) -> Result<T, windows::core::Error> {
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::Win32::UI::Shell::SHCreateItemFromParsingName;

    let norm_input = PathBuf::from(p.to_string_lossy().replace('/', "\\"));
    let abs = fs::canonicalize(&norm_input)
        .or_else(|_| fs::canonicalize(p))
        .unwrap_or(norm_input);
    let raw_s = abs.to_string_lossy().replace('/', "\\");
    let display_s = strip_win_extended_prefix(abs.clone());

    let try_create = |s: &str| -> Result<T, windows::core::Error> {
        let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
    };

    let first_err = match try_create(&display_s) {
        Ok(item) => return Ok(item),
        Err(e) => e,
    };
    if raw_s != display_s {
        if let Ok(item) = try_create(&raw_s) {
            return Ok(item);
        }
    }
    let long_wide: Vec<u16> = abs
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let req_len = unsafe { GetShortPathNameW(PCWSTR(long_wide.as_ptr()), None) };
    if req_len > 0 {
        let mut short_buf = vec![0u16; req_len as usize + 2];
        let written =
            unsafe { GetShortPathNameW(PCWSTR(long_wide.as_ptr()), Some(&mut short_buf)) };
        if written > 0 {
            let short_s = String::from_utf16_lossy(&short_buf[..(written as usize).min(short_buf.len())]);
            let short_clean = strip_win_extended_prefix(PathBuf::from(short_s));
            if let Ok(item) = try_create(&short_clean) {
                return Ok(item);
            }
        }
    }
    Err(first_err)
}

#[cfg(target_os = "windows")]
fn win_shell_item_for_path(p: &Path) -> Result<windows::Win32::UI::Shell::IShellItem, String> {
    win_shell_create_item(p).map_err(|_| format!("无法定位文件以移入回收站: {}", p.display()))
}

#[cfg(target_os = "windows")]
fn ensure_windows_recycle_bin_available(p: &Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};

    const DRIVE_FIXED_CONST: u32 = 3;
    let canon = fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let win_s = strip_win_extended_prefix(canon);
    if win_s.starts_with(r"\\") {
        return Err("网络共享目录不支持回收站，已阻止永久删除".to_string());
    }
    let b = win_s.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || (b[2] != b'\\' && b[2] != b'/')
    {
        return Err("无法确认目标路径回收站状态，已阻止永久删除".to_string());
    }
    let drive_root = format!("{}:\\", win_s.chars().next().unwrap_or('C'));
    let root_wide: Vec<u16> = drive_root.encode_utf16().chain(std::iter::once(0)).collect();
    let dtype = unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) };
    if dtype != DRIVE_FIXED_CONST {
        return Err("该设备不支持系统回收站（如可移动存储/SD卡/网络驱动器），已阻止永久删除".to_string());
    }
    let mut rb_info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        SHQueryRecycleBinW(PCWSTR(root_wide.as_ptr()), &mut rb_info).map_err(|_| {
            "当前驱动器回收站不可用，已阻止永久删除".to_string()
        })?;
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn move_paths_to_system_trash(paths: &[PathBuf]) -> Result<(), String> {
    use windows::Win32::System::Com::{
        CoCreateInstance, CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IFileOperationProgressSink, FOFX_EARLYFAILURE,
        FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING,
    };

    if paths.is_empty() {
        return Ok(());
    }

    for p in paths {
        ensure_windows_recycle_bin_available(p)?;
    }

    let paths_owned = paths.to_vec();
    run_in_win_sta_com(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE, move || unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
            .map_err(|e| format!("初始化文件操作接口失败: {}", e))?;
        op.SetOperationFlags(
            FOF_ALLOWUNDO
                | FOFX_RECYCLEONDELETE
                | FOF_NOCONFIRMATION
                | FOF_SILENT
                | FOF_WANTNUKEWARNING
                | FOFX_EARLYFAILURE,
        )
        .map_err(|e| format!("设置回收站操作标志失败: {}", e))?;

        for p in &paths_owned {
            let item = win_shell_item_for_path(p)?;
            op.DeleteItem(&item, None::<&IFileOperationProgressSink>)
                .map_err(|e| format!("加入回收站队列失败 ({}): {}", p.display(), e))?;
        }

        op.PerformOperations()
            .map_err(|e| format!("移入回收站失败: {}", e))?;
        let aborted = op
            .GetAnyOperationsAborted()
            .map_err(|e| format!("检查回收站操作状态失败: {}", e))?;
        if aborted.as_bool() {
            return Err("移入回收站操作已取消".to_string());
        }
        Ok(())
    })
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

fn move_items_to_trash_with_fn<F>(targets: Vec<TrashTarget>, mut trash_fn: F) -> Result<TrashResult, String>
where
    F: FnMut(&[PathBuf]) -> Result<(), String>,
{
    let mut trashed_ids = Vec::new();
    let mut trashed_files = 0usize;
    let mut errors = Vec::new();
    let mut deleted_by_root: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();

    for target in targets {
        let paths = match collect_item_trash_paths(&target) {
            Ok(p) => p,
            Err(e) => {
                errors.push(format!("{}: {}", target.id, e));
                continue;
            }
        };
        if paths.is_empty() {
            // Confirm root & trusted canonical root are intact before cleaning DB record.
            let root = if !target.root_dir.is_empty() {
                target.root_dir.clone()
            } else {
                target.dir_path.clone()
            };
            if !root.trim().is_empty() {
                let root_path = Path::new(root.as_str());
                let r_meta = match fs::symlink_metadata(root_path) {
                    Ok(m) => m,
                    Err(e) => {
                        errors.push(format!("{}: 无法检查根目录 ({}): {e}", target.id, root, ));
                        continue;
                    }
                };
                if !r_meta.is_dir() || is_reparse_or_symlink(&r_meta) {
                    errors.push(format!("{}: 根目录已重定向或无效，拒绝清理索引 ({})", target.id, root));
                    continue;
                }
                if let Some(trusted) = target.canonical_root.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    match fs::canonicalize(root_path).map(strip_win_extended_prefix) {
                        Ok(canon) if norm_slash_key(&canon) == norm_slash_key(trusted) => {}
                        Ok(canon) => {
                            errors.push(format!("{}: 根目录实际位置已改变 ({} != {})，拒绝清理索引", target.id, canon, trusted));
                            continue;
                        }
                        Err(e) => {
                            errors.push(format!("{}: 无法解析根目录 ({}): {e}", target.id, root));
                            continue;
                        }
                    }
                }
            }
            deleted_by_root.entry(root).or_default().push(target.id.clone());
            trashed_ids.push(target.id);
            continue;
        }
        // Re-verify immediately before invoking system trash function.
        let exp_parent = (!target.dir_path.trim().is_empty()).then(|| Path::new(target.dir_path.as_str()));
        let exp_root = (!target.root_dir.trim().is_empty()).then(|| Path::new(target.root_dir.as_str()));
        let trusted_root = target.canonical_root.as_deref();
        let mut recheck_err: Option<String> = None;
        for p in &paths {
            match validate_file_for_destructive_op_checked(p, exp_parent, exp_root, trusted_root) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    recheck_err = Some(format!("文件在回收前已变化或不存在: {}", p.display()));
                    break;
                }
                Err(e) => {
                    recheck_err = Some(e);
                    break;
                }
            }
        }
        if let Some(err) = recheck_err {
            errors.push(format!("{}: {}", target.id, err));
            continue;
        }
        if let Err(err) = target.versions.check(
            target.jpg_path.as_deref(), target.raw_path.as_deref(), target.video_path.as_deref(),
        ) {
            errors.push(format!("{}: {}", target.id, err));
            continue;
        }

        match trash_fn(&paths) {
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
}

#[tauri::command]
async fn move_items_to_trash(targets: Vec<TrashTarget>) -> Result<TrashResult, String> {
    spawn_blocking(move || move_items_to_trash_with_fn(targets, move_paths_to_system_trash))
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
                proofs::discard();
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
            matches::find_media_matches,
            matches::cancel_media_matches,
            proofs::start_proof,
            proofs::proof_preview,
            proofs::append_proof,
            proofs::finish_proof,
            proofs::proof_receipt,
            proofs::verify_proof_selection,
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

    fn sample_versions(primary: &Path, raw: Option<&Path>) -> FileVersions {
        let key = |p: &Path| cache_key_for_file(p.to_str().unwrap()).unwrap_or_default();
        FileVersions { source_key: key(primary), pair_key: raw.map(key) }
    }

    #[test]
    fn changed_or_missing_pair_is_never_moved_or_recycled_using_an_old_scan() {
        let dir = std::env::temp_dir().join(format!("image-select-versions-{}", std::process::id()));
        let source = dir.join("source");
        let output = dir.join("out");
        fs::create_dir_all(&source).unwrap();
        let jpg = source.join("A.jpg");
        let raw = source.join("A.arw");
        let xmp = source.join("A.xmp");
        fs::write(&jpg, b"preview").unwrap();
        fs::write(&raw, b"raw one").unwrap();
        fs::write(&xmp, b"original sidecar").unwrap();
        let root = source.to_str().unwrap();
        let item = scan_single_directory_sync(root, false).unwrap().remove(0);
        assert!(item.pair_key.is_some());
        let payload = serde_json::to_value(&item).unwrap();
        let mut update: ScopedItemChange = serde_json::from_value(payload.clone()).unwrap();
        update.change.status = "keep".to_string();
        let extract: ExtractItem = serde_json::from_value(payload.clone()).unwrap();
        let trash: TrashTarget = serde_json::from_value(payload).unwrap();
        let old = matches::Target::from(item);
        let mtime = fs::metadata(&raw).unwrap().modified().unwrap();
        fs::write(&raw, b"raw two").unwrap();
        File::options().write(true).open(&raw).unwrap().set_modified(mtime).unwrap();
        for missing in [false, true] {
            if missing {
                fs::remove_file(&raw).unwrap();
            }
            assert!(old.snapshot().is_err());
            assert!(save_item_changes_sync(None, std::slice::from_ref(&update), true).is_err());
            let res = extract_kept_files_sync(None, vec![extract.clone()], root, output.to_str().unwrap(),
                "move", "both", "flat").unwrap();
            assert_eq!(res.errors.len(), 1);
            assert_eq!(res.extracted_images + res.extracted_raws, 0);
            let recycled = move_items_to_trash_with_fn(vec![trash.clone()], |_| {
                panic!("stale pair must not be sent to the recycler")
            }).unwrap();
            assert_eq!(recycled.errors.len(), 1);
            assert!(recycled.trashed_ids.is_empty());
            assert_eq!(fs::read(&jpg).unwrap(), b"preview");
            assert_eq!(fs::read(&xmp).unwrap(), b"original sidecar");
            assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
        }
        let current = scan_single_directory_sync(root, false).unwrap().remove(0);
        let fresh: TrashTarget = serde_json::from_value(serde_json::to_value(&current).unwrap()).unwrap();
        fs::write(&jpg, b"another").unwrap();
        let result = move_items_to_trash_with_fn(vec![fresh], |_| panic!("replaced image")).unwrap();
        assert_eq!(result.errors.len(), 1);
        assert!(result.trashed_ids.is_empty());
        save_item_changes_sync(None, &[update], false).unwrap();
        assert_eq!(fs::read(&xmp).unwrap(), b"original sidecar");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn readback_holds_destination_and_source_against_writes_until_unlink() {
        let dir = std::env::temp_dir().join(format!("image-select-move-guards-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("source.mov");
        let dest = dir.join("verified.mov");
        let bytes = vec![42; 2 * 1024 * 1024];
        fs::write(&src, &bytes).unwrap();
        fs::write(&dest, &bytes).unwrap();
        let key = cache_key_for_file(src.to_str().unwrap()).unwrap();
        let existing = File::options().write(true).open(&dest).unwrap();
        assert!(guard_move_readback(&src, &dest).is_err());
        drop(existing);
        {
            let _guards = guard_move_readback(&src, &dest).unwrap();
            verify_cross_volume_copy(&src, &dest, &key).unwrap();
            assert!(File::options().write(true).open(&src).is_err());
            assert!(File::options().write(true).open(&dest).is_err());
            assert!(fs::remove_file(&dest).is_err());
            fs::remove_file(&src).unwrap();
        }
        assert!(!src.exists());
        assert_eq!(fs::read(&dest).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn move_readback_checks_bytes_and_source_identity_before_unlink() {
        let dir = std::env::temp_dir().join(format!("image-select-readback-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.mp4");
        let dest = dir.join("copy.mp4");
        let mut bytes = vec![0; 620_000];
        fs::write(&src, &bytes).unwrap();
        let before = cache_key_for_file(src.to_str().unwrap()).unwrap();
        fs::write(&dest, &bytes).unwrap();
        let copied_version = verify_cross_volume_copy(&src, &dest, &before).unwrap();
        bytes[433_111] = 7;
        fs::write(&dest, &bytes).unwrap();
        assert!(media_version::check_key(dest.to_str().unwrap(), &copied_version).is_err());
        assert!(verify_cross_volume_copy(&src, &dest, &before).is_err());
        fs::write(&src, &bytes).unwrap();
        assert!(verify_cross_volume_copy(&src, &dest, &before).is_err());
        let stale_dest = dir.join("stale.mp4");
        assert!(copy_file_atomic(&src, &stale_dest, Some(&before)).is_err());
        assert!(!stale_dest.exists());
        assert_eq!(fs::read(&src).unwrap(), bytes);
        fs::remove_dir_all(dir).unwrap();
    }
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
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("jpg"))
            {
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
            versions: sample_versions(&jpg_dest, Some(&arw_dest)),
            id: String::new(),
            root_dir: base.to_string_lossy().to_string(),
            canonical_root: None,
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

        let arw_exif = media::read_exif_header_fast(paired.raw_path.as_deref().unwrap());
        assert_eq!(arw_exif.camera.as_deref(), Some("ImageSelect Lab Demo Camera M1"));
        assert_eq!(arw_exif.lens.as_deref(), Some("Demo Prime 35mm F1.8"));
        assert_eq!(arw_exif.iso.as_deref(), Some("ISO 100"));

        let dng_exif = media::read_exif_header_fast(dng_only.raw_path.as_deref().unwrap());
        assert_eq!(dng_exif.camera.as_deref(), Some("ImageSelect Lab Demo Camera M1"));
        assert_eq!(dng_exif.lens.as_deref(), Some("Demo Wide 24mm F1.4"));
        assert_eq!(dng_exif.focal_length.as_deref(), Some("24 mm"));
        assert_eq!(dng_exif.iso.as_deref(), Some("ISO 1600"));
        assert_eq!(dng_exif.date_taken.as_deref(), Some("2026-12-01 20:05:41"));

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
            versions: sample_versions(&p_jpg, Some(&p_raw)),
            id: "t|1".to_string(),
            root_dir: base.to_string_lossy().to_string(),
            canonical_root: None,
            dir_path: base.to_string_lossy().to_string(),
            jpg_path: Some(p_jpg.to_string_lossy().to_string()),
            raw_path: Some(p_raw.to_string_lossy().to_string()),
            video_path: None,
        }).unwrap();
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
        fs::write(card.join("DSC0001.xmp"), br#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="0.25"/></rdf:RDF>"#).unwrap();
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
        assert!(xmp_xml.contains("crs:Exposure2012"));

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
                versions: FileVersions::from(no_exif_item),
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
                source_key: no_exif_item.source_key.clone(),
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
                    versions: FileVersions::from(item_a),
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
                    versions: FileVersions::from(item_b),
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
                versions: FileVersions::from(item_a),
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
                versions: FileVersions::from(item_b),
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
    fn replacing_raw_with_the_same_size_and_mtime_invalidates_all_derived_data() {
        let dir = std::env::temp_dir().join(format!("image_select_swap_{}", std::process::id()));
        let media = dir.join("DCIM");
        fs::create_dir_all(&media).unwrap();
        let samples = dir.join("samples");
        tutorial::ensure_samples_in_dir(&samples).unwrap();
        let source = media.join("A.DNG");
        let path = source.to_str().unwrap();
        let root = media.to_str().unwrap();
        let time = UNIX_EPOCH + Duration::from_secs(1_736_924_889);
        let replace = |sample: &str| {
            let mut bytes = fs::read(samples.join(sample)).unwrap();
            assert!(bytes.len() < 1_048_576);
            bytes.resize(1_048_576, 0);
            fs::write(&source, bytes).unwrap();
            fs::OpenOptions::new().write(true).open(&source).unwrap().set_modified(time).unwrap();
        };
        let scan = |defer| {
            let mut rows = scan_single_directory_internal(root, false, defer, None, 1).unwrap();
            assert_eq!(rows.len(), 1);
            rows.pop().unwrap()
        };

        replace("05_夜景光斑_纯RAW.DNG");
        let first = scan(false);
        let preview = ensure_raw_preview_sync(path).unwrap();
        let thumb = ensure_thumbnail_sync(path, true, false).unwrap();
        assert_eq!(ensure_raw_preview_sync(path).unwrap(), preview);
        assert_eq!(first.source_key, cache_key_for_file(path).unwrap());
        assert!(first.lens.is_some());

        replace("01_金色山峦_成对示例.ARW");
        let pending = scan(true);
        assert_eq!(first.id, pending.id);
        assert_eq!(first.modified_ms, pending.modified_ms);
        assert_eq!(first.file_size, pending.file_size);
        assert_ne!(first.source_key, pending.source_key);
        assert!(pending.camera.is_none() && pending.lens.is_none());
        db::update_exif_cache(&media, &[db::ExifCacheUpdate {
            source_key: first.source_key,
            id: first.id,
            camera: first.camera,
            lens: first.lens.clone(),
            focal_length: first.focal_length,
            date_taken: first.date_taken.clone(),
        }]).unwrap();
        let saved = db::load_saved_map(&media).unwrap();
        assert!(!saved[&pending.id].exif_checked);
        assert!(saved[&pending.id].lens.is_none());
        let second = scan(false);
        assert_ne!(first.lens, second.lens);
        assert_ne!(first.date_taken, second.date_taken);
        assert_eq!(scan(true).lens, second.lens);
        let new_preview = ensure_raw_preview_sync(path).unwrap();
        let new_thumb = ensure_thumbnail_sync(path, true, false).unwrap();
        assert_ne!(fs::read(&preview).unwrap(), fs::read(&new_preview).unwrap());
        assert_ne!(fs::read(&thumb).unwrap(), fs::read(&new_thumb).unwrap());

        for cache in [preview, thumb, new_preview, new_thumb] {
            fs::remove_file(cache).unwrap();
        }
        fs::remove_dir_all(dir).unwrap();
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
                versions: FileVersions::from(item),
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

    #[test]
    fn test_windows_case_slash_scan_and_in_place_migration() {
        let base = std::env::temp_dir().join(format!(
            "image_select_case_slash_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let shoot = base.join("ShootMain");
        let sub = shoot.join("Day1");
        fs::create_dir_all(&sub).unwrap();

        let img = image::RgbImage::from_pixel(32, 32, image::Rgb([100, 150, 200]));
        img.save(shoot.join("TOP.JPG")).unwrap();
        img.save(sub.join("SUB.JPG")).unwrap();

        let shoot_str = shoot.to_string_lossy().to_string();
        let initial = scan_single_directory_internal(&shoot_str, true, false, None, 0).unwrap();
        assert_eq!(initial.len(), 2);

        let changes: Vec<ScopedItemChange> = initial
            .iter()
            .map(|it| ScopedItemChange {
                versions: FileVersions::from(it),
                root_dir: shoot_str.clone(),
                change: db::ItemChange {
                    id: it.id.clone(),
                    dir_path: it.dir_path.clone(),
                    base_name: it.base_name.clone(),
                    media_type: it.media_type.clone(),
                    jpg_path: it.jpg_path.clone(),
                    raw_path: it.raw_path.clone(),
                    video_path: it.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 5,
                    color_label: "blue".to_string(),
                    tags: vec!["保留测试".to_string()],
                    description: "must-survive".to_string(),
                    camera: it.camera.clone(),
                    lens: it.lens.clone(),
                    focal_length: it.focal_length.clone(),
                    date_taken: it.date_taken.clone(),
                    modified_ms: it.modified_ms,
                    exif_checked: true,
                    rotation: 90,
                    flip_h: false,
                    flip_v: false,
                },
            })
            .collect();
        save_item_changes_sync(Some(&shoot_str), &changes, false).unwrap();

        #[cfg(target_os = "windows")]
        {
            // Flip ASCII case of root path & use forward slashes
            let toggled: String = shoot_str
                .replace('\\', "/")
                .chars()
                .map(|c| {
                    if c.is_ascii_lowercase() {
                        c.to_ascii_uppercase()
                    } else if c.is_ascii_uppercase() {
                        c.to_ascii_lowercase()
                    } else {
                        c
                    }
                })
                .collect();
            let reopened = scan_single_directory_internal(&toggled, true, false, None, 0).unwrap();
            assert_eq!(reopened.len(), 2);
            for item in &reopened {
                assert_eq!(item.status, "keep");
                assert_eq!(item.rating, 5);
                assert_eq!(item.color_label, "blue");
                assert_eq!(item.tags, vec!["保留测试".to_string()]);
                assert_eq!(item.description, "must-survive");
                assert_eq!(item.rotation, 90);
            }
            let saved_after = db::load_saved_map(Path::new(&toggled)).unwrap();
            assert_eq!(saved_after.len(), 2);
        }

        // Slash normalization check (all platforms where applicable, Windows / -> \)
        #[cfg(not(target_os = "windows"))]
        {
            let with_trailing = format!("{}/", shoot_str);
            let reopened =
                scan_single_directory_internal(&with_trailing, true, false, None, 0).unwrap();
            assert_eq!(reopened.len(), 2);
            assert!(reopened.iter().all(|i| i.status == "keep" && i.rating == 5));
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_subfolder_only_moved_root_auto_migrates() {
        let base = std::env::temp_dir().join(format!(
            "image_select_subfolder_move_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);

        // Case 1: Parent with ONLY two subfolders (no direct files in root)
        let old_wedding = base.join("OldWedding");
        let cam_a = old_wedding.join("CamA");
        let cam_b = old_wedding.join("CamB");
        fs::create_dir_all(&cam_a).unwrap();
        fs::create_dir_all(&cam_b).unwrap();
        let img = image::RgbImage::from_pixel(24, 24, image::Rgb([180, 120, 90]));
        img.save(cam_a.join("A01.JPG")).unwrap();
        img.save(cam_b.join("B01.JPG")).unwrap();

        let old_str = old_wedding.to_string_lossy().to_string();
        let items = scan_single_directory_internal(&old_str, true, false, None, 0).unwrap();
        assert_eq!(items.len(), 2);
        let changes: Vec<ScopedItemChange> = items
            .iter()
            .map(|it| ScopedItemChange {
                versions: FileVersions::from(it),
                root_dir: old_str.clone(),
                change: db::ItemChange {
                    id: it.id.clone(),
                    dir_path: it.dir_path.clone(),
                    base_name: it.base_name.clone(),
                    media_type: it.media_type.clone(),
                    jpg_path: it.jpg_path.clone(),
                    raw_path: it.raw_path.clone(),
                    video_path: it.video_path.clone(),
                    status: "keep".to_string(),
                    rating: 4,
                    color_label: "green".to_string(),
                    tags: vec!["多子目录".to_string()],
                    description: "subfolder-only-preserved".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: it.modified_ms,
                    exif_checked: true,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            })
            .collect();
        save_item_changes_sync(Some(&old_str), &changes, false).unwrap();

        let moved_wedding = base.join("Archive").join("WeddingMoved");
        fs::create_dir_all(moved_wedding.parent().unwrap()).unwrap();
        fs::rename(&old_wedding, &moved_wedding).unwrap();

        let moved_str = moved_wedding.to_string_lossy().to_string();
        let rescanned = scan_single_directory_internal(&moved_str, true, false, None, 0).unwrap();
        assert_eq!(rescanned.len(), 2);
        for it in &rescanned {
            assert_eq!(it.status, "keep");
            assert_eq!(it.rating, 4);
            assert_eq!(it.tags, vec!["多子目录".to_string()]);
            assert_eq!(it.description, "subfolder-only-preserved");
        }

        // Case 2: Nested single-branch subfolder (SoloRoot/Level1/Level2/S01.JPG) moved without hint
        let solo_old = base.join("SoloOld");
        let solo_deep = solo_old.join("Level1").join("Level2");
        fs::create_dir_all(&solo_deep).unwrap();
        img.save(solo_deep.join("S01.JPG")).unwrap();
        let solo_old_str = solo_old.to_string_lossy().to_string();
        let solo_items =
            scan_single_directory_internal(&solo_old_str, true, false, None, 0).unwrap();
        assert_eq!(solo_items.len(), 1);
        save_item_changes_sync(
            Some(&solo_old_str),
            &[ScopedItemChange {
                versions: FileVersions::from(&solo_items[0]),
                root_dir: solo_old_str.clone(),
                change: db::ItemChange {
                    id: solo_items[0].id.clone(),
                    dir_path: solo_items[0].dir_path.clone(),
                    base_name: solo_items[0].base_name.clone(),
                    media_type: solo_items[0].media_type.clone(),
                    jpg_path: solo_items[0].jpg_path.clone(),
                    raw_path: solo_items[0].raw_path.clone(),
                    video_path: solo_items[0].video_path.clone(),
                    status: "reject".to_string(),
                    rating: 2,
                    color_label: "red".to_string(),
                    tags: vec!["深层单分支".to_string()],
                    description: "nested-preserved".to_string(),
                    camera: None,
                    lens: None,
                    focal_length: None,
                    date_taken: None,
                    modified_ms: solo_items[0].modified_ms,
                    exif_checked: true,
                    rotation: 0,
                    flip_h: false,
                    flip_v: false,
                },
            }],
            false,
        )
        .unwrap();

        let solo_new = base.join("SoloNew");
        fs::rename(&solo_old, &solo_new).unwrap();
        let solo_new_str = solo_new.to_string_lossy().to_string();
        let solo_after =
            scan_single_directory_internal(&solo_new_str, true, false, None, 0).unwrap();
        assert_eq!(solo_after.len(), 1);
        assert_eq!(solo_after[0].status, "reject");
        assert_eq!(solo_after[0].rating, 2);
        assert_eq!(solo_after[0].description, "nested-preserved");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_raw_nested_exif_thumb_and_orientation_one_not_double_rotated() {
        let base = std::env::temp_dir().join(format!(
            "image_select_raw_nested_jpeg_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        // Build >35KB landscape JPEG (640x320)
        let landscape_img = image::RgbImage::from_fn(640, 320, |x, y| {
            let mut h = x.wrapping_mul(2654435761).wrapping_add(y.wrapping_mul(2246822519));
            h ^= h >> 15;
            image::Rgb([(h & 0xFF) as u8, ((h >> 8) & 0xFF) as u8, ((h >> 16) & 0xFF) as u8])
        });
        let mut main_jpg = Vec::new();
        image::DynamicImage::ImageRgb8(landscape_img)
            .write_to(&mut std::io::Cursor::new(&mut main_jpg), image::ImageFormat::Jpeg)
            .unwrap();
        assert!(main_jpg.len() >= 30_000);

        // Build small inner EXIF thumbnail JPEG (contains its own FF D8 ... FF D9!)
        let thumb_img = image::RgbImage::from_pixel(32, 24, image::Rgb([10, 20, 30]));
        let mut inner_thumb = Vec::new();
        image::DynamicImage::ImageRgb8(thumb_img)
            .write_to(&mut std::io::Cursor::new(&mut inner_thumb), image::ImageFormat::Jpeg)
            .unwrap();

        // Build APP1 Exif segment with Orientation = 1 AND embedded inner thumbnail JPEG (with FF D9!)
        let mut tiff_payload = Vec::new();
        let ifd0_offset = 8u32;
        let thumb_off = 8u32 + 2 + 12 + 4; // right after IFD0
        tiff_payload.extend_from_slice(b"II");
        tiff_payload.extend_from_slice(&42u16.to_le_bytes());
        tiff_payload.extend_from_slice(&ifd0_offset.to_le_bytes());
        tiff_payload.extend_from_slice(&1u16.to_le_bytes());
        tiff_payload.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
        tiff_payload.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        tiff_payload.extend_from_slice(&1u32.to_le_bytes());
        tiff_payload.extend_from_slice(&1u16.to_le_bytes()); // Value = 1 (already upright!)
        tiff_payload.extend_from_slice(&0u16.to_le_bytes());
        tiff_payload.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        let _ = thumb_off;
        tiff_payload.extend_from_slice(&inner_thumb); // contains inner FF D8 ... FF D9!

        let seg_len = (2 + 6 + tiff_payload.len()) as u16;
        let mut embedded_with_nested = Vec::new();
        embedded_with_nested.extend_from_slice(&main_jpg[..2]);
        embedded_with_nested.extend_from_slice(&[0xFF, 0xE1]);
        embedded_with_nested.extend_from_slice(&seg_len.to_be_bytes());
        embedded_with_nested.extend_from_slice(b"Exif\0\0");
        embedded_with_nested.extend_from_slice(&tiff_payload);
        embedded_with_nested.extend_from_slice(&main_jpg[2..]);

        // Outer RAW TIFF header has Orientation = 6 (which must NOT double-rotate embedded Orientation = 1!)
        let mut arw_bytes = Vec::new();
        arw_bytes.extend_from_slice(b"II");
        arw_bytes.extend_from_slice(&42u16.to_le_bytes());
        arw_bytes.extend_from_slice(&8u32.to_le_bytes());
        arw_bytes.extend_from_slice(&1u16.to_le_bytes());
        arw_bytes.extend_from_slice(&0x0112u16.to_le_bytes());
        arw_bytes.extend_from_slice(&3u16.to_le_bytes());
        arw_bytes.extend_from_slice(&1u32.to_le_bytes());
        arw_bytes.extend_from_slice(&6u16.to_le_bytes());
        arw_bytes.extend_from_slice(&0u16.to_le_bytes());
        arw_bytes.extend_from_slice(&0u32.to_le_bytes());
        arw_bytes.extend_from_slice(&embedded_with_nested);

        let extracted = extract_largest_embedded_jpeg(&arw_bytes)
            .expect("must extract full embedded JPEG despite inner APP1 FF D9");
        assert_eq!(extracted.len(), embedded_with_nested.len());
        let decoded = image::load_from_memory(extracted).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (640, 320));

        let raw_path = base.join("NESTED_ORIENT1.ARW");
        fs::write(&raw_path, &arw_bytes).unwrap();
        let raw_str = raw_path.to_string_lossy().to_string();
        assert_eq!(resolve_raw_orientation(&raw_str, extracted), 1);

        let preview_file = ensure_raw_preview_sync(&raw_str).unwrap();
        let dims = image::image_dimensions(&preview_file).unwrap();
        assert_eq!(dims, (640, 320), "Orientation=1 embedded JPEG must stay 640x320");

        let _ = fs::remove_file(&preview_file);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn partial_scan_error_does_not_prune_existing_reviews() {
        let root = std::env::temp_dir().join(format!("partial_scan_{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let path = root.to_string_lossy().to_string();
        fs::write(root.join("A.jpg"), b"jpg").unwrap();
        xmp::write_xmp(&root.join("A.xmp"), "keep", 4, "", &[], "").unwrap();
        let initial = scan_single_directory_internal(&path, true, true, None, 0).unwrap();
        let id = &initial[0].id;
        assert_eq!(db::load_saved_map(&root).unwrap()[id].rating, 4);
        // An incomplete traversal returns some entries, then an actual WalkDir error.
        let incomplete = WalkDir::new(&root).into_iter().take(1)
            .chain(WalkDir::new(root.join("unavailable")));
        assert!(scan_directory_entries(path, true, true, None, 0, incomplete).is_err());
        assert_eq!(db::load_saved_map(&root).unwrap()[id].rating, 4);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scan_same_stem_preserves_every_format_and_partial_move_keeps_sidecar() {
        let base = std::env::temp_dir().join(format!("same_stem_{}", std::process::id()));
        let src = base.join("source");
        let dest = base.join("dest");
        fs::create_dir_all(&src).unwrap();
        let root = src.to_str().unwrap();
        for ext in ["png", "jpg", "arw", "dng"] {
            fs::write(src.join(format!("A.{ext}")), ext.as_bytes()).unwrap();
        }
        let sidecar = src.join("A.xmp");
        xmp::write_xmp(&sidecar, "keep", 4, "", &[], "").unwrap();
        let scan = || scan_single_directory_internal(root, true, true, None, 0).unwrap();
        let rows = scan();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().map(|i| &i.id).collect::<HashSet<_>>().len(), 3);
        assert_eq!(rows.iter().map(|i| i.file_size).sum::<u64>(), 12);
        let primary = rows.iter().find(|i| i.raw_path.is_some() && i.jpg_path.is_some()).unwrap();
        assert!(primary.jpg_path.as_ref().unwrap().ends_with("A.jpg"));
        assert!(primary.raw_path.as_ref().unwrap().ends_with("A.arw"));
        assert_eq!(primary.rating, 4);
        let png = rows.iter().find(|i| i.base_name == "A.png").unwrap();
        assert_eq!(png.rating, 0);
        let alt = xmp::item_sidecar(&png.id, png.jpg_path.as_deref(), None, None).unwrap();
        assert_eq!(alt, src.join("A.png.xmp"));
        xmp::write_xmp(&alt, "keep", 2, "", &[], "").unwrap();
        let paths = collect_item_trash_paths(&TrashTarget {
            versions: FileVersions::from(png),
            id: png.id.clone(), root_dir: root.into(), canonical_root: None, dir_path: root.into(),
            jpg_path: png.jpg_path.clone(), raw_path: None, video_path: None,
        }).unwrap();
        assert!(paths.contains(&alt) && !paths.contains(&sidecar));
        let item = ExtractItem {
            versions: FileVersions::from(primary),
            id: primary.id.clone(), root_dir: root.into(), canonical_root: None, dir_path: root.into(),
            jpg_path: primary.jpg_path.clone(), raw_path: primary.raw_path.clone(),
            video_path: None, tags: vec![],
        };
        let result = extract_kept_files_sync(None, vec![item], root, dest.to_str().unwrap(),
            "move", "jpg_only", "flat").unwrap();
        assert!(result.errors.is_empty());
        assert!(src.join("A.arw").is_file() && !src.join("A.jpg").exists());
        assert_eq!(fs::read(&sidecar).unwrap(), fs::read(dest.join("A.xmp")).unwrap());
        let rescanned = scan();
        assert_eq!(rescanned.iter().find(|i| i.id == png.id).unwrap().rating, 2);
        assert_eq!(rescanned.iter().find(|i| i.id == primary.id).unwrap().rating, 4);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn flat_export_never_pairs_unrelated_files_or_inherits_an_orphan_sidecar() {
        let dir = std::env::temp_dir().join(format!("unrelated_export_{}", std::process::id()));
        let input = dir.join("source");
        let output = dir.join("export");
        for sub in ["first", "second"] {
            fs::create_dir_all(input.join(sub)).unwrap();
        }
        fs::create_dir_all(&output).unwrap();
        fs::write(input.join("first/A.jpg"), b"jpg").unwrap();
        fs::write(input.join("second/A.arw"), b"unrelated raw").unwrap();
        fs::write(output.join("A.xmp"), b"unrelated metadata").unwrap();
        let root = input.to_str().unwrap();
        let items = scan_single_directory_sync(root, true).unwrap().into_iter().map(|item| ExtractItem {
            versions: FileVersions::from(&item),
            id: item.id, root_dir: item.root_dir, canonical_root: item.canonical_root, dir_path: item.dir_path,
            jpg_path: item.jpg_path, raw_path: item.raw_path, video_path: None, tags: vec![],
        }).collect();
        let result = extract_kept_files_sync(None, items, root, output.to_str().unwrap(),
            "copy", "both", "flat").unwrap();
        assert!(result.errors.is_empty());
        let exported = scan_single_directory_sync(output.to_str().unwrap(), false).unwrap();
        assert_eq!(exported.len(), 2);
        assert!(exported.iter().all(|i| i.base_name != "A"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn partial_move_keeps_original_sidecar_when_a_destination_fails() {
        let base = std::env::temp_dir().join(format!("image_select_partial_move_{}", std::process::id()));
        let source = base.join("card");
        let output = base.join("target");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&output).unwrap();
        fs::write(source.join("S.jpg"), b"image").unwrap();
        fs::write(source.join("S.arw"), b"raw").unwrap();
        fs::write(source.join("S.xmp"), b"metadata").unwrap();
        fs::write(output.join("RAW"), b"blocks RAW directory").unwrap();
        let root = source.to_str().unwrap();
        let item = ExtractItem {
            versions: sample_versions(&source.join("S.jpg"), Some(&source.join("S.arw"))),
            id: format!("{root}|s"), root_dir: root.into(), canonical_root: None, dir_path: root.into(),
            jpg_path: Some(source.join("S.jpg").to_string_lossy().into_owned()),
            raw_path: Some(source.join("S.arw").to_string_lossy().into_owned()),
            video_path: None, tags: vec![],
        };
        let result = extract_kept_files_sync(None, vec![item], root, output.to_str().unwrap(),
            "move", "both", "by_type").unwrap();
        assert_eq!((result.extracted_images, result.extracted_raws), (1, 0));
        assert_eq!(result.errors.len(), 1);
        assert!(source.join("S.arw").is_file() && output.join("JPG/S.jpg").is_file());
        assert_eq!(fs::read(output.join("JPG/S.xmp")).unwrap(), fs::read(source.join("S.xmp")).unwrap());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn publishing_does_not_replace_a_late_collision() {
        let dir = std::env::temp_dir().join(format!("image_select_no_replace_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let original = dir.join("source.jpg");
        let occupied = dir.join("existing.jpg");
        fs::write(&original, b"original").unwrap();
        fs::write(&occupied, b"existing").unwrap();
        assert!(rename_new(&original, &occupied).is_err());
        assert!(copy_file_atomic(&original, &occupied, None).is_err());
        assert!(transfer_file_to_dest(&original, &occupied, true, original.parent(), None, None, None).is_err());
        assert_eq!(fs::read(original).unwrap(), b"original");
        assert_eq!(fs::read(occupied).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn test_extract_paired_stems_raw_option_xmp_and_move_overlap_guard() {
        let base = std::env::temp_dir().join(format!(
            "image_select_extract_hardened_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let sub_a = src.join("A");
        let sub_b = src.join("B");
        let out_copy = base.join("out_copy");
        let out_raw_only = base.join("out_raw_only");
        fs::create_dir_all(&sub_a).unwrap();
        fs::create_dir_all(&sub_b).unwrap();

        fs::write(sub_a.join("DSC0001.JPG"), b"jpg_a").unwrap();
        fs::write(sub_a.join("DSC0001.ARW"), b"arw_a").unwrap();
        fs::write(sub_a.join("DSC0001.XMP"), b"xmp_a").unwrap();

        // Duplicate JPG name in sub_b (only JPG, no RAW)
        fs::write(sub_b.join("DSC0001.JPG"), b"jpg_b").unwrap();
        fs::write(sub_b.join("DSC0001.xmp"), b"xmp_b").unwrap();

        let src_str = src.to_string_lossy().to_string();
        let item_a = ExtractItem {
            versions: sample_versions(&sub_a.join("DSC0001.JPG"), Some(&sub_a.join("DSC0001.ARW"))),
            id: String::new(),
            root_dir: src_str.clone(),
            canonical_root: None,
            dir_path: sub_a.to_string_lossy().to_string(),
            jpg_path: Some(sub_a.join("DSC0001.JPG").to_string_lossy().to_string()),
            raw_path: Some(sub_a.join("DSC0001.ARW").to_string_lossy().to_string()),
            video_path: None,
            tags: vec![],
        };
        let item_b = ExtractItem {
            versions: sample_versions(&sub_b.join("DSC0001.JPG"), None),
            id: String::new(),
            root_dir: src_str.clone(),
            canonical_root: None,
            dir_path: sub_b.to_string_lossy().to_string(),
            jpg_path: Some(sub_b.join("DSC0001.JPG").to_string_lossy().to_string()),
            raw_path: None,
            video_path: None,
            tags: vec![],
        };

        // 1. A pre-cancelled task_id must stay cancelled when entering extract_kept_files_with_cancel,
        //    while a fresh independent task runs normally without inheriting cancellation.
        extract_cancel_registry().cancel(Some("pre-cancelled-task"));
        let (cancelled_tok, cancelled_guard) = extract_cancel_registry().register(Some("pre-cancelled-task".into()));
        assert!(cancelled_tok.load(Ordering::SeqCst));
        let pre_cancelled_res = extract_kept_files_with_cancel(
            None,
            vec![item_a.clone()],
            &src_str,
            &out_copy.to_string_lossy(),
            "copy",
            "both",
            "flat",
            cancelled_tok,
        )
        .unwrap();
        drop(cancelled_guard);
        assert!(pre_cancelled_res.cancelled);
        assert_eq!(pre_cancelled_res.extracted_images, 0);

        // Pre-occupy DSC0001.JPG in out_copy so item_a must bump ALL 3 (JPG+ARW+XMP) to _1
        fs::create_dir_all(&out_copy).unwrap();
        fs::write(out_copy.join("DSC0001.JPG"), b"existing").unwrap();
        let (fresh_tok, fresh_guard) = extract_cancel_registry().register(Some("fresh-task".into()));
        let res = extract_kept_files_with_cancel(
            None,
            vec![item_a.clone()],
            &src_str,
            &out_copy.to_string_lossy(),
            "copy",
            "both",
            "flat",
            fresh_tok,
        )
        .unwrap();
        drop(fresh_guard);
        assert!(!res.cancelled);
        assert_eq!(res.extracted_images, 1);
        assert_eq!(res.extracted_raws, 1);
        assert!(res.errors.is_empty(), "{:?}", res.errors);
        assert!(out_copy.join("DSC0001_1.JPG").exists());
        assert!(out_copy.join("DSC0001_1.ARW").exists());
        assert!(out_copy.join("DSC0001_1.XMP").exists());
        assert!(!out_copy.join("DSC0001.ARW").exists());

        let by_type = base.join("by_type");
        let split = extract_kept_files_sync(None, vec![item_a.clone()], &src_str,
            by_type.to_str().unwrap(), "copy", "both", "by_type").unwrap();
        assert!(split.errors.is_empty());
        for dir in ["JPG", "RAW"] {
            let meta = by_type.join(dir).join("DSC0001.XMP");
            assert_eq!(fs::read(meta).unwrap(), fs::read(sub_a.join("DSC0001.XMP")).unwrap());
        }

        // 2. raw_option="raw_only" must NOT copy orphan .xmp for JPG-only item_b
        let res_raw = extract_kept_files_sync(
            None,
            vec![item_b.clone()],
            &src_str,
            &out_raw_only.to_string_lossy(),
            "copy",
            "raw_only",
            "flat",
        )
        .unwrap();
        assert_eq!(res_raw.extracted_images, 0);
        assert_eq!(res_raw.extracted_raws, 0);
        assert!(!out_raw_only.join("DSC0001.xmp").exists());

        // 3. Invalid enum rejected
        assert!(extract_kept_files_sync(
            None,
            vec![item_a.clone()],
            &src_str,
            &out_copy.to_string_lossy(),
            "copy",
            "raw-only",
            "flat",
        )
        .is_err());

        // 4. mode="move" overlapping target_dir (same / ancestor / descendant) MUST be blocked!
        assert!(extract_kept_files_sync(
            None,
            vec![item_a.clone()],
            &src_str,
            &src_str,
            "move",
            "both",
            "flat",
        )
        .is_err());
        assert!(extract_kept_files_sync(
            None,
            vec![item_a.clone()],
            &src_str,
            &base.to_string_lossy(),
            "move",
            "both",
            "flat",
        )
        .is_err());
        assert!(extract_kept_files_sync(
            None,
            vec![item_a],
            &src_str,
            &src.join("Selected").to_string_lossy(),
            "move",
            "both",
            "flat",
        )
        .is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_sanitize_folder_name_preserve_rel_ignored_dirs_and_cache_memo() {
        assert_eq!(sanitize_folder_name("."), "未分类");
        assert_eq!(sanitize_folder_name(".."), "未分类");
        assert_eq!(sanitize_folder_name("..."), "未分类");
        assert_eq!(sanitize_folder_name("CON"), "_CON");
        assert_eq!(sanitize_folder_name("nul.txt"), "_nul.txt");
        assert_eq!(sanitize_folder_name("foo.. "), "foo");
        assert_eq!(sanitize_folder_name("a\x00b/c"), "a_b_c");

        // preserve_rel rejects .. traversal and normalizes slashes/case
        assert_eq!(
            strip_root_relative_components("E:\\Shoot\\..\\Secret", "E:\\Shoot"),
            None
        );
        #[cfg(target_os = "windows")]
        {
            let rel = strip_root_relative_components("e:/shoot/Day1/Sub", "E:\\Shoot").unwrap();
            assert_eq!(rel, PathBuf::from("Day1").join("Sub"));
        }
        #[cfg(not(target_os = "windows"))]
        {
            let rel = strip_root_relative_components("/Shoot/Day1/Sub", "/Shoot/").unwrap();
            assert_eq!(rel, PathBuf::from("Day1").join("Sub"));
        }

        // Ignored subdirs & non-browser-native thumbnail guard & media version invalidation
        let base = std::env::temp_dir().join(format!(
            "image_select_misc_guards_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let ignored = base.join("$RECYCLE.BIN");
        let eadir = base.join("@eaDir");
        fs::create_dir_all(&ignored).unwrap();
        fs::create_dir_all(&eadir).unwrap();
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([50, 60, 70]));
        img.save(base.join("LIVE.JPG")).unwrap();
        img.save(ignored.join("TRASHED.JPG")).unwrap();
        img.save(eadir.join("SYNOLOGY_THUMB.JPG")).unwrap();

        let items =
            scan_single_directory_internal(&base.to_string_lossy(), true, false, None, 0).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].base_name, "LIVE");

        // Cache key invalidates when file size/content changes
        let live_path = base.join("LIVE.JPG");
        let live_str = live_path.to_string_lossy().to_string();
        let k1 = cache_key_for_file(&live_str).unwrap();
        fs::write(&live_path, b"different_longer_bytes_1234567890").unwrap();
        let k2 = cache_key_for_file(&live_str).unwrap();
        assert_ne!(k1, k2);

        // Small non-browser-native file (.tif) must NOT bypass into raw path when shell thumb fails
        let tif_path = base.join("SMALL.TIF");
        fs::write(&tif_path, b"not_a_real_tiff").unwrap();
        let tif_res = ensure_thumbnail_sync(&tif_path.to_string_lossy(), false, false);
        assert!(tif_res.is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_collect_item_trash_paths_dedups_sidecar_and_case_variants() {
        let base = std::env::temp_dir().join(format!(
            "image_select_trash_dedup_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let jpg_path = base.join("DSC0001.JPG");
        let raw_path = base.join("dsc0001.ARW");
        let xmp_path = base.join("DSC0001.xmp");
        fs::write(&jpg_path, b"jpg").unwrap();
        fs::write(&raw_path, b"arw").unwrap();
        fs::write(&xmp_path, b"<xmp/>").unwrap();

        let target = TrashTarget {
            versions: sample_versions(&jpg_path, Some(&raw_path)),
            id: format!("{}|dsc0001", base.to_string_lossy()),
            root_dir: base.to_string_lossy().to_string(),
            canonical_root: None,
            dir_path: base.to_string_lossy().to_string(),
            jpg_path: Some(jpg_path.to_string_lossy().to_string()),
            raw_path: Some(raw_path.to_string_lossy().to_string()),
            video_path: None,
        };
        let collected = collect_item_trash_paths(&target).unwrap();
        let xmp_count = collected
            .iter()
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
            })
            .count();
        assert_eq!(xmp_count, 1, "expected exactly 1 XMP path, got {:?}", collected);

        // Also verify uppercase .XMP sidecar is collected once
        let _ = fs::remove_file(&xmp_path);
        let upper_xmp = base.join("DSC0001.XMP");
        fs::write(&upper_xmp, b"<xmp/>").unwrap();
        let collected_upper = collect_item_trash_paths(&target).unwrap();
        let upper_xmp_count = collected_upper
            .iter()
            .filter(|p| {
                p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("xmp"))
            })
            .count();
        assert_eq!(
            upper_xmp_count, 1,
            "expected exactly 1 uppercase XMP path, got {:?}",
            collected_upper
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_is_path_equal_or_inside_unix_root_and_dot_root_subdirs() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(is_path_equal_or_inside("/tmp/photos", "/"));
            assert!(is_path_equal_or_inside("/", "/"));
            assert!(!is_path_equal_or_inside("rel/photos", "/"));
        }
        #[cfg(target_os = "windows")]
        {
            assert!(is_path_equal_or_inside("E:\\Photos", "e:/"));
        }

        let base = std::env::temp_dir().join(format!(
            "image_select_dot_root_subdirs_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let dot_root = base.join(".hidden_shoot_root");
        let sub = dot_root.join("Day1");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("A.JPG"), b"jpg").unwrap();

        let entries = list_media_subdirectories_sync(&dot_root.to_string_lossy()).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "Day1");

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_windows_mta_sta_com_fallback_and_shell_thumbnail_paths() {
        let base = std::env::temp_dir().join(format!(
            "image_select_win_mta_sta_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let jpg_path = base.join("MTA_IMG.JPG");
        let img = image::RgbImage::from_pixel(64, 64, image::Rgb([40, 120, 200]));
        img.save(&jpg_path).unwrap();
        let slash_path = PathBuf::from(jpg_path.to_string_lossy().replace('\\', "/"));
        let canon_path = fs::canonicalize(&jpg_path).unwrap();
        let thumb_slash = base.join("thumb_slash.jpg");
        let thumb_canon = base.join("thumb_canon.jpg");

        let handle = std::thread::spawn(move || {
            use windows::Win32::System::Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL,
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, COINIT_MULTITHREADED,
            };
            use windows::Win32::UI::Shell::{
                FileOpenDialog, FileOperation, IFileOpenDialog, IFileOperation,
                IShellItemImageFactory,
            };

            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert!(hr.is_ok(), "MTA CoInitializeEx failed: {:?}", hr);

            media::extract_shell_thumbnail(&slash_path, &thumb_slash).unwrap();
            media::extract_shell_thumbnail(&canon_path, &thumb_canon).unwrap();
            assert!(image::image_dimensions(&thumb_slash).is_ok());
            assert!(image::image_dimensions(&thumb_canon).is_ok());

            run_in_win_sta_com(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE, move || unsafe {
                let _item_slash: IShellItemImageFactory = win_shell_create_item(&slash_path)
                    .map_err(|e| format!("win_shell_create_item slash failed: {}", e))?;
                let _item_canon: IShellItemImageFactory = win_shell_create_item(&canon_path)
                    .map_err(|e| format!("win_shell_create_item canon failed: {}", e))?;
                let _dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
                    .map_err(|e| format!("IFileOpenDialog failed: {}", e))?;
                let _op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                    .map_err(|e| format!("IFileOperation failed: {}", e))?;
                Ok(())
            })
            .unwrap();

            unsafe {
                CoUninitialize();
            }
        });
        handle.join().unwrap();

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b2_b3_trash_and_extract_reject_dir_replacement_and_junction_escape() {
        let base = std::env::temp_dir().join(format!("image_select_b2_b3_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let shoot = base.join("shoot");
        let third = base.join("third");
        let out = base.join("out");
        fs::create_dir_all(&shoot).unwrap();
        fs::create_dir_all(&third).unwrap();
        fs::create_dir_all(&out).unwrap();

        // B2: replaced path with directory containing sentinel must NOT call trash_fn or delete DB.
        let fake_jpg = shoot.join("REPLACED.JPG");
        fs::create_dir_all(&fake_jpg).unwrap();
        fs::write(fake_jpg.join("sentinel.txt"), b"keep").unwrap();
        let mut called = false;
        let trash_res = move_items_to_trash_with_fn(
            vec![TrashTarget {
                versions: sample_versions(&fake_jpg, None),
                id: format!("{}|replaced", shoot.to_string_lossy()),
                root_dir: shoot.to_string_lossy().into(),
                canonical_root: None,
                dir_path: shoot.to_string_lossy().into(),
                jpg_path: Some(fake_jpg.to_string_lossy().into()),
                raw_path: None,
                video_path: None,
            }],
            |_| {
                called = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(!called, "trash_fn must not run on replaced directory");
        assert!(trash_res.trashed_ids.is_empty());
        assert_eq!(trash_res.errors.len(), 1);
        assert!(fake_jpg.join("sentinel.txt").is_file());

        // Group atomicity: normal JPG + replaced ARW directory must reject ENTIRE group.
        let real_jpg = shoot.join("PAIR.JPG");
        let dir_arw = shoot.join("PAIR.ARW");
        fs::write(&real_jpg, b"jpg").unwrap();
        fs::create_dir_all(&dir_arw).unwrap();
        let mut called_pair = false;
        let pair_res = move_items_to_trash_with_fn(
            vec![TrashTarget {
                versions: sample_versions(&real_jpg, Some(&dir_arw)),
                id: format!("{}|pair", shoot.to_string_lossy()),
                root_dir: shoot.to_string_lossy().into(),
                canonical_root: None,
                dir_path: shoot.to_string_lossy().into(),
                jpg_path: Some(real_jpg.to_string_lossy().into()),
                raw_path: Some(dir_arw.to_string_lossy().into()),
                video_path: None,
            }],
            |_| {
                called_pair = true;
                Ok(())
            },
        )
        .unwrap();
        assert!(!called_pair);
        assert!(pair_res.trashed_ids.is_empty());
        assert!(real_jpg.is_file());

        // B3: extract by_type where out/JPG is a junction to third dir MUST be rejected.
        #[cfg(windows)]
        {
            let jpg_junc = out.join("JPG");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&jpg_junc)
                .arg(&third)
                .status()
                .unwrap();
            assert!(status.success());
            let item = ExtractItem {
                versions: sample_versions(&real_jpg, None),
                id: format!("{}|pair", shoot.to_string_lossy()),
                root_dir: shoot.to_string_lossy().into(),
                canonical_root: None,
                dir_path: shoot.to_string_lossy().into(),
                jpg_path: Some(real_jpg.to_string_lossy().into()),
                raw_path: None,
                video_path: None,
                tags: vec![],
            };
            let err = validate_extract_options(
                &[item],
                &shoot.to_string_lossy(),
                &out.to_string_lossy(),
                "copy",
                "jpg_only",
                "by_type",
            );
            assert!(err.is_err(), "junction escape must be rejected");
            assert!(fs::read_dir(&third).unwrap().next().is_none());
            let _ = fs::remove_dir(&jpg_junc);

            // B2: recursively scan shoot/sub/A.JPG, then replace shoot with a junction to other/sub/A.JPG.
            // Both exp_root and parent would canonicalize inside other, and sub is not a link —
            // fake recycler MUST NOT receive other/sub/A.JPG.
            let b2_shoot = base.join("b2_shoot");
            let b2_real = base.join("b2_shoot_real");
            let b2_other = base.join("b2_other");
            fs::create_dir_all(b2_shoot.join("sub")).unwrap();
            fs::create_dir_all(b2_other.join("sub")).unwrap();
            fs::write(b2_shoot.join("sub").join("A.JPG"), b"orig").unwrap();
            fs::write(b2_other.join("sub").join("A.JPG"), b"victim").unwrap();
            let scanned = scan_single_directory_sync(&b2_shoot.to_string_lossy(), true).unwrap();
            let item_a = scanned.into_iter().find(|i| i.base_name.eq_ignore_ascii_case("A")).unwrap();
            assert!(item_a.canonical_root.is_some());

            fs::rename(&b2_shoot, &b2_real).unwrap();
            let st_root = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&b2_shoot)
                .arg(&b2_other)
                .status()
                .unwrap();
            assert!(st_root.success());

            let mut recycled_paths: Vec<PathBuf> = Vec::new();
            let junc_trash_res = move_items_to_trash_with_fn(
                vec![TrashTarget {
                    versions: FileVersions::from(&item_a),
                    id: item_a.id.clone(),
                    root_dir: item_a.root_dir.clone(),
                    canonical_root: item_a.canonical_root.clone(),
                    dir_path: item_a.dir_path.clone(),
                    jpg_path: item_a.jpg_path.clone(),
                    raw_path: item_a.raw_path.clone(),
                    video_path: item_a.video_path.clone(),
                }],
                |paths| {
                    recycled_paths.extend_from_slice(paths);
                    Ok(())
                },
            )
            .unwrap();
            assert!(recycled_paths.is_empty(), "victim must not be recycled: {recycled_paths:?}");
            assert!(junc_trash_res.trashed_ids.is_empty());
            assert_eq!(junc_trash_res.errors.len(), 1);
            assert!(b2_other.join("sub").join("A.JPG").is_file());
            assert!(b2_real.join("sub").join("A.JPG").is_file());

            // Also verify junction pointing to an EMPTY directory (missing sub/A.JPG & XMP)
            // MUST abort BEFORE marking trashed_ids or touching .image_select.db in the victim dir.
            let _ = fs::remove_dir(&b2_shoot);
            let b2_empty = base.join("b2_empty_other");
            fs::create_dir_all(&b2_empty).unwrap();
            let st_empty = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&b2_shoot)
                .arg(&b2_empty)
                .status()
                .unwrap();
            assert!(st_empty.success());
            let empty_res = move_items_to_trash_with_fn(
                vec![TrashTarget {
                    versions: FileVersions::from(&item_a),
                    id: item_a.id.clone(),
                    root_dir: item_a.root_dir.clone(),
                    canonical_root: item_a.canonical_root.clone(),
                    dir_path: item_a.dir_path.clone(),
                    jpg_path: item_a.jpg_path.clone(),
                    raw_path: item_a.raw_path.clone(),
                    video_path: item_a.video_path.clone(),
                }],
                |_| Ok(()),
            )
            .unwrap();
            assert!(empty_res.trashed_ids.is_empty(), "must not mark trashed on redirected empty root: {empty_res:?}");
            assert_eq!(empty_res.errors.len(), 1);
            assert!(!b2_empty.join(".image_select.db").exists(), "must not create DB in redirected empty root");
            let _ = fs::remove_dir(&b2_shoot);

            // Normal untouched root with genuinely deleted file still cleans DB record cleanly.
            let normal_missing = base.join("normal_missing");
            fs::create_dir_all(normal_missing.join("sub")).unwrap();
            let nm_file = normal_missing.join("sub").join("GONE.JPG");
            fs::write(&nm_file, b"tmp").unwrap();
            let nm_scanned = scan_single_directory_sync(&normal_missing.to_string_lossy(), true).unwrap();
            let nm_item = nm_scanned.into_iter().find(|i| i.base_name.eq_ignore_ascii_case("GONE")).unwrap();
            fs::remove_file(&nm_file).unwrap();
            let nm_res = move_items_to_trash_with_fn(
                vec![TrashTarget {
                    versions: FileVersions::from(&nm_item),
                    id: nm_item.id.clone(),
                    root_dir: nm_item.root_dir.clone(),
                    canonical_root: nm_item.canonical_root.clone(),
                    dir_path: nm_item.dir_path.clone(),
                    jpg_path: nm_item.jpg_path.clone(),
                    raw_path: nm_item.raw_path.clone(),
                    video_path: nm_item.video_path.clone(),
                }],
                |_| panic!("trash_fn must not be called for already-missing file"),
            )
            .unwrap();
            assert_eq!(nm_res.trashed_ids, vec![nm_item.id]);
            assert!(nm_res.errors.is_empty());

            // Also verify ancestor directory swap via junction is caught by canonical_root!
            let wrap_a = base.join("wrap_a");
            let wrap_a_real = base.join("wrap_a_real");
            let wrap_b = base.join("wrap_b");
            fs::create_dir_all(wrap_a.join("proj").join("sub")).unwrap();
            fs::create_dir_all(wrap_b.join("proj").join("sub")).unwrap();
            fs::write(wrap_a.join("proj").join("sub").join("A.JPG"), b"orig2").unwrap();
            fs::write(wrap_b.join("proj").join("sub").join("A.JPG"), b"victim2").unwrap();
            let scanned2 = scan_single_directory_sync(&wrap_a.join("proj").to_string_lossy(), true).unwrap();
            let item_a2 = scanned2.into_iter().find(|i| i.base_name.eq_ignore_ascii_case("A")).unwrap();
            fs::rename(&wrap_a, &wrap_a_real).unwrap();
            let st_anc = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&wrap_a)
                .arg(&wrap_b)
                .status()
                .unwrap();
            assert!(st_anc.success());
            let mut recycled2: Vec<PathBuf> = Vec::new();
            let anc_res = move_items_to_trash_with_fn(
                vec![TrashTarget {
                    versions: FileVersions::from(&item_a2),
                    id: item_a2.id.clone(),
                    root_dir: item_a2.root_dir.clone(),
                    canonical_root: item_a2.canonical_root.clone(),
                    dir_path: item_a2.dir_path.clone(),
                    jpg_path: item_a2.jpg_path.clone(),
                    raw_path: item_a2.raw_path.clone(),
                    video_path: item_a2.video_path.clone(),
                }],
                |paths| {
                    recycled2.extend_from_slice(paths);
                    Ok(())
                },
            )
            .unwrap();
            assert!(recycled2.is_empty(), "ancestor junction victim must not be recycled: {recycled2:?}");
            assert!(anc_res.trashed_ids.is_empty());
            assert_eq!(anc_res.errors.len(), 1);
            assert!(wrap_b.join("proj").join("sub").join("A.JPG").is_file());
            let _ = fs::remove_dir(&wrap_a);
        }

        let _ = fs::remove_dir_all(&base);
    }
}
