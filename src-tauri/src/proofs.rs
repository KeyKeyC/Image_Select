//! Offline proofs. The outbound files contain rendered pixels, never paths or sidecars.
//! The private index binds each displayed number to the versions of *both* files.
use crate::matches::{Source, Target};
use crate::{decode_semaphore, ensure_thumbnail_sync, is_reparse_or_symlink, library, media};
use image::imageops::FilterType;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::{InvokeBody, Request, Response};

const MAX_PHOTOS: usize = 1000;
const MAX_ALBUM: usize = 300;
const TEMPLATE: &str = include_str!("proof_gallery.html");

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Stamp {
    key: String,
    pair: Option<String>,
}

impl Stamp {
    fn from_sources(files: &[Source<'_>]) -> Self {
        Self {
            key: files[0].version.clone(),
            pair: files.get(1).map(|file| file.version.clone()),
        }
    }

    fn valid(&self) -> bool {
        let hex = |s: &str| matches!(s.len(), 16 | 32) && s.bytes().all(|b| b.is_ascii_hexdigit());
        hex(&self.key) && self.pair.as_deref().is_none_or(hex)
    }

    fn matches_receipt(&self, current: &Self) -> bool {
        let same = |old: &str, now: &str| {
            old == now || (old.len() == 16 && now.len() == 32 && now.starts_with(old))
        };
        same(&self.key, &current.key)
            && match (&self.pair, &current.pair) {
                (Some(old), Some(now)) => same(old, now),
                (None, None) => true,
                _ => false,
            }
    }
}

#[derive(Deserialize)]
pub(crate) struct Options {
    code: String,
    title: String,
    dark: bool,
    names: bool,
    // One image per part for a gallery. Each contact sheet holds several images.
    per_page: usize,
    quota: usize,
}

struct Export {
    options: Options,
    dest: PathBuf,
    targets: Vec<Target>,
    stamps: Vec<Stamp>,
    parts: Vec<Vec<u8>>,
    bytes: usize,
}

// Serialize one desktop export. No filesystem output until explicit commit.
static ACTIVE: Mutex<Option<Export>> = Mutex::new(None);

fn check_code(code: &str) -> Result<(), String> {
    if code.len() != 10
        || !code
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
    {
        return Err("无效的选片册编号".into());
    }
    Ok(())
}

// Reserve only our own directory + page filename combination. Opening the
// album directory itself still lets a photographer check the rendered sheets.
pub(crate) fn nested_sheet(root: &Path, path: &Path, name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("IS-")
        .and_then(|s| s.strip_suffix(".jpg"))
    else {
        return false;
    };
    let Some((code, number)) = stem.split_once('-') else {
        return false;
    };
    let Some(parent) = path.parent().filter(|p| *p != root) else {
        return false;
    };
    number.len() == 3
        && number.bytes().all(|b| b.is_ascii_digit())
        && number
            .parse::<usize>()
            .is_ok_and(|n| (1..=MAX_PHOTOS.div_ceil(12)).contains(&n))
        && check_code(code).is_ok()
        && parent
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.strip_prefix("ImageSelect-"))
            == Some(code)
}

fn io(err: std::io::Error) -> String {
    err.to_string()
}

fn checked_dir(path: &Path) -> Result<PathBuf, String> {
    if !path.is_absolute() || crate::tail_has_non_normal(path) {
        return Err("请选择已存在的绝对目录".into());
    }
    let meta = fs::symlink_metadata(path).map_err(io)?;
    if is_reparse_or_symlink(&meta) || !meta.is_dir() {
        return Err("目标不是普通目录，请选择其他文件夹".into());
    }
    fs::canonicalize(path).map_err(io)
}

fn private_index(data: &Path, code: &str) -> Result<PathBuf, String> {
    check_code(code)?;
    let root = checked_dir(data)?;
    let indexes = root.join("proofs");
    fs::create_dir_all(&indexes).map_err(io)?;
    let dir = checked_dir(&indexes)?;
    if dir.parent() != Some(root.as_path()) {
        return Err("本机选片索引目录无效".into());
    }
    Ok(dir.join(format!("{code}.json")))
}

