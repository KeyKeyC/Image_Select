use crate::{
    is_ext_in, media, norm_slash_key, sanitize_folder_name, xmp, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS,
};
use serde::{Deserialize, Serialize};
use crate::output_names::OutputNames;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::UNIX_EPOCH;
use tauri::{AppHandle, Emitter};
use walkdir::WalkDir;

pub(crate) static INGEST_CANCEL_REGISTRY: std::sync::OnceLock<crate::TaskCancelRegistry> =
    std::sync::OnceLock::new();

pub(crate) fn ingest_cancel_registry() -> &'static crate::TaskCancelRegistry {
    INGEST_CANCEL_REGISTRY.get_or_init(crate::TaskCancelRegistry::new)
}

pub(crate) fn cancel_ingest_task(task_id: Option<&str>) {
    ingest_cancel_registry().cancel(task_id);
}

static INGEST_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct CardDriveInfo {
    pub path: String,
    pub label: String,
    pub drive_type: String, // "removable" | "external_dcim"
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub has_dcim: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IngestScanSummary {
    pub total_files: usize,
    pub images: usize,
    pub raws: usize,
    pub videos: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestProgress {
    pub current: usize,
    pub total: usize,
    pub copied_bytes: u64,
    pub total_bytes: u64,
    pub file_name: String,
    pub phase: String, // "copying" | "verifying" | "backup"
}

#[derive(Debug, Clone, Deserialize)]
pub struct IngestRequest {
    pub source_dir: String,
    pub target_dir: String,
    #[serde(default)]
    pub project_name: String,
    #[serde(default)]
    pub layout: String, // "date_project" | "year_date" | "by_exif_date" | "by_type" | "preserve_rel"
    #[serde(default)]
    pub incremental_skip: bool,
    #[serde(default)]
    pub verify_after_copy: bool,
    #[serde(default)]
    pub backup_dir: String,
    #[serde(default)]
    pub enable_backup: bool,
    #[serde(default)]
    pub today_ymd: String,
    #[serde(default)]
    pub tz_offset_minutes: i32,
    #[serde(default)]
    pub rename_template: String, // "keep_original" | "date_project_seq" | "date_orig"
    #[serde(default)]
    pub creator: String,
    #[serde(default)]
    pub rights: String,
    #[serde(default)]
    pub headline: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct IngestResult {
    pub copied_files: usize,
    pub skipped_files: usize,
    pub verified_files: usize,
    pub backup_copied_files: usize,
    pub copied_bytes: u64,
    pub primary_dest_dir: String,
    pub dest_dirs: Vec<String>,
    pub cancelled: bool,
    pub errors: Vec<String>,
}

enum CopyOutcome {
    Copied(u64),
    Skipped,
}

#[derive(PartialEq, Eq)]
enum MediaSlot {
    Image,
    Raw,
    Video,
}

fn classify_ingest_file(path: &Path) -> Option<MediaSlot> {
    let ext = path.extension().and_then(|e| e.to_str())?;
    if is_ext_in(ext, IMAGE_EXTS) {
        Some(MediaSlot::Image)
    } else if is_ext_in(ext, RAW_EXTS) {
        Some(MediaSlot::Raw)
    } else if is_ext_in(ext, VIDEO_EXTS) {
        Some(MediaSlot::Video)
    } else {
        None
    }
}

fn is_ignored_card_entry(path: &Path) -> bool {
    for comp in path.components() {
        if let Some(name) = comp.as_os_str().to_str() {
            if name.starts_with('.')
                || name.eq_ignore_ascii_case("System Volume Information")
                || name.eq_ignore_ascii_case("$RECYCLE.BIN")
                || name.eq_ignore_ascii_case("__MACOSX")
            {
                return true;
            }
        }
    }
    false
}

fn has_camera_tree(root: &Path) -> bool {
    root.join("DCIM").is_dir()
        || root.join("PRIVATE").join("M4ROOT").is_dir()
        || root.join("AVCHD").is_dir()
}

#[cfg(target_os = "windows")]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
    };

    const DRIVE_REMOVABLE_CONST: u32 = 2;
    const DRIVE_FIXED_CONST: u32 = 3;

    let mut drives = Vec::new();
    let len = unsafe { GetLogicalDriveStringsW(None) };
    if len == 0 {
        return drives;
    }
    let mut cap = (len as usize).saturating_add(4).max(64);
    let mut buf = vec![0u16; cap];
    let mut written = 0u32;
    for _ in 0..8 {
        written = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) };
        if written == 0 {
            return drives;
        }
        if (written as usize) < buf.len() {
            break;
        }
        cap = (written as usize).saturating_add(4);
        buf.resize(cap, 0);
    }

    let valid_len = (written as usize).min(buf.len());
    let slice = &buf[..valid_len];
    for part in slice.split(|&c| c == 0) {
        if part.is_empty() {
            continue;
        }
        let drive_str = String::from_utf16_lossy(part);
        let wide: Vec<u16> = part.iter().copied().chain(std::iter::once(0)).collect();
        let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };

        let path = Path::new(&drive_str);
        let is_dcim = has_camera_tree(path);
        let upper = drive_str.to_ascii_uppercase();
        let is_system_drive = upper.starts_with("C:");

        if dtype != DRIVE_REMOVABLE_CONST && !(dtype == DRIVE_FIXED_CONST && is_dcim && !is_system_drive)
        {
            continue;
        }

        let mut label_buf = [0u16; 260];
        let label_ok = unsafe {
            GetVolumeInformationW(
                PCWSTR(wide.as_ptr()),
                Some(&mut label_buf),
                None,
                None,
                None,
                None,
            )
            .is_ok()
        };
        let label_str = if label_ok {
            let end = label_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(label_buf.len());
            String::from_utf16_lossy(&label_buf[..end]).trim().to_string()
        } else {
            String::new()
        };

        let mut total_bytes: u64 = 0;
        let mut free_bytes: u64 = 0;
        unsafe {
            let _ = GetDiskFreeSpaceExW(
                PCWSTR(wide.as_ptr()),
                None,
                Some(&mut total_bytes),
                Some(&mut free_bytes),
            );
        }

        if total_bytes == 0 && !path.exists() {
            continue;
        }

        let drive_letter = drive_str.trim_end_matches('\\');
        let display_label = if label_str.is_empty() {
            format!("存储卡 ({})", drive_letter)
        } else {
            format!("{} ({})", label_str, drive_letter)
        };

        drives.push(CardDriveInfo {
            path: drive_str,
            label: display_label,
            drive_type: if dtype == DRIVE_REMOVABLE_CONST {
                "removable".to_string()
            } else {
                "external_dcim".to_string()
            },
            total_bytes,
            free_bytes,
            has_dcim: is_dcim,
        });
    }

    drives.sort_by(|a, b| b.has_dcim.cmp(&a.has_dcim).then(a.path.cmp(&b.path)));
    drives
}

#[cfg(target_os = "macos")]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    let mut drives = Vec::new();
    let Ok(entries) = fs::read_dir("/Volumes") else {
        return drives;
    };
    let root_canon = fs::canonicalize("/").ok();

    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(rc) = &root_canon {
            if fs::canonicalize(&path).ok().as_ref() == Some(rc) {
                continue;
            }
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(
                name.as_str(),
                "Macintosh HD" | "Preboot" | "Recovery" | "VM" | "Update" | "com.apple.TimeMachine.localsnapshots"
            )
        {
            continue;
        }
        if !path.is_dir() {
            continue;
        }

        let (total_bytes, free_bytes) = mac_volume_space(&path).unwrap_or((0, 0));
        let is_dcim = has_camera_tree(&path);
        drives.push(CardDriveInfo {
            path: path.to_string_lossy().to_string(),
            label: name,
            drive_type: if is_dcim {
                "external_dcim".to_string()
            } else {
                "removable".to_string()
            },
            total_bytes,
            free_bytes,
            has_dcim: is_dcim,
        });
    }
    drives.sort_by(|a, b| b.has_dcim.cmp(&a.has_dcim).then(a.path.cmp(&b.path)));
    drives
}

#[cfg(target_os = "macos")]
fn mac_volume_space(path: &Path) -> Option<(u64, u64)> {
    let out = std::process::Command::new("df")
        .arg("-k")
        .arg(path)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?;
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() >= 4 {
        let total_kb: u64 = cols[1].parse().ok()?;
        let avail_kb: u64 = cols[3].parse().ok()?;
        return Some((total_kb.saturating_mul(1024), avail_kb.saturating_mul(1024)));
    }
    None
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn list_removable_drives_sync() -> Vec<CardDriveInfo> {
    Vec::new()
}

fn card_media(root: &Path) -> impl Iterator<Item = Result<(PathBuf, MediaSlot, u64), String>> + '_ {
    WalkDir::new(root).min_depth(1).into_iter()
        .filter_entry(|e| !is_ignored_card_entry(Path::new(e.file_name())))
        .filter_map(|entry| {
            let entry = match entry {
                Ok(e) => e,
                Err(e) => return Some(Err(format!("存储卡扫描不完整: {e}"))),
            };
            if entry.file_type().is_dir() { return None; }
            let path = entry.into_path();
            let slot = classify_ingest_file(&path)?;
            match fs::metadata(&path) {
                Ok(meta) if meta.is_file() => Some(Ok((path, slot, meta.len()))),
                Ok(_) => None,
                Err(e) => Some(Err(format!("无法读取存储卡文件 {}: {e}", path.display()))),
            }
        })
}

