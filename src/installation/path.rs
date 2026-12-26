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
    let shared = fs::read_dir(bin)?.any(|e| !e.is_ok_and(|e| dry_run && e.file_name() == "vl"));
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
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let block = format!("\n# Viloka\n{line}\n");
        let Some((head, tail)) = text.split_once(&block) else {
            continue;
        };
        if shared {
            if en {
                println!(
                    "Keeping the PATH entry in {} because other tools use this directory.",
                    path.display()
                );
            } else {
                println!(
                    "他のツールと共用のため、{} の PATH 設定を残します。",
                    path.display()
                );
            }
            continue;
        }
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
            if en {
                eprintln!(
                    "Keeping the PATH entry in the linked or shared file {}",
                    path.display()
                );
            } else {
                eprintln!(
                    "リンクまたは共有ファイルのため、{} の PATH 設定を残します。",
                    path.display()
                );
            }
            continue;
        }
        if !dry_run {
            let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
            tmp.write_all(head.as_bytes())?;
            tmp.write_all(tail.as_bytes())?;
            tmp.as_file().set_permissions(meta.permissions())?;
            ensure!(
                super::id(&path.symlink_metadata()?) == super::id(&meta)
                    && fs::read_to_string(&path)? == text,
                "編集中に {} が変更されました",
                path.display()
            );
            tmp.persist(&path)?;
        }
        if en {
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
