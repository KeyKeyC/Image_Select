//! A destination stem belongs to one shot, including all its extensions.
//! Snapshot each output directory once and reserve stems across this operation.
use crate::{is_ext_in, norm_slash_key, IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

#[derive(Default)]
pub(crate) struct OutputNames {
    directories: HashMap<String, Directory>,
}

#[derive(Default)]
pub(crate) struct Directory {
    existing: HashSet<String>,
    reserved: HashSet<String>,
    last_sequence: HashMap<String, usize>,
    numbered: HashMap<(String, u64), Vec<String>>,
}

impl OutputNames {
    pub fn at(&mut self, dir: &Path) -> &mut Directory {
        self.directories
            .entry(norm_slash_key(&dir.to_string_lossy()))
            .or_insert_with(|| Directory::read(dir))
    }
}

impl Directory {
    fn read(dir: &Path) -> Self {
        let mut result = Self::default();
        let Ok(entries) = fs::read_dir(dir) else {
            return result;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !ext.eq_ignore_ascii_case("xmp")
                && ![IMAGE_EXTS, RAW_EXTS, VIDEO_EXTS]
                    .iter()
                    .any(|exts| is_ext_in(ext, exts))
            {
                continue;
            }
            result.existing.insert(stem.to_lowercase());
            let Some((prefix, suffix)) = stem.rsplit_once('_') else {
                continue;
            };
            let Ok(number) = suffix.parse::<usize>() else {
                continue;
            };
            let last = result
                .last_sequence
                .entry(format!("{prefix}_"))
                .or_default();
            *last = (*last).max(number);
            if suffix.len() >= 4 && !ext.eq_ignore_ascii_case("xmp") {
                if let Ok(meta) = entry.metadata() {
                    result
                        .numbered
                        .entry((ext.to_lowercase(), meta.len()))
                        .or_default()
                        .push(stem.to_owned());
                }
            }
        }
        result
    }

    pub fn reserved(&self, stem: &str) -> bool {
        self.reserved.contains(&stem.to_lowercase())
    }

    pub fn occupied(&self, stem: &str) -> bool {
        self.reserved(stem) || self.existing.contains(&stem.to_lowercase())
    }

    pub fn reserve(&mut self, stem: &str) {
        self.reserved.insert(stem.to_lowercase());
    }

    pub fn last_sequence(&self, prefix: &str) -> usize {
        self.last_sequence.get(prefix).copied().unwrap_or(0)
    }

    pub fn numbered_candidates<'a>(
        &'a self,
        ext: &str,
        size: u64,
        prefix: &'a str,
    ) -> impl Iterator<Item = &'a String> {
        self.numbered
            .get(&(ext.to_lowercase(), size))
            .into_iter()
            .flatten()
            .filter(move |stem| {
                stem.strip_prefix(prefix)
                    .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            })
    }
}
