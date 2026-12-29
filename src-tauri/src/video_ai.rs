use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{ColorType, DynamicImage, ImageEncoder, RgbImage};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

static PROXY_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TagScopeImportResult {
    pub file_name: String,
    pub content: String,
    pub char_count: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoProbeItem {
    pub path: String,
    pub duration_secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub file_size: u64,
}

#[derive(Debug, Clone, Default)]
pub struct VideoMetadata {
    pub camera: Option<String>,
    pub date_taken: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiVideoEnvSummary {
    pub has_ffmpeg: bool,
    pub has_native_mf: bool,
    pub videos: Vec<VideoProbeItem>,
}

/// Hold the file handle throughout upload. Only generated proxies own a cleanup guard.
pub(crate) struct GeminiPreparedVideo {
    pub file: fs::File,
    pub byte_len: u64,
    pub mime_type: &'static str,
    _cleanup: Option<TempFileGuard>,
}

impl GeminiPreparedVideo {
    const INLINE_LIMIT: u64 = 10 * 1024 * 1024;

    fn open(path: &Path, mime_type: &'static str) -> Result<Self, String> {
        let file = fs::File::open(path).map_err(|e| format!("无法打开待上传视频: {e}"))?;
        let byte_len = file.metadata().map_err(|e| format!("无法检查视频长度: {e}"))?.len();
        if byte_len == 0 {
            return Err("待上传视频为空".into());
        }
        Ok(Self { file, byte_len, mime_type, _cleanup: None })
    }

    fn from_proxy(temp: TempFileGuard) -> Result<Self, String> {
        let mut video = Self::open(&temp.0, "video/mp4")?;
        video._cleanup = Some(temp);
        Ok(video)
    }

    pub fn fits_inline(&self) -> bool {
        self.byte_len <= Self::INLINE_LIMIT
    }

    pub async fn read_inline(self) -> Result<Vec<u8>, String> {
        use tokio::io::AsyncReadExt;
        if !self.fits_inline() {
            return Err("视频超出内联大小限制".into());
        }
        let mut data = vec![0; self.byte_len as usize];
        let mut reader = tokio::fs::File::from_std(self.file);
        reader.read_exact(&mut data).await.map_err(|e| format!("读取视频失败: {e}"))?;
        Ok(data)
    }

    #[cfg(test)]
    pub fn mock_proxy(contents: &[u8]) -> Self {
        let path = std::env::temp_dir().join(format!(
            "test_gemini_upload_{}_{}.mp4",
            std::process::id(), PROXY_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, contents).unwrap();
        Self::from_proxy(TempFileGuard(path)).unwrap()
    }
}

fn silent_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn run_command_output(
    mut cmd: Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<Output, String> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频处理".to_string());
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("启动外部工具失败: {}", e))?;
    let stdout_pipe = child
        .stdout
        .take()
        .ok_or_else(|| "无法获取子进程标准输出".to_string())?;
    let stderr_pipe = child
        .stderr
        .take()
        .ok_or_else(|| "无法获取子进程错误输出".to_string())?;

    let out_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout_pipe.take(16 * 1024 * 1024).read_to_end(&mut buf);
        buf
    });
    let err_handle = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr_pipe.take(512 * 1024).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + timeout;
    let mut aborted: Option<String> = None;
    let status = loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            let _ = child.kill();
            let _ = child.wait();
            aborted = Some("已取消视频处理".to_string());
            break None;
        }
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    aborted = Some("外部视频处理工具执行超时".to_string());
                    break None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                aborted = Some(format!("等待子进程异常: {}", e));
                break None;
            }
        }
    };

    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();
    match status {
        Some(st) => Ok(Output {
            status: st,
            stdout,
            stderr,
        }),
        None => Err(aborted.unwrap_or_else(|| "外部视频处理异常终止".to_string())),
    }
}

fn run_command_status(
    mut cmd: Command,
    timeout: Duration,
    cancel: Option<&AtomicBool>,
) -> Result<std::process::ExitStatus, String> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频处理".to_string());
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| format!("启动外部工具失败: {}", e))?;

    let deadline = Instant::now() + timeout;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("已取消视频处理".to_string());
        }
        match child.try_wait() {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("外部视频处理工具执行超时".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待子进程异常: {}", e));
            }
        }
    }
}

fn find_tool_in_search_paths(
    file_name: &str,
    path_var: Option<&std::ffi::OsStr>,
    exe_dir: Option<&Path>,
    extra_dirs: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            let candidate = dir.join(file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    if let Some(dir) = exe_dir {
        let sibling = dir.join(file_name);
        if sibling.is_file() {
            return Some(sibling);
        }
        let nested = dir.join("bin").join(file_name);
        if nested.is_file() {
            return Some(nested);
        }
    }

    extra_dirs
        .iter()
        .map(|d| d.join(file_name))
        .find(|p| p.is_file())
}

pub fn find_tool_executable(binary_stem: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    let file_name = format!("{}.exe", binary_stem);
    #[cfg(not(target_os = "windows"))]
    let file_name = binary_stem.to_string();

    let path_var = std::env::var_os("PATH");
    let exe_path = std::env::current_exe().ok();
    let exe_dir = exe_path.as_deref().and_then(|p| p.parent());

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let mut extra_dirs: Vec<PathBuf> = Vec::new();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let extra_dirs: Vec<PathBuf> = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            extra_dirs.push(base.join("com.imageselect.desktop").join("bin"));
            extra_dirs.push(base.join("Programs").join("ffmpeg").join("bin"));
            extra_dirs.push(base.join("Microsoft").join("WinGet").join("Links"));
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            extra_dirs.push(PathBuf::from(profile).join("scoop").join("shims"));
        }
        extra_dirs.push(PathBuf::from(r"C:\ffmpeg\bin"));
        extra_dirs.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin"));
    }
    #[cfg(target_os = "macos")]
    {
        extra_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        extra_dirs.push(PathBuf::from("/usr/local/bin"));
    }

    find_tool_in_search_paths(&file_name, path_var.as_deref(), exe_dir, &extra_dirs)
}

pub fn has_ffmpeg() -> bool {
    find_tool_executable("ffmpeg").is_some()
}

pub fn has_native_mf() -> bool {
    cfg!(target_os = "windows")
}

/// Format seconds cleanly as MM:SS for timestamped frame prompts.
pub fn format_timestamp_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let mins = total / 60;
    let rem = total % 60;
    format!("{:02}:{:02}", mins, rem)
}