impl Export {
    fn new(options: Options, dest: &Path, targets: Vec<Target>) -> Result<Self, String> {
        check_code(&options.code)?;
        let mut ids = HashSet::new();
        if targets.is_empty()
            || targets.len() > MAX_PHOTOS
            || !matches!(options.per_page, 1 | 12 | 20 | 30)
            || (options.per_page == 1 && targets.len() > MAX_ALBUM)
            || options.title.chars().count() > 60
            || options.quota > targets.len()
            || targets
                .iter()
                .any(|t| t.id.is_empty() || !ids.insert(&t.id) || t.video_path.is_some())
        {
            return Err("选片册仅支持照片，请检查范围、张数与版式".into());
        }
        Ok(Self {
            options,
            dest: checked_dir(dest)?,
            targets,
            stamps: Vec::new(),
            parts: Vec::new(),
            bytes: 0,
        })
    }

    fn target(&self, index: usize) -> Result<Target, String> {
        if self.stamps.len() != index || index / self.options.per_page != self.parts.len() {
            return Err("预览顺序已变化，请重新导出".into());
        }
        self.targets
            .get(index)
            .cloned()
            .ok_or_else(|| "照片编号超出范围".into())
    }

    fn append(&mut self, part: usize, jpeg: &[u8]) -> Result<(), String> {
        let per_page = self.options.per_page;
        if part != self.parts.len()
            || part >= self.targets.len().div_ceil(per_page)
            || self.stamps.len() != ((part + 1) * per_page).min(self.targets.len())
        {
            return Err("选片册页面顺序错误".into());
        }
        let limit = if per_page == 1 { 48 } else { 128 };
        if jpeg.len() > 8 * 1024 * 1024 || self.bytes + jpeg.len() > limit * 1024 * 1024 {
            return Err("文件过大，请缩小导出范围后分批导出".into());
        }
        let (w, h) = image::ImageReader::with_format(Cursor::new(jpeg), image::ImageFormat::Jpeg)
            .into_dimensions()
            .map_err(|_| "无效的 JPEG 预览")?;
        let edge = if per_page == 1 { 1280 } else { 4096 };
        if w == 0 || h == 0 || w > edge || h > edge || !jpeg.ends_with(&[0xff, 0xd9]) {
            return Err("选片册图片尺寸或格式无效".into());
        }
        self.bytes += jpeg.len();
        self.parts.push(jpeg.to_vec());
        Ok(())
    }

    fn gallery(&self, file: &mut File) -> Result<(), String> {
        let opts = &self.options;
        let (header, footer) = TEMPLATE
            .split_once("<!--FRAMES-->")
            .ok_or("缺少选片册模板")?;
        // User text is inserted last, only into text nodes. No substitution in JS.
        let header = header
            .replace("{{code}}", &opts.code)
            .replace("{{theme}}", if opts.dark { "dark" } else { "light" })
            .replace("{{quota}}", &opts.quota.to_string())
            .replace("{{title}}", &escape(&opts.title));
        file.write_all(header.as_bytes()).map_err(io)?;
        for (i, part) in self.parts.iter().enumerate() {
            let number = i + 1;
            let caption = if opts.names {
                let t = &self.targets[i];
                t.jpg_path
                    .as_deref()
                    .or(t.raw_path.as_deref())
                    .and_then(|p| Path::new(p).file_name())
                    .and_then(|name| name.to_str())
                    .map(escape)
                    .unwrap_or_default()
            } else {
                String::new()
            };
            let image = crate::ai::encode_base64(part);
            writeln!(file,
                r#"<article><button type="button" class="photo" aria-label="查看第 {number} 张"><img loading="lazy" decoding="async" alt="" src="data:image/jpeg;base64,{image}"></button><button type="button" class="pick" aria-pressed="false"><b>{number:04}</b><span>{caption}</span><i aria-hidden="true"></i></button></article>"#
            ).map_err(io)?;
        }
        file.write_all(footer.replace("{{code}}", &opts.code).as_bytes())
            .map_err(io)
    }

