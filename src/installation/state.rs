//! Viloka が管理する設定とキャッシュだけを列挙する。入力や任意の出力先はたどらない。
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Purge {
    files: BTreeMap<PathBuf, (u64, u64)>,
    dirs: BTreeSet<PathBuf>,
    other: BTreeSet<PathBuf>,
}

fn owned(meta: &fs::Metadata) -> bool {
    meta.uid() == unsafe { libc::geteuid() }
}

// ユーザーが指定した XDG ルートと既定の場所の両方を調べる。
fn roots(home: &Path, variable: &str, default: &str) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::from([home.join(default).join("viloka")]);
    if let Some(path) = env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        paths.insert(path.join("viloka"));
    }
    paths
}

fn hash_file(name: &str, suffix: &str) -> bool {
    name.strip_suffix(suffix)
        .is_some_and(|stem| stem.len() == 16 && stem.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn temporary(name: &str) -> bool {
    name.strip_prefix(".tmp")
        .is_some_and(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[derive(Clone, Copy)]
enum Kind {
    Config,
    State,
    Cache,
    Views,
    Netcdf,
    Arco,
    Http,
}

impl Kind {
    fn child(self, name: &str) -> Option<Self> {
        match (self, name) {
            (Self::Config, "views") => Some(Self::Views),
            (Self::Cache, "netcdf") => Some(Self::Netcdf),
            (Self::Cache, "arco-v1") => Some(Self::Arco),
            (Self::Cache, "arco-http-v1") => Some(Self::Http),
            _ => None,
        }
    }

    fn file(self, name: &str) -> bool {
        temporary(name)
            || match self {
                Self::Config => matches!(name, "config.toml" | "data.toml" | "cache.toml"),
                Self::State => matches!(name, "history" | "history.lock"),
                Self::Cache => {
                    matches!(name, "stats.lock" | "arco-v1.changes")
                        || hash_file(name, ".stats")
                        || hash_file(name, ".grib-index")
                }
                Self::Views => name.ends_with(".vlv"),
                Self::Netcdf => hash_file(name, ".header"),
                Self::Arco => name.starts_with("arco-") && name.ends_with(".vlc"),
                Self::Http => {
                    name == "until"
                        || matches!(name, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8")
                }
            }
    }
}

impl Purge {
    pub(super) fn plan() -> Result<Self> {
        let home = env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .context("HOME には絶対パスを指定してください")?;
        let mut plan = Self::default();
        for (variable, default, kind) in [
            ("XDG_CONFIG_HOME", ".config", Kind::Config),
            ("XDG_STATE_HOME", ".local/state", Kind::State),
            ("XDG_CACHE_HOME", ".cache", Kind::Cache),
        ] {
            for root in roots(&home, variable, default) {
                plan.scan(&root, kind)?;
            }
        }
        Ok(plan)
    }

    fn scan(&mut self, dir: &Path, kind: Kind) -> Result<()> {
        let meta = match fs::symlink_metadata(dir) {
            Ok(meta) => meta,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            meta.is_dir() && owned(&meta),
            "本人が所有する通常のディレクトリを確認してください。{}",
            dir.display()
        );
        self.dirs.insert(dir.to_owned());
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let meta = fs::symlink_metadata(&path)?;
            if let Some(child) = kind.child(&name) {
                self.scan(&path, child)?;
            } else if kind.file(&name) {
                ensure!(
                    (meta.is_file() || meta.is_symlink()) && owned(&meta),
                    "削除対象が変わりました。{}",
                    path.display()
                );
                self.files.insert(path, super::id(&meta));
            } else {
                // SSH は接続先の登録解除後に別途処理する。未知のファイルは残す。
                if !matches!(kind, Kind::Cache) || name != "ssh" {
                    self.other.insert(path);
                }
            }
        }
        Ok(())
    }

    pub(super) fn apply(&self, dry_run: bool, en: bool) -> Result<()> {
        for (file, &id) in &self.files {
            if en {
                println!(
                    "{} {}",
                    if dry_run { "Would remove" } else { "Remove" },
                    file.display()
                );
            } else {
                println!(
                    "{} {}",
                    if dry_run { "削除予定" } else { "削除" },
                    file.display()
                );
            }
            if !dry_run {
                let meta = fs::symlink_metadata(file)?;
                ensure!(
                    owned(&meta) && super::id(&meta) == id && (meta.is_file() || meta.is_symlink()),
                    "削除対象が変わりました。{}",
                    file.display()
                );
                fs::remove_file(file)?;
            }
        }
        // 子ディレクトリから削除する。未認識のファイルがあるディレクトリは残す。
        let mut dirs: Vec<_> = self.dirs.iter().collect();
        dirs.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in dirs {
            if dry_run {
                if en {
                    println!("Remove {} if empty", dir.display());
                } else {
                    println!("空になった場合は削除 {}", dir.display());
                }
            } else if let Err(e) = fs::remove_dir(dir)
                && e.kind() != ErrorKind::DirectoryNotEmpty
            {
                return Err(e.into());
            }
        }
        for path in self
            .other
            .iter()
            .filter(|p| !self.files.contains_key(*p) && !self.dirs.contains(*p))
        {
            if en {
                eprintln!("Keeping unrecognized entry: {}", path.display());
            } else {
                eprintln!("未確認の項目は残します。{}", path.display());
            }
        }
        Ok(())
    }
}