/// Read UTF-8 / UTF-8-BOM / UTF-16LE / UTF-16BE / lossy plain text cleanly.
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) && bytes.len() >= 2 {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = chunks.iter().map(|&c| u16::from_le_bytes(c)).collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) && bytes.len() >= 2 {
        let (chunks, _) = bytes[2..].as_chunks::<2>();
        let units: Vec<u16> = chunks.iter().map(|&c| u16::from_be_bytes(c)).collect();
        return String::from_utf16_lossy(&units);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn unescape_xml_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after = &rest[amp_idx + 1..];
        if let Some(semi_idx) = after.find(';') {
            let entity = &after[..semi_idx];
            if entity.len() <= 12 {
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                        u32::from_str_radix(&entity[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                    }
                    _ if entity.starts_with('#') => {
                        entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                    }
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    rest = &after[semi_idx + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

const MAX_DOCX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_DOCX_XML_BYTES: u64 = 8 * 1024 * 1024;
const MAX_SCOPE_TEXT_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Extract clean readable lines and paragraphs from a `.docx` Word XML zip container.
pub fn extract_docx_text(bytes: &[u8]) -> Result<String, String> {
    if bytes.len() as u64 > MAX_DOCX_FILE_BYTES {
        return Err("Word (.docx) 文件体积超过 16 MB 限制".to_string());
    }
    let cursor = Cursor::new(bytes);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| format!("无法打开 Word (.docx) 压缩结构: {}", e))?;

    let doc_xml = {
        let entry = archive
            .by_name("word/document.xml")
            .map_err(|_| "该 .docx 文件缺少正文 word/document.xml 内容".to_string())?;
        if entry.size() > MAX_DOCX_XML_BYTES {
            return Err("Word 正文 XML 体积超过 8 MB 安全限制".to_string());
        }
        let mut xml_bytes = Vec::new();
        entry
            .take(MAX_DOCX_XML_BYTES + 1)
            .read_to_end(&mut xml_bytes)
            .map_err(|e| format!("读取 Word 正文 XML 失败: {}", e))?;
        if xml_bytes.len() as u64 > MAX_DOCX_XML_BYTES {
            return Err("Word 正文 XML 实际解压体积超过 8 MB 安全限制".to_string());
        }
        String::from_utf8(xml_bytes).map_err(|e| format!("Word 正文 XML 编码无效: {}", e))?
    };

    let mut out = String::with_capacity(doc_xml.len() / 6);
    let mut in_text_node = false;
    let mut text_buf = String::new();
    let mut pos = 0usize;
    let xml_bytes = doc_xml.as_bytes();

    while pos < xml_bytes.len() {
        if let Some(rel_lt) = doc_xml[pos..].find('<') {
            if in_text_node && rel_lt > 0 {
                text_buf.push_str(&doc_xml[pos..pos + rel_lt]);
            }
            let tag_start = pos + rel_lt;
            let Some(rel_gt) = doc_xml[tag_start + 1..].find('>') else {
                break;
            };
            let tag_end = tag_start + 1 + rel_gt;
            let raw_tag = doc_xml[tag_start + 1..tag_end].trim();
            let self_closing = raw_tag.ends_with('/');
            let tag_core = raw_tag.trim_end_matches('/').trim();
            let is_closing = tag_core.starts_with('/');
            let tag_name = tag_core
                .trim_start_matches('/')
                .split(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("");

            if !is_closing && (tag_name == "w:t" || tag_name == "t") && !self_closing {
                in_text_node = true;
                text_buf.clear();
            } else if is_closing && (tag_name == "w:t" || tag_name == "t") {
                if in_text_node {
                    out.push_str(&unescape_xml_entities(&text_buf));
                    text_buf.clear();
                    in_text_node = false;
                }
            } else if !is_closing
                && matches!(tag_name, "w:br" | "w:cr" | "br" | "cr")
            {
                out.push('\n');
            } else if !is_closing && matches!(tag_name, "w:tab" | "tab") {
                out.push(' ');
            } else if is_closing && matches!(tag_name, "w:tc" | "tc") {
                if !out.ends_with(['\n', ' ']) {
                    out.push(' ');
                }
            } else if is_closing && matches!(tag_name, "w:p" | "p") && !out.ends_with('\n') {
                out.push('\n');
            }

            pos = tag_end + 1;
        } else {
            break;
        }
    }

    let cleaned = normalize_scope_lines(&out);
    if cleaned.is_empty() {
        return Err("未在该 Word 文档中提取到可读文字内容".to_string());
    }
    Ok(cleaned)
}

fn normalize_scope_lines(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !trimmed.is_empty() {
            lines.push(trimmed);
        }
    }
    lines.join("\n")
}

#[tauri::command]
pub fn import_tag_scope_file(path: String) -> Result<TagScopeImportResult, String> {
    let p = Path::new(&path);
    if !p.is_file() {
        return Err("所选标签范围文件不存在或不是常规文件".to_string());
    }
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("scope")
        .to_string();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "docx" | "txt" | "md" | "csv" => {}
        "doc" => {
            return Err("暂不支持旧版 .doc 二进制 Word 格式，请在 Word/WPS 中「另存为 .docx」或 .txt 后再导入".to_string());
        }
        _ => {
            return Err("仅支持导入 .docx、.txt、.md、.csv 格式的标签范围文件".to_string());
        }
    }

    let file = fs::File::open(p).map_err(|e| format!("打开文件失败: {}", e))?;
    let mut pre_truncated = false;
    let parsed = if ext == "docx" {
        let meta_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if meta_len > MAX_DOCX_FILE_BYTES {
            return Err("Word (.docx) 文件体积超过 16 MB 限制".to_string());
        }
        let mut raw_bytes = Vec::new();
        file.take(MAX_DOCX_FILE_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .map_err(|e| format!("读取文件失败: {}", e))?;
        if raw_bytes.len() as u64 > MAX_DOCX_FILE_BYTES {
            return Err("Word (.docx) 文件体积超过 16 MB 限制".to_string());
        }
        extract_docx_text(&raw_bytes)?
    } else {
        let mut raw_bytes = Vec::new();
        file.take((MAX_SCOPE_TEXT_FILE_BYTES as u64) + 1)
            .read_to_end(&mut raw_bytes)
            .map_err(|e| format!("读取文件失败: {}", e))?;
        if raw_bytes.len() > MAX_SCOPE_TEXT_FILE_BYTES {
            raw_bytes.truncate(MAX_SCOPE_TEXT_FILE_BYTES);
            pre_truncated = true;
        }
        normalize_scope_lines(&decode_text_bytes(&raw_bytes))
    };

    if parsed.trim().is_empty() {
        return Err("导入文件内容为空".to_string());
    }

    const MAX_SCOPE_CHARS: usize = 8000;
    let total_chars = parsed.chars().count();
    let (content, char_truncated) = if total_chars > MAX_SCOPE_CHARS {
        let clipped: String = parsed.chars().take(MAX_SCOPE_CHARS).collect();
        (clipped, true)
    } else {
        (parsed, false)
    };

    Ok(TagScopeImportResult {
        file_name,
        char_count: content.chars().count(),
        content,
        truncated: pre_truncated || char_truncated,
    })
}

/// Fast pure-Rust ISO BMFF (MP4 / MOV / M4V) atom reader for duration & display dimensions.
pub fn probe_mp4_boxes(path: &Path) -> Option<(f64, Option<u32>, Option<u32>)> {
    let mut file = fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let mut pos = 0u64;

    while pos.checked_add(8).is_some_and(|e| e <= file_len) {
        file.seek(SeekFrom::Start(pos)).ok()?;
        let mut hdr = [0u8; 8];
        file.read_exact(&mut hdr).ok()?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];

        let (header_len, box_size) = if size32 == 1 {
            if !pos.checked_add(16).is_some_and(|e| e <= file_len) {
                break;
            }
            let mut ext_buf = [0u8; 8];
            file.read_exact(&mut ext_buf).ok()?;
            (16u64, u64::from_be_bytes(ext_buf))
        } else if size32 == 0 {
            (8u64, file_len.saturating_sub(pos))
        } else {
            (8u64, size32)
        };

        let Some(box_end) = pos.checked_add(box_size) else {
            break;
        };
        if box_size < header_len || box_end > file_len {
            break;
        }

        if box_type == b"moov" {
            let Ok(payload_len) = usize::try_from((box_size - header_len).min(16 * 1024 * 1024)) else {
                break;
            };
            let mut payload = vec![0u8; payload_len];
            file.read_exact(&mut payload).ok()?;
            return parse_moov_payload(&payload);
        }

        pos = box_end;
    }

    None
}

fn parse_moov_payload(moov: &[u8]) -> Option<(f64, Option<u32>, Option<u32>)> {
    let mut duration_secs: Option<f64> = None;
    let mut best_dims: Option<(u32, u32)> = None;
    parse_mp4_container(moov, 0, &mut duration_secs, &mut best_dims);
    let dur = duration_secs?;
    Some((
        dur,
        best_dims.map(|d| d.0),
        best_dims.map(|d| d.1),
    ))
}

fn parse_mp4_container(
    buf: &[u8],
    depth: usize,
    duration_secs: &mut Option<f64>,
    best_dims: &mut Option<(u32, u32)>,
) {
    if depth > 12 {
        return;
    }
    let mut off = 0usize;
    while off.checked_add(8).is_some_and(|e| e <= buf.len()) {
        let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let kind = &buf[off + 4..off + 8];
        let (hdr_len, box_len) = if size32 == 0 {
            (8, buf.len() - off)
        } else if size32 == 1 {
            if !off.checked_add(16).is_some_and(|e| e <= buf.len()) {
                break;
            }
            let sz64 = u64::from_be_bytes([
                buf[off + 8],
                buf[off + 9],
                buf[off + 10],
                buf[off + 11],
                buf[off + 12],
                buf[off + 13],
                buf[off + 14],
                buf[off + 15],
            ]);
            let Ok(sz) = usize::try_from(sz64) else {
                break;
            };
            (16, sz)
        } else {
            (8, size32)
        };
        let Some(box_end) = off.checked_add(box_len) else {
            break;
        };
        if box_len < hdr_len || box_end > buf.len() {
            break;
        }
        let body = &buf[off + hdr_len..box_end];
        match kind {
            b"mvhd" if body.len() >= 20 => {
                let version = body[0];
                if version == 0 && body.len() >= 20 {
                    let timescale = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                    let units = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
                    if timescale > 0 {
                        *duration_secs = Some(units as f64 / timescale as f64);
                    }
                } else if version == 1 && body.len() >= 32 {
                    let timescale = u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
                    let units = u64::from_be_bytes([
                        body[24], body[25], body[26], body[27], body[28], body[29], body[30],
                        body[31],
                    ]);
                    if timescale > 0 {
                        *duration_secs = Some(units as f64 / timescale as f64);
                    }
                }
            }
            b"tkhd" if body.len() >= 84 => {
                let version = body[0];
                let dim_off = if version == 1 { 88 } else { 76 };
                if body.len() >= dim_off + 8 {
                    let w_fixed = u32::from_be_bytes([
                        body[dim_off],
                        body[dim_off + 1],
                        body[dim_off + 2],
                        body[dim_off + 3],
                    ]);
                    let h_fixed = u32::from_be_bytes([
                        body[dim_off + 4],
                        body[dim_off + 5],
                        body[dim_off + 6],
                        body[dim_off + 7],
                    ]);
                    let w = w_fixed >> 16;
                    let h = h_fixed >> 16;
                    if w > 0 && h > 0 && best_dims.is_none() {
                        *best_dims = Some((w, h));
                    }
                }
            }
            b"trak" => parse_mp4_container(body, depth + 1, duration_secs, best_dims),
            _ => {}
        }
        off = box_end;
    }
}

fn probe_with_ffprobe(path: &Path) -> Option<(f64, Option<u32>, Option<u32>)> {
    let ffprobe = find_tool_executable("ffprobe")?;
    let mut cmd = silent_command(&ffprobe);
    cmd.args([
        "-v",
        "error",
        "-select_streams",
        "v:0",
        "-show_entries",
        "stream=width,height",
        "-show_entries",
        "format=duration",
        "-of",
        "json",
    ])
    .arg(path);
    let output = run_command_output(cmd, Duration::from_secs(12), None).ok()?;
    if !output.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    let dur = json
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()))?;
    let stream0 = json
        .get("streams")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first());
    let w = stream0
        .and_then(|s| s.get("width"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    let h = stream0
        .and_then(|s| s.get("height"))
        .and_then(|v| v.as_u64())
        .map(|n| n as u32);
    Some((dur, w, h))
}

pub fn probe_video_item(path: &Path) -> VideoProbeItem {
    let file_size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut probed = probe_with_ffprobe(path).or_else(|| probe_mp4_boxes(path));
    #[cfg(target_os = "windows")]
    if probed.is_none() {
        probed = win_mf::probe_video_mf(path);
    }

    let (duration_secs, width, height) = probed.unwrap_or((10.0, None, None));
    VideoProbeItem {
        path: path.to_string_lossy().to_string(),
        duration_secs: duration_secs.max(0.5),
        width,
        height,
        file_size,
    }
}

fn civil_from_days(days_since_unix: i64) -> (i32, u32, u32) {
    let z = days_since_unix + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + if m <= 2 { 1 } else { 0 }) as i32;
    (year, m as u32, d as u32)
}

fn format_unix_secs_utc(unix_secs: i64) -> Option<String> {
    // Filter out clearly unset/dummy QuickTime epoch (e.g. 1904/1970) or far-future garbage
    if !(631_152_000..=4_102_444_800).contains(&unix_secs) {
        return None;
    }
    let days = unix_secs.div_euclid(86_400);
    let rem = unix_secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    let (y, m, d) = civil_from_days(days);
    Some(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, hour, min, sec))
}

#[cfg(target_os = "windows")]
fn unix_utc_to_local_secs(unix_secs: i64) -> i64 {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
    const EPOCH_DIFF_SECS: i128 = 11_644_473_600;
    let ft_ticks = ((unix_secs as i128) + EPOCH_DIFF_SECS) * 10_000_000;
    if ft_ticks <= 0 || ft_ticks > (u64::MAX as i128) {
        return unix_secs;
    }
    let utc_ft = FILETIME {
        dwLowDateTime: (ft_ticks as u64) as u32,
        dwHighDateTime: ((ft_ticks as u64) >> 32) as u32,
    };
    let mut local_ft = FILETIME::default();
    unsafe {
        if FileTimeToLocalFileTime(&utc_ft, &mut local_ft).is_ok() {
            let local_ticks = ((local_ft.dwHighDateTime as u64) << 32) | (local_ft.dwLowDateTime as u64);
            return ((local_ticks / 10_000_000) as i64) - (EPOCH_DIFF_SECS as i64);
        }
    }
    unix_secs
}

#[cfg(all(unix, target_pointer_width = "64"))]
fn unix_utc_to_local_secs(unix_secs: i64) -> i64 {
    use std::os::raw::{c_char, c_int, c_long};

    #[repr(C)]
    struct CTm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        _tm_gmtoff: c_long,
        _tm_zone: *const c_char,
        _pad: [u64; 2],
    }

    extern "C" {
        fn localtime_r(timep: *const c_long, result: *mut CTm) -> *mut CTm;
    }

    if !((631_152_000 - 86_400)..=(4_102_444_800 + 86_400)).contains(&unix_secs) {
        return unix_secs;
    }
    let t: c_long = unix_secs;
    unsafe {
        let mut tm = std::mem::zeroed::<CTm>();
        let res = localtime_r(&t, &mut tm);
        if res.is_null() {
            return unix_secs;
        }
        let Some(year) = tm.tm_year.checked_add(1900) else {
            return unix_secs;
        };
        let Some(mon) = tm.tm_mon.checked_add(1) else {
            return unix_secs;
        };
        let mday = tm.tm_mday;
        if !(1900..=9999).contains(&year) || !(1..=12).contains(&mon) || !(1..=31).contains(&mday) {
            return unix_secs;
        }
        days_from_civil(year, mon as u32, mday as u32) * 86_400
            + (tm.tm_hour as i64) * 3600
            + (tm.tm_min as i64) * 60
            + (tm.tm_sec as i64)
    }
}