    fn commit(self, data: &Path) -> Result<Receipt, String> {
        let per_page = self.options.per_page;
        if self.stamps.len() != self.targets.len()
            || self.parts.len() != self.targets.len().div_ceil(per_page)
        {
            return Err("还有页面未完成，未交付任何文件".into());
        }
        verify(
            &self.targets,
            Some(&self.stamps),
            &(1..=self.targets.len()).collect::<Vec<_>>(),
        )?;
        if checked_dir(&self.dest)? != self.dest {
            return Err("导出目录发生变化".into());
        }
        let code = &self.options.code;
        let index = private_index(data, code)?;
        let dir = self.dest.join(format!("ImageSelect-{code}"));
        fs::create_dir(&dir).map_err(|e| format!("无法新建选片册目录，未覆盖已有文件。{e}"))?;
        let mut out = Output {
            dir,
            files: Vec::new(),
            success: false,
        };
        if per_page == 1 {
            let mut file = out.create(&format!("IS-{code}.html"))?;
            self.gallery(&mut file)?;
            file.sync_all().map_err(io)?;
        } else {
            for (i, part) in self.parts.iter().enumerate() {
                let mut file = out.create(&format!("IS-{code}-{:03}.jpg", i + 1))?;
                file.write_all(part).map_err(io)?;
                file.sync_all().map_err(io)?;
            }
        }
        let first = &out.files[0];
        let receipt = Receipt {
            path: crate::strip_win_extended_prefix(first.clone()),
            files: out.files.len(),
            bytes: out
                .files
                .iter()
                .map(|p| fs::metadata(p).map(|m| m.len()))
                .sum::<Result<u64, _>>()
                .map_err(io)?,
        };
        let json = serde_json::to_vec(&self.stamps).map_err(|e| e.to_string())?;
        let mut file = File::create_new(&index)
            .map_err(|e| format!("无法保存本机编号索引，请重新导出。{e}"))?;
        if let Err(err) = file.write_all(&json).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&index);
            return Err(io(err));
        }
        out.success = true;
        Ok(receipt)
    }
}

fn escape(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

// Roll back only our own exclusively created files, never recurse through an output folder.
struct Output {
    dir: PathBuf,
    files: Vec<PathBuf>,
    success: bool,
}

impl Output {
    fn create(&mut self, name: &str) -> Result<File, String> {
        if checked_dir(&self.dir)? != self.dir {
            return Err("导出子目录发生变化".into());
        }
        let path = self.dir.join(name);
        let file = File::create_new(&path).map_err(io)?;
        self.files.push(path);
        Ok(file)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if self.success || checked_dir(&self.dir).as_ref().ok() != Some(&self.dir) {
            return;
        }
        for path in &self.files {
            let _ = fs::remove_file(path);
        }
        let _ = fs::remove_dir(&self.dir);
    }
}

#[derive(Serialize, Debug)]
pub(crate) struct Receipt {
    path: String,
    files: usize,
    bytes: u64,
}

fn preview(t: &Target, large: bool) -> Result<(Stamp, Vec<u8>), String> {
    let files = t.snapshot()?;
    let path = files[0].path;
    let image = if large {
        crate::decode_oriented_display_image(t.jpg_path.as_deref(), t.raw_path.as_deref())?
    } else {
        let cached = ensure_thumbnail_sync(path, t.jpg_path.is_none(), false)?;
        let bytes = fs::read(cached).map_err(io)?;
        let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
        media::apply_exif_orientation(image, &bytes)
    };
    let edge = if large { 1280 } else { 520 };
    let rgb = if image.width().max(image.height()) > edge {
        image.resize(edge, edge, FilterType::Triangle).into_rgb8()
    } else {
        image.into_rgb8()
    };
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 92)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    t.confirm(&files)?;
    Ok((Stamp::from_sources(&files), jpeg))
}

