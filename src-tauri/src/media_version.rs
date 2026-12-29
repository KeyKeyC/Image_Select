//! Invalidate derived metadata and previews even when a camera reuses a path,
//! file size and modification time. Never hash an entire multi-GB video.
use std::collections::hash_map::DefaultHasher;
use std::fs::{File, Metadata};
use std::hash::{Hash, Hasher};
use std::io::{self, Read, Seek, SeekFrom};

#[cfg(windows)]
fn hash_identity(file: &File, _: &Metadata, hash: &mut DefaultHasher) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO,
    };

    let handle = HANDLE(file.as_raw_handle());
    let mut info = FILE_BASIC_INFO::default();
    let mut id = FILE_ID_INFO::default();
    // SAFETY: the borrowed handle stays open, and each output buffer matches
    // the queried information class and its exact size.
    unsafe {
        if GetFileInformationByHandleEx(
            handle,
            FileBasicInfo,
            (&raw mut info).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
        .is_err()
            || GetFileInformationByHandleEx(
                handle,
                FileIdInfo,
                (&raw mut id).cast(),
                size_of::<FILE_ID_INFO>() as u32,
            )
            .is_err()
        {
            return false;
        }
    }
    id.VolumeSerialNumber.hash(hash);
    id.FileId.Identifier.hash(hash);
    info.ChangeTime.hash(hash);
    // Coarse timestamps and filesystems without stable IDs need content samples.
    info.ChangeTime > 0 && info.ChangeTime % 100_000 != 0 && id.FileId.Identifier != [0; 16]
}

#[cfg(unix)]
fn hash_identity(_: &File, meta: &Metadata, hash: &mut DefaultHasher) -> bool {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()).hash(hash);
    meta.ino() != 0 && meta.ctime_nsec() % 10_000_000 != 0
}

#[cfg(not(any(windows, unix)))]
fn hash_identity(_: &File, _: &Metadata, _: &mut DefaultHasher) -> bool {
    false
}

const PREVIOUS_LIMIT: u64 = 256 * 1024;
pub(crate) const FULL_READ_LIMIT: u64 = 1024 * 1024;

fn sample(file: &mut File, size: u64, limit: u64, hash: &mut DefaultHasher) -> io::Result<()> {
    const BLOCK: u64 = 4096;
    let mut buf = [0; BLOCK as usize];
    if size <= limit {
        let mut remaining = size;
        while remaining > 0 {
            let n = remaining.min(BLOCK) as usize;
            file.read_exact(&mut buf[..n])?;
            hash.write(&buf[..n]);
            remaining -= n as u64;
        }
    } else {
        for offset in [0, (size - BLOCK) / 2, size - BLOCK] {
            file.seek(SeekFrom::Start(offset))?;
            file.read_exact(&mut buf)?;
            hash.write(&buf);
        }
    }
    Ok(())
}

fn version(path: &str) -> io::Result<String> {
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    meta.len().hash(&mut hash);
    meta.modified().ok().hash(&mut hash);
    meta.created().ok().hash(&mut hash);
    let precise = hash_identity(&file, &meta, &mut hash);
    if meta.len() <= PREVIOUS_LIMIT {
        sample(&mut file, meta.len(), PREVIOUS_LIMIT, &mut hash)?;
        return Ok(format!("{:016x}", hash.finish()));
    }
    // Rapid rewrites can have identical file IDs and timestamps even on NTFS.
    // Keep the v0.1.4 prefix for reading old receipt indexes only. New scans,
    // writes and previews always compare the complete, content-aware key.
    let mut previous = hash.clone();
    if !precise {
        sample(&mut file, meta.len(), PREVIOUS_LIMIT, &mut previous)?;
        if meta.len() > FULL_READ_LIMIT {
            return Ok(format!("{:016x}", previous.finish()));
        }
        file.rewind()?;
    }
    sample(&mut file, meta.len(), FULL_READ_LIMIT, &mut hash)?;
    Ok(format!("{:016x}{:016x}", previous.finish(), hash.finish()))
}

// A transient read error must not make a previously cached preview usable.
pub(crate) fn cache_key_for_file(path: &str) -> Result<String, String> {
    version(path).map_err(|e| format!("无法读取素材版本 {path}: {e}"))
}

// Keep the display source key stable for metadata and thumbnail caches. A paired
// RAW needs its own identity even when its size and timestamp have not changed.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct FileVersions {
    pub source_key: String,
    pub pair_key: Option<String>,
}

impl From<&crate::MediaItem> for FileVersions {
    fn from(item: &crate::MediaItem) -> Self {
        Self {
            source_key: item.source_key.clone(),
            pair_key: item.pair_key.clone(),
        }
    }
}

impl FileVersions {
    pub(crate) fn check(
        &self,
        jpg: Option<&str>,
        raw: Option<&str>,
        video: Option<&str>,
    ) -> Result<(), String> {
        if video.is_some() && (jpg.is_some() || raw.is_some()) {
            return Err("素材类型不一致，请重新扫描目录".into());
        }
        let primary = jpg.or(raw).or(video).ok_or("素材路径缺失")?;
        check_key(primary, &self.source_key)?;
        match (jpg.and(raw), self.pair_key.as_deref()) {
            (Some(path), Some(key)) => check_key(path, key),
            (None, None) => Ok(()),
            _ => Err("配对文件发生变化，请重新扫描目录".into()),
        }
    }

    pub(crate) fn raw_key(&self) -> &str {
        self.pair_key.as_deref().unwrap_or(&self.source_key)
    }
}

pub(crate) fn check_key(path: &str, expected: &str) -> Result<(), String> {
    let ordinary = std::fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && !crate::is_reparse_or_symlink(&m));
    if !ordinary || expected.is_empty() || cache_key_for_file(path)? != expected {
        return Err(format!("素材已变更，请重新扫描目录。{path}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn equal_identity_and_times_still_compare_the_entire_medium_file() {
        let path = std::env::temp_dir().join(format!("medium-{}.bin", std::process::id()));
        let mut data = vec![0; 620_000];
        let signature = |contents: &[u8]| {
            fs::write(&path, contents).unwrap();
            let mut h = DefaultHasher::new();
            sample(&mut File::open(&path).unwrap(), contents.len() as u64, FULL_READ_LIMIT, &mut h).unwrap();
            h.finish()
        };
        let original = signature(&data);
        data[433_111] = 7;
        assert_ne!(original, signature(&data));
        fs::remove_file(&path).unwrap();
    }
}
