//! 更新と削除の対象は、実行中の vl と一致する導入記録があるものに限る。
use anyhow::{Context, Result, ensure};
use std::{
    env,
    fs::{self, File, TryLockError},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
};
use viloka::config::Config;

mod path;
mod state;

const UNMANAGED: &str = "Viloka の導入記録と実行ファイルが一致しません";
const CHANGED: &str = "処理中に導入先のファイルが変更されました";

pub fn checksum(tool: &str, args: &[&str], file: &Path) -> Result<String> {
    let out = Command::new(tool)
        .args(args)
        .stdin(File::open(file)?)
        .output()
        .context(tool.to_owned())?;
    ensure!(
        out.status.success(),
        "{tool}: {}",
        String::from_utf8_lossy(&out.stderr).trim()
    );
    Ok(String::from_utf8(out.stdout)?.trim_end().to_owned())
}

pub fn record_for(file: &Path) -> Result<String> {
    // install.sh と同じ導入記録。手動で置き換えた同名コマンドは上書きしない。
    Ok(format!("viloka-v1 {}\n", checksum("cksum", &[], file)?))
}

pub struct Installation {
    pub exe: PathBuf,
    pub receipt: PathBuf,
    // receipt をロックしたまま、処理の直前に対象の差し替えも確認する。
    lock: File,
    executable_id: (u64, u64),
    original: String,
}

fn id(meta: &fs::Metadata) -> (u64, u64) {
    (meta.dev(), meta.ino())
}

impl Installation {
    // 同じユーザーの別の導入先も設定を共有する。片方を残す場合は管理データを保つ。
    fn check_other(&self) -> Result<()> {
        let mut candidates = Vec::new();
        if let Some(home) = env::var_os("HOME") {
            candidates.push(PathBuf::from(home).join(".local/bin/vl"));
        }
        if let Some(path) = env::var_os("PATH") {
            candidates.extend(env::split_paths(&path).map(|dir| dir.join("vl")));
        }
        let current = self.exe.canonicalize()?;
        for candidate in candidates {
            let Ok(candidate) = candidate.canonicalize() else {
                continue;
            };
            if candidate == current || !candidate.ends_with("bin/vl") {
                continue;
            }
            let Some(prefix) = candidate.parent().and_then(Path::parent) else {
                continue;
            };
            let receipt = prefix.join("share/viloka/install.cksum");
            if candidate.is_file()
                && receipt.symlink_metadata().is_ok_and(|m| m.is_file())
                && let (Ok(record), Ok(expected)) =
                    (fs::read_to_string(receipt), record_for(&candidate))
                && record == expected
            {
                anyhow::bail!(
                    "別の Viloka が導入されています。設定を残すには --keep-data を指定してください。{}",
                    candidate.display()
                );
            }
        }
        Ok(())
    }

    pub fn lock() -> Result<Self> {
        let exe = env::current_exe()?;
        ensure!(exe.ends_with("bin/vl"), UNMANAGED);
        let prefix = exe.parent().and_then(Path::parent).context(UNMANAGED)?;
        let receipt = prefix.join("share/viloka/install.cksum");
        let binary = exe.symlink_metadata().context(UNMANAGED)?;
        ensure!(
            binary.is_file() && receipt.symlink_metadata().is_ok_and(|m| m.is_file()),
            UNMANAGED
        );
        // NFS でも排他ロックを取得できるように書き込み可能な状態で開く。
        let lock = File::options().read(true).write(true).open(&receipt)?;
        match lock.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => anyhow::bail!("ほかの更新または削除が実行中です"),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let original = fs::read_to_string(&receipt)?;
        ensure!(record_for(&exe)? == original, UNMANAGED);
        let installation = Self {
            exe,
            receipt,
            lock,
            executable_id: id(&binary),
            original,
        };
        installation.check_files()?;
        Ok(installation)
    }

    fn check_files(&self) -> Result<()> {
        let locked = id(&self.lock.metadata()?);
        ensure!(
            self.exe
                .symlink_metadata()
                .is_ok_and(|m| id(&m) == self.executable_id)
                && self
                    .receipt
                    .symlink_metadata()
                    .is_ok_and(|m| id(&m) == locked),
            CHANGED
        );
        Ok(())
    }

    pub fn verify(&self) -> Result<()> {
        self.check_files()?;
        ensure!(
            record_for(&self.exe)? == self.original
                && fs::read_to_string(&self.receipt)? == self.original,
            CHANGED
        );
        self.check_files()
    }

    fn prepare_removal(&self) -> Result<tempfile::TempDir> {
        let share = self.receipt.parent().unwrap();
        let stage = tempfile::Builder::new()
            .prefix(".uninstall-")
            .tempdir_in(share)?;
        // SSH の設定を外す前に、導入記録とコマンド両方のディレクトリを確認する。
        tempfile::NamedTempFile::new_in(self.exe.parent().unwrap())?.close()?;
        self.verify()?;
        Ok(stage)
    }

    fn remove(&self, stage: tempfile::TempDir) -> Result<()> {
        let share = self.receipt.parent().unwrap();
        let saved = stage.path().join("install.cksum");
        self.verify()?;
        fs::rename(&self.receipt, &saved)?;
        if let Err(e) = fs::remove_file(&self.exe) {
            fs::rename(saved, &self.receipt)?;
            return Err(e.into());
        }
        stage.close()?;
        let _ = fs::remove_dir(share);
        Ok(())
    }
}

pub fn help() {
    if Config::messages_in_english() {
        println!(
            "Remove this installation, SSH display setup, settings, history, saved views and caches.\nUser input files and exported results are kept. Use --keep-data to retain settings and caches.\nUse --dry-run to preview without making changes."
        );
    } else {
        println!(
            "この端末の Viloka、SSH 自動表示、設定、履歴、保存した図の設定、キャッシュを削除します。\n入力データと書き出した結果は残します。設定やキャッシュを残す場合は --keep-data を指定します。\n--dry-run で削除対象だけを確認できます。"
        );
    }
}

pub fn uninstall(dry_run: bool, keep_data: bool) -> Result<()> {
    let en = Config::messages_in_english();
    let installation = Installation::lock()?;
    let exe = &installation.exe;
    if !keep_data {
        installation.check_other()?;
    }
    let state = (!keep_data).then(state::Purge::plan).transpose()?;
    let stage = (!dry_run)
        .then(|| installation.prepare_removal())
        .transpose()?;
    if dry_run {
        if en {
            println!(
                "Would remove {} and its installation record.",
                exe.display()
            );
        } else {
            println!("削除対象は {} とその導入記録です。", exe.display());
        }
    }
    // 解除に失敗した場合は実行ファイルと導入記録を残し、再実行できるようにする。
    viloka::ssh::uninstall(dry_run)?;
    path::clean(exe.parent().unwrap(), dry_run, en)?;
    if let Some(state) = state {
        state.apply(dry_run, en)?;
    }
    if let Some(stage) = stage {
        installation.remove(stage)?;
    }
    match (dry_run, en, keep_data) {
        (true, true, _) => println!("No changes made."),
        (true, false, _) => println!("変更はありません。"),
        (false, true, true) => println!("Uninstalled Viloka. Settings and caches were kept."),
        (false, false, true) => {
            println!("Viloka をアンインストールしました。設定とキャッシュは残しました。")
        }
        (false, true, false) => println!("Uninstalled Viloka and removed its managed data."),
        (false, false, false) => println!("Viloka と管理データをアンインストールしました。"),
    }
    Ok(())
}