#[cfg(not(any(target_os = "windows", all(unix, target_pointer_width = "64"))))]
fn unix_utc_to_local_secs(unix_secs: i64) -> i64 {
    unix_secs
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m64 = m as u64;
    let doy = (153 * (if m64 > 2 { m64 - 3 } else { m64 + 9 }) + 2) / 5 + (d as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

fn parse_iso_tz_offset_secs(tz: &str) -> Option<i64> {
    if tz.eq_ignore_ascii_case("Z") {
        return Some(0);
    }
    let (sign, rest) = tz
        .strip_prefix('+')
        .map(|r| (1i64, r))
        .or_else(|| tz.strip_prefix('-').map(|r| (-1i64, r)))?;

    let (oh, om): (i64, i64) = if rest.len() == 5 && rest.as_bytes()[2] == b':'
        && rest.bytes().enumerate().all(|(i, b)| i == 2 || b.is_ascii_digit())
    {
        (rest[0..2].parse().ok()?, rest[3..5].parse().ok()?)
    } else if rest.len() == 4 && rest.bytes().all(|b| b.is_ascii_digit()) {
        (rest[0..2].parse().ok()?, rest[2..4].parse().ok()?)
    } else if rest.len() == 2 && rest.bytes().all(|b| b.is_ascii_digit()) {
        (rest.parse().ok()?, 0)
    } else {
        return None;
    };
    if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
        return None;
    }
    Some(sign * (oh * 3600 + om * 60))
}

fn format_video_iso_timestamp(raw: &str, tz_hint_z_means_utc: bool) -> Option<String> {
    let s = raw.trim().trim_matches('"').trim_end_matches('\0');
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    let (y, m, d) = crate::media::capture_date(s.get(..10)?)?;
    if !(1990..=2100).contains(&y)
        || !matches!(bytes[10], b'T' | b't' | b' ')
        || bytes[13] != b':' || bytes[16] != b':'
        || !(11..19).all(|i| i == 13 || i == 16 || bytes[i].is_ascii_digit())
    {
        return None;
    }
    let h: i64 = s.get(11..13)?.parse().ok()?;
    let min: i64 = s.get(14..16)?.parse().ok()?;
    let sec: i64 = s.get(17..19)?.parse().ok()?;
    if !(0..=23).contains(&h) || !(0..=59).contains(&min) || !(0..=59).contains(&sec) {
        return None;
    }
    let tail = s.get(19..)?;
    let tz = if let Some(rest) = tail.strip_prefix(['.', ',']) {
        let zone = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        if zone.len() == rest.len() {
            return None;
        }
        zone.trim()
    } else {
        tail.trim()
    };
    if !tz.is_empty() {
        let tz_offset_secs = parse_iso_tz_offset_secs(tz)?;
        if tz_hint_z_means_utc {
            let wall_secs = days_from_civil(y, m, d) * 86_400 + h * 3600 + min * 60 + sec;
            let unix_utc = wall_secs - tz_offset_secs;
            if ((631_152_000 - 86_400)..=(4_102_444_800 + 86_400)).contains(&unix_utc) {
                return format_unix_secs_utc(unix_utc_to_local_secs(unix_utc));
            }
            return None;
        }
    }
    Some(format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", y, m, d, h, min, sec))
}

fn is_software_encoder_name(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.len() < 2 {
        return true;
    }
    const SW_PREFIXES: &[&str] = &[
        "lavf", "ffmpeg", "handbrake", "x264", "x265", "adobe", "premiere", "davinci",
        "capcut", "jianying", "isomedia", "google", "gstreamer", "libx", "obs ", "avid",
        "final cut", "imovie", "quicktime", "voukoder", "media foundation", "mf ",
    ];
    SW_PREFIXES.iter().any(|p| lower.contains(p))
}

fn normalize_video_device_label(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .trim_matches(|c: char| c == '\0' || c == '"' || c.is_whitespace())
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    if cleaned.len() < 2 || is_software_encoder_name(&cleaned) {
        return None;
    }
    let normalized = match cleaned.as_str() {
        "DJIAction2" => "DJI Action 2".to_string(),
        "DJIAction3" => "DJI Action 3".to_string(),
        "DJIAction4" => "DJI Action 4".to_string(),
        "DJIAction5Pro" => "DJI Action 5 Pro".to_string(),
        _ => cleaned,
    };
    Some(normalized)
}

fn combine_make_model(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let mk = make.and_then(normalize_video_device_label);
    let md = model.and_then(normalize_video_device_label);
    match (mk, md) {
        (Some(a), Some(b)) => {
            if b.to_ascii_lowercase().starts_with(&a.to_ascii_lowercase()) {
                Some(b)
            } else {
                Some(format!("{} {}", a, b))
            }
        }
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn extract_xml_attr(slice: &str, key: &str) -> Option<String> {
    let needle = format!("{}=\"", key);
    let idx = slice.find(&needle)?;
    let rest = &slice[idx + needle.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

fn slice_max_bytes_char_boundary(s: &str, start: usize, max_bytes: usize) -> &str {
    if start >= s.len() || !s.is_char_boundary(start) {
        return "";
    }
    let mut end = s.len().min(start.saturating_add(max_bytes));
    while end > start && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[start..end]
}

fn scan_sony_xml_and_device_hints(bytes: &[u8], meta: &mut VideoMetadata) {
    let text = String::from_utf8_lossy(bytes);
    if meta.date_taken.is_none() {
        if let Some(val) = extract_xml_attr(&text, "CreationDate value")
            .or_else(|| {
                text.find("<CreationDate").and_then(|pos| {
                    let sub = slice_max_bytes_char_boundary(&text, pos, 160);
                    extract_xml_attr(sub, "value")
                })
            })
        {
            if let Some(dt) = format_video_iso_timestamp(&val, false) {
                meta.date_taken = Some(dt);
            }
        }
    }
    if meta.camera.is_none() {
        if let Some(pos) = text.find("<Device ") {
            let sub = slice_max_bytes_char_boundary(&text, pos, 256);
            let mfr = extract_xml_attr(sub, "manufacturer");
            let model = extract_xml_attr(sub, "modelName");
            if let Some(cam) = combine_make_model(mfr.as_deref(), model.as_deref()) {
                meta.camera = Some(cam);
                return;
            }
        }
        for prefix in [
            "Canon EOS ",
            "Canon PowerShot ",
            "NIKON Z ",
            "NIKON D",
            "FUJIFILM X-",
            "FUJIFILM GFX",
            "GoPro HERO",
            "Insta360 ",
            "DJI Osmo",
            "DJI Action",
            "DJI Pocket",
            "DJI Mavic",
            "DJI Mini",
            "DJI Air",
            "DJI Avata",
        ] {
            if let Some(pos) = text.find(prefix) {
                let window = slice_max_bytes_char_boundary(&text, pos, 48);
                let raw_end = window
                    .find(|c: char| c == '\0' || c.is_control() || c == '<' || c == '"')
                    .unwrap_or(window.len());
                let cand = window[..raw_end].trim();
                if let Some(cam) = normalize_video_device_label(cand) {
                    meta.camera = Some(cam);
                    break;
                }
            }
        }
    }
}

fn decode_qt_data_payload(atom: &[u8]) -> Option<String> {
    // QuickTime `data` atom: 4-byte size + "data" + 4-byte type (1=UTF-8, 2=UTF-16BE) + 4-byte locale + payload
    if atom.len() < 16 || &atom[4..8] != b"data" {
        return None;
    }
    let data_type = u32::from_be_bytes([0, atom[9], atom[10], atom[11]]);
    let val = &atom[16..];
    let decoded = match data_type {
        1 => String::from_utf8_lossy(val).into_owned(),
        2 => {
            let (chunks, _) = val.as_chunks::<2>();
            let units: Vec<u16> = chunks.iter().map(|&c| u16::from_be_bytes(c)).collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let s = decoded.trim_end_matches('\0').trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

#[derive(Default)]
struct Mp4MetaScan {
    mvhd_qt_secs: Option<u64>,
    make: Option<String>,
    model: Option<String>,
    tool: Option<String>,
    iso_date: Option<String>,
    keys: Vec<String>,
}

fn parse_qt_ilst(buf: &[u8], scan: &mut Mp4MetaScan) {
    let mut off = 0usize;
    while off.checked_add(8).is_some_and(|e| e <= buf.len()) {
        let size = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let Some(box_end) = off.checked_add(size) else {
            break;
        };
        if size < 8 || box_end > buf.len() {
            break;
        }
        let kind = &buf[off + 4..off + 8];
        let body = &buf[off + 8..box_end];
        let val = if body.len() >= 16 && &body[4..8] == b"data" {
            decode_qt_data_payload(body)
        } else if body.len() >= 4 {
            // Classic udta string: 2-byte len + 2-byte lang + string
            let slen = u16::from_be_bytes([body[0], body[1]]) as usize;
            body.get(4..4 + slen).map(|s| String::from_utf8_lossy(s).trim().to_string())
        } else {
            None
        };

        if let Some(v) = val {
            let idx_1based = u32::from_be_bytes([kind[0], kind[1], kind[2], kind[3]]) as usize;
            if (1..=scan.keys.len()).contains(&idx_1based) {
                let key_name = scan.keys[idx_1based - 1].to_ascii_lowercase();
                if key_name == "com.apple.quicktime.make" && scan.make.is_none() {
                    scan.make = Some(v);
                } else if key_name == "com.apple.quicktime.model" && scan.model.is_none() {
                    scan.model = Some(v);
                } else if key_name == "com.apple.quicktime.creationdate" && scan.iso_date.is_none() {
                    scan.iso_date = Some(v);
                }
            } else if kind == b"\xA9mak" && scan.make.is_none() {
                scan.make = Some(v);
            } else if kind == b"\xA9mod" && scan.model.is_none() {
                scan.model = Some(v);
            } else if kind == b"\xA9too" && scan.tool.is_none() {
                scan.tool = Some(v);
            } else if kind == b"\xA9day" && scan.iso_date.is_none() {
                scan.iso_date = Some(v);
            }
        }
        off = box_end;
    }
}

fn parse_mp4_metadata_container(
    buf: &[u8],
    depth: usize,
    meta: &mut VideoMetadata,
    scan: &mut Mp4MetaScan,
) {
    if depth > 12 {
        return;
    }
    let mut off = 0usize;
    while off.checked_add(8).is_some_and(|e| e <= buf.len()) {
        let size32 = u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]) as usize;
        let kind = &buf[off + 4..off + 8];
        let (hdr_len, box_len) = if size32 == 0 {
            (8, buf.len() - off)
        } else if size32 == 1 {
            if !off.checked_add(16).is_some_and(|e| e <= buf.len()) {
                break;
            }
            let sz64 = u64::from_be_bytes([
                buf[off + 8], buf[off + 9], buf[off + 10], buf[off + 11],
                buf[off + 12], buf[off + 13], buf[off + 14], buf[off + 15],
            ]);
            let Ok(sz) = usize::try_from(sz64) else {
                break;
            };
            (16, sz)
        } else {
            (8, size32)
        };
        let Some(box_end) = off.checked_add(box_len) else {
            break;
        };
        if box_len < hdr_len || box_end > buf.len() {
            break;
        }
        let body = &buf[off + hdr_len..box_end];
        match kind {
            b"mvhd" if body.len() >= 20 => {
                let version = body[0];
                if version == 0 && body.len() >= 20 {
                    let ctime = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as u64;
                    let timescale = u32::from_be_bytes([body[12], body[13], body[14], body[15]]);
                    let units = u32::from_be_bytes([body[16], body[17], body[18], body[19]]);
                    if ctime > 0 && scan.mvhd_qt_secs.is_none() {
                        scan.mvhd_qt_secs = Some(ctime);
                    }
                    if timescale > 0 && meta.duration_secs.is_none() {
                        meta.duration_secs = Some(units as f64 / timescale as f64);
                    }
                } else if version == 1 && body.len() >= 32 {
                    let ctime = u64::from_be_bytes([
                        body[4], body[5], body[6], body[7],
                        body[8], body[9], body[10], body[11],
                    ]);
                    let timescale = u32::from_be_bytes([body[20], body[21], body[22], body[23]]);
                    let units = u64::from_be_bytes([
                        body[24], body[25], body[26], body[27],
                        body[28], body[29], body[30], body[31],
                    ]);
                    if ctime > 0 && scan.mvhd_qt_secs.is_none() {
                        scan.mvhd_qt_secs = Some(ctime);
                    }
                    if timescale > 0 && meta.duration_secs.is_none() {
                        meta.duration_secs = Some(units as f64 / timescale as f64);
                    }
                }
            }
            b"tkhd" if body.len() >= 84 => {
                let version = body[0];
                let dim_off = if version == 1 { 88 } else { 76 };
                if body.len() >= dim_off + 8 {
                    let w = u32::from_be_bytes([body[dim_off], body[dim_off + 1], body[dim_off + 2], body[dim_off + 3]]) >> 16;
                    let h = u32::from_be_bytes([body[dim_off + 4], body[dim_off + 5], body[dim_off + 6], body[dim_off + 7]]) >> 16;
                    if w > 0 && h > 0 && meta.width.is_none() {
                        meta.width = Some(w);
                        meta.height = Some(h);
                    }
                }
            }
            b"trak" | b"udta" => {
                parse_mp4_metadata_container(body, depth + 1, meta, scan);
            }
            b"meta" => {
                // ISOBMFF FullBox meta has 4 version/flags bytes if child isn't immediate sub-box
                let sub = if body.len() >= 12 && !matches!(&body[4..8], b"hdlr" | b"keys" | b"ilst") {
                    &body[4..]
                } else {
                    body
                };
                parse_mp4_metadata_container(sub, depth + 1, meta, scan);
            }
            b"keys" if body.len() >= 8 => {
                let entry_count = u32::from_be_bytes([body[4], body[5], body[6], body[7]]) as usize;
                let mut kpos = 8usize;
                scan.keys.clear();
                for _ in 0..entry_count.min(256) {
                    if !kpos.checked_add(8).is_some_and(|e| e <= body.len()) {
                        break;
                    }
                    let ks = u32::from_be_bytes([body[kpos], body[kpos + 1], body[kpos + 2], body[kpos + 3]]) as usize;
                    let Some(k_end) = kpos.checked_add(ks) else {
                        break;
                    };
                    if ks < 8 || k_end > body.len() {
                        break;
                    }
                    scan.keys.push(String::from_utf8_lossy(&body[kpos + 8..k_end]).to_string());
                    kpos = k_end;
                }
            }
            b"ilst" => parse_qt_ilst(body, scan),
            b"\xA9mak" | b"\xA9mod" | b"\xA9too" | b"\xA9day" => {
                parse_qt_ilst(&buf[off..box_end], scan);
            }
            _ => {}
        }
        off = box_end;
    }
}

/// Fast pure-Rust extraction of shooting date_taken & camera device for MP4/MOV/Sony/DJI/Canon videos.
pub fn read_video_metadata_fast(path: &Path) -> VideoMetadata {
    let mut meta = VideoMetadata::default();
    let Ok(mut file) = fs::File::open(path) else {
        return meta;
    };
    let Ok(file_len) = file.metadata().map(|m| m.len()) else {
        return meta;
    };

    let mut is_canon_local_mvhd = false;
    let mut scan = Mp4MetaScan::default();
    let mut moov_bytes: Option<Vec<u8>> = None;

    let mut pos = 0u64;
    let mut box_iters = 0usize;
    while pos.checked_add(8).is_some_and(|e| e <= file_len) && box_iters < 256 {
        box_iters += 1;
        if file.seek(SeekFrom::Start(pos)).is_err() {
            break;
        }
        let mut hdr = [0u8; 8];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
        let box_type = &hdr[4..8];
        let (header_len, box_size) = if size32 == 1 {
            if !pos.checked_add(16).is_some_and(|e| e <= file_len) {
                break;
            }
            let mut ext_buf = [0u8; 8];
            if file.read_exact(&mut ext_buf).is_err() {
                break;
            }
            (16u64, u64::from_be_bytes(ext_buf))
        } else if size32 == 0 {
            (8u64, file_len.saturating_sub(pos))
        } else {
            (8u64, size32)
        };
        let Some(box_end) = pos.checked_add(box_size) else {
            break;
        };
        if box_size < header_len || box_end > file_len {
            break;
        }

        if box_type == b"ftyp" {
            let plen = usize::try_from((box_size - header_len).min(256)).unwrap_or(256);
            let mut payload = vec![0u8; plen];
            if file.read_exact(&mut payload).is_ok() {
                let s = String::from_utf8_lossy(&payload);
                if s.contains("CAEP") || s.contains("CNTH") || s.contains("CNFV") {
                    is_canon_local_mvhd = true;
                }
            }
        } else if box_type == b"moov" {
            let plen = usize::try_from((box_size - header_len).min(8 * 1024 * 1024)).unwrap_or(8 * 1024 * 1024);
            let mut payload = vec![0u8; plen];
            if file.read_exact(&mut payload).is_ok() {
                parse_mp4_metadata_container(&payload, 0, &mut meta, &mut scan);
                moov_bytes = Some(payload);
            }
        } else if box_type == b"uuid" || box_type == b"meta" {
            let plen = usize::try_from((box_size - header_len).min(256 * 1024)).unwrap_or(256 * 1024);
            let mut payload = vec![0u8; plen];
            if file.read_exact(&mut payload).is_ok() {
                scan_sony_xml_and_device_hints(&payload, &mut meta);
            }
        }

        pos = box_end;
    }

    if let Some(ref mb) = moov_bytes {
        scan_sony_xml_and_device_hints(mb, &mut meta);
    }
    if (meta.camera.is_none() || meta.date_taken.is_none()) && file_len > 0 {
        let tail_len = file_len.min(256 * 1024) as usize;
        if file.seek(SeekFrom::Start(file_len - tail_len as u64)).is_ok() {
            let mut tail = vec![0u8; tail_len];
            if file.read_exact(&mut tail).is_ok() {
                scan_sony_xml_and_device_hints(&tail, &mut meta);
            }
        }
    }

    if meta.camera.is_none() {
        meta.camera = combine_make_model(scan.make.as_deref(), scan.model.as_deref())
            .or_else(|| scan.tool.as_deref().and_then(normalize_video_device_label));
    }
    if meta.date_taken.is_none() {
        if let Some(ref raw_iso) = scan.iso_date {
            meta.date_taken = format_video_iso_timestamp(raw_iso, true);
        }
    }
    if meta.date_taken.is_none() {
        if let Some(qt_secs) = scan.mvhd_qt_secs {
            const QT_TO_UNIX: i64 = 2_082_844_800;
            if let Some(unix_secs) = i64::try_from(qt_secs)
                .ok()
                .and_then(|q| q.checked_sub(QT_TO_UNIX))
                .filter(|s| ((631_152_000 - 86_400)..=(4_102_444_800 + 86_400)).contains(s))
            {
                let effective_secs = if is_canon_local_mvhd {
                    unix_secs
                } else {
                    unix_utc_to_local_secs(unix_secs)
                };
                meta.date_taken = format_unix_secs_utc(effective_secs);
            }
        }
    }

    meta
}

/// Complete video metadata reader with `ffprobe` fallback for non-MP4 formats (MKV/AVI/MTS/WMV).
pub fn read_video_metadata_full(path: &Path) -> VideoMetadata {
    let mut meta = read_video_metadata_fast(path);
    if meta.camera.is_some()
        && meta.date_taken.is_some()
        && meta.width.is_some()
        && meta.height.is_some()
    {
        return meta;
    }

    let Some(ffprobe) = find_tool_executable("ffprobe") else {
        return meta;
    };
    let mut cmd = silent_command(&ffprobe);
    cmd.args([
        "-v",
        "quiet",
        "-print_format",
        "json",
        "-show_entries",
        "format=duration:format_tags:stream=width,height",
        "-select_streams",
        "v:0",
    ])
    .arg(path);
    let Ok(output) = run_command_output(cmd, Duration::from_secs(12), None) else {
        return meta;
    };
    if !output.status.success() {
        return meta;
    }
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return meta;
    };

    if meta.duration_secs.is_none() {
        meta.duration_secs = json
            .get("format")
            .and_then(|f| f.get("duration"))
            .and_then(|v| v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()));
    }
    if meta.width.is_none() || meta.height.is_none() {
        if let Some(s0) = json.get("streams").and_then(|s| s.as_array()).and_then(|a| a.first()) {
            meta.width = s0.get("width").and_then(|v| v.as_u64()).map(|n| n as u32);
            meta.height = s0.get("height").and_then(|v| v.as_u64()).map(|n| n as u32);
        }
    }
    if let Some(tags) = json.get("format").and_then(|f| f.get("tags")).and_then(|t| t.as_object()) {
        let find_tag = |keys: &[&str]| -> Option<String> {
            for target in keys {
                for (k, v) in tags {
                    if k.eq_ignore_ascii_case(target) {
                        if let Some(s) = v.as_str() {
                            return Some(s.to_string());
                        }
                    }
                }
            }
            None
        };
        if meta.date_taken.is_none() {
            if let Some(raw_dt) = find_tag(&[
                "com.apple.quicktime.creationdate",
                "creation_time",
                "date",
            ]) {
                meta.date_taken = format_video_iso_timestamp(&raw_dt, true);
            }
        }
        if meta.camera.is_none() {
            let mk = find_tag(&["com.apple.quicktime.make", "make"]);
            let md = find_tag(&["com.apple.quicktime.model", "model", "device"]);
            let enc = find_tag(&["encoder"]);
            meta.camera = combine_make_model(mk.as_deref(), md.as_deref())
                .or_else(|| enc.as_deref().and_then(normalize_video_device_label));
        }
    }

    meta
}

#[tauri::command]
pub async fn probe_ai_video_env(paths: Vec<String>) -> Result<AiVideoEnvSummary, String> {
    tokio::task::spawn_blocking(move || {
        let has_ff = has_ffmpeg();
        let has_mf = has_native_mf();
        let videos = paths
            .into_iter()
            .take(100)
            .map(|p| probe_video_item(Path::new(&p)))
            .collect();
        AiVideoEnvSummary {
            has_ffmpeg: has_ff,
            has_native_mf: has_mf,
            videos,
        }
    })
    .await
    .map_err(|e| format!("检测视频参数失败: {}", e))
}

fn resize_and_encode_rgb_jpeg(rgb: RgbImage, max_dim: u32) -> Result<Vec<u8>, String> {
    let dyn_img = DynamicImage::ImageRgb8(rgb);
    let target = max_dim.clamp(256, 2048);
    let resized = if dyn_img.width() > target || dyn_img.height() > target {
        dyn_img.resize(target, target, FilterType::Triangle)
    } else {
        dyn_img
    };
    let final_rgb = resized.to_rgb8();
    let mut out = Vec::with_capacity(48 * 1024);
    let encoder = JpegEncoder::new_with_quality(&mut out, 82);
    encoder
        .write_image(
            final_rgb.as_raw(),
            final_rgb.width(),
            final_rgb.height(),
            ColorType::Rgb8.into(),
        )
        .map_err(|e| format!("JPEG 编码失败: {}", e))?;
    Ok(out)
}

fn sample_timestamps(duration_secs: f64, frame_count: usize) -> Vec<f64> {
    let count = frame_count.clamp(2, 12);
    let dur = duration_secs.max(0.5);
    if dur <= 1.2 {
        return vec![(dur * 0.25).min(dur), (dur * 0.75).min(dur)];
    }
    let start = dur * 0.06;
    let end = dur * 0.94;
    let span = (end - start).max(0.2);
    (0..count)
        .map(|idx| {
            if count == 1 {
                dur * 0.5
            } else {
                start + span * (idx as f64 / (count - 1) as f64)
            }
        })
        .collect()
}

fn extract_single_frame_ffmpeg(
    ffmpeg: &Path,
    video_path: &Path,
    scale_filter: &str,
    ts_secs: f64,
    duration_secs: Option<f64>,
    cancel: Option<&AtomicBool>,
) -> Result<Option<Vec<u8>>, String> {
    let clamped_ts = match duration_secs {
        Some(dur) if dur > 0.2 => ts_secs.clamp(0.0, (dur - 0.15).max(0.0)),
        _ => ts_secs.max(0.0),
    };
    let run_seek = |pre_args: &[&str], post_args: &[&str]| -> Result<Option<Vec<u8>>, String> {
        let mut cmd = silent_command(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        cmd.args(pre_args);
        cmd.arg("-i").arg(video_path);
        cmd.args(post_args);
        cmd.args([
            "-frames:v",
            "1",
            "-vf",
            scale_filter,
            "-f",
            "image2pipe",
            "-vcodec",
            "mjpeg",
            "-q:v",
            "4",
            "pipe:1",
        ]);
        let output = run_command_output(cmd, Duration::from_secs(20), cancel)?;
        if output.status.success() && output.stdout.starts_with(&[0xFF, 0xD8]) {
            Ok(Some(output.stdout))
        } else {
            Ok(None)
        }
    };

    let ts_arg = format!("{:.3}", clamped_ts);
    if let Some(jpg) = run_seek(&["-ss", &ts_arg], &[])? {
        return Ok(Some(jpg));
    }

    // Fallback 1: output-seek in case input keyframe index skipped past the frame
    if let Some(jpg) = run_seek(&[], &["-ss", &ts_arg])? {
        return Ok(Some(jpg));
    }

    // Fallback 2: near-EOF short/low-fps clips (e.g. 2fps 2s clip with last PTS at 1.5s)
    if duration_secs.is_none_or(|d| clamped_ts >= d * 0.70) {
        for eof_off in ["-0.6", "-1.5", "-3.0"] {
            if let Some(jpg) = run_seek(&["-sseof", eof_off], &[])? {
                return Ok(Some(jpg));
            }
        }
    }

    if clamped_ts > 0.25 {
        let earlier = format!("{:.3}", (clamped_ts - 0.5).max(0.0));
        if let Some(jpg) = run_seek(&["-ss", &earlier], &[])? {
            return Ok(Some(jpg));
        }
    }

    Ok(None)
}

fn extract_keyframes_ffmpeg(
    video_path: &Path,
    timestamps: &[f64],
    max_dim: u32,
    duration_secs: Option<f64>,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<(String, String)>, String> {
    let ffmpeg = find_tool_executable("ffmpeg")
        .ok_or_else(|| "未检测到 ffmpeg".to_string())?;
    let scale_filter = format!(
        "scale=w={}:h={}:force_original_aspect_ratio=decrease",
        max_dim.clamp(256, 1536),
        max_dim.clamp(256, 1536)
    );
    let mut frames = Vec::with_capacity(timestamps.len());
    let total = timestamps.len();

    for (idx, ts) in timestamps.iter().enumerate() {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("已取消视频抽帧".to_string());
        }
        if let Some(jpg_bytes) =
            extract_single_frame_ffmpeg(&ffmpeg, video_path, &scale_filter, *ts, duration_secs, cancel)?
        {
            let b64 = crate::ai::encode_base64(&jpg_bytes);
            let label = format!("第 {}/{} 帧 ({})", idx + 1, total, format_timestamp_mmss(*ts));
            frames.push((label, b64));
        }
    }

    if frames.is_empty() {
        return Err("ffmpeg 未能从该视频解码出画面帧".to_string());
    }
    Ok(frames)
}

pub type KeyframesExtractOutput = (Vec<(String, String)>, f64, bool);

/// Extract evenly-spaced keyframes (pure JPEG base64 with timestamps) across all OS/codecs cleanly.
pub fn extract_video_keyframes_base64(
    video_path: &Path,
    frame_count: usize,
    max_dim: u32,
) -> Result<KeyframesExtractOutput, String> {
    extract_video_keyframes_base64_cancellable(video_path, frame_count, max_dim, None)
}

pub(crate) fn extract_video_keyframes_base64_cancellable(
    video_path: &Path,
    frame_count: usize,
    max_dim: u32,
    cancel: Option<&AtomicBool>,
) -> Result<KeyframesExtractOutput, String> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频处理".to_string());
    }
    let probed = probe_video_item(video_path);
    let timestamps = sample_timestamps(probed.duration_secs, frame_count);

    // Priority 1: ffmpeg (handles every camera codec including Sony 10-bit 4:2:2 XAVC S)
    match extract_keyframes_ffmpeg(
        video_path,
        &timestamps,
        max_dim,
        Some(probed.duration_secs),
        cancel,
    ) {
        Ok(frames) => return Ok((frames, probed.duration_secs, false)),
        Err(e) if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) => return Err(e),
        Err(_) => {}
    }

    // Priority 2: Windows Media Foundation SourceReader
    #[cfg(target_os = "windows")]
    {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("已取消视频处理".to_string());
        }
        if let Ok(mf_frames) = win_mf::extract_keyframes_mf(video_path, &timestamps, max_dim) {
            let formatted = mf_frames
                .into_iter()
                .map(|(label, jpg)| (label, crate::ai::encode_base64(&jpg)))
                .collect();
            return Ok((formatted, probed.duration_secs, false));
        }
    }

    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频处理".to_string());
    }

    // Priority 3: OS shell cover frame fallback (single representative thumbnail)
    let tmp_jpg = std::env::temp_dir().join(format!(
        "image_select_ai_cov_{}_{}.jpg",
        std::process::id(),
        PROXY_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _cleanup = TempFileGuard(tmp_jpg.clone());
    if crate::media::extract_shell_thumbnail(video_path, &tmp_jpg).is_ok() {
        if let Ok(raw_jpg) = fs::read(&tmp_jpg) {
            if raw_jpg.starts_with(&[0xFF, 0xD8]) {
                let b64 = crate::ai::encode_base64(&raw_jpg);
                return Ok((
                    vec![(
                        "视频代表封面帧（系统未安装 ffmpeg，仅取得单帧预览）".to_string(),
                        b64,
                    )],
                    probed.duration_secs,
                    true,
                ));
            }
        }
    }

    Err("未能解码该视频画面（如为 Sony XAVC S 10-bit 4:2:2 等专业编码，请先在系统中安装 ffmpeg）".to_string())
}

/// Prepare a compressed low-resolution MP4 proxy for Gemini native video upload to save tokens & bandwidth.
pub(crate) fn prepare_gemini_video_proxy_cancellable(
    video_path: &Path,
    target_height: u32,
    cancel: Option<&AtomicBool>,
) -> Result<GeminiPreparedVideo, String> {
    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频压制".to_string());
    }
    let target_h = match target_height {
        0..=400 => 360,
        401..=560 => 480,
        _ => 720,
    };
    let probed = probe_video_item(video_path);

    let tmp_mp4 = std::env::temp_dir().join(format!(
        "image_select_gemini_proxy_{}_{}.mp4",
        std::process::id(),
        PROXY_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let cleanup = TempFileGuard(tmp_mp4.clone());

    // Priority 1: ffmpeg downscaled H.264 2fps proxy (matches Gemini 1 FPS native sampling & slashes size)
    if let Some(ffmpeg) = find_tool_executable("ffmpeg") {
        let vf = format!("scale=-2:'min({},ih)'", target_h);
        let mut cmd = silent_command(&ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(video_path)
            .args([
                "-vf",
                &vf,
                "-r",
                "2",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "29",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ac",
                "1",
                "-b:a",
                "48k",
                "-movflags",
                "+faststart",
            ])
            .arg(&tmp_mp4);
        let status = run_command_status(cmd, Duration::from_secs(180), cancel)?;

        if status.success() && is_nonempty_file(&tmp_mp4) {
            return GeminiPreparedVideo::from_proxy(cleanup);
        }
    }

    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频压制".to_string());
    }

    // Priority 2: If original is already compact low-res MP4/MOV, pass directly without transcode loss
    let ext = video_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let already_compact = matches!(ext.as_str(), "mp4" | "mov" | "m4v" | "webm")
        && probed.file_size > 0
        && probed.file_size <= 8 * 1024 * 1024
        && probed.height.map(|h| h <= target_h + 40).unwrap_or(false);
    if already_compact {
        let mime = if ext == "mov" {
            "video/quicktime"
        } else if ext == "webm" {
            "video/webm"
        } else {
            "video/mp4"
        };
        let video = GeminiPreparedVideo::open(video_path, mime)?;
        if video.byte_len != probed.file_size {
            return Err("视频在处理过程中发生变化".into());
        }
        return Ok(video);
    }

    // Priority 3: Windows Media Foundation H.264 downscaled proxy transcode
    #[cfg(target_os = "windows")]
    {
        if win_mf::transcode_proxy_mp4_mf_cancellable(video_path, &tmp_mp4, target_h, cancel).is_ok()
            && is_nonempty_file(&tmp_mp4)
        {
            return GeminiPreparedVideo::from_proxy(cleanup);
        }
    }

    if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return Err("已取消视频压制".to_string());
    }

    Err("未能生成低清压缩代理视频（无 ffmpeg 且系统解码器暂不支持该编码）".to_string())
}

/// Extract attached cover picture (if any) or first decoded video frame as JPEG bytes.
pub fn extract_video_first_frame_jpeg(video_path: &Path, max_dim: u32) -> Result<Vec<u8>, String> {
    let target = max_dim.clamp(256, 1536);
    if let Some(ffmpeg) = find_tool_executable("ffmpeg") {
        let scale_filter = format!(
            "scale=w={}:h={}:force_original_aspect_ratio=decrease",
            target, target
        );
        // 1. Prefer attached cover art stream if present in container
        let mut cover_cmd = silent_command(&ffmpeg);
        cover_cmd
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(video_path)
            .args([
                "-map",
                "0:v:m:attached_pic",
                "-frames:v",
                "1",
                "-vf",
                &scale_filter,
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "-q:v",
                "4",
                "pipe:1",
            ]);
        if let Ok(output) = run_command_output(cover_cmd, Duration::from_secs(15), None) {
            if output.status.success() && output.stdout.starts_with(&[0xFF, 0xD8]) {
                return Ok(output.stdout);
            }
        }

        // 2. Decode first frame (ss=00:00:00), fallback to 00:00:01
        for ss in ["00:00:00", "00:00:01"] {
            let mut frame_cmd = silent_command(&ffmpeg);
            frame_cmd
                .args(["-hide_banner", "-loglevel", "error", "-ss", ss, "-i"])
                .arg(video_path)
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    &scale_filter,
                    "-f",
                    "image2pipe",
                    "-vcodec",
                    "mjpeg",
                    "-q:v",
                    "4",
                    "pipe:1",
                ]);
            if let Ok(output) = run_command_output(frame_cmd, Duration::from_secs(15), None) {
                if output.status.success() && output.stdout.starts_with(&[0xFF, 0xD8]) {
                    return Ok(output.stdout);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Ok(mf_frames) = win_mf::extract_keyframes_mf(video_path, &[0.0], target) {
            if let Some((_, jpg)) = mf_frames.into_iter().next() {
                if jpg.starts_with(&[0xFF, 0xD8]) {
                    return Ok(jpg);
                }
            }
        }
    }

    Err("无法提取视频首帧画面".to_string())
}

fn is_nonempty_file(p: &Path) -> bool {
    fs::metadata(p)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

type HoverInflightEntry = Arc<(Mutex<bool>, Condvar)>;

struct HoverSingleflightGuard {
    key: String,
    entry: HoverInflightEntry,
}

fn hover_inflight_map() -> &'static Mutex<HashMap<String, HoverInflightEntry>> {
    static MAP: OnceLock<Mutex<HashMap<String, HoverInflightEntry>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

impl HoverSingleflightGuard {
    fn acquire(key: String) -> Self {
        let entry = {
            let mut map = hover_inflight_map()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.entry(key.clone())
                .or_insert_with(|| Arc::new((Mutex::new(false), Condvar::new())))
                .clone()
        };
        let mut busy = entry.0.lock().unwrap_or_else(|e| e.into_inner());
        while *busy {
            busy = entry.1.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy = true;
        drop(busy);
        Self { key, entry }
    }
}

impl Drop for HoverSingleflightGuard {
    fn drop(&mut self) {
        {
            let mut busy = self.entry.0.lock().unwrap_or_else(|e| e.into_inner());
            *busy = false;
            self.entry.1.notify_all();
        }
        let mut map = hover_inflight_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = map.get(&self.key) {
            if Arc::ptr_eq(existing, &self.entry) && Arc::strong_count(existing) == 2 {
                map.remove(&self.key);
            }
        }
    }
}

/// Generate and atomically cache a low-bitrate H.264 MP4 preview (360p, <=12s, muted) for instant hover playback.
pub fn generate_hover_video_proxy(video_path: &Path, dest_mp4: &Path) -> Result<PathBuf, String> {
    if is_nonempty_file(dest_mp4) {
        return Ok(dest_mp4.to_path_buf());
    }

    let sf_key = dest_mp4.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
    let _singleflight = HoverSingleflightGuard::acquire(sf_key);
    if is_nonempty_file(dest_mp4) {
        return Ok(dest_mp4.to_path_buf());
    }

    let probed = probe_video_item(video_path);
    let ext = video_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let already_compact = matches!(ext.as_str(), "mp4" | "webm" | "m4v")
        && probed.file_size > 0
        && probed.file_size <= 8 * 1024 * 1024
        && probed.height.map(|h| h <= 540).unwrap_or(false);
    if already_compact {
        return Ok(video_path.to_path_buf());
    }

    if let Some(parent) = dest_mp4.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let stem = dest_mp4
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("hover");
    let tmp_mp4 = dest_mp4.with_file_name(format!(
        ".{}.tmp_{}_{}.mp4",
        stem,
        std::process::id(),
        PROXY_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _cleanup = TempFileGuard(tmp_mp4.clone());

    let commit_tmp = |tmp: &Path, dst: &Path| -> Option<PathBuf> {
        if !is_nonempty_file(tmp) {
            return None;
        }
        if fs::rename(tmp, dst).is_ok() || is_nonempty_file(dst) {
            Some(dst.to_path_buf())
        } else {
            None
        }
    };

    if let Some(ffmpeg) = find_tool_executable("ffmpeg") {
        let mut cmd = silent_command(&ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-i"])
            .arg(video_path)
            .args([
                "-t",
                "12",
                "-vf",
                "scale=-2:'min(360,ih)'",
                "-r",
                "15",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "32",
                "-pix_fmt",
                "yuv420p",
                "-an",
                "-movflags",
                "+faststart",
            ])
            .arg(&tmp_mp4);
        if run_command_status(cmd, Duration::from_secs(45), None)
            .map(|s| s.success())
            .unwrap_or(false)
        {
            if let Some(res) = commit_tmp(&tmp_mp4, dest_mp4) {
                return Ok(res);
            }
        }
        if is_nonempty_file(dest_mp4) {
            return Ok(dest_mp4.to_path_buf());
        }
    }

    #[cfg(target_os = "windows")]
    {
        if win_mf::transcode_hover_mp4_mf(video_path, &tmp_mp4, 360).is_ok() {
            if let Some(res) = commit_tmp(&tmp_mp4, dest_mp4) {
                return Ok(res);
            }
        }
        if is_nonempty_file(dest_mp4) {
            return Ok(dest_mp4.to_path_buf());
        }
    }

    Ok(video_path.to_path_buf())
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[cfg(target_os = "windows")]
pub(crate) mod win_mf {
    use super::{format_timestamp_mmss, resize_and_encode_rgb_jpeg};
    use image::imageops::FilterType;
    use image::RgbImage;
    use std::mem::ManuallyDrop;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::PCWSTR;
    use windows::Win32::Media::MediaFoundation::{
        IMFAttributes, IMFMediaBuffer, IMFSample, IMFSinkWriter, IMFSourceReader,
        MFCreateAttributes, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
        MFCreateSinkWriterFromURL, MFCreateSourceReaderFromURL, MFMediaType_Video,
        MFShutdown, MFStartup, MFVideoFormat_H264, MFVideoFormat_RGB32,
        MFVideoInterlace_Progressive, MFSTARTUP_NOSOCKET, MF_MT_AVG_BITRATE,
        MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE,
        MF_MT_MAJOR_TYPE, MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_PD_DURATION,
        MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
        MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
        MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE, MF_VERSION,
    };
    use windows::Win32::System::Com::StructuredStorage::{
        PropVariantClear, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0,
    };
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Variant::{VT_I8, VT_UI8};

    struct MfSession {
        co_uninit: bool,
        mf_started: bool,
    }

    impl MfSession {
        fn enter() -> Result<Self, String> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                let mut session = Self {
                    co_uninit: hr.is_ok(),
                    mf_started: false,
                };
                MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET)
                    .map_err(|e| format!("初始化 Media Foundation 失败: {}", e))?;
                session.mf_started = true;
                Ok(session)
            }
        }
    }

    struct BufferLockGuard<'a>(&'a IMFMediaBuffer);
    impl Drop for BufferLockGuard<'_> {
        fn drop(&mut self) {
            unsafe {
                let _ = self.0.Unlock();
            }
        }
    }

    impl Drop for MfSession {
        fn drop(&mut self) {
            unsafe {
                if self.mf_started {
                    let _ = MFShutdown();
                }
                if self.co_uninit {
                    CoUninitialize();
                }
            }
        }
    }

    fn propvariant_i64(val: i64) -> PROPVARIANT {
        let mut inner = PROPVARIANT_0_0 {
            vt: VT_I8,
            ..Default::default()
        };
        inner.Anonymous.hVal = val;
        PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(inner),
            },
        }
    }

    fn wide_null(path: &Path) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn open_rgb32_reader(path: &Path) -> Result<(IMFSourceReader, u32, u32, i32, f64), String> {
        unsafe {
            let mut attrs: Option<IMFAttributes> = None;
            MFCreateAttributes(&mut attrs, 2).map_err(|e| e.to_string())?;
            let attrs = attrs.ok_or_else(|| "创建 MF 属性失败".to_string())?;
            let _ = attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1);

            let url_w = wide_null(path);
            let reader = MFCreateSourceReaderFromURL(PCWSTR(url_w.as_ptr()), &attrs)
                .map_err(|e| format!("Media Foundation 打开视频失败: {}", e))?;

            let req_type = MFCreateMediaType().map_err(|e| e.to_string())?;
            req_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            req_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(|e| e.to_string())?;
            reader
                .SetCurrentMediaType(
                    MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                    None,
                    &req_type,
                )
                .map_err(|e| format!("不支持的视频解码格式: {}", e))?;

            let out_type = reader
                .GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)
                .map_err(|e| e.to_string())?;
            let frame_size = out_type
                .GetUINT64(&MF_MT_FRAME_SIZE)
                .map_err(|e| format!("获取视频分辨率失败: {}", e))?;
            let width = (frame_size >> 32) as u32;
            let height = (frame_size & 0xFFFF_FFFF) as u32;
            if width == 0 || height == 0 {
                return Err("无效的视频尺寸".to_string());
            }

            let stride = out_type
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|v| v as i32)
                .unwrap_or((width * 4) as i32);

            let mut duration_secs = 0.0f64;
            if let Ok(mut pv) = reader.GetPresentationAttribute(
                MF_SOURCE_READER_MEDIASOURCE.0 as u32,
                &MF_PD_DURATION,
            ) {
                let inner = &pv.Anonymous.Anonymous;
                if inner.vt == VT_UI8 {
                    duration_secs = inner.Anonymous.uhVal as f64 / 10_000_000.0;
                } else if inner.vt == VT_I8 {
                    duration_secs = inner.Anonymous.hVal.max(0) as f64 / 10_000_000.0;
                }
                let _ = PropVariantClear(&mut pv);
            }

            Ok((reader, width, height, stride, duration_secs))
        }
    }

    pub fn probe_video_mf(path: &Path) -> Option<(f64, Option<u32>, Option<u32>)> {
        let _session = MfSession::enter().ok()?;
        let (_reader, w, h, _stride, dur) = open_rgb32_reader(path).ok()?;
        Some((dur.max(0.5), Some(w), Some(h)))
    }

    fn sample_to_rgb_image(
        sample: &IMFSample,
        width: u32,
        height: u32,
        stride: i32,
    ) -> Result<RgbImage, String> {
        unsafe {
            let buffer: IMFMediaBuffer = sample
                .ConvertToContiguousBuffer()
                .map_err(|e| format!("转换视频帧缓冲区失败: {}", e))?;
            let mut data_ptr: *mut u8 = std::ptr::null_mut();
            let mut cur_len: u32 = 0;
            buffer
                .Lock(&mut data_ptr, None, Some(&mut cur_len))
                .map_err(|e| format!("锁定视频帧失败: {}", e))?;
            let _lock_guard = BufferLockGuard(&buffer);

            let w = width as usize;
            let h = height as usize;
            let min_row_bytes = w
                .checked_mul(4)
                .ok_or_else(|| "视频帧宽度溢出".to_string())?;
            let row_abs = stride.unsigned_abs() as usize;
            if row_abs < min_row_bytes {
                return Err("视频帧步长无效".to_string());
            }
            let needed = row_abs
                .checked_mul(h)
                .ok_or_else(|| "视频帧缓冲溢出".to_string())?;
            let rgb_bytes = w
                .checked_mul(h)
                .and_then(|px| px.checked_mul(3))
                .ok_or_else(|| "RGB 图像尺寸溢出".to_string())?;

            if data_ptr.is_null() || (cur_len as usize) < needed {
                return Err("视频帧长度不足".to_string());
            }

            let slice = std::slice::from_raw_parts(data_ptr, cur_len as usize);
            let mut rgb = vec![0u8; rgb_bytes];
            for y in 0..h {
                let src_y = if stride >= 0 { y } else { h - 1 - y };
                let row_start = src_y * row_abs;
                let row = &slice[row_start..row_start + min_row_bytes];
                let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
                for x in 0..w {
                    let b = row[x * 4];
                    let g = row[x * 4 + 1];
                    let r = row[x * 4 + 2];
                    dst_row[x * 3] = r;
                    dst_row[x * 3 + 1] = g;
                    dst_row[x * 3 + 2] = b;
                }
            }
            RgbImage::from_raw(width, height, rgb)
                .ok_or_else(|| "构造帧图像缓冲失败".to_string())
        }
    }

    fn read_next_video_sample(
        reader: &IMFSourceReader,
    ) -> Result<Option<(IMFSample, i64)>, String> {
        unsafe {
            for _attempt in 0..32 {
                let mut flags: u32 = 0;
                let mut timestamp: i64 = 0;
                let mut sample: Option<IMFSample> = None;
                reader
                    .ReadSample(
                        MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut timestamp),
                        Some(&mut sample),
                    )
                    .map_err(|e| format!("读取视频帧失败: {}", e))?;

                if (flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32)) != 0 {
                    return Ok(None);
                }
                if let Some(s) = sample {
                    return Ok(Some((s, timestamp)));
                }
            }
            Ok(None)
        }
    }

    pub fn extract_keyframes_mf(
        path: &Path,
        timestamps: &[f64],
        max_dim: u32,
    ) -> Result<Vec<(String, Vec<u8>)>, String> {
        let _session = MfSession::enter()?;
        let (reader, width, height, stride, _dur) = open_rgb32_reader(path)?;
        let total = timestamps.len();
        let mut results = Vec::with_capacity(total);

        for (idx, ts) in timestamps.iter().enumerate() {
            let mut sample_opt: Option<(IMFSample, i64)> = None;
            for candidate_ts in [ts.max(0.0), (ts - 0.5).max(0.0), 0.0] {
                let seek_hns = (candidate_ts * 10_000_000.0).round() as i64;
                let mut pv = propvariant_i64(seek_hns);
                unsafe {
                    let seek_res = reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &pv);
                    let _ = PropVariantClear(&mut pv);
                    if seek_res.is_err() && idx > 0 {
                        continue;
                    }
                }
                if let Ok(Some(s)) = read_next_video_sample(&reader) {
                    sample_opt = Some(s);
                    break;
                }
            }
            if let Some((sample, _pts)) = sample_opt {
                if let Ok(rgb) = sample_to_rgb_image(&sample, width, height, stride) {
                    if let Ok(jpg) = resize_and_encode_rgb_jpeg(rgb, max_dim) {
                        let label = format!(
                            "第 {}/{} 帧 ({})",
                            idx + 1,
                            total,
                            format_timestamp_mmss(*ts)
                        );
                        results.push((label, jpg));
                    }
                }
            }
        }

        if results.is_empty() {
            return Err("Windows 内置解码器未抽取到画面帧".to_string());
        }
        Ok(results)
    }

    unsafe fn setup_h264_sink_writer(
        out_path: &Path,
        out_w: u32,
        out_h: u32,
        bitrate: u32,
        fps: u32,
    ) -> Result<(IMFSinkWriter, u32), String> {
        let out_size_packed = ((out_w as u64) << 32) | (out_h as u64);
        let mut writer_attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut writer_attrs, 2).map_err(|e| e.to_string())?;
        let writer_attrs = writer_attrs.ok_or_else(|| "创建 SinkWriter 属性失败".to_string())?;
        let _ = writer_attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1);
        let _ = writer_attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1);

        let out_wstr = wide_null(out_path);
        let writer: IMFSinkWriter =
            MFCreateSinkWriterFromURL(PCWSTR(out_wstr.as_ptr()), None, &writer_attrs)
                .map_err(|e| format!("创建 MP4 编码器失败: {}", e))?;

        let fps_packed = ((fps.max(1) as u64) << 32) | 1u64;
        let par_packed = (1u64 << 32) | 1u64;

        let out_type = MFCreateMediaType().map_err(|e| e.to_string())?;
        out_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| e.to_string())?;
        out_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT32(&MF_MT_AVG_BITRATE, bitrate)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_FRAME_SIZE, out_size_packed)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_FRAME_RATE, fps_packed)
            .map_err(|e| e.to_string())?;
        out_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, par_packed)
            .map_err(|e| e.to_string())?;

        let stream_idx = writer
            .AddStream(&out_type)
            .map_err(|e| format!("添加 H264 输出流失败: {}", e))?;

        let in_type = MFCreateMediaType().map_err(|e| e.to_string())?;
        in_type
            .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
            .map_err(|e| e.to_string())?;
        in_type
            .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_FRAME_SIZE, out_size_packed)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_FRAME_RATE, fps_packed)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, par_packed)
            .map_err(|e| e.to_string())?;
        in_type
            .SetUINT32(&MF_MT_DEFAULT_STRIDE, out_w * 4)
            .map_err(|e| e.to_string())?;

        writer
            .SetInputMediaType(stream_idx, &in_type, None)
            .map_err(|e| format!("设置编码器输入格式失败: {}", e))?;
        writer
            .BeginWriting()
            .map_err(|e| format!("启动 MP4 写入失败: {}", e))?;

        Ok((writer, stream_idx))
    }

    unsafe fn write_rgb_frame_to_sink(
        writer: &IMFSinkWriter,
        stream_idx: u32,
        rgb: &RgbImage,
        sample_time_hns: i64,
        frame_dur_hns: i64,
    ) -> Result<(), String> {
        let out_w = rgb.width();
        let out_h = rgb.height();
        let out_buf_bytes = out_w
            .checked_mul(out_h)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| "输出视频帧尺寸溢出".to_string())?;

        let out_sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
        let out_buf: IMFMediaBuffer =
            MFCreateMemoryBuffer(out_buf_bytes).map_err(|e| e.to_string())?;
        let mut dst_ptr: *mut u8 = std::ptr::null_mut();
        let mut max_len: u32 = 0;
        out_buf
            .Lock(&mut dst_ptr, Some(&mut max_len), None)
            .map_err(|e| e.to_string())?;
        {
            let _lock_guard = BufferLockGuard(&out_buf);
            if dst_ptr.is_null() || (max_len as usize) < (out_buf_bytes as usize) {
                return Err("锁定输出视频帧缓冲失败或容量不足".to_string());
            }
            let dst_slice = std::slice::from_raw_parts_mut(dst_ptr, out_buf_bytes as usize);
            let raw = rgb.as_raw();
            for p_idx in 0..(out_w as usize * out_h as usize) {
                dst_slice[p_idx * 4] = raw[p_idx * 3 + 2]; // B
                dst_slice[p_idx * 4 + 1] = raw[p_idx * 3 + 1]; // G
                dst_slice[p_idx * 4 + 2] = raw[p_idx * 3]; // R
                dst_slice[p_idx * 4 + 3] = 255;
            }
        }
        let _ = out_buf.SetCurrentLength(out_buf_bytes);

        out_sample
            .AddBuffer(&out_buf)
            .map_err(|e| e.to_string())?;
        let _ = out_sample.SetSampleTime(sample_time_hns);
        let _ = out_sample.SetSampleDuration(frame_dur_hns);

        writer
            .WriteSample(stream_idx, &out_sample)
            .map_err(|e| format!("写入 H264 帧失败: {}", e))?;
        Ok(())
    }

    fn transcode_mp4_mf_inner(
        input_path: &Path,
        out_path: &Path,
        target_height: u32,
        fps: u32,
        max_duration_secs: f64,
        bitrate_override: Option<u32>,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        let _session = MfSession::enter()?;
        let (reader, in_w, in_h, in_stride, dur_secs) = open_rgb32_reader(input_path)?;

        let out_h_raw = in_h.clamp(240, target_height.max(240));
        let out_h = (out_h_raw / 2) * 2;
        let out_w_raw = ((in_w as f64) * (out_h as f64 / in_h as f64)).round() as u32;
        let out_w = ((out_w_raw.max(160)) / 2) * 2;
        let bitrate = bitrate_override.unwrap_or(match out_h {
            0..=400 => 320_000,
            401..=560 => 520_000,
            _ => 900_000,
        });

        let eff_fps = fps.max(1);
        let step_secs = 1.0 / (eff_fps as f64);
        let frame_dur_hns: i64 = (10_000_000i64 / (eff_fps as i64)).max(100_000);
        let clipped_dur = dur_secs.clamp(0.5, max_duration_secs.max(0.5));
        let max_frames = ((max_duration_secs * (eff_fps as f64)).ceil() as usize).max(1);
        let est_frames = ((clipped_dur * (eff_fps as f64)).ceil() as usize).clamp(1, max_frames);

        unsafe {
            let setup = setup_h264_sink_writer(out_path, out_w, out_h, bitrate, eff_fps);
            let (writer, stream_idx) = match setup {
                Ok(pair) => pair,
                Err(e) => {
                    let _ = std::fs::remove_file(out_path);
                    return Err(e);
                }
            };

            let mut written_frames = 0usize;
            let mut loop_err: Option<String> = None;

            for i in 0..est_frames {
                if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
                    loop_err = Some("已取消视频压制".to_string());
                    break;
                }
                let ts_secs = if est_frames == 1 {
                    0.0
                } else {
                    (i as f64) * step_secs
                };
                if ts_secs > clipped_dur {
                    break;
                }
                let seek_hns = (ts_secs * 10_000_000.0).round() as i64;
                let mut pv = propvariant_i64(seek_hns);
                let _ = reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &pv);
                let _ = PropVariantClear(&mut pv);

                let Ok(Some((src_sample, _))) = read_next_video_sample(&reader) else {
                    break;
                };
                let Ok(rgb) = sample_to_rgb_image(&src_sample, in_w, in_h, in_stride) else {
                    continue;
                };
                let scaled = if in_w != out_w || in_h != out_h {
                    image::imageops::resize(&rgb, out_w, out_h, FilterType::Triangle)
                } else {
                    rgb
                };

                if let Err(e) = write_rgb_frame_to_sink(
                    &writer,
                    stream_idx,
                    &scaled,
                    (written_frames as i64) * frame_dur_hns,
                    frame_dur_hns,
                ) {
                    loop_err = Some(e);
                    break;
                }
                written_frames += 1;
            }

            if let Some(err) = loop_err {
                let _ = writer.Finalize();
                drop(writer);
                let _ = std::fs::remove_file(out_path);
                return Err(err);
            }
            if written_frames == 0 {
                let _ = writer.Finalize();
                drop(writer);
                let _ = std::fs::remove_file(out_path);
                return Err("未成功写入任何转码视频帧".to_string());
            }
            if let Err(e) = writer.Finalize() {
                drop(writer);
                let _ = std::fs::remove_file(out_path);
                return Err(format!("封装代理 MP4 失败: {}", e));
            }
            Ok(())
        }
    }

    pub fn transcode_proxy_mp4_mf_cancellable(
        input_path: &Path,
        out_path: &Path,
        target_height: u32,
        cancel: Option<&AtomicBool>,
    ) -> Result<(), String> {
        transcode_mp4_mf_inner(input_path, out_path, target_height, 2, 90.0, None, cancel)
    }

    pub fn transcode_hover_mp4_mf(
        input_path: &Path,
        out_path: &Path,
        target_height: u32,
    ) -> Result<(), String> {
        transcode_mp4_mf_inner(input_path, out_path, target_height, 8, 12.0, Some(300_000), None)
    }

    #[cfg(test)]
    pub(crate) fn synth_test_h264_mp4(
        out_path: &Path,
        w: u32,
        h: u32,
        frame_count: usize,
    ) -> Result<(), String> {
        let _session = MfSession::enter()?;
        unsafe {
            let (writer, stream_idx) = match setup_h264_sink_writer(out_path, w, h, 800_000, 2) {
                Ok(pair) => pair,
                Err(e) => {
                    let _ = std::fs::remove_file(out_path);
                    return Err(e);
                }
            };
            let frame_dur_hns: i64 = 5_000_000;
            for idx in 0..frame_count {
                let img = RgbImage::from_fn(w, h, |x, y| {
                    let r = ((x + idx as u32 * 40) % 255) as u8;
                    let g = ((y * 2) % 255) as u8;
                    let b = 120u8;
                    image::Rgb([r, g, b])
                });
                if let Err(e) = write_rgb_frame_to_sink(
                    &writer,
                    stream_idx,
                    &img,
                    (idx as i64) * frame_dur_hns,
                    frame_dur_hns,
                ) {
                    let _ = writer.Finalize();
                    drop(writer);
                    let _ = std::fs::remove_file(out_path);
                    return Err(e);
                }
            }
            if let Err(e) = writer.Finalize() {
                drop(writer);
                let _ = std::fs::remove_file(out_path);
                return Err(format!("封装测试 MP4 失败: {}", e));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_dates_validate_calendar_separators_fractions_and_timezone() {
        for valid in ["2024:02:29 17:03:12", "2024-02-29T17:03:12.251+08:00",
                      "2024-02-29T17:03:12,1Z"] {
            assert_eq!(format_video_iso_timestamp(valid, false).as_deref(), Some("2024-02-29 17:03:12"));
        }
        for invalid in ["2023-02-29T12:00:00", "2024-02-31T00:00:00Z", "2024:01-01T12:00:00",
                        "2024-01-01T12.34.56", "2024-01-01T12:00:00.abc", "2024-01-01T12:00:00+01:60",
                        "2024-01-01T12:00:00+24:00", "2024-01-01T12:00:00extra"] {
            assert_eq!(format_video_iso_timestamp(invalid, true), None);
        }
    }
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn test_extract_docx_text_parses_paragraphs_entities_and_tables() {
        let mut zip_buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(Cursor::new(&mut zip_buf));
            let xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:r><w:t>人像特写 &amp; 逆光剪影</w:t></w:r></w:p>
    <w:p><w:r><w:t>夜景氛围</w:t><w:tab/><w:t>街头纪实 &lt;精选&gt;</w:t></w:r></w:p>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:t>美食探店</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>自然风光</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body>
</w:document>"#;
            zw.start_file("word/document.xml", SimpleFileOptions::default())
                .unwrap();
            zw.write_all(xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }

        let extracted = extract_docx_text(&zip_buf).unwrap();
        assert!(extracted.contains("人像特写 & 逆光剪影"));
        assert!(extracted.contains("夜景氛围 街头纪实 <精选>"));
        assert!(extracted.contains("美食探店"));
        assert!(extracted.contains("自然风光"));
    }

    #[test]
    fn test_decode_text_bytes_handles_utf16le_bom() {
        let sample = "婚礼跟拍\n外景人像";
        let mut raw = vec![0xFFu8, 0xFE];
        for unit in sample.encode_utf16() {
            raw.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_text_bytes(&raw);
        assert_eq!(decoded, sample);
    }

    #[test]
    fn test_probe_mp4_boxes_reads_mvhd_and_tkhd() {
        // Construct minimal valid mvhd (v0: timescale 1000, duration 25500 => 25.5s) + tkhd (1920x1080)
        let mut mvhd_body = vec![0u8; 100];
        mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd_body[16..20].copy_from_slice(&25500u32.to_be_bytes());

        let mut tkhd_body = vec![0u8; 84];
        tkhd_body[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd_body[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());

        let mut trak = Vec::new();
        trak.extend_from_slice(&((8 + tkhd_body.len()) as u32).to_be_bytes());
        trak.extend_from_slice(b"tkhd");
        trak.extend_from_slice(&tkhd_body);

        let mut moov_inner = Vec::new();
        moov_inner.extend_from_slice(&((8 + mvhd_body.len()) as u32).to_be_bytes());
        moov_inner.extend_from_slice(b"mvhd");
        moov_inner.extend_from_slice(&mvhd_body);
        moov_inner.extend_from_slice(&((8 + trak.len()) as u32).to_be_bytes());
        moov_inner.extend_from_slice(b"trak");
        moov_inner.extend_from_slice(&trak);

        let mut mp4 = Vec::new();
        // ftyp dummy atom (16 bytes)
        mp4.extend_from_slice(&16u32.to_be_bytes());
        mp4.extend_from_slice(b"ftyp");
        mp4.extend_from_slice(b"isom\0\0\0\0");
        // moov atom
        mp4.extend_from_slice(&((8 + moov_inner.len()) as u32).to_be_bytes());
        mp4.extend_from_slice(b"moov");
        mp4.extend_from_slice(&moov_inner);

        let tmp = std::env::temp_dir().join(format!("test_mp4_probe_{}.mp4", std::process::id()));
        fs::write(&tmp, &mp4).unwrap();
        let res = probe_mp4_boxes(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert!((res.0 - 25.5).abs() < 0.01);
        assert_eq!(res.1, Some(1920));
        assert_eq!(res.2, Some(1080));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn test_windows_mf_keyframe_and_proxy_roundtrip() {
        let src_mp4 = std::env::temp_dir().join(format!("test_mf_src_{}.mp4", std::process::id()));
        win_mf::synth_test_h264_mp4(&src_mp4, 1280, 720, 4).unwrap();

        let probed = probe_video_item(&src_mp4);
        assert!(probed.duration_secs >= 1.5, "dur={}", probed.duration_secs);
        assert_eq!(probed.width, Some(1280));
        assert_eq!(probed.height, Some(720));

        // Test multi-frame keyframe extraction (including near-EOF 3rd frame on 4-frame 2fps clip)
        let (frames, _, cover_only) = extract_video_keyframes_base64(&src_mp4, 3, 512).unwrap();
        assert!(!cover_only);
        assert_eq!(frames.len(), 3);
        assert!(frames[0].0.contains("第 1/3 帧"));
        assert!(!frames[0].1.is_empty());

        // Test Windows Media Foundation keyframe extraction & proxy transcode directly
        let timestamps = sample_timestamps(probed.duration_secs, 3);
        let mf_frames = win_mf::extract_keyframes_mf(&src_mp4, &timestamps, 512).unwrap();
        assert_eq!(mf_frames.len(), 3);
        assert!(mf_frames[2].1.starts_with(&[0xFF, 0xD8]));

        let mf_proxy_tmp = std::env::temp_dir().join(format!("test_mf_direct_proxy_{}.mp4", std::process::id()));
        win_mf::transcode_proxy_mp4_mf_cancellable(&src_mp4, &mf_proxy_tmp, 360, None).unwrap();
        let mf_proxy_probe = probe_video_item(&mf_proxy_tmp);
        assert_eq!(mf_proxy_probe.height, Some(360));

        // If ffmpeg is installed, verify ffmpeg end-of-clip extraction directly too
        if has_ffmpeg() {
            let ff_frames = extract_keyframes_ffmpeg(&src_mp4, &[0.12, 1.00, 1.95], 512, Some(probed.duration_secs), None).unwrap();
            assert_eq!(ff_frames.len(), 3);
        }

        // Test downscaled 360p H.264 proxy transcoding
        let proxy = prepare_gemini_video_proxy_cancellable(&src_mp4, 360, None).unwrap();
        assert_eq!(proxy.mime_type, "video/mp4");
        assert!(proxy.byte_len > 256);
        let proxy_path = proxy._cleanup.as_ref().unwrap().0.clone();
        let proxy_probe = probe_video_item(&proxy_path);
        assert_eq!(proxy_probe.height, Some(360));
        drop(proxy);
        assert!(!proxy_path.exists());

        let _ = fs::remove_file(&src_mp4);
        let _ = fs::remove_file(&mf_proxy_tmp);
    }

    #[test]
    fn gemini_proxy_size_limit_and_cleanup() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let large = std::env::temp_dir().join(format!("test_large_clip_{}.mp4", std::process::id()));
        fs::File::create(&large).unwrap().set_len(GeminiPreparedVideo::INLINE_LIMIT + 1).unwrap();
        let proxy = GeminiPreparedVideo::from_proxy(TempFileGuard(large.clone())).unwrap();
        assert!(!proxy.fits_inline() && large.exists());
        assert!(rt.block_on(proxy.read_inline()).is_err());
        assert!(!large.exists());

        let original = std::env::temp_dir().join(format!("test_small_clip_{}.mp4", std::process::id()));
        fs::write(&original, b"small clip").unwrap();
        let video = GeminiPreparedVideo::open(&original, "video/mp4").unwrap();
        assert!(video.fits_inline());
        assert_eq!(rt.block_on(video.read_inline()).unwrap(), b"small clip");
        assert_eq!(fs::read(&original).unwrap(), b"small clip");
        fs::remove_file(original).unwrap();
    }

    #[test]
    fn test_scan_sony_xml_utf8_char_boundary_and_qt_data_and_tz_and_malformed_boxes() {
        // 1. RS-MEDIA-1: invalid UTF-8 and multi-byte UTF-8 straddling byte cutoffs (48 / 160 / 256)
        let mut raw = Vec::new();
        raw.extend_from_slice(b"<CreationDate");
        raw.resize(raw.len() + 145, b' ');
        raw.extend_from_slice(&[0xFF, 0xFE, 0x80, 0xE4, 0xB8, 0xAD]); // U+FFFD x3 + '中' straddling 160
        raw.extend_from_slice(b" value=\"2024-10-31T17:39:31Z\"/>");
        raw.extend_from_slice(b"<Device ");
        raw.resize(raw.len() + 246, b' ');
        raw.extend_from_slice("中文测试".as_bytes()); // multi-byte UTF-8 straddling 256
        raw.extend_from_slice(b"DJI Mini");
        raw.extend_from_slice(&[0xFF; 45]); // invalid bytes straddling +48 cutoff
        let mut meta = VideoMetadata::default();
        scan_sony_xml_and_device_hints(&raw, &mut meta);
        assert!(meta.camera.as_deref().unwrap_or("").starts_with("DJI Mini"));

        // 2. RS-MEDIA-14: QuickTime data atom UTF-8 (type 1), UTF-16BE (type 2), and skip binary (type 0/21)
        let make_data_atom = |dtype: u32, payload: &[u8]| -> Vec<u8> {
            let mut a = Vec::new();
            a.extend_from_slice(&((16 + payload.len()) as u32).to_be_bytes());
            a.extend_from_slice(b"data");
            a.extend_from_slice(&dtype.to_be_bytes());
            a.extend_from_slice(&0u32.to_be_bytes());
            a.extend_from_slice(payload);
            a
        };
        assert_eq!(decode_qt_data_payload(&make_data_atom(1, b"Sony A7M4")).as_deref(), Some("Sony A7M4"));
        let utf16be: Vec<u8> = "索尼相机".encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
        assert_eq!(decode_qt_data_payload(&make_data_atom(2, &utf16be)).as_deref(), Some("索尼相机"));
        assert!(decode_qt_data_payload(&make_data_atom(21, &[0, 1, 2, 3])).is_none());

        // 3. RS-MEDIA-14: format_video_iso_timestamp parses explicit ±HH:MM and ±HHMM offsets
        let z_res = format_video_iso_timestamp("2024-06-01T12:00:00Z", true).unwrap();
        let plus_zero = format_video_iso_timestamp("2024-06-01T12:00:00+00:00", true).unwrap();
        let plus_eight = format_video_iso_timestamp("2024-06-01T20:00:00+08:00", true).unwrap();
        let minus_five = format_video_iso_timestamp("2024-06-01T07:00:00-0500", true).unwrap();
        assert_eq!(z_res, plus_zero);
        assert_eq!(z_res, plus_eight);
        assert_eq!(z_res, minus_five);

        // 4. RS-MEDIA-4: malformed 64-bit MP4 box sizes at off > 0 never overflow or panic
        let mut bad_container = Vec::new();
        bad_container.extend_from_slice(&16u32.to_be_bytes());
        bad_container.extend_from_slice(b"ftyp");
        bad_container.extend_from_slice(b"isom\0\0\0\0");
        bad_container.extend_from_slice(&1u32.to_be_bytes());
        bad_container.extend_from_slice(b"moov");
        bad_container.extend_from_slice(&(u64::MAX - 2).to_be_bytes());
        let mut dur = None;
        let mut dims = None;
        parse_mp4_container(&bad_container, 0, &mut dur, &mut dims);
        assert!(dur.is_none());
        let bad_path = std::env::temp_dir().join(format!("test_bad_box_{}.mp4", std::process::id()));
        fs::write(&bad_path, &bad_container).unwrap();
        assert!(probe_mp4_boxes(&bad_path).is_none());
        let _ = read_video_metadata_fast(&bad_path);
        let _ = fs::remove_file(&bad_path);

        // 5. RS-MEDIA-10: import_tag_scope_file rejects disallowed extensions
        let disallowed = std::env::temp_dir().join(format!("test_scope_reject_{}.exe", std::process::id()));
        fs::write(&disallowed, b"MZ").unwrap();
        assert!(import_tag_scope_file(disallowed.to_string_lossy().into_owned()).is_err());
        let _ = fs::remove_file(&disallowed);
    }

    #[test]
    fn test_read_video_metadata_fast_sony_xml_and_mvhd() {
        let mut mvhd_body = vec![0u8; 100];
        // QuickTime creation_time = 2024-05-22 14:25:31 UTC => Unix 1716387931 + 2082844800 = 3799232731
        let qt_ctime: u32 = 3_799_232_731;
        mvhd_body[4..8].copy_from_slice(&qt_ctime.to_be_bytes());
        mvhd_body[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd_body[16..20].copy_from_slice(&12_000u32.to_be_bytes());

        let mut tkhd_body = vec![0u8; 84];
        tkhd_body[76..80].copy_from_slice(&(3840u32 << 16).to_be_bytes());
        tkhd_body[80..84].copy_from_slice(&(2160u32 << 16).to_be_bytes());

        let mut trak = Vec::new();
        trak.extend_from_slice(&((8 + tkhd_body.len()) as u32).to_be_bytes());
        trak.extend_from_slice(b"tkhd");
        trak.extend_from_slice(&tkhd_body);

        let mut moov_inner = Vec::new();
        moov_inner.extend_from_slice(&((8 + mvhd_body.len()) as u32).to_be_bytes());
        moov_inner.extend_from_slice(b"mvhd");
        moov_inner.extend_from_slice(&mvhd_body);
        moov_inner.extend_from_slice(&((8 + trak.len()) as u32).to_be_bytes());
        moov_inner.extend_from_slice(b"trak");
        moov_inner.extend_from_slice(&trak);

        let xml_tail = br#"<NonRealTimeMeta><CreationDate value="2024-10-31T17:39:31+08:00"/><Device manufacturer="Sony" modelName="ILME-FX3"/></NonRealTimeMeta>"#;
        let mut uuid_box = Vec::new();
        uuid_box.extend_from_slice(&((8 + xml_tail.len()) as u32).to_be_bytes());
        uuid_box.extend_from_slice(b"uuid");
        uuid_box.extend_from_slice(xml_tail);

        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&16u32.to_be_bytes());
        mp4.extend_from_slice(b"ftyp");
        mp4.extend_from_slice(b"XAVCmp42");
        mp4.extend_from_slice(&((8 + moov_inner.len()) as u32).to_be_bytes());
        mp4.extend_from_slice(b"moov");
        mp4.extend_from_slice(&moov_inner);
        mp4.extend_from_slice(&uuid_box);

        let tmp = std::env::temp_dir().join(format!("test_vid_meta_{}.mp4", std::process::id()));
        fs::write(&tmp, &mp4).unwrap();
        let meta = read_video_metadata_fast(&tmp);
        let _ = fs::remove_file(&tmp);

        assert_eq!(meta.camera.as_deref(), Some("Sony ILME-FX3"));
        assert_eq!(meta.date_taken.as_deref(), Some("2024-10-31 17:39:31"));
        assert_eq!(meta.width, Some(3840));
        assert_eq!(meta.height, Some(2160));
        assert!(normalize_video_device_label("Lavf58.29.100").is_none());
        assert_eq!(normalize_video_device_label("DJIAction2").as_deref(), Some("DJI Action 2"));
    }

    #[test]
    fn test_mp4_1000_nested_boxes_recursion_limit_and_mvhd_v1_bounds() {
        fn wrap_box(tag: &[u8; 4], payload: Vec<u8>) -> Vec<u8> {
            let mut out = Vec::with_capacity(8 + payload.len());
            out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(&payload);
            out
        }

        // 1. A2-RS-MEDIA-2: 1000 deeply nested trak / udta / meta boxes never overflow stack
        let mut tkhd_body = vec![0u8; 84];
        tkhd_body[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd_body[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
        let mut nested_trak = wrap_box(b"tkhd", tkhd_body);
        for _ in 0..1000 {
            nested_trak = wrap_box(b"trak", nested_trak);
        }

        let mut dur = None;
        let mut dims = None;
        parse_mp4_container(&nested_trak, 0, &mut dur, &mut dims);
        assert!(dims.is_none());

        let mut meta = VideoMetadata::default();
        let mut scan = Mp4MetaScan::default();
        let mut nested_meta = wrap_box(b"\xA9mak", b"Sony".to_vec());
        for i in 0..1000 {
            let tag = match i % 3 {
                0 => b"udta",
                1 => b"trak",
                _ => b"meta",
            };
            if tag == b"meta" {
                let mut full_payload = vec![0u8; 4];
                full_payload.extend_from_slice(&nested_meta);
                nested_meta = wrap_box(tag, full_payload);
            } else {
                nested_meta = wrap_box(tag, nested_meta);
            }
        }
        parse_mp4_metadata_container(&nested_meta, 0, &mut meta, &mut scan);
        assert!(scan.make.is_none());

        let nested_mp4 = [wrap_box(b"ftyp", b"isom\0\0\0\0".to_vec()), wrap_box(b"moov", nested_trak)].concat();
        let nested_path = std::env::temp_dir().join(format!("test_nested_1000_{}.mp4", std::process::id()));
        fs::write(&nested_path, &nested_mp4).unwrap();
        assert!(probe_mp4_boxes(&nested_path).is_none());
        let _ = read_video_metadata_fast(&nested_path);
        let _ = fs::remove_file(&nested_path);

        // 2. A2-RS-MEDIA-3: mvhd v1 extreme creation_time values never overflow tm_year + 1900 or panic
        let build_mvhd_v1_mp4 = |ctime: u64| -> Vec<u8> {
            let mut mvhd_body = vec![0u8; 32];
            mvhd_body[0] = 1; // version 1
            mvhd_body[4..12].copy_from_slice(&ctime.to_be_bytes());
            mvhd_body[20..24].copy_from_slice(&1000u32.to_be_bytes());
            mvhd_body[24..32].copy_from_slice(&5000u64.to_be_bytes());
            let moov = wrap_box(b"moov", wrap_box(b"mvhd", mvhd_body));
            [wrap_box(b"ftyp", b"isom\0\0\0\0".to_vec()), moov].concat()
        };

        let extreme_ctimes = [
            0u64,
            100u64,
            (631_152_000u64 + 2_082_844_800) - 86_401,
            (4_102_444_800u64 + 2_082_844_800) + 86_401,
            ((i32::MAX as u64).saturating_sub(1970)) * 31_536_000 + 2_082_844_800,
            i64::MAX as u64,
            u64::MAX,
        ];
        let ext_path = std::env::temp_dir().join(format!("test_mvhd_v1_extreme_{}.mp4", std::process::id()));
        for ctime in extreme_ctimes {
            fs::write(&ext_path, build_mvhd_v1_mp4(ctime)).unwrap();
            let m = read_video_metadata_fast(&ext_path);
            assert!(m.date_taken.is_none(), "expected None for extreme ctime={ctime}, got {:?}", m.date_taken);
        }
        // Valid mvhd v1 timestamp (2024-05-22 14:25:31 UTC)
        fs::write(&ext_path, build_mvhd_v1_mp4(1_716_387_931 + 2_082_844_800)).unwrap();
        let valid_meta = read_video_metadata_fast(&ext_path);
        assert!(valid_meta.date_taken.is_some());
        let _ = fs::remove_file(&ext_path);

        // 3. A2-RS-MEDIA-4: extra_dirs fallback finds tools when PATH is absent (e.g., Finder/Dock launch)
        let hb_dir = std::env::temp_dir().join(format!("test_homebrew_bin_{}", std::process::id()));
        let _ = fs::create_dir_all(&hb_dir);
        let dummy_exiftool = hb_dir.join("exiftool");
        fs::write(&dummy_exiftool, b"stub").unwrap();
        assert_eq!(
            find_tool_in_search_paths("exiftool", None, None, std::slice::from_ref(&hb_dir)),
            Some(dummy_exiftool.clone())
        );
        let _ = fs::remove_file(&dummy_exiftool);
        let _ = fs::remove_dir(&hb_dir);
    }
}
