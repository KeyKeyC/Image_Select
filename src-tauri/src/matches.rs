//! Local, advisory media matching. A visual score is never proof of equality.
//! Each exact match covers every source in the review unit, excluding sidecars.
use crate::{
    cache_key_for_file, decode_semaphore, ensure_thumbnail_sync, is_ext_in, is_reparse_or_symlink,
    meta_size_mtime, MediaItem, TaskCancelRegistry, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS,
};
use serde::{Deserialize, Serialize};
use std::collections::{hash_map::DefaultHasher, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Target {
    pub(crate) id: String,
    pub(crate) jpg_path: Option<String>,
    pub(crate) raw_path: Option<String>,
    pub(crate) video_path: Option<String>,
    file_size: u64,
    modified_ms: u64,
    source_key: String,
    pair_key: Option<String>,
}

impl From<MediaItem> for Target {
    fn from(m: MediaItem) -> Self {
        Self {
            id: m.id,
            jpg_path: m.jpg_path,
            raw_path: m.raw_path,
            video_path: m.video_path,
            file_size: m.file_size,
            modified_ms: m.modified_ms,
            source_key: m.source_key,
            pair_key: m.pair_key,
        }
    }
}

#[derive(Debug, Serialize)]
struct Hit {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    score: Option<u8>,
}

#[derive(Debug, Serialize, Default)]
pub(crate) struct Report {
    groups: Vec<Vec<Hit>>,
    checked: usize,
    skipped: usize,
    errors: Vec<String>,
}

impl Report {
    fn skip(&mut self, item: &Target, reason: String) {
        self.skipped += 1;
        if self.errors.len() < 5 {
            self.errors.push(format!("{} · {reason}", item.id));
        }
    }
}

#[derive(Serialize, Clone)]
pub(crate) struct Progress {
    current: usize,
    total: usize,
}

struct Job<'a> {
    stop: &'a AtomicBool,
    progress: &'a dyn Fn(Progress),
    last_update: Instant,
    total: usize,
}

impl Job<'_> {
    fn check(&self) -> Result<(), String> {
        if self.stop.load(Ordering::Relaxed) {
            Err("已取消查找".into())
        } else {
            Ok(())
        }
    }

    fn step(&mut self, current: usize) -> Result<(), String> {
        self.check()?;
        if current == 1
            || current == self.total
            || self.last_update.elapsed() >= Duration::from_millis(100)
        {
            (self.progress)(Progress {
                current,
                total: self.total,
            });
            self.last_update = Instant::now();
        }
        Ok(())
    }
}

#[derive(PartialEq, Eq)]
pub(crate) struct Source<'a> {
    pub(crate) path: &'a str,
    length: u64,
    pub(crate) version: String,
}

impl Target {
    fn slots(&self) -> [Option<&str>; 3] {
        [
            self.jpg_path.as_deref(),
            self.raw_path.as_deref(),
            self.video_path.as_deref(),
        ]
    }

    pub(crate) fn snapshot(&self) -> Result<Vec<Source<'_>>, String> {
        let mut sources = Vec::with_capacity(2);
        let mut total = 0u64;
        let mut latest = 0;
        for (slot, extensions) in self
            .slots()
            .into_iter()
            .zip([IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS])
        {
            let Some(path) = slot else { continue };
            let ext = Path::new(path)
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            if !is_ext_in(ext, extensions) {
                return Err("文件格式与素材类型不符".into());
            }
            let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
            if !meta.is_file() || meta.len() == 0 || is_reparse_or_symlink(&meta) {
                return Err("空文件、链接或非普通文件".into());
            }
            let (length, modified) = meta_size_mtime(&meta);
            total = total.checked_add(length).ok_or("文件过大")?;
            latest = latest.max(modified);
            sources.push(Source {
                path,
                length,
                version: cache_key_for_file(path)?,
            });
        }
        if sources.is_empty() || (self.video_path.is_some() && sources.len() != 1) {
            return Err("素材路径无效".into());
        }
        if total != self.file_size
            || latest != self.modified_ms
            || sources[0].version != self.source_key
            || sources.get(1).map(|s| s.version.as_str()) != self.pair_key.as_deref()
        {
            return Err("素材已变更，请重新扫描目录".into());
        }
        Ok(sources)
    }

    pub(crate) fn confirm(&self, sources: &[Source<'_>]) -> Result<(), String> {
        if self.snapshot()? != sources {
            return Err("处理期间素材发生变化".into());
        }
        Ok(())
    }

    fn hit(&self, score: Option<u8>) -> Hit {
        Hit {
            id: self.id.clone(),
            score,
        }
    }
}