fn load_index(data: &Path, code: &str) -> Result<Vec<Stamp>, String> {
    let path = private_index(data, code)?;
    let meta = fs::symlink_metadata(&path)
        .map_err(|_| "本机没有该册的编号记录，请核对册号或按文件名导入")?;
    if !meta.is_file() || is_reparse_or_symlink(&meta) || meta.len() > 1024 * 1024 {
        return Err("选片册索引无效".into());
    }
    let stamps: Vec<Stamp> =
        serde_json::from_reader(File::open(path).map_err(io)?).map_err(|_| "无法读取选片册索引")?;
    if stamps.is_empty() || stamps.len() > MAX_PHOTOS || !stamps.iter().all(Stamp::valid) {
        return Err("选片册编号记录不完整".into());
    }
    Ok(stamps)
}

fn verify(targets: &[Target], stamps: Option<&[Stamp]>, positions: &[usize]) -> Result<(), String> {
    if targets.is_empty()
        || targets.len() > 10_000
        || (stamps.is_some() && targets.len() != positions.len())
        || (stamps.is_none() && !positions.is_empty())
    {
        return Err("请检查回单中的照片数量".into());
    }
    for (i, target) in targets.iter().enumerate() {
        let versions = target.snapshot()?;
        if let Some(index) = stamps {
            let num = positions[i];
            if !num.checked_sub(1).and_then(|p| index.get(p))
                .is_some_and(|previous| previous.matches_receipt(&Stamp::from_sources(&versions)))
            {
                return Err(format!(
                    "第 {num} 项与原选片册不符，请重新核对文件及配对状态"
                ));
            }
        }
    }
    Ok(())
}

fn with_active<T>(
    code: &str,
    f: impl FnOnce(&mut Export) -> Result<T, String>,
) -> Result<T, String> {
    let mut guard = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    let job = guard
        .as_mut()
        .filter(|job| job.options.code == code)
        .ok_or("选片册导出已结束")?;
    f(job)
}

pub(crate) fn discard() {
    ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).take();
}

