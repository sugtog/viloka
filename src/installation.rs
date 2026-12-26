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

    fn remove(&self) -> Result<()> {
        let share = self.receipt.parent().unwrap();
        let stage = tempfile::Builder::new()
            .prefix(".uninstall-")
            .tempdir_in(share)?;
        // SSH の設定を外す前に、導入記録とコマンド両方のディレクトリを確認する。
        tempfile::NamedTempFile::new_in(self.exe.parent().unwrap())?.close()?;
        viloka::ssh::uninstall(false)?;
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
            "Remove this installation and its local SSH display setup. Keep settings and data.\nUse --dry-run to preview without making changes."
        );
    } else {
        println!(
            "この端末の Viloka と SSH 自動表示の設定を削除します。個人設定とデータは残します。\n--dry-run で削除対象だけを確認できます。"
        );
    }
}

pub fn uninstall(dry_run: bool) -> Result<()> {
    let en = Config::messages_in_english();
    let installation = Installation::lock()?;
    let exe = &installation.exe;
    if dry_run {
        if en {
            println!(
                "Would remove {} and its installation record.",
                exe.display()
            );
        } else {
            println!("削除対象は {} とその導入記録です。", exe.display());
        }
        viloka::ssh::uninstall(true)?;
    } else {
        installation.remove()?;
    }
    if let Err(e) = path::clean(exe.parent().unwrap(), dry_run, en) {
        if en {
            eprintln!("Could not check or remove the Viloka PATH entry: {e}");
        } else {
            eprintln!("Viloka 用の PATH 設定を確認または解除できませんでした。{e}");
        }
    }
    match (dry_run, en) {
        (true, true) => println!("No changes made. Settings and data will be kept."),
        (true, false) => println!("変更はありません。個人設定とデータは削除対象外です。"),
        (false, true) => println!("Uninstalled Viloka. Settings and data were kept."),
        (false, false) => {
            println!("Viloka をアンインストールしました。個人設定とデータは残しました。")
        }
    }
    Ok(())
}