pub fn scan_ingest_source_sync(source_dir: &str) -> Result<IngestScanSummary, String> {
    let root = Path::new(source_dir);
    if !root.exists() || !root.is_dir() {
        return Err("请选择有效的存储卡或源文件夹".to_string());
    }

    let mut summary = IngestScanSummary::default();
    for entry in card_media(root) {
        let (_, slot, bytes) = entry?;
        summary.total_files += 1;
        summary.total_bytes = summary.total_bytes.saturating_add(bytes);
        match slot {
            MediaSlot::Image => summary.images += 1,
            MediaSlot::Raw => summary.raws += 1,
            MediaSlot::Video => summary.videos += 1,
        }
    }
    Ok(summary)
}

pub fn civil_ymd_from_unix_ms(unix_ms: i64, tz_offset_minutes: i32) -> (i32, u32, u32) {
    let adjusted_secs = (unix_ms / 1000) + (tz_offset_minutes as i64) * 60;
    let z = adjusted_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

fn extract_exif_ymd(path: &Path, slot: &MediaSlot) -> Option<(i32, u32, u32)> {
    if matches!(slot, MediaSlot::Video) {
        return None;
    }
    let p_str = path.to_str()?;
    let exif = media::read_exif_header_fast(p_str);
    let dt = exif.date_taken?;
    // EXIF display format: "YYYY-MM-DD HH:MM:SS" or "YYYY:MM:DD HH:MM:SS"
    media::capture_date(dt.split_whitespace().next()?)
        .filter(|(year, _, _)| (1970..=2100).contains(year))
}

fn extract_mtime_ymd(path: &Path, tz_offset_minutes: i32) -> (i32, u32, u32) {
    let ms = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        });
    civil_ymd_from_unix_ms(ms, tz_offset_minutes)
}

fn resolve_pair_ymd<'a, I>(members: I, tz_offset_minutes: i32) -> (i32, u32, u32)
where
    I: IntoIterator<Item = (&'a Path, &'a MediaSlot)>,
{
    let mut raw_member: Option<&Path> = None;
    let mut first_member: Option<&Path> = None;
    let mut image_fallback_exif: Option<(i32, u32, u32)> = None;

    for (path, slot) in members {
        if first_member.is_none() {
            first_member = Some(path);
        }
        if matches!(slot, MediaSlot::Raw) && raw_member.is_none() {
            raw_member = Some(path);
        }
        if let Some(ymd) = extract_exif_ymd(path, slot) {
            if matches!(slot, MediaSlot::Raw) {
                return ymd;
            }
            if image_fallback_exif.is_none() {
                image_fallback_exif = Some(ymd);
            }
        }
    }

    if let Some(ymd) = image_fallback_exif {
        return ymd;
    }

    let rep_path = raw_member
        .or(first_member)
        .unwrap_or_else(|| Path::new("."));
    extract_mtime_ymd(rep_path, tz_offset_minutes)
}

fn fnv1a_update(hash: &mut u64, data: &[u8]) {
    for &b in data {
        *hash ^= b as u64;
        *hash = hash.wrapping_mul(0x100000001b3);
    }
}

fn verify_file_hash(path: &Path, expected_len: u64, expected_hash: u64) -> Result<(), String> {
    let f = File::open(path).map_err(|e| format!("校验打开目标文件失败: {}", e))?;
    let actual_len = f.metadata().map(|m| m.len()).unwrap_or(0);
    if actual_len != expected_len {
        return Err(format!(
            "文件大小校验不一致 (期望 {} 字节，实际 {} 字节)",
            expected_len, actual_len
        ));
    }
    let mut reader = BufReader::with_capacity(256 * 1024, f);
    let mut buf = vec![0u8; 256 * 1024];
    let mut hash = 0xcbf29ce484222325u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("校验读取失败: {}", e))?;
        if n == 0 {
            break;
        }
        fnv1a_update(&mut hash, &buf[..n]);
    }
    if hash != expected_hash {
        return Err("文件回读校验和不一致，可能存在写入损坏".to_string());
    }
    Ok(())
}

pub(crate) fn same_contents(src: &Path, dest: &Path, len: u64, cancel: &AtomicBool) -> std::io::Result<bool> {
    let dest_meta = fs::symlink_metadata(dest)?;
    if crate::is_reparse_or_symlink(&dest_meta) || !dest_meta.is_file() {
        return Ok(false);
    }
    let mut left = File::open(src)?;
    let mut right = File::open(dest)?;
    if left.metadata()?.len() != len || right.metadata()?.len() != len {
        return Ok(false);
    }
    let mut a = vec![0; 256 * 1024];
    let mut b = vec![0; a.len()];
    let mut remaining = len;
    while remaining != 0 {
        if cancel.load(Ordering::SeqCst) { return Ok(false); }
        let n = remaining.min(a.len() as u64) as usize;
        left.read_exact(&mut a[..n])?;
        right.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] { return Ok(false); }
        remaining -= n as u64;
    }
    Ok(left.read(&mut a)? == 0 && right.read(&mut b)? == 0)
}

// Incremental reuse is valid only for the specific files compared during
// planning. A later replacement of the same length is not a verified copy.
#[derive(Debug)]
struct VerifiedCopy {
    source: String,
    destination: String,
}

type Reusable = HashMap<PathBuf, VerifiedCopy>;

fn version_of(path: &Path) -> Result<String, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("无法检查拷卡文件: {e}"))?;
    if crate::is_reparse_or_symlink(&meta) || !meta.is_file() {
        return Err(format!("拷卡文件不是普通文件。{}", path.display()));
    }
    crate::cache_key_for_file(path.to_str().ok_or("无法识别拷卡文件路径")?)
}

fn copy_to_exact_dest(
    src: &Path,
    final_dest: &Path,
    matched: Option<&VerifiedCopy>,
    verify: bool,
    cancel: &AtomicBool,
) -> Result<(CopyOutcome, PathBuf), String> {
    let dest_dir = final_dest
        .parent()
        .ok_or_else(|| "无效目标目录".to_string())?;
    let file_name = final_dest
        .file_name()
        .ok_or_else(|| "无效目标文件名".to_string())?;
    if cancel.load(Ordering::SeqCst) {
        return Err("__CANCELLED__".into());
    }
    let before = version_of(src)?;
    if matched.is_some_and(|m| m.source != before) {
        return Err("拷卡源文件在核对后发生变化，请重新扫描".into());
    }
    let src_meta = fs::metadata(src).map_err(|e| format!("读取源文件信息失败: {}", e))?;
    let src_len = src_meta.len();
    let src_mtime = src_meta.modified().ok();

    match fs::symlink_metadata(final_dest) {
        Ok(dest_meta) => {
            if crate::is_reparse_or_symlink(&dest_meta) || !dest_meta.is_file() {
                return Err(format!(
                    "目标路径是链接或非普通文件，拒绝跳过或覆盖: {}",
                    final_dest.display()
                ));
            }
            if let Some(m) = matched {
                if dest_meta.len() == src_len && m.destination == version_of(final_dest)? {
                    // A large file may have changed outside the sampled blocks.
                    // Verify its bytes again immediately before skipping it.
                    let equal = src_len <= crate::media_version::FULL_READ_LIMIT ||
                        same_contents(src, final_dest, src_len, cancel)
                            .map_err(|e| format!("增量复查失败: {e}"))?;
                    if cancel.load(Ordering::SeqCst) { return Err("__CANCELLED__".into()); }
                    if equal && version_of(src)? == m.source && version_of(final_dest)? == m.destination {
                        return Ok((CopyOutcome::Skipped, final_dest.to_path_buf()));
                    }
                }
                return Err(format!("已核对的目标文件发生变化，未覆盖。{}", final_dest.display()));
            }
            return Err(format!("目标文件已存在且无法覆盖: {}", final_dest.display()));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!("无法检查目标文件 ({}): {}", final_dest.display(), e));
        }
    }

    fs::create_dir_all(dest_dir).map_err(|e| format!("创建目标目录失败: {}", e))?;

    let seq = INGEST_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        ".ingest_tmp_{}_{}_{}",
        std::process::id(),
        seq,
        file_name.to_string_lossy()
    );
    let tmp_path = dest_dir.join(tmp_name);
    let dst_file = File::create_new(&tmp_path).map_err(|e| format!("创建临时目标文件失败: {e}"))?;

    let copy_res = (|| -> Result<u64, String> {
        let src_file = File::open(src).map_err(|e| format!("打开源文件失败: {}", e))?;
        let mut reader = BufReader::with_capacity(256 * 1024, src_file);
        let mut writer = BufWriter::with_capacity(256 * 1024, dst_file);
        let mut buf = vec![0u8; 256 * 1024];
        let mut hash = 0xcbf29ce484222325u64;

        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err("__CANCELLED__".to_string());
            }
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("读取源文件失败: {}", e))?;
            if n == 0 {
                break;
            }
            if verify {
                fnv1a_update(&mut hash, &buf[..n]);
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("写入目标磁盘失败: {}", e))?;
        }
        writer
            .flush()
            .map_err(|e| format!("刷新写入缓冲区失败: {}", e))?;
        let inner_file = writer
            .into_inner()
            .map_err(|e| format!("完成文件写入失败: {}", e))?;
        let written = inner_file.metadata().map_err(|e| format!("无法检查目标文件: {e}"))?.len();
        if written != src_len {
            return Err(format!("拷贝长度不符，期望 {src_len} 字节，实际 {written} 字节"));
        }
        inner_file.sync_all().map_err(|e| format!("同步目标文件失败: {e}"))?;
        if let Some(mt) = src_mtime {
            let _ = inner_file.set_modified(mt);
        }
        Ok(hash)
    })();

    let src_hash = match copy_res {
        Ok(h) => h,
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    };

    if verify {
        if let Err(e) = verify_file_hash(&tmp_path, src_len, src_hash) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    }

    if cancel.load(Ordering::SeqCst) || version_of(src).as_ref().ok() != Some(&before) {
        let _ = fs::remove_file(&tmp_path);
        return Err(if cancel.load(Ordering::SeqCst) {
            "__CANCELLED__".into()
        } else {
            "拷卡时源文件发生变化，未提交副本".into()
        });
    }
    if let Err(e) = crate::rename_new(&tmp_path, final_dest) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("提交目标文件失败: {}", e));
    }

    Ok((CopyOutcome::Copied(src_len), final_dest.to_path_buf()))
}