#[tauri::command]
pub(crate) async fn start_proof(
    options: Options,
    dest: String,
    targets: Vec<Target>,
) -> Result<(), String> {
    spawn_blocking(move || {
        let job = Export::new(options, Path::new(&dest), targets)?;
        let mut guard = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_some() {
            return Err("另一个选片册正在导出".into());
        }
        *guard = Some(job);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn proof_preview(code: String, index: usize) -> Result<Response, String> {
    let permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    spawn_blocking(move || {
        let _permit = permit;
        let (target, large) = with_active(&code, |job| {
            Ok((job.target(index)?, job.options.per_page == 1))
        })?;
        let (stamp, image) =
            preview(&target, large).map_err(|e| format!("第 {} 张预览失败。{e}", index + 1))?;
        with_active(&code, |job| {
            job.target(index)?;
            job.stamps.push(stamp);
            Ok(Response::new(image))
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn append_proof(request: Request<'_>) -> Result<(), String> {
    let header = |key: &str| {
        request
            .headers()
            .get(key)
            .and_then(|v| v.to_str().ok())
            .ok_or("缺少选片册标识")
    };
    let code = header("x-proof-code")?;
    let part = header("x-proof-part")?
        .parse::<usize>()
        .map_err(|_| "无效的页码")?;
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("缺少页面数据".into());
    };
    with_active(code, |job| job.append(part, bytes))
}

#[tauri::command]
pub(crate) async fn finish_proof(code: String, commit: bool) -> Result<Option<Receipt>, String> {
    let job = {
        let mut guard = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_none_or(|job| job.options.code != code) {
            return Err("选片册导出已结束".into());
        }
        guard.take().ok_or("选片册导出已结束")?
    };
    if !commit {
        return Ok(None);
    }
    spawn_blocking(move || job.commit(&library::app_data_dir_fallback()?).map(Some))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn proof_receipt(code: String) -> Result<Vec<Stamp>, String> {
    spawn_blocking(move || load_index(&library::app_data_dir_fallback()?, &code))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) async fn verify_proof_selection(
    targets: Vec<Target>,
    code: Option<String>,
    positions: Vec<usize>,
) -> Result<(), String> {
    spawn_blocking(move || {
        let index = code
            .map(|id| load_index(&library::app_data_dir_fallback()?, &id))
            .transpose()?;
        verify(&targets, index.as_deref(), &positions)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CODE: &str = "FC1234DC05";

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            static ID: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "proof-{}-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&path).unwrap();
            let dir = path.join("private");
            fs::create_dir(&dir).unwrap();
            for (i, name) in ["桃&花", "花园"].iter().enumerate() {
                RgbImage::from_pixel(48, 32, Rgb([10 + i as u8, 33, 68]))
                    .save(dir.join(format!("{name}.jpg")))
                    .unwrap();
            }
            fs::write(dir.join("桃&花.arw"), b"first raw").unwrap();
            Self(path)
        }

        fn targets(&self) -> Vec<Target> {
            let mut items: Vec<_> = crate::scan_folders_sync(
                &[self.0.join("private").to_string_lossy().into_owned()],
                true,
            )
            .unwrap()
            .into_iter()
            .map(Target::from)
            .collect();
            items.sort_by_key(|t| t.raw_path.is_none());
            assert_eq!(items.len(), 2);
            items
        }

        fn export(&self, per_page: usize) -> Export {
            let opts = Options {
                title: "测试 & </title><script>bad()</script>".into(),
                dark: true,
                names: false,
                code: CODE.into(),
                per_page,
                quota: 1,
            };
            Export::new(opts, &self.0, self.targets()).unwrap()
        }

        fn finished(&self, per_page: usize) -> Export {
            let mut export = self.export(per_page);
            for i in 0..2 {
                let (stamp, jpeg) = preview(&export.target(i).unwrap(), per_page == 1).unwrap();
                export.stamps.push(stamp);
                if per_page == 1 || i == 1 {
                    export.append(i / per_page, &jpeg).unwrap();
                }
            }
            export
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn html_escapes_user_text_and_hides_names_and_local_index() {
        let tmp = Temp::new();
        let receipt = tmp.finished(1).commit(&tmp.0).unwrap();
        assert_eq!(receipt.files, 1);
        let html = fs::read_to_string(&receipt.path).unwrap();
        assert_eq!(receipt.bytes, html.len() as u64);
        assert_eq!(html.matches("data:image/jpeg;base64,").count(), 2);
        assert_eq!(html.matches("<script>").count(), 1);
        assert!(!html.contains("桃") && !html.contains("private") && !html.contains("{{"));
        assert!(html.contains("&amp; &lt;/title&gt;"));
        let stamps = load_index(&tmp.0, CODE).unwrap();
        assert_eq!(stamps.len(), 2);
        assert!(stamps[0].pair.is_some());
        assert!(stamps[1].pair.is_none());
        assert!(!html.contains(&stamps[0].key));
        let targets = tmp.targets();
        verify(&targets, Some(&stamps), &[1, 2]).unwrap();
        assert!(verify(&targets, Some(&stamps), &[2, 1]).is_err());
        assert!(verify(&targets, Some(&stamps), &[0, 3]).is_err());
        assert!(verify(&targets, Some(&stamps), &[]).is_err());
        assert!(tmp.finished(1).commit(&tmp.0).is_err());
        assert_eq!(fs::read_to_string(receipt.path).unwrap(), html);
    }

    #[test]
    fn old_album_identifiers_work_without_truncating_new_receipts() {
        let tmp = Temp::new();
        fs::write(tmp.0.join("private/桃&花.arw"), vec![4; 620_000]).unwrap();
        let job = tmp.finished(1);
        let mut old = job.stamps.clone();
        assert_eq!(old[0].pair.as_ref().unwrap().len(), 32);
        old[0].pair.as_mut().unwrap().truncate(16);
        assert!(old[0].valid());
        verify(&job.targets, Some(&old), &[1, 2]).unwrap();
        let mut other = job.stamps.clone();
        let pair = other[0].pair.as_mut().unwrap();
        let digit = if pair.ends_with('0') { "1" } else { "0" };
        pair.replace_range(31..32, digit);
        assert!(verify(&job.targets, Some(&other), &[1, 2]).is_err());
        old[0].pair = None;
        assert!(verify(&job.targets, Some(&old), &[1, 2]).is_err());
    }

    #[test]
    fn optional_caption_is_escaped_and_does_not_include_parent_path() {
        let tmp = Temp::new();
        let mut job = tmp.finished(1);
        job.options.names = true;
        let html = fs::read_to_string(job.commit(&tmp.0).unwrap().path).unwrap();
        assert!(html.contains("桃&amp;花.jpg"));
        assert!(!html.contains("private"));
    }

    #[test]
    fn changed_raw_invalidates_an_export_or_return_even_after_rescan() {
        let tmp = Temp::new();
        let job = tmp.finished(1);
        let stamps = job.stamps.clone();
        fs::write(tmp.0.join("private/桃&花.arw"), b"later raw").unwrap();
        let current = tmp.targets();
        assert_eq!(current[0].snapshot().unwrap()[0].version, stamps[0].key);
        assert!(verify(&current, Some(&stamps), &[1, 2]).is_err());
        assert!(job.commit(&tmp.0).is_err());
        assert!(!tmp.0.join(format!("ImageSelect-{CODE}")).exists());
        fs::remove_file(tmp.0.join("private/花园.jpg")).unwrap();
        assert!(verify(&current, None, &[]).is_err());
    }

    #[test]
    fn invalid_sequence_incomplete_output_and_cancellation_publish_nothing() {
        let tmp = Temp::new();
        let mut job = tmp.export(1);
        assert!(job.target(1).is_err());
        assert!(job.append(0, b"bad").is_err());
        let (stamp, jpeg) = preview(&job.target(0).unwrap(), true).unwrap();
        job.stamps.push(stamp);
        assert!(job.append(0, b"bad").is_err());
        assert!(job.append(1, &jpeg).is_err());
        job.append(0, &jpeg).unwrap();
        assert!(job.append(0, &jpeg).is_err());
        assert!(job.commit(&tmp.0).is_err());
        drop(tmp.finished(12));
        assert_eq!(fs::read_dir(&tmp.0).unwrap().count(), 1);
        let receipt = tmp.finished(12).commit(&tmp.0).unwrap();
        assert!(receipt.path.ends_with("-001.jpg"));
        assert_eq!(receipt.files, 1);
        image::open(receipt.path).unwrap();
    }

    #[test]
    fn recursive_scan_omits_its_own_sheets_but_keeps_siblings_and_directly_opened_pages() {
        let tmp = Temp::new();
        let sheet = tmp.finished(12).commit(&tmp.0).unwrap();
        let page = Path::new(&sheet.path);
        let dir = page.parent().unwrap();
        for name in [
            "camera.jpg",
            "IS-0000000000-001.jpg",
            "IS-FC1234DC05-000.jpg",
        ] {
            fs::copy(page, dir.join(name)).unwrap();
        }
        fs::copy(page, tmp.0.join(page.file_name().unwrap())).unwrap();
        let scan = |p: &Path| crate::scan_single_directory_sync(p.to_str().unwrap(), true).unwrap();
        let all = scan(&tmp.0);
        assert_eq!(all.len(), 6); // two originals + three siblings + a top-level copy
        assert!(!all.iter().any(|t| t.jpg_path.as_deref() == page.to_str()));
        let opened = scan(dir);
        assert_eq!(opened.len(), 4);
        assert!(opened
            .iter()
            .any(|t| t.jpg_path.as_deref() == page.to_str()));
    }

    #[test]
    fn invalid_codes_and_index_conflicts_do_not_overwrite_or_leave_partial_pages() {
        let tmp = Temp::new();
        for bad in [
            "",
            "../private",
            "1/../abcde",
            "FFFFFFFFFG",
            "abcdef1234",
            "01234567890",
        ] {
            assert!(load_index(&tmp.0, bad).is_err());
        }
        let index = private_index(&tmp.0, CODE).unwrap();
        fs::write(&index, b"broken index").unwrap();
        assert!(load_index(&tmp.0, CODE).is_err());
        assert!(tmp.finished(12).commit(&tmp.0).is_err());
        assert_eq!(fs::read(index).unwrap(), b"broken index");
        assert!(!tmp.0.join(format!("ImageSelect-{CODE}")).exists());
        let mut bad = tmp.export(1).options;
        bad.per_page = 0;
        assert!(Export::new(bad, &tmp.0, tmp.targets()).is_err());
    }
}