// Size/slot partitioning avoids reading unique large videos. The streaming
// fingerprint is only a candidate index. Even collisions must pass byte checks.
fn fingerprint(files: &[Source<'_>], buf: &mut [u8], job: &Job<'_>) -> Result<u64, String> {
    let mut hash = DefaultHasher::new();
    for src in files {
        let mut file = File::open(src.path).map_err(|e| e.to_string())?;
        hash.write_u64(src.length);
        let mut remaining = src.length;
        while remaining > 0 {
            job.check()?;
            let take = remaining.min(buf.len() as u64) as usize;
            file.read_exact(&mut buf[..take])
                .map_err(|e| e.to_string())?;
            hash.write(&buf[..take]);
            remaining -= take as u64;
        }
    }
    Ok(hash.finish())
}

fn identical(
    a: &[Source<'_>],
    b: &[Source<'_>],
    left: &mut [u8],
    right: &mut [u8],
    job: &Job<'_>,
) -> Result<bool, String> {
    if a.len() != b.len() {
        return Ok(false);
    }
    for (one, two) in a.iter().zip(b) {
        if one.length != two.length {
            return Ok(false);
        }
        let mut x = File::open(one.path).map_err(|e| e.to_string())?;
        let mut y = File::open(two.path).map_err(|e| e.to_string())?;
        let mut remaining = one.length;
        while remaining > 0 {
            job.check()?;
            let take = remaining.min(left.len() as u64).min(right.len() as u64) as usize;
            x.read_exact(&mut left[..take]).map_err(|e| e.to_string())?;
            y.read_exact(&mut right[..take])
                .map_err(|e| e.to_string())?;
            if left[..take] != right[..take] {
                return Ok(false);
            }
            remaining -= take as u64;
        }
    }
    Ok(true)
}

fn exact(items: &[Target], job: &mut Job<'_>) -> Result<Report, String> {
    let mut report = Report::default();
    let key = |t: &Target| (t.file_size, t.slots().map(|s| s.is_some()));
    let mut counts = HashMap::new();
    for t in items {
        *counts.entry(key(t)).or_insert(0usize) += 1;
    }

    let mut buckets: HashMap<_, Vec<usize>> = HashMap::new();
    let mut groups: Vec<Vec<(usize, Vec<Source<'_>>)>> = Vec::new();
    let mut left = vec![0; 256 * 1024];
    let mut right = vec![0; left.len()];
    for (idx, t) in items.iter().enumerate() {
        job.check()?;
        let result = (|| -> Result<(), String> {
            let sources = t.snapshot()?;
            if counts[&key(t)] == 1 {
                return Ok(());
            }
            let digest = fingerprint(&sources, &mut left, job)?;
            let bucket = buckets.entry((key(t), digest)).or_default();
            for &index in bucket.iter() {
                let group = &mut groups[index];
                if identical(&group[0].1, &sources, &mut left, &mut right, job)? {
                    group.push((idx, sources));
                    return Ok(());
                }
            }
            bucket.push(groups.len());
            groups.push(vec![(idx, sources)]);
            Ok(())
        })();
        if let Err(err) = result {
            report.skip(t, err);
        }
        job.step(idx + 1)?;
    }

    for group in groups.into_iter().filter(|g| g.len() >= 2) {
        let mut hits = Vec::new();
        for (idx, sources) in group {
            job.check()?;
            let item = &items[idx];
            match item.confirm(&sources) {
                Ok(()) => hits.push(item.hit(None)),
                Err(err) => report.skip(item, err),
            }
        }
        if hits.len() >= 2 {
            report.groups.push(hits);
        }
    }
    report.checked = items.len() - report.skipped;
    Ok(report)
}

const GRID: u32 = 16;
struct Preview {
    colors: image::RgbImage,
    aspect: f32,
}

impl Preview {
    fn sample(img: &image::DynamicImage) -> Self {
        Self {
            colors: img
                .resize_exact(GRID, GRID, image::imageops::FilterType::Triangle)
                .to_rgb8(),
            aspect: img.width() as f32 / img.height().max(1) as f32,
        }
    }

    fn load(t: &Target) -> Result<Self, String> {
        let files = t.snapshot()?;
        let thumb = ensure_thumbnail_sync(files[0].path, t.jpg_path.is_none(), false)?;
        let bytes = fs::read(&thumb).map_err(|e| e.to_string())?;
        let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
        let oriented = crate::media::apply_exif_orientation(image, &bytes);
        let preview = Self::sample(&oriented);
        t.confirm(&files)?;
        Ok(preview)
    }

    // Blend coarse per-cell colour and local contrast. Contrast discounts a
    // small uniform exposure shift but penalizes differences in composition.
    fn score(&self, other: &Self) -> u8 {
        let mut color = 0f32;
        let mut edges = 0f32;
        let mut delta = [0f32; (GRID * GRID) as usize];
        for (i, (a, b)) in self.colors.pixels().zip(other.colors.pixels()).enumerate() {
            let [r, g, b] = std::array::from_fn(|c| a[c] as f32 - b[c] as f32);
            color += (r.abs() + g.abs() + b.abs()) / 3.;
            delta[i] = 0.299 * r + 0.587 * g + 0.114 * b;
            if i % GRID as usize != 0 {
                edges += (delta[i] - delta[i - 1]).abs();
            }
            if i >= GRID as usize {
                edges += (delta[i] - delta[i - GRID as usize]).abs();
            }
        }
        let mean_color = color / (GRID * GRID) as f32;
        let mean_edge = edges / (2 * GRID * (GRID - 1)) as f32;
        let aspect_gap = 1. - self.aspect.min(other.aspect) / self.aspect.max(other.aspect);
        (100. - mean_color * 0.46 - mean_edge * 0.36 - aspect_gap * 16.)
            .round()
            .clamp(0., 100.) as u8
    }
}

fn similar(items: &[Target], id: &str, minimum: u8, job: &mut Job<'_>) -> Result<Report, String> {
    let reference = items
        .iter()
        .find(|t| t.id == id && t.video_path.is_none())
        .ok_or("参考图必须是查找范围内的照片")?;
    let base = Preview::load(reference).map_err(|e| format!("无法读取参考图：{e}"))?;
    let mut report = Report::default();
    let mut matches = Vec::new();
    job.step(1)?;
    for (idx, t) in items
        .iter()
        .filter(|t| t.id != id && t.video_path.is_none())
        .enumerate()
    {
        job.check()?;
        match Preview::load(t) {
            Ok(other) => {
                let score = base.score(&other);
                if score >= minimum {
                    matches.push(t.hit(Some(score)));
                }
            }
            Err(err) => report.skip(t, err),
        }
        job.step(idx + 2)?;
    }
    reference.snapshot()?;
    if !matches.is_empty() {
        matches.sort_by_key(|hit| std::cmp::Reverse(hit.score));
        matches.insert(0, reference.hit(Some(100)));
        report.groups.push(matches);
    }
    report.checked = job.total - report.skipped;
    Ok(report)
}

pub(crate) fn search(
    items: &[Target],
    reference_id: Option<&str>,
    minimum: u8,
    stop: &AtomicBool,
    progress: &dyn Fn(Progress),
) -> Result<Report, String> {
    if !(70..=100).contains(&minimum) {
        return Err("最低相似度须为 70 到 100".into());
    }
    let mut seen = HashSet::new();
    if items
        .iter()
        .any(|t| t.id.trim().is_empty() || !seen.insert(&t.id))
    {
        return Err("素材 ID 为空或重复".into());
    }
    let total = items
        .iter()
        .filter(|t| reference_id.is_none() || t.video_path.is_none())
        .count();
    let mut job = Job {
        stop,
        progress,
        last_update: Instant::now(),
        total,
    };
    job.check()?;
    if let Some(id) = reference_id {
        similar(items, id, minimum, &mut job)
    } else {
        exact(items, &mut job)
    }
}

fn registry() -> &'static TaskCancelRegistry {
    static TASKS: OnceLock<TaskCancelRegistry> = OnceLock::new();
    TASKS.get_or_init(TaskCancelRegistry::new)
}

#[tauri::command]
pub(crate) async fn find_media_matches(
    items: Vec<Target>,
    reference_id: Option<String>,
    task_id: String,
    on_progress: tauri::ipc::Channel<Progress>,
) -> Result<Report, String> {
    if task_id.trim().is_empty() {
        return Err("缺少任务 ID".into());
    }
    let (stop, guard) = registry().register(Some(task_id));
    let permit = decode_semaphore()
        .acquire_owned()
        .await
        .map_err(|e| e.to_string())?;
    tauri::async_runtime::spawn_blocking(move || {
        let (_guard, _permit) = (guard, permit);
        search(&items, reference_id.as_deref(), 70, &stop, &|step| {
            let _ = on_progress.send(step);
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn cancel_media_matches(task_id: String) {
    if !task_id.trim().is_empty() {
        registry().cancel(Some(&task_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgb, RgbImage};
    use std::path::PathBuf;
    use std::sync::atomic::AtomicUsize;

    struct Samples(PathBuf);
    impl Samples {
        fn new() -> Self {
            static INDEX: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "image-select-查重-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos(),
                INDEX.fetch_add(1, Ordering::Relaxed),
            ));
            fs::create_dir(&dir).unwrap();
            Self(dir)
        }
        fn targets(&self) -> Vec<Target> {
            crate::scan_folders_sync(&[self.0.to_string_lossy().into_owned()], true)
                .unwrap()
                .into_iter()
                .map(Target::from)
                .collect()
        }
    }
    impl Drop for Samples {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn run(items: &[Target], reference: Option<&str>) -> Report {
        search(items, reference, 90, &AtomicBool::new(false), &|_| {}).unwrap()
    }

    #[test]
    fn exact_uses_all_slots_and_ignores_sidecars_and_review_metadata() {
        let s = Samples::new();
        fs::create_dir(s.0.join("副本")).unwrap();
        for stem in ["甲", "副本/乙", "丙", "单张"] {
            fs::write(s.0.join(format!("{stem}.jpg")), b"JPEGbytes").unwrap();
            if stem != "单张" {
                let raw = if stem == "丙" {
                    b"different"
                } else {
                    b"identical"
                };
                fs::write(s.0.join(format!("{stem}.arw")), raw).unwrap();
            }
        }
        let mut items = s.targets();
        assert_eq!(items.len(), 4);
        fs::write(s.0.join("甲.xmp"), "only one sidecar").unwrap();
        items.reverse();
        let r = run(&items, None);
        assert_eq!((r.checked, r.skipped, r.groups.len()), (4, 0, 1));
        let group = &r.groups[0];
        assert_eq!(group.len(), 2);
        assert!(group.iter().any(|h| h.id.ends_with("|甲")));
        assert!(group.iter().any(|h| h.id.ends_with("|乙")));
        assert!(group.iter().all(|h| h.score.is_none()));
        assert_eq!(
            fs::read_to_string(s.0.join("甲.xmp")).unwrap(),
            "only one sidecar"
        );
    }

    #[test]
    fn videos_check_even_the_last_block_and_do_not_match_stills() {
        let s = Samples::new();
        let mut data = vec![1; 524_289];
        for name in ["a.mp4", "b.mov", "c.jpg"] {
            fs::write(s.0.join(name), &data).unwrap();
        }
        *data.last_mut().unwrap() = 2;
        fs::write(s.0.join("d.mp4"), &data).unwrap();
        let items = s.targets();
        let r = run(&items, None);
        assert_eq!(r.groups.len(), 1);
        assert_eq!(r.groups[0].len(), 2);
        assert!(r.groups[0]
            .iter()
            .all(|h| h.id.contains("|a|") || h.id.contains("|b|")));
        let first = items
            .iter()
            .find(|t| t.id.contains("|a|"))
            .unwrap()
            .snapshot()
            .unwrap();
        let last = items
            .iter()
            .find(|t| t.id.contains("|d|"))
            .unwrap()
            .snapshot()
            .unwrap();
        let job = Job {
            stop: &AtomicBool::new(false),
            progress: &|_| {},
            last_update: Instant::now(),
            total: 2,
        };
        assert!(!identical(&first, &last, &mut [0; 1024], &mut [0; 1024], &job).unwrap());
    }

    #[test]
    fn missing_changed_empty_or_cancelled_sources_are_never_reported_as_copies() {
        let s = Samples::new();
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            fs::write(s.0.join(name), b"abc").unwrap();
        }
        fs::write(s.0.join("empty.jpg"), []).unwrap();
        let items = s.targets();
        fs::write(s.0.join("a.jpg"), b"xyz").unwrap();
        fs::remove_file(s.0.join("b.jpg")).unwrap();
        let r = run(&items, None);
        assert!(r.groups.is_empty());
        assert_eq!((r.skipped, r.checked), (3, 1));
        let stop = AtomicBool::new(false);
        assert!(search(&items, None, 90, &stop, &|_| stop
            .store(true, Ordering::Relaxed))
        .is_err());
        assert!(search(&items, None, 90, &stop, &|_| panic!()).is_err());
        let (one, _guard) = registry().register(Some("match-1".into()));
        let (two, _guard2) = registry().register(Some("match-2".into()));
        cancel_media_matches("match-1".into());
        assert!(one.load(Ordering::Relaxed) && !two.load(Ordering::Relaxed));
    }

    fn pattern(scale: u32, exposure: u8, flip: bool) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(120 * scale, 80 * scale, |x, y| {
            let red = if (x < 60 * scale) ^ flip { 200 } else { 20 };
            Rgb([red + exposure, (y / scale) as u8 * 2 + exposure, 220 - red])
        }))
    }

    #[test]
    fn visual_score_is_symmetric_and_robust_to_small_exposure_and_scale_changes() {
        let a = Preview::sample(&pattern(2, 0, false));
        let b = Preview::sample(&pattern(1, 6, false));
        let c = Preview::sample(&pattern(1, 0, true));
        assert_eq!(a.score(&a), 100);
        assert_eq!(a.score(&b), b.score(&a));
        assert!(a.score(&b) >= 95 && a.score(&b) < 100);
        assert!(a.score(&c) < 70);
    }

    #[test]
    fn visual_search_orders_candidates_excludes_videos_and_reports_decode_errors() {
        let s = Samples::new();
        for (file, img) in [
            ("原.png", pattern(2, 0, false)),
            ("近.png", pattern(1, 6, false)),
            ("同.png", pattern(2, 0, false)),
            ("异.png", pattern(1, 0, true)),
        ] {
            img.save(s.0.join(file)).unwrap();
        }
        fs::write(s.0.join("bad.jpg"), b"not a photo").unwrap();
        fs::write(s.0.join("skip.mp4"), b"not a photo").unwrap();
        let items = s.targets();
        let id = &items.iter().find(|t| t.id.ends_with("|原")).unwrap().id;
        let r = run(&items, Some(id));
        assert_eq!((r.checked, r.skipped), (4, 1), "{r:?}");
        assert_eq!(r.groups[0].len(), 3);
        assert_eq!(&r.groups[0][0].id, id);
        assert!(r.groups[0][1].id.ends_with("|同"));
        assert!(r.groups[0][2].id.ends_with("|近"));
        let stop = AtomicBool::new(false);
        assert!(search(&items, Some("missing"), 90, &stop, &|_| {}).is_err());
        assert!(search(&items, Some(id), 101, &stop, &|_| {}).is_err());
        assert_eq!(
            search(&items, Some(id), 100, &stop, &|_| {})
                .unwrap()
                .groups[0]
                .len(),
            2
        );
    }
}