fn non_empty_trimmed(s: &str) -> Option<&str> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn write_ingested_xmp(
    xmp_src: Option<&Path>,
    dest_xmp_path: &Path,
    dest_root: &Path,
    forbidden_roots: &[(&str, &str)],
    label: &str,
    stamp: Option<&IngestRequest>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("__CANCELLED__".to_string());
    }
    let dest_dir = dest_xmp_path
        .parent()
        .ok_or_else(|| "无效 XMP 目标目录".to_string())?;
    crate::validate_output_dir_within_root(dest_root, dest_dir, forbidden_roots, label)?;
    match fs::symlink_metadata(dest_xmp_path) {
        Ok(meta) => {
            if crate::is_reparse_or_symlink(&meta) || !meta.is_file() {
                return Err(format!(
                    "目标 XMP 是链接或非普通文件，已拒绝写入: {}",
                    dest_xmp_path.display()
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!("无法检查目标 XMP ({}): {}", dest_xmp_path.display(), e));
        }
    }
    if let Some(req) = stamp {
        xmp::stamp_xmp_from_template(
            xmp_src,
            dest_xmp_path,
            non_empty_trimmed(&req.creator),
            non_empty_trimmed(&req.rights),
            non_empty_trimmed(&req.headline),
        )
    } else if let Some(xsrc) = xmp_src {
        if matches!(fs::symlink_metadata(dest_xmp_path), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            copy_to_exact_dest(xsrc, dest_xmp_path, None, false, cancel).map(|_| ())
        } else {
            Ok(())
        }
    } else {
        Ok(())
    }
}

fn sanitize_today_ymd(raw: &str, tz_offset_minutes: i32) -> String {
    if let Some((y, m, d)) = media::capture_date(raw.trim()) {
        return format!("{y:04}-{m:02}-{d:02}");
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_ymd_from_unix_ms(now_ms, tz_offset_minutes);
    format!("{:04}-{:02}-{:02}", y, m, d)
}

#[allow(clippy::too_many_arguments)]
fn resolve_ingest_dest_dir(
    target_root: &Path,
    source_root: &Path,
    src_file: &Path,
    slot: &MediaSlot,
    req: &IngestRequest,
    year_str: &str,
    session_folder: &str,
    pair_ymd: Option<(i32, u32, u32)>,
) -> PathBuf {
    match req.layout.as_str() {
        "year_date" => target_root.join(year_str).join(session_folder),
        "by_exif_date" => {
            let (y, m, d) = pair_ymd.unwrap_or_else(|| {
                extract_exif_ymd(src_file, slot)
                    .unwrap_or_else(|| extract_mtime_ymd(src_file, req.tz_offset_minutes))
            });
            let date_folder = format!("{:04}-{:02}-{:02}", y, m, d);
            let clean_proj = req.project_name.trim();
            if clean_proj.is_empty() {
                target_root.join(date_folder)
            } else {
                target_root.join(format!("{}_{}", date_folder, sanitize_folder_name(clean_proj)))
            }
        }
        "by_type" => {
            let sub = match slot {
                MediaSlot::Image => "JPG",
                MediaSlot::Raw => "RAW",
                MediaSlot::Video => "Video",
            };
            target_root.join(session_folder).join(sub)
        }
        "preserve_rel" => {
            let base = target_root.join(session_folder);
            if let Ok(rel_parent) = src_file
                .parent()
                .unwrap_or(source_root)
                .strip_prefix(source_root)
            {
                if !rel_parent.as_os_str().is_empty()
                    && rel_parent
                        .components()
                        .all(|c| matches!(c, Component::Normal(_)))
                {
                    return base.join(rel_parent);
                }
            }
            base
        }
        _ => target_root.join(session_folder),
    }
}

struct QueuedMember {
    src_path: PathBuf,
    slot: MediaSlot,
    file_sz: u64,
    ext: String,
}

struct PlannedMember {
    src_path: PathBuf,
    slot: MediaSlot,
    file_sz: u64,
    ext: String,
    dest_dir: PathBuf,
    backup_dest_dir: Option<PathBuf>,
}

impl PlannedMember {
    fn output_dir(&self, backup: bool) -> &Path {
        if backup {
            self.backup_dest_dir.as_deref().unwrap_or(&self.dest_dir)
        } else {
            &self.dest_dir
        }
    }
}

// Reuse a destination only for an exact content match. A bare sidecar or a
// different extension from an unrelated shot must not claim the new files.
fn reserve_stem_with_probe(
    members: &[PlannedMember],
    stem: &str,
    incremental: bool,
    names: &mut OutputNames,
    backup: bool,
    cancel: &AtomicBool,
    probe: &mut impl FnMut(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<Option<Reusable>, String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("__CANCELLED__".to_string());
    }
    let mut matched = Reusable::new();
    for member in members {
        if cancel.load(Ordering::SeqCst) {
            return Err("__CANCELLED__".to_string());
        }
        let dir = member.output_dir(backup);
        let index = names.at(dir);
        if index.reserved(stem) || (!incremental && index.occupied(stem)) {
            return Ok(None);
        }
        let dest = dir.join(format!("{stem}.{}", member.ext));
        match probe(&dest) {
            Ok(meta) => {
                if crate::is_reparse_or_symlink(&meta) || !meta.is_file() {
                    return Err(format!(
                        "目标路径是链接或非普通文件，拒绝覆盖或复用: {}",
                        dest.display()
                    ));
                }
                if !incremental || meta.len() != member.file_sz {
                    return Ok(None);
                }
                let versions = VerifiedCopy {
                    source: version_of(&member.src_path)?,
                    destination: version_of(&dest)?,
                };
                if !same_contents(&member.src_path, &dest, member.file_sz, cancel)
                    .map_err(|e| format!("增量核对失败: {e}"))? {
                    return Ok(None);
                }
                matched.insert(dest, versions);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(format!("无法检查目标路径 ({}): {e}", dest.display()));
            }
        }
    }
    for member in members {
        let dir = member.output_dir(backup);
        if names.at(dir).occupied(stem) && !matched.keys().any(|p| p.parent() == Some(dir)) {
            return Ok(None);
        }
    }
    for member in members {
        names.at(member.output_dir(backup)).reserve(stem);
    }
    Ok(Some(matched))
}

fn allocate_paired_stem_with_probe(
    members: &[PlannedMember],
    base: &str,
    incremental: bool,
    names: &mut OutputNames,
    backup: bool,
    cancel: &AtomicBool,
    probe: &mut impl FnMut(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<(String, Reusable), String> {
    let mut stem = base.to_owned();
    let mut suffix = 0usize;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("__CANCELLED__".to_string());
        }
        if let Some(matched) =
            reserve_stem_with_probe(members, &stem, incremental, names, backup, cancel, probe)?
        {
            return Ok((stem, matched));
        }
        suffix = suffix.checked_add(1).ok_or("拷卡文件名后缀已达到上限")?;
        stem = format!("{base}_{suffix}");
    }
}

fn allocate_paired_stem(
    members: &[PlannedMember],
    base: &str,
    incremental: bool,
    names: &mut OutputNames,
    backup: bool,
    cancel: &AtomicBool,
) -> Result<(String, Reusable), String> {
    allocate_paired_stem_with_probe(
        members,
        base,
        incremental,
        names,
        backup,
        cancel,
        &mut |p| fs::symlink_metadata(p),
    )
}

fn allocate_numbered_stem_with_probe(
    members: &[PlannedMember],
    prefix: &str,
    incremental: bool,
    names: &mut OutputNames,
    next: &mut usize,
    cancel: &AtomicBool,
    probe: &mut impl FnMut(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<(String, Reusable), String> {
    if cancel.load(Ordering::SeqCst) {
        return Err("__CANCELLED__".to_string());
    }
    let mut candidates = Vec::new();
    for member in members {
        let dir = names.at(&member.dest_dir);
        *next = (*next).max(dir.last_sequence(prefix));
        if incremental {
            candidates.extend(dir.numbered_candidates(&member.ext, member.file_sz, prefix).cloned());
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    for stem in candidates {
        if cancel.load(Ordering::SeqCst) {
            return Err("__CANCELLED__".to_string());
        }
        if let Some(matched) =
            reserve_stem_with_probe(members, &stem, true, names, false, cancel, probe)?
        {
            return Ok((stem, matched));
        }
    }
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err("__CANCELLED__".to_string());
        }
        *next = next.checked_add(1).ok_or("拷卡序号已达到上限")?;
        let stem = format!("{prefix}{next:04}");
        if let Some(matched) =
            reserve_stem_with_probe(members, &stem, false, names, false, cancel, probe)?
        {
            return Ok((stem, matched));
        }
    }
}

fn allocate_numbered_stem(
    members: &[PlannedMember],
    prefix: &str,
    incremental: bool,
    names: &mut OutputNames,
    next: &mut usize,
    cancel: &AtomicBool,
) -> Result<(String, Reusable), String> {
    allocate_numbered_stem_with_probe(
        members,
        prefix,
        incremental,
        names,
        next,
        cancel,
        &mut |p| fs::symlink_metadata(p),
    )
}

// Resolve existing ancestors (including junctions) before creating any output.
// Check again after creation so filesystem aliases can't turn a backup into the main copy.
fn validate_ingest_roots(
    source: &Path,
    target: &Path,
    backup: Option<&Path>,
) -> Result<(String, String, Option<String>), String> {
    let overlaps = |a: &str, b: &str| {
        crate::is_path_equal_or_inside(a, b) || crate::is_path_equal_or_inside(b, a)
    };
    let source = crate::resolve_dir_with_reparse_check(source, "源目录")?;
    let target = crate::resolve_dir_with_reparse_check(target, "目标目录")?;
    if overlaps(&source, &target) {
        return Err("源目录与目标目录不能相同或互相包含".into());
    }
    let backup_resolved = if let Some(backup) = backup {
        let backup = crate::resolve_dir_with_reparse_check(backup, "热备目录")?;
        if overlaps(&target, &backup) {
            return Err("热备目录与目标目录不能相同或互相包含，请选择独立目录".into());
        }
        if overlaps(&source, &backup) {
            return Err("热备目录与源目录不能相同或互相包含".into());
        }
        Some(backup)
    } else {
        None
    };
    Ok((source, target, backup_resolved))
}

#[allow(dead_code)]
pub fn run_ingest_sync(app: Option<&AppHandle>, req: IngestRequest) -> Result<IngestResult, String> {
    run_ingest_sync_with_cancel(app, req, Arc::new(AtomicBool::new(false)))
}

pub fn run_ingest_sync_with_cancel(
    app: Option<&AppHandle>,
    req: IngestRequest,
    cancel: Arc<AtomicBool>,
) -> Result<IngestResult, String> {
    if cancel.load(Ordering::SeqCst) {
        return Ok(IngestResult {
            cancelled: true,
            ..IngestResult::default()
        });
    }

    let source_root = Path::new(&req.source_dir);
    if !source_root.exists() || !source_root.is_dir() {
        return Err(format!("源目录无效: {}", req.source_dir));
    }
    let target_root = Path::new(&req.target_dir);
    let backup_root_opt = req.enable_backup.then(|| Path::new(&req.backup_dir));
    validate_ingest_roots(source_root, target_root, backup_root_opt)?;
    if cancel.load(Ordering::SeqCst) {
        return Ok(IngestResult {
            cancelled: true,
            ..IngestResult::default()
        });
    }
    fs::create_dir_all(target_root).map_err(|e| format!("无法创建目标目录: {}", e))?;
    if let Some(backup) = backup_root_opt {
        fs::create_dir_all(backup).map_err(|e| format!("无法创建热备目录: {}", e))?;
    }
    let (resolved_source, resolved_target, resolved_backup) =
        validate_ingest_roots(source_root, target_root, backup_root_opt)?;

    let today_ymd = sanitize_today_ymd(&req.today_ymd, req.tz_offset_minutes);
    let year_str = today_ymd[..4].to_string();
    let clean_proj = req.project_name.trim();
    let session_folder = if clean_proj.is_empty() {
        today_ymd.clone()
    } else {
        format!("{}_{}", today_ymd, sanitize_folder_name(clean_proj))
    };

    let mut queue: Vec<(PathBuf, MediaSlot, u64)> = Vec::new();
    let mut total_bytes = 0u64;
    for entry in card_media(source_root) {
        let (path, slot, sz) = entry?;
        total_bytes = total_bytes.saturating_add(sz);
        queue.push((path, slot, sz));
    }

    queue.sort_by(|a, b| a.0.cmp(&b.0));

    let rename_mode = req.rename_template.trim();
    let has_xmp_stamp = !req.creator.trim().is_empty()
        || !req.rights.trim().is_empty()
        || !req.headline.trim().is_empty();

    // Group queue into shot pairs so JPG + RAW + XMP always receive synchronized stems and date folders
    let mut group_order: Vec<String> = Vec::new();
    let mut raw_groups: HashMap<String, Vec<QueuedMember>> = HashMap::new();

    for (src_path, slot, file_sz) in queue {
        let parent_key = src_path
            .parent()
            .map(|p| norm_slash_key(&p.to_string_lossy()))
            .unwrap_or_default();
        let orig_stem = src_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("IMG");
        let orig_ext = src_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_string();
        let pair_key = if matches!(slot, MediaSlot::Video) {
            format!(
                "vid|{}|{}|{}",
                parent_key,
                orig_stem.to_lowercase(),
                orig_ext.to_lowercase()
            )
        } else {
            format!("img|{}|{}", parent_key, orig_stem.to_lowercase())
        };
        raw_groups
            .entry(pair_key.clone())
            .or_insert_with(|| {
                group_order.push(pair_key);
                Vec::new()
            })
            .push(QueuedMember {
                src_path,
                slot,
                file_sz,
                ext: orig_ext,
            });
    }

    // Match the scanner: at most one primary image and one RAW per shot.
    // Other formats have their own review and optional filename-qualified XMP.
    for key in std::mem::take(&mut group_order) {
        let mut members = raw_groups.remove(&key).unwrap_or_default();
        members.sort_by_key(|member| {
            let priority = match member.slot {
                MediaSlot::Image => IMAGE_EXTS,
                MediaSlot::Raw => RAW_EXTS,
                MediaSlot::Video => VIDEO_EXTS,
            };
            priority.iter().position(|ext| ext.eq_ignore_ascii_case(&member.ext))
        });
        let mut primary = Vec::new();
        let mut extras = Vec::new();
        for member in members {
            if primary.iter().any(|m: &QueuedMember| m.slot == member.slot) {
                extras.push(member);
            } else {
                primary.push(member);
            }
        }
        raw_groups.insert(key.clone(), primary);
        group_order.push(key.clone());
        for extra in extras {
            let alt_key = format!("{key}|alt:{}", extra.ext);
            raw_groups.insert(alt_key.clone(), vec![extra]);
            group_order.push(alt_key);
        }
    }

    let mut groups: HashMap<String, Vec<PlannedMember>> = HashMap::with_capacity(raw_groups.len());
    for key in &group_order {
        let Some(raw_members) = raw_groups.remove(key) else {
            continue;
        };
        let pair_ymd = if req.layout == "by_exif_date" {
            Some(resolve_pair_ymd(
                raw_members.iter().map(|m| (m.src_path.as_path(), &m.slot)),
                req.tz_offset_minutes,
            ))
        } else {
            None
        };
        let planned: Vec<PlannedMember> = raw_members
            .into_iter()
            .map(|m| {
                let dest_dir = resolve_ingest_dest_dir(
                    target_root,
                    source_root,
                    &m.src_path,
                    &m.slot,
                    &req,
                    &year_str,
                    &session_folder,
                    pair_ymd,
                );
                let backup_dest_dir = backup_root_opt.map(|bp| {
                    resolve_ingest_dest_dir(
                        bp,
                        source_root,
                        &m.src_path,
                        &m.slot,
                        &req,
                        &year_str,
                        &session_folder,
                        pair_ymd,
                    )
                });
                PlannedMember {
                    src_path: m.src_path,
                    slot: m.slot,
                    file_sz: m.file_sz,
                    ext: m.ext,
                    dest_dir,
                    backup_dest_dir,
                }
            })
            .collect();
        groups.insert(key.clone(), planned);
    }

    // Validate every derived output directory against its root and forbidden roots BEFORE
    // filename allocation, incremental content comparison, copying, or XMP stamping.
    let mut primary_forbidden: Vec<(&str, &str)> = vec![("源目录", resolved_source.as_str())];
    if let Some(ref b) = resolved_backup {
        primary_forbidden.push(("热备目录", b.as_str()));
    }
    let backup_forbidden: Vec<(&str, &str)> = vec![
        ("源目录", resolved_source.as_str()),
        ("主盘目录", resolved_target.as_str()),
    ];
    let mut checked_primary_dirs = HashSet::new();
    let mut checked_backup_dirs = HashSet::new();
    for members in groups.values() {
        for mm in members {
            if checked_primary_dirs.insert(mm.dest_dir.clone()) {
                crate::validate_output_dir_within_root(
                    target_root,
                    &mm.dest_dir,
                    &primary_forbidden,
                    "主盘输出目录",
                )?;
            }
            if let (Some(backup_root), Some(ref b_dir)) = (backup_root_opt, &mm.backup_dest_dir) {
                if checked_backup_dirs.insert(b_dir.clone()) {
                    crate::validate_output_dir_within_root(
                        backup_root,
                        b_dir,
                        &backup_forbidden,
                        "热备输出目录",
                    )?;
                }
            }
        }
    }

    let total_files: usize = groups.values().map(|v| v.len()).sum();
    // Opening the session must include every copied subdirectory, regardless of file order.
    let review_root = match req.layout.as_str() {
        "by_exif_date" => target_root.to_path_buf(),
        "year_date" => target_root.join(&year_str).join(&session_folder),
        _ => target_root.join(&session_folder),
    };
    let mut res = IngestResult::default();
    let mut dest_dir_set: HashSet<String> = HashSet::new();
    let mut primary_names = OutputNames::default();
    let mut backup_names = OutputNames::default();
    let mut seq_by_prefix: HashMap<String, usize> = HashMap::new();
    let mut processed_bytes = 0u64;
    let mut file_idx = 0usize;

    for pair_key in group_order {
        if cancel.load(Ordering::SeqCst) {
            res.cancelled = true;
            break;
        }
        let Some(members) = groups.get(&pair_key) else {
            continue;
        };
        if members.is_empty() {
            continue;
        }

        let path_for = |slot| members.iter().find(|m| m.slot == slot).and_then(|m| m.src_path.to_str());
        let xmp_src = xmp::item_sidecar(
            &pair_key, path_for(MediaSlot::Image), path_for(MediaSlot::Raw), path_for(MediaSlot::Video),
        ).filter(|p| p.is_file());
        // Allocate synchronized primary stem for the entire pair
        let rep = members
            .iter()
            .find(|m| matches!(m.slot, MediaSlot::Raw))
            .unwrap_or(&members[0]);
        let orig_stem = rep
            .src_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("IMG");

        let pair_ymd_for_rename = if matches!(rename_mode, "date_project_seq" | "date_orig") {
            Some(resolve_pair_ymd(
                members.iter().map(|mm| (mm.src_path.as_path(), &mm.slot)),
                req.tz_offset_minutes,
            ))
        } else {
            None
        };

        let primary_alloc = if rename_mode == "date_project_seq" {
            let (y, m, d) = pair_ymd_for_rename.unwrap();
            let ymd = format!("{:04}{:02}{:02}", y, m, d);
            let proj = if req.project_name.trim().is_empty() {
                "Shoot".to_string()
            } else {
                sanitize_folder_name(req.project_name.trim())
            };
            let prefix_with_sep = format!("{}_{}_", ymd, proj);
            let seq = seq_by_prefix.entry(prefix_with_sep.clone()).or_default();
            allocate_numbered_stem(
                members,
                &prefix_with_sep,
                req.incremental_skip,
                &mut primary_names,
                seq,
                &cancel,
            )
        } else {
            let base_stem = if rename_mode == "date_orig" {
                let (y, m, d) = pair_ymd_for_rename.unwrap();
                format!("{y:04}{m:02}{d:02}_{orig_stem}")
            } else {
                orig_stem.to_string()
            };
            allocate_paired_stem(
                members,
                &base_stem,
                req.incremental_skip,
                &mut primary_names,
                false,
                &cancel,
            )
        };
        let (primary_stem, primary_matches) = match primary_alloc {
            Ok(pair) => pair,
            Err(e) if e == "__CANCELLED__" => {
                res.cancelled = true;
                break;
            }
            Err(e) => return Err(e),
        };

        let (backup_stem_opt, backup_matches) = if backup_root_opt.is_some() {
            match allocate_paired_stem(
                members,
                &primary_stem,
                req.incremental_skip,
                &mut backup_names,
                true,
                &cancel,
            ) {
                Ok((stem, matched)) => (Some(stem), matched),
                Err(e) if e == "__CANCELLED__" => {
                    res.cancelled = true;
                    break;
                }
                Err(e) => return Err(e),
            }
        } else {
            (None, Reusable::new())
        };

        let mut primary_xmp_dirs = HashSet::new();
        let mut backup_xmp_dirs = HashSet::new();

        for mm in members {
            if cancel.load(Ordering::SeqCst) {
                res.cancelled = true;
                break;
            }
            file_idx += 1;
            let file_name = mm
                .src_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();

            if let Some(a) = app {
                let _ = a.emit(
                    "ingest-progress",
                    IngestProgress {
                        current: file_idx,
                        total: total_files,
                        copied_bytes: processed_bytes,
                        total_bytes,
                        file_name: file_name.clone(),
                        phase: "copying".to_string(),
                    },
                );
            }

            let target_fname = if mm.ext.is_empty() {
                primary_stem.clone()
            } else {
                format!("{}.{}", primary_stem, mm.ext)
            };
            let primary_final_path = mm.dest_dir.join(target_fname);

            let primary_result = crate::validate_output_dir_within_root(
                target_root,
                &mm.dest_dir,
                &primary_forbidden,
                "主盘输出目录",
            )
            .and_then(|_| {
                copy_to_exact_dest(
                    &mm.src_path,
                    &primary_final_path,
                    primary_matches.get(&primary_final_path),
                    req.verify_after_copy,
                    &cancel,
                )
            });
            if primary_result.is_ok() {
                primary_xmp_dirs.insert(mm.dest_dir.as_path());
                let dest_dir_str = mm.dest_dir.to_string_lossy().to_string();
                if dest_dir_set.insert(dest_dir_str.clone()) {
                    res.dest_dirs.push(dest_dir_str);
                }
            }
            match primary_result {
                Ok((CopyOutcome::Copied(bytes), _)) => {
                    res.copied_files += 1;
                    res.copied_bytes = res.copied_bytes.saturating_add(bytes);
                    if req.verify_after_copy {
                        res.verified_files += 1;
                    }
                }
                Ok((CopyOutcome::Skipped, _)) => {
                    res.skipped_files += 1;
                }
                Err(e) if e == "__CANCELLED__" => {
                    res.cancelled = true;
                    break;
                }
                Err(e) => {
                    res.errors.push(format!("{}: {}", file_name, e));
                }
            }

            if let (Some(backup_dir), Some(b_stem), Some(backup_root)) =
                (&mm.backup_dest_dir, &backup_stem_opt, backup_root_opt)
            {
                if cancel.load(Ordering::SeqCst) {
                    res.cancelled = true;
                    break;
                }
                let b_fname = if mm.ext.is_empty() {
                    b_stem.clone()
                } else {
                    format!("{}.{}", b_stem, mm.ext)
                };
                let backup_final_path = backup_dir.join(b_fname);
                let backup_res = crate::validate_output_dir_within_root(
                    backup_root,
                    backup_dir,
                    &backup_forbidden,
                    "热备输出目录",
                )
                .and_then(|_| {
                    copy_to_exact_dest(
                        &mm.src_path,
                        &backup_final_path,
                        backup_matches.get(&backup_final_path),
                        req.verify_after_copy,
                        &cancel,
                    )
                });
                match backup_res {
                    Ok((CopyOutcome::Copied(_), _)) => {
                        backup_xmp_dirs.insert(backup_dir.as_path());
                        res.backup_copied_files += 1;
                    }
                    Ok((CopyOutcome::Skipped, _)) => {
                        backup_xmp_dirs.insert(backup_dir.as_path());
                    }
                    Err(e) if e == "__CANCELLED__" => {
                        res.cancelled = true;
                        break;
                    }
                    Err(e) => {
                        res.errors.push(format!("热备 {}: {}", file_name, e));
                    }
                }
            }

            processed_bytes = processed_bytes.saturating_add(mm.file_sz);
            if let Some(a) = app {
                let _ = a.emit(
                    "ingest-progress",
                    IngestProgress {
                        current: file_idx,
                        total: total_files,
                        copied_bytes: processed_bytes,
                        total_bytes,
                        file_name,
                        phase: if req.verify_after_copy {
                            "verifying".to_string()
                        } else {
                            "copying".to_string()
                        },
                    },
                );
            }
        }

        if res.cancelled {
            break;
        }

        // Each successful output directory is independently reviewable, even
        // when a pair is split by type or the other destination had an error.
        if xmp_src.is_some() || has_xmp_stamp {
            for (dirs, stem, label, dest_root, forbidden) in [
                (
                    primary_xmp_dirs,
                    Some(primary_stem.as_str()),
                    "主盘",
                    Some(target_root),
                    primary_forbidden.as_slice(),
                ),
                (
                    backup_xmp_dirs,
                    backup_stem_opt.as_deref(),
                    "热备",
                    backup_root_opt,
                    backup_forbidden.as_slice(),
                ),
            ] {
                let (Some(stem), Some(dest_root)) = (stem, dest_root) else { continue };
                for dir in dirs {
                    let path = dir.join(format!("{stem}.xmp"));
                    let path = xmp::find_existing_xmp_sidecar(&path).unwrap_or(path);
                    match write_ingested_xmp(
                        xmp_src.as_deref(),
                        &path,
                        dest_root,
                        forbidden,
                        label,
                        has_xmp_stamp.then_some(&req),
                        &cancel,
                    ) {
                        Ok(()) => {}
                        Err(e) if e == "__CANCELLED__" => {
                            res.cancelled = true;
                            break;
                        }
                        Err(e) => {
                            res.errors.push(format!("{label} XMP 写入失败 ({}): {e}", path.display()));
                        }
                    }
                }
                if res.cancelled {
                    break;
                }
            }
            if res.cancelled {
                break;
            }
        }
    }

    if !res.dest_dirs.is_empty() {
        res.primary_dest_dir = review_root.to_string_lossy().into_owned();
    }

    Ok(res)
}

pub fn eject_drive_sync(path: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let drive = path.trim().trim_end_matches(['\\', '/']);
        let b = drive.as_bytes();
        if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
            return Err("仅支持弹出盘符根目录（如 E:）".to_string());
        }
        let drive_root = &drive[..2];
        if drive_root.eq_ignore_ascii_case("C:") {
            return Err("禁止弹出系统盘 C:".to_string());
        }
        let ps_cmd = format!(
            "$s = New-Object -ComObject Shell.Application; $item = $s.Namespace(17).ParseName('{}'); if ($item) {{ $item.InvokeVerb('Eject') }} else {{ exit 1 }}",
            drive_root
        );
        let encoded = crate::encode_ps_utf16le_base64(&ps_cmd);
        let mut cmd = std::process::Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
        cmd.creation_flags(0x08000000);
        let status = cmd
            .status()
            .map_err(|e| format!("执行安全弹出失败: {}", e))?;
        if !status.success() {
            return Err("系统未能弹出该存储卡，请确认没有文件正在占用".to_string());
        }
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("diskutil")
            .args(["eject", path])
            .status()
            .map_err(|e| format!("调用 diskutil 弹出失败: {}", e))?;
        if !status.success() {
            return Err("无法安全推出存储卡，请确认没有程序正在占用".to_string());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Err("当前系统暂不支持快捷弹出".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_dates_reject_impossible_days_before_allocating_folders() {
        assert_eq!(media::capture_date("2000:02:29"), Some((2000, 2, 29)));
        assert_eq!(sanitize_today_ymd(" 2024:02:29 ", 0), "2024-02-29");
        for bad in ["2025-02-29", "2100:02:29", "2024-04-31", "2024-12:03",
                    "2024-01-00", "2024-13-01", "0000-01-01", "2024-01-01-x", "二零二六"] {
            assert_eq!(media::capture_date(bad), None);
            let fallback = sanitize_today_ymd(bad, 0);
            assert!(media::capture_date(&fallback).is_some());
            assert!(!fallback.contains(':'));
        }
    }

    #[test]
    fn preserves_card_tree_and_opens_all_imported_subdirectories() {
        let base = std::env::temp_dir().join(format!("ingest_tree_{}", std::process::id()));
        let source = base.join("card");
        let target = base.join("main");
        let backup = base.join("main_backup");
        for dir in ["DCIM/100", "DCIM/101"] {
            fs::create_dir_all(source.join(dir)).unwrap();
            fs::write(source.join(dir).join("A.jpg"), dir).unwrap();
        }
        let run = || run_ingest_sync(None, serde_json::from_value(serde_json::json!({
            "source_dir": source, "target_dir": target, "enable_backup": true, "backup_dir": backup,
            "layout": "preserve_rel", "project_name": "双机位", "incremental_skip": true,
            "today_ymd": "2026-12-18"
        })).unwrap()).unwrap();
        let first = run();
        assert!(first.errors.is_empty());
        assert_eq!((first.copied_files, first.backup_copied_files), (2, 2));
        assert_eq!(first.dest_dirs.len(), 2);
        assert_eq!(Path::new(&first.primary_dest_dir), target.join("2026-12-18_双机位"));
        assert_eq!(crate::scan_single_directory_sync(&first.primary_dest_dir, true).unwrap().len(), 2);
        let resumed = run();
        assert_eq!(resumed.skipped_files, 2);
        assert_eq!(resumed.primary_dest_dir, first.primary_dest_dir);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_overlapping_ingest_roots_before_writing() {
        let base = std::env::temp_dir().join(format!("ingest_overlap_{}", std::process::id()));
        let source = base.join("card");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("A.jpg"), b"original").unwrap();
        let target = base.join("main");
        let invalid = |dest: &Path, backup: &Path| {
            let req = serde_json::from_value(serde_json::json!({
                "source_dir": source, "target_dir": dest, "enable_backup": true, "backup_dir": backup,
            })).unwrap();
            assert!(run_ingest_sync(None, req).is_err(), "{dest:?} {backup:?}");
        };
        invalid(&target, &target.join("."));
        invalid(&target, &target.join("backup"));
        invalid(&target.join("child"), &target);
        invalid(&target, &source.join("oops"));
        invalid(&source.join("oops"), &target);
        invalid(&target, Path::new(""));
        #[cfg(target_os = "windows")]
        invalid(&target, &base.join("MAIN"));
        assert!(!target.exists());
        assert!(!source.join("oops").exists());
        assert_eq!(fs::read(source.join("A.jpg")).unwrap(), b"original");
        fs::create_dir_all(target.join("sub")).unwrap();
        invalid(&target, &target.join("sub").join(".."));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn large_incremental_skip_rechecks_even_if_both_version_tokens_still_match() {
        let dir = std::env::temp_dir().join(format!("ingest-reuse-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let src = dir.join("original.mp4");
        let dest = dir.join("existing.mp4");
        let mut bytes = vec![9; 2 * 1024 * 1024];
        fs::write(&src, &bytes).unwrap();
        bytes[450_001] = 11;
        fs::write(&dest, &bytes).unwrap();
        // Simulate a prior comparison followed by a change outside sampled blocks.
        let pair = VerifiedCopy {
            source: version_of(&src).unwrap(),
            destination: version_of(&dest).unwrap(),
        };
        let cancel = AtomicBool::new(false);
        assert!(copy_to_exact_dest(&src, &dest, Some(&pair), false, &cancel).is_err());
        assert_eq!(fs::read(&dest).unwrap(), bytes);
        assert_eq!(fs::read(&src).unwrap()[450_001], 9);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn incremental_compares_bytes_and_reuses_numbered_pairs() {
        let base = std::env::temp_dir().join(format!("ingest_same_len_{}", std::process::id()));
        let src = base.join("card");
        fs::create_dir_all(&src).unwrap();
        let run = || run_ingest_sync(None, serde_json::from_value(serde_json::json!({
            "source_dir": src, "target_dir": base.join("main"), "enable_backup": true,
            "backup_dir": base.join("backup"), "incremental_skip": true,
            "verify_after_copy": true, "today_ymd": "2026-12-18"
        })).unwrap()).unwrap();
        fs::write(src.join("A.jpg"), b"first").unwrap();
        fs::write(src.join("A.arw"), b"raw").unwrap();
        assert_eq!(run().copied_files, 2);
        fs::write(src.join("A.jpg"), b"other").unwrap();
        let second = run();
        assert_eq!((second.copied_files, second.backup_copied_files), (2, 2));
        for dir in ["main", "backup"] {
            let folder = base.join(dir).join("2026-12-18");
            assert_eq!(fs::read(folder.join("A.jpg")).unwrap(), b"first");
            assert_eq!(fs::read(folder.join("A_1.jpg")).unwrap(), b"other");
            assert!(folder.join("A_1.arw").exists());
        }
        assert_eq!(run().skipped_files, 2);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn resume_keeps_alternate_and_video_sidecars_independent_on_both_drives() {
        let base = std::env::temp_dir().join(format!("image_select_ingest_stems_{}", std::process::id()));
        let source = base.join("card");
        fs::create_dir_all(&source).unwrap();
        for ext in ["jpg", "arw", "png", "mp4"] {
            fs::write(source.join(format!("A.{ext}")), ext.as_bytes()).unwrap();
        }
        for (name, rating) in [("A.xmp", 5), ("A.png.xmp", 2), ("A.mp4.xmp", 1)] {
            xmp::write_xmp(&source.join(name), "keep", rating, "", &[], "").unwrap();
        }
        for (template, layout) in [
            ("keep_original", "date_project"), ("date_project_seq", "date_project"),
            ("keep_original", "by_type"), ("date_project_seq", "by_type"),
        ] {
            let target = base.join(template).join(layout).join("main");
            let backup = base.join(template).join(layout).join("backup");
            let run = || run_ingest_sync(None, serde_json::from_value(serde_json::json!({
                "source_dir": source, "target_dir": target, "backup_dir": backup,
                "enable_backup": true, "incremental_skip": true, "layout": layout,
                "rename_template": template, "today_ymd": "2026-12-18",
            })).unwrap()).unwrap();
            let first = run();
            assert!(first.errors.is_empty(), "{:?}", first.errors);
            assert_eq!((first.copied_files, first.backup_copied_files), (4, 4));
            let second = run();
            assert!(second.errors.is_empty(), "{:?}", second.errors);
            assert_eq!((second.copied_files, second.backup_copied_files, second.skipped_files), (0, 0, 4));
            for root in [&target, &backup] {
                let rows = crate::scan_single_directory_internal(root.to_str().unwrap(), true, true, None, 0).unwrap();
                assert_eq!(rows.len(), if layout == "by_type" { 4 } else { 3 });
                for row in rows {
                    let expected = if row.video_path.is_some() { 1 }
                        else if row.jpg_path.as_deref().is_some_and(|p| p.ends_with(".png")) { 2 }
                        else { 5 };
                    assert_eq!(row.rating, expected, "{}", row.base_name);
                }
            }
        }
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn test_ingest_pair_collision_seq_sanitize_and_xmp_merge() {
        let base = std::env::temp_dir().join(format!("image_select_ingest_hardened_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let card1 = base.join("CARD1").join("DCIM");
        let card2 = base.join("CARD2").join("DCIM");
        let dest = base.join("DEST");
        fs::create_dir_all(&card1).unwrap();
        fs::create_dir_all(&card2).unwrap();

        // 1. Test paired collision + uppercase .XMP + foreign crs: preservation
        fs::write(card1.join("DSC0001.JPG"), b"card1_jpg").unwrap();
        fs::write(card1.join("DSC0001.ARW"), b"card1_arw_longer").unwrap();
        fs::write(
            card1.join("DSC0001.XMP"),
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.50"/>
  </rdf:RDF>
</x:xmpmeta>"#,
        )
        .unwrap();

        // Pre-populate dest with a conflicting DSC0001.JPG of different size
        let session_dir = dest.join("2026-12-10_TestProj");
        fs::create_dir_all(&session_dir).unwrap();
        fs::write(session_dir.join("DSC0001.JPG"), b"old_diff_size").unwrap();

        let req = IngestRequest {
            source_dir: base.join("CARD1").to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "TestProj".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: true,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-10".to_string(),
            tz_offset_minutes: 480,
            rename_template: "keep_original".to_string(),
            creator: "Alice".to_string(),
            rights: String::new(),
            headline: "Shoot".to_string(),
        };
        let res = run_ingest_sync(None, req).unwrap();
        assert_eq!(res.copied_files, 2);
        assert!(res.errors.is_empty(), "errors={:?}", res.errors);
        // Entire pair (JPG + ARW + xmp) must receive _1 stem together!
        assert!(session_dir.join("DSC0001_1.JPG").exists());
        assert!(session_dir.join("DSC0001_1.ARW").exists());
        assert!(!session_dir.join("DSC0001.ARW").exists());
        let xmp_txt = fs::read_to_string(session_dir.join("DSC0001_1.xmp")).unwrap();
        assert!(xmp_txt.contains("crs:Exposure2012=\"+0.50\""));
        assert!(xmp_txt.contains("Alice"));

        // 2. Test date_project_seq across 2 sequential runs + sanitized today_ymd
        let seq_dest = base.join("SEQ_DEST");
        fs::write(card2.join("IMG_A.JPG"), b"c2_a").unwrap();
        let req_seq1 = IngestRequest {
            source_dir: base.join("CARD2").to_string_lossy().to_string(),
            target_dir: seq_dest.to_string_lossy().to_string(),
            project_name: "SeqProj".to_string(),
            layout: "date_project".to_string(),
            incremental_skip: true,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "../../evil".to_string(),
            tz_offset_minutes: 0,
            rename_template: "date_project_seq".to_string(),
            creator: String::new(),
            rights: String::new(),
            headline: String::new(),
        };
        let r1 = run_ingest_sync(None, req_seq1.clone()).unwrap();
        assert_eq!(r1.copied_files, 1);
        let pdir = PathBuf::from(&r1.primary_dest_dir);
        assert!(pdir.starts_with(&seq_dest), "must not traverse outside target_dir");

        let resumed = run_ingest_sync(None, req_seq1.clone()).unwrap();
        assert_eq!((resumed.copied_files, resumed.skipped_files), (0, 1));
        // A deliberate second import with incremental mode off still advances the sequence.
        let r2 = run_ingest_sync(None, IngestRequest { incremental_skip: false, ..req_seq1 }).unwrap();
        assert_eq!(r2.copied_files, 1);
        let names: Vec<String> = fs::read_dir(&pdir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(names.iter().any(|n| n.ends_with("_0001.JPG")), "{:?}", names);
        assert!(names.iter().any(|n| n.ends_with("_0002.JPG")), "{:?}", names);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn test_ingest_by_exif_date_keeps_pair_together_on_unparsed_raw_mtime_mismatch() {
        let base = std::env::temp_dir().join(format!(
            "image_select_ingest_exif_pair_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let card = base.join("CARD").join("DCIM");
        let dest = base.join("DEST");
        fs::create_dir_all(&card).unwrap();

        // Build valid JPEG with EXIF DateTimeOriginal = "2024:08:20 14:30:00"
        let img = image::RgbImage::from_pixel(16, 16, image::Rgb([120, 80, 40]));
        let mut raw_jpg = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(&mut std::io::Cursor::new(&mut raw_jpg), image::ImageFormat::Jpeg)
            .unwrap();
        let mut app1 = Vec::new();
        app1.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x48]); // len = 72 (2 + 6 + 64)
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(b"II");
        app1.extend_from_slice(&42u16.to_le_bytes());
        app1.extend_from_slice(&8u32.to_le_bytes()); // IFD0 @ 8
        app1.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        app1.extend_from_slice(&0x8769u16.to_le_bytes()); // ExifIFD
        app1.extend_from_slice(&4u16.to_le_bytes()); // LONG
        app1.extend_from_slice(&1u32.to_le_bytes());
        app1.extend_from_slice(&26u32.to_le_bytes()); // ExifIFD @ 26
        app1.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        app1.extend_from_slice(&1u16.to_le_bytes()); // ExifIFD 1 entry
        app1.extend_from_slice(&0x9003u16.to_le_bytes()); // DateTimeOriginal
        app1.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        app1.extend_from_slice(&20u32.to_le_bytes());
        app1.extend_from_slice(&44u32.to_le_bytes()); // data @ 44
        app1.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        app1.extend_from_slice(b"2024:08:20 14:30:00\0");
        assert_eq!(app1.len(), 74);

        let mut jpg_bytes = Vec::with_capacity(raw_jpg.len() + app1.len());
        jpg_bytes.extend_from_slice(&raw_jpg[..2]);
        jpg_bytes.extend_from_slice(&app1);
        jpg_bytes.extend_from_slice(&raw_jpg[2..]);

        let jpg_path = card.join("DSC0001.JPG");
        let cr3_path = card.join("DSC0001.CR3");
        let xmp_path = card.join("DSC0001.XMP");
        fs::write(&jpg_path, jpg_bytes).unwrap();
        // Dummy CR3 bytes (not parseable by kamadak-exif) -> must inherit pair's EXIF date, not mtime!
        fs::write(&cr3_path, b"ftypcrx_mock_unparsed_raw").unwrap();
        fs::write(
            &xmp_path,
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#,
        )
        .unwrap();

        // Set explicit mtime to 2026-01-15 12:00:00 UTC on all source files
        let mtime_2026 = UNIX_EPOCH + std::time::Duration::from_secs(1_768_478_400);
        for p in [&jpg_path, &cr3_path, &xmp_path] {
            fs::OpenOptions::new()
                .write(true)
                .open(p)
                .unwrap()
                .set_modified(mtime_2026)
                .unwrap();
        }

        let req = IngestRequest {
            source_dir: base.join("CARD").to_string_lossy().to_string(),
            target_dir: dest.to_string_lossy().to_string(),
            project_name: "ExifSync".to_string(),
            layout: "by_exif_date".to_string(),
            incremental_skip: false,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-10".to_string(),
            tz_offset_minutes: 0,
            rename_template: "keep_original".to_string(),
            creator: String::new(),
            rights: String::new(),
            headline: String::new(),
        };
        let res = run_ingest_sync(None, req).unwrap();
        assert_eq!(res.copied_files, 2);
        assert!(res.errors.is_empty(), "errors={:?}", res.errors);

        let expected_dir = dest.join("2024-08-20_ExifSync");
        assert!(expected_dir.join("DSC0001.JPG").exists());
        assert!(expected_dir.join("DSC0001.CR3").exists());
        assert!(expected_dir.join("DSC0001.xmp").exists());
        assert!(!dest.join("2026-01-15_ExifSync").exists());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b3_b7_b9_ingest_junction_isolation_stamp_preserve_and_cancel() {
        let base = std::env::temp_dir().join(format!("image_select_ingest_b3_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let card = base.join("card");
        let primary = base.join("primary");
        let backup = base.join("backup");
        fs::create_dir_all(&card).unwrap();
        fs::create_dir_all(&primary).unwrap();
        fs::create_dir_all(&backup).unwrap();

        fs::write(card.join("A.JPG"), b"photo-bytes").unwrap();
        let orig_xmp = concat!(
            "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>",
            "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
            "<rdf:Description rdf:about=\"\" xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmp:Rating=\"4\" xmp:Label=\"ClientChoice\">",
            "<dc:description><rdf:Alt><rdf:li xml:lang=\"zh-CN\">保留中文</rdf:li><rdf:li xml:lang=\"x-default\">Keep EN</rdf:li></rdf:Alt></dc:description>",
            "</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
        );
        fs::write(card.join("A.xmp"), orig_xmp).unwrap();

        // B9: pre-cancelled token must stay cancelled without creating outputs.
        let pre_cancel = Arc::new(AtomicBool::new(true));
        let req_cancel = IngestRequest {
            source_dir: card.to_string_lossy().into(),
            target_dir: primary.join("unused").to_string_lossy().into(),
            project_name: "Shoot".into(),
            layout: "date_project".into(),
            incremental_skip: true,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-21".into(),
            tz_offset_minutes: 480,
            rename_template: "keep_original".into(),
            creator: "Me".into(), rights: String::new(), headline: String::new(),
        };
        let cancel_res = run_ingest_sync_with_cancel(None, req_cancel, pre_cancel).unwrap();
        assert!(cancel_res.cancelled);
        assert_eq!(cancel_res.copied_files, 0);
        assert!(!primary.join("unused").exists());

        // B3: derived session subdir junction -> source card MUST be rejected without stamping card XMP.
        #[cfg(windows)]
        {
            let junc = primary.join("2026-12-21_Shoot");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc)
                .arg(&card)
                .status()
                .unwrap();
            assert!(status.success());
            let req_junc = IngestRequest {
                source_dir: card.to_string_lossy().into(),
                target_dir: primary.to_string_lossy().into(),
                project_name: "Shoot".into(),
                layout: "date_project".into(),
                incremental_skip: true,
                verify_after_copy: false,
                backup_dir: String::new(),
                enable_backup: false,
                today_ymd: "2026-12-21".into(),
                tz_offset_minutes: 480,
                rename_template: "keep_original".into(),
                creator: "Photographer".into(), rights: String::new(), headline: String::new(),
            };
            assert!(run_ingest_sync(None, req_junc).is_err());
            assert_eq!(fs::read_to_string(card.join("A.xmp")).unwrap(), orig_xmp);
            let _ = fs::remove_dir(&junc);

            // Backup session subdir junction -> primary MUST also be rejected.
            let bjunc = backup.join("2026-12-21_Shoot");
            let status2 = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&bjunc)
                .arg(&primary)
                .status()
                .unwrap();
            assert!(status2.success());
            let req_bjunc = IngestRequest {
                source_dir: card.to_string_lossy().into(),
                target_dir: primary.to_string_lossy().into(),
                project_name: "Shoot".into(),
                layout: "date_project".into(),
                incremental_skip: true,
                verify_after_copy: false,
                backup_dir: backup.to_string_lossy().into(),
                enable_backup: true,
                today_ymd: "2026-12-21".into(),
                tz_offset_minutes: 480,
                rename_template: "keep_original".into(),
                creator: String::new(), rights: String::new(), headline: String::new(),
            };
            assert!(run_ingest_sync(None, req_bjunc).is_err());
            let _ = fs::remove_dir(&bjunc);
        }

        // B7: clean ingest with creator stamp preserves ClientChoice + both description languages.
        let ok_primary = base.join("ok_primary");
        let req_ok = IngestRequest {
            source_dir: card.to_string_lossy().into(),
            target_dir: ok_primary.to_string_lossy().into(),
            project_name: "Ok".into(),
            layout: "date_project".into(),
            incremental_skip: true,
            verify_after_copy: false,
            backup_dir: String::new(),
            enable_backup: false,
            today_ymd: "2026-12-21".into(),
            tz_offset_minutes: 480,
            rename_template: "keep_original".into(),
            creator: "Photographer".into(), rights: String::new(), headline: String::new(),
        };
        let res_ok = run_ingest_sync(None, req_ok).unwrap();
        assert_eq!(res_ok.copied_files, 1);
        assert!(res_ok.errors.is_empty(), "{:?}", res_ok.errors);
        let out_xmp = fs::read_to_string(ok_primary.join("2026-12-21_Ok").join("A.xmp")).unwrap();
        assert!(out_xmp.contains("Photographer"));
        assert!(out_xmp.contains("ClientChoice"));
        assert!(out_xmp.contains("保留中文"));
        assert!(out_xmp.contains("Keep EN"));
        assert_eq!(fs::read_to_string(card.join("A.xmp")).unwrap(), orig_xmp);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn b3_b9_stem_allocation_propagates_metadata_errors_and_checks_cancel() {
        let base = std::env::temp_dir().join(format!("image_select_stem_err_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("src");
        let dst = base.join("dst");
        fs::create_dir_all(&src).unwrap();
        fs::create_dir_all(&dst).unwrap();
        let src_file = src.join("IMG.JPG");
        fs::write(&src_file, b"abc").unwrap();

        let members = vec![PlannedMember {
            src_path: src_file.clone(),
            slot: MediaSlot::Image,
            file_sz: 3,
            ext: "JPG".into(),
            dest_dir: dst.clone(),
            backup_dest_dir: None,
        }];

        // Non-NotFound error MUST fail immediately without looping.
        let mut calls = 0usize;
        let mut names = OutputNames::default();
        let cancel = AtomicBool::new(false);
        let err = allocate_paired_stem_with_probe(
            &members,
            "IMG",
            true,
            &mut names,
            false,
            &cancel,
            &mut |_| {
                calls += 1;
                Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied"))
            },
        )
        .unwrap_err();
        assert_eq!(calls, 1, "must abort on first non-NotFound error");
        assert!(err.contains("无法检查目标路径"), "err={err}");

        let mut next = 0usize;
        let mut n_calls = 0usize;
        let mut names_n = OutputNames::default();
        let err_n = allocate_numbered_stem_with_probe(
            &members,
            "20261221_S_",
            false,
            &mut names_n,
            &mut next,
            &cancel,
            &mut |_| {
                n_calls += 1;
                Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "name too long"))
            },
        )
        .unwrap_err();
        assert_eq!(n_calls, 1);
        assert!(err_n.contains("无法检查目标路径"), "err_n={err_n}");

        // Normal collision still renames to IMG_1.
        let existing = dst.join("IMG.JPG");
        fs::write(&existing, b"different-content").unwrap();
        let mut names_ok = OutputNames::default();
        let (chosen, _) = allocate_paired_stem(&members, "IMG", true, &mut names_ok, false, &cancel).unwrap();
        assert_eq!(chosen, "IMG_1");

        // Do not skip an equal-length file replaced between comparison and copy.
        fs::write(&existing, b"abc").unwrap();
        let (_, matched) = allocate_paired_stem(&members, "IMG", true, &mut OutputNames::default(), false, &cancel).unwrap();
        let verified = matched.get(&existing);
        assert!(verified.is_some());
        let (outcome, _) = copy_to_exact_dest(&src_file, &existing, verified, true, &cancel).unwrap();
        assert!(matches!(outcome, CopyOutcome::Skipped));
        fs::write(&existing, b"xyz").unwrap();
        assert!(copy_to_exact_dest(&src_file, &existing, verified, true, &cancel).is_err());
        assert_eq!(fs::read(&existing).unwrap(), b"xyz");
        fs::write(&src_file, b"xyz").unwrap();
        assert!(copy_to_exact_dest(&src_file, &existing, verified, true, &cancel).is_err());

        // Cancel stops collision loops immediately in both paired and numbered allocators.
        let cancelled = AtomicBool::new(true);
        let mut names_c = OutputNames::default();
        let cerr1 = allocate_paired_stem_with_probe(
            &members,
            "IMG",
            false,
            &mut names_c,
            false,
            &cancelled,
            &mut |_| panic!("must not probe after cancel"),
        )
        .unwrap_err();
        assert_eq!(cerr1, "__CANCELLED__");
        let mut next_c = 0usize;
        let cerr2 = allocate_numbered_stem_with_probe(
            &members,
            "20261221_S_",
            false,
            &mut names_c,
            &mut next_c,
            &cancelled,
            &mut |_| panic!("must not probe after cancel"),
        )
        .unwrap_err();
        assert_eq!(cerr2, "__CANCELLED__");

        let _ = fs::remove_dir_all(&base);
    }
}
