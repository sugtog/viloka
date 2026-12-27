//! ディレクトリ直下から入力ファイルを選ぶ。GrADS のデータ本体は記述子から読む。
use anyhow::{Context, Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

type Entry = (PathBuf, (u64, u64));
type Listings = HashMap<PathBuf, Arc<Vec<Entry>>>;

/// 同じ入力の再構築では、最初に選んだファイルとその順序を保持する。
#[derive(Clone, Default)]
pub(crate) struct Snapshot(Arc<Mutex<Listings>>);

impl Snapshot {
    /// 追加が失敗した場合は、元の入力に新しい一覧を残さない。
    pub(crate) fn fork(&self) -> Self {
        Self(Arc::new(Mutex::new(self.0.lock().unwrap().clone())))
    }

    pub(super) fn entries(
        &self,
        path: &Path,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Option<Arc<Vec<Entry>>>> {
        let cached = self.0.lock().unwrap().get(path).cloned();
        if let Some(entries) = cached {
            for (file, id) in entries.iter() {
                check()?;
                let meta = fs::metadata(file).with_context(|| {
                    format!("入力ファイルを確認してください。{}", file.display())
                })?;
                ensure!(
                    (meta.dev(), meta.ino()) == *id,
                    "入力ファイルが置き換わりました。{}",
                    file.display()
                );
            }
            return Ok(Some(entries));
        }
        if !path.is_dir() {
            return Ok(None);
        }
        let entries = Arc::new(files(path, check)?);
        let entries = self
            .0
            .lock()
            .unwrap()
            .entry(path.to_owned())
            .or_insert(entries)
            .clone();
        Ok(Some(entries))
    }
}

pub(super) fn files(directory: &Path, check: &dyn Fn() -> Result<()>) -> Result<Vec<Entry>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(directory)? {
        check()?;
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with("._") || name.chars().any(char::is_control) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let known = matches!(
            ext.as_str(),
            "nc" | "nc3"
                | "nc4"
                | "cdf"
                | "netcdf"
                | "h5"
                | "hdf5"
                | "ctl"
                | "grib"
                | "grib1"
                | "grib2"
                | "grb"
                | "grb1"
                | "grb2"
        );
        if !known {
            // 拡張子がない NetCDF/GRIB も通常の読み取りと同じ先頭部分で判定する。
            let mut bytes = Vec::new();
            if fs::File::open(&path)
                .and_then(|f| f.take(256).read_to_end(&mut bytes))
                .is_err()
                || !(bytes.starts_with(b"CDF")
                    || bytes.starts_with(b"\x89HDF")
                    || bytes.windows(4).any(|tag| tag == b"GRIB"))
            {
                continue;
            }
        }
        files.push((path, (meta.dev(), meta.ino())));
    }
    files.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut seen = HashSet::new();
    files.retain(|(_, id)| seen.insert(*id));
    Ok(files)
}
