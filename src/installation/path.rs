//! install.sh --path が追記した 2 行だけを対象とする。
use anyhow::{Result, ensure};
use std::{
    env, fs,
    io::Write,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

fn entries(home: &Path, bin: &Path) -> Vec<(PathBuf, String)> {
    let default_bin = home.join(".local/bin");
    let standard = default_bin == bin
        || default_bin
            .canonicalize()
            .ok()
            .zip(bin.canonicalize().ok())
            .is_some_and(|(a, b)| a == b);
    let quote = |s: String| {
        if standard {
            r#""$HOME/.local/bin""#.to_owned()
        } else {
            format!("'{}'", s.replace('\'', "'\\''"))
        }
    };
    let Some(dir) = bin.to_str() else {
        return vec![];
    };
    let dir_sh = quote(dir.to_owned());
    let sh = format!(
        r#"case ":${{PATH-}}:" in *:{dir_sh}:*) ;; *) export PATH={dir_sh}${{PATH:+":$PATH"}} ;; esac"#
    );
    let mut files = [
        ".profile",
        ".bash_profile",
        ".bash_login",
        ".bashrc",
        ".zshrc",
    ]
    .map(|name| (home.join(name), sh.clone()))
    .to_vec();
    if let Some(dir) = env::var_os("ZDOTDIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        files.push((dir.join(".zshrc"), sh));
    }
    let fish = quote(dir.replace('\\', "\\\\"));
    let config = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home.join(".config"));
    files.push((
        config.join("fish/config.fish"),
        format!("contains -- {fish} $PATH; or set -gx PATH {fish} $PATH"),
    ));
    let csh = quote(dir.replace('!', "\\!"));
    let pattern = csh
        .replace('[', "[[]")
        .replace('*', "[*]")
        .replace('?', "[?]");
    for file in [".tcshrc", ".cshrc"] {
        files.push((
            home.join(file),
            format!(r#"if ( ":${{PATH}}:" !~ *:{pattern}:* ) setenv PATH {csh}:"$PATH""#),
        ));
    }
    files.sort();
    files.dedup();
    files
}

pub(super) fn clean(bin: &Path, dry_run: bool, en: bool) -> Result<()> {
    // 他のツールが同じディレクトリを使うときは PATH を外さない。
    let shared = fs::read_dir(bin)?.any(|e| !e.is_ok_and(|e| e.file_name() == "vl"));
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute());
    let Some(home) = home else { return Ok(()) };
    for (path, line) in entries(&home, bin) {
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&path)?;
        let block = format!("\n# Viloka\n{line}\n");
        if !text.contains(&block) {
            continue;
        }
        // install.sh はリンク先に追記する。リンク自体を残して同じ通常ファイルを編集する。
        let target = path.canonicalize()?;
        let target_meta = fs::symlink_metadata(&target)?;
        ensure!(
            target_meta.is_file()
                && target_meta.nlink() == 1
                && target_meta.uid() == unsafe { libc::geteuid() },
            "本人が所有する通常のファイルを確認してください。{}",
            path.display()
        );
        // 他のコマンドも利用する PATH 行は残し、Viloka の目印だけを外す。
        let replacement = if shared {
            format!("\n{line}\n")
        } else {
            String::new()
        };
        let updated = text.replace(&block, &replacement);
        if !dry_run {
            let mut tmp = tempfile::NamedTempFile::new_in(target.parent().unwrap())?;
            tmp.write_all(updated.as_bytes())?;
            tmp.as_file().set_permissions(target_meta.permissions())?;
            ensure!(
                super::id(&path.symlink_metadata()?) == super::id(&meta)
                    && path.canonicalize()? == target
                    && super::id(&fs::symlink_metadata(&target)?) == super::id(&target_meta)
                    && fs::read_to_string(&target)? == text,
                "編集中に {} が変更されました",
                path.display()
            );
            tmp.persist(&target)?;
        }
        if shared && en {
            println!(
                "{} Viloka's marker in {}; the shared PATH entry is kept.",
                if dry_run { "Would remove" } else { "Removed" },
                path.display()
            );
        } else if shared {
            println!(
                "{} の Viloka の目印を{}。共有 PATH 設定は残します。",
                path.display(),
                if dry_run {
                    "削除する予定です"
                } else {
                    "削除しました"
                }
            );
        } else if en {
            println!(
                "{} Viloka PATH entry in {}",
                if dry_run { "Would remove" } else { "Removed" },
                path.display()
            );
        } else {
            println!(
                "{} の Viloka 用 PATH 設定を{}",
                path.display(),
                if dry_run {
                    "削除する予定です。"
                } else {
                    "削除しました。"
                }
            );
        }
    }
    Ok(())
}
