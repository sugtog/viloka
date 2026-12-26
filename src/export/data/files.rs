//! 時刻ラベルの暦で分割する。分割後の全ファイルと GrADS の対を一緒に確定する。
use super::{Grid, Save, Stamp};
use crate::{
    export::Split,
    model::Meta,
    view::{Format, View},
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    fs,
    io::ErrorKind,
    ops::Range,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};

fn key(t: Stamp, unit: Split) -> String {
    match unit {
        Split::Year => format!("{:04}", t.year),
        Split::Month => format!("{:04}{:02}", t.year, t.month),
        Split::Day => format!("{:04}{:02}{:02}", t.year, t.month, t.day),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> Result<PathBuf> {
    let mut name = path
        .file_stem()
        .context("保存ファイル名を確認してください")?
        .to_owned();
    name.push("_");
    name.push(suffix);
    name.push(".");
    name.push(
        path.extension()
            .context("保存ファイル名を確認してください")?,
    );
    Ok(path.with_file_name(name))
}

pub(super) fn groups(grid: &Grid, spec: &Save) -> Result<Vec<(Range<usize>, PathBuf)>> {
    let Some(unit) = spec.ranges.split else {
        return Ok(vec![(0..grid.nt(), spec.path.clone())]);
    };
    ensure!(!grid.times.is_empty(), "分割保存には時刻軸が必要です");
    let mut start = 0;
    let mut groups = vec![];
    for span in grid.times.chunk_by(|a, b| same_period(*a, *b, unit)) {
        let end = start + span.len();
        groups.push((start..end, with_suffix(&spec.path, &key(span[0], unit))?));
        start = end;
    }
    Ok(groups)
}

fn same_period(a: Stamp, b: Stamp, unit: Split) -> bool {
    a.year == b.year
        && (unit == Split::Year || a.month == b.month && (unit == Split::Month || a.day == b.day))
}

/// 別名を選ぶ場合も全期間で同じ共通名にそろえる。範囲外の同名ファイルには触れない。
pub(crate) fn alternative(spec: &Save, v: &View, m: &Meta) -> Result<Option<PathBuf>> {
    if spec.overwrite || spec.batch.is_some() {
        return Ok(None);
    }
    let Some(unit) = spec.ranges.split else {
        return crate::export::alternative(spec);
    };
    let (times, _) = super::axes::time(v, m, spec.ranges)?;
    ensure!(!times.is_empty(), "分割保存には時刻軸が必要です");
    let suffixes: Vec<_> = times
        .chunk_by(|a, b| same_period(*a, *b, unit))
        .map(|s| key(s[0], unit))
        .collect();
    crate::export::suggest(spec, |base| {
        for suffix in &suffixes {
            if crate::export::occupied(&with_suffix(base, suffix)?, spec.format)? {
                return Ok(true);
            }
        }
        Ok(false)
    })
}

/// 表示には共通名だけでなく先頭・末尾の実ファイル名を使う。
pub(crate) fn label(spec: &Save, v: &View, m: &Meta, path: &Path) -> Result<String> {
    let mut out = path.to_owned();
    let mut end = None;
    if let Some(unit) = spec.ranges.split {
        let (times, _) = super::axes::time(v, m, spec.ranges)?;
        let first = times.first().context("分割保存には時刻軸が必要です")?;
        out = with_suffix(path, &key(*first, unit))?;
        if let Some(last) = times.last()
            && !same_period(*first, *last, unit)
        {
            end = Some(with_suffix(path, &key(*last, unit))?);
        }
    }
    let mut label = out.display().to_string();
    if let Some(last) = end {
        label.push_str(" … ");
        label.push_str(&last.file_name().unwrap_or_default().to_string_lossy());
        if spec.format == Format::Grads {
            label.push_str(" (+ .dat)");
        }
    } else if spec.format == Format::Grads {
        label.push_str(" + ");
        label.push_str(
            &out.with_extension("dat")
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
        );
    }
    Ok(label)
}

pub(super) struct Pending {
    tmp: TempPath,
    path: PathBuf,
}

impl Pending {
    pub fn new(file: NamedTempFile, path: PathBuf) -> Result<Self> {
        file.as_file().sync_all()?;
        // 年月日が多くても、完了したファイルの記述子は開いたままにしない。
        Ok(Self {
            tmp: file.into_temp_path(),
            path,
        })
    }
}

fn existing(path: &Path, overwrite: bool) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => {
            ensure!(
                m.is_file(),
                "保存先は通常のファイルを指定してください。{}",
                path.display()
            );
            ensure!(
                overwrite,
                "同じ名前のファイルがあります。{}",
                path.display()
            );
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

struct Change {
    path: PathBuf,
    original: Option<PathBuf>,
    replacement: (u64, u64),
}

impl Change {
    fn undo(self) -> Result<()> {
        match self.path.symlink_metadata() {
            Ok(m) if (m.dev(), m.ino()) == self.replacement => fs::remove_file(&self.path)?,
            Err(e) if e.kind() == ErrorKind::NotFound => (),
            _ if self.original.is_none() => return Ok(()),
            _ => bail!("保存先のファイルが変更されました。{}", self.path.display()),
        }
        if let Some(original) = self.original {
            fs::rename(original, self.path)?;
        }
        Ok(())
    }
}

/// データ列・対の全書き出しが成功するまで既存ファイルを変更しない。
pub(super) fn publish(
    pending: Vec<Pending>,
    spec: &Save,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    for item in &pending {
        check()?;
        existing(&item.path, spec.overwrite)?;
    }
    let backup = if spec.overwrite {
        let dir = spec
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Some(
            tempfile::Builder::new()
                .prefix(".viloka-backup-")
                .tempdir_in(dir)?,
        )
    } else {
        None
    };
    let mut changes = Vec::new();
    let result = (|| -> Result<()> {
        for Pending { tmp, path } in pending {
            check()?;
            let m = fs::symlink_metadata(&tmp)?;
            let original = if let Some(dir) = &backup
                && existing(&path, true)?
            {
                let old = dir.path().join(changes.len().to_string());
                fs::rename(&path, &old)?;
                Some(old)
            } else {
                None
            };
            changes.push(Change {
                path: path.clone(),
                original,
                replacement: (m.dev(), m.ino()),
            });
            tmp.persist_noclobber(&path)?;
        }
        check()
    })();
    if let Err(error) = result {
        let mut failed = None;
        for change in changes.into_iter().rev() {
            if let Err(e) = change.undo() {
                failed = Some(e);
            }
        }
        if let Some(reason) = failed {
            if let Some(dir) = backup {
                return Err(reason).with_context(|| {
                    format!(
                        "元のデータを復元できません。退避先は {} です",
                        dir.keep().display()
                    )
                });
            }
            return Err(reason);
        }
        return Err(error);
    }
    Ok(())
}
