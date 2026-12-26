//! 実際のシェル設定には触れず、導入先と PATH を一時ホームで確認する。
use std::{
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
    process::{Command, Stdio},
};

fn isolated(program: &str, home: &Path) -> Command {
    #[cfg(target_os = "macos")]
    {
        // テスト用ホームの解除で実際の launchd に接続しない。
        let stub = home.join("launchctl");
        if !stub.exists() {
            fs::write(&stub, "#!/bin/sh\n[ \"$1\" = print ] && exit 113\nexit 1\n").unwrap();
            fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .env("HOME", home)
        .env("SHELL", "/bin/bash")
        .env("LC_ALL", "ja")
        .env("PATH", format!("{}:/usr/bin:/bin", home.display()));
    cmd
}

fn executable(path: &Path, contents: &str) -> anyhow::Result<()> {
    fs::write(path, contents)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

fn fake_version(version: &str) -> String {
    format!(
        r#"#!/bin/sh
case "${{1-}}" in
  uninstall)
    rm "$0" "$(dirname "$0")/../share/viloka/install.cksum"
    case "${{LC_ALL:-}}" in ja*) echo 'Viloka をアンインストールしました。' ;; *) echo 'Uninstalled Viloka.' ;; esac
    ;;
  *) printf 'Viloka {version}\n' ;;
esac
"#
    )
}

fn fixture(home: &Path) -> anyhow::Result<String> {
    let binary = home.join("fixture");
    executable(&binary, &fake_version("1.0.0"))?;
    Ok(binary.to_str().unwrap().to_owned())
}

fn install(home: &Path, args: &[&str]) -> anyhow::Result<bool> {
    Ok(isolated("./install.sh", home)
        .args(args)
        .status()?
        .success())
}

#[test]
fn messages_follow_the_environment_locale() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    executable(
        &home.join("uname"),
        "#!/bin/sh\ncase \"$1\" in -s) echo OtherOS ;; -m) echo other ;; esac\n",
    )?;
    let get_script = fs::read("tools/get.sh.in")?;
    for (all, messages, lang, japanese) in [
        (Some("ja_JP.UTF-8"), Some("en_US"), Some("en"), true),
        (Some(""), Some("JA-JP"), Some("en"), true),
        (None, Some(""), Some("ja.UTF-8"), true),
        (None, None, Some("ja@variant"), true),
        (Some("C"), Some("ja"), Some("ja"), false),
        (None, Some("en_US"), Some("ja"), false),
        (None, None, None, false),
    ] {
        let locale = |program: &str| {
            let mut cmd = isolated(program, home);
            cmd.env_remove("LC_ALL");
            for (key, value) in [("LC_ALL", all), ("LC_MESSAGES", messages), ("LANG", lang)] {
                if let Some(value) = value {
                    cmd.env(key, value);
                }
            }
            cmd
        };
        let help = locale("./install.sh").arg("--help").output()?;
        assert!(help.status.success());
        let help = String::from_utf8(help.stdout)?;
        assert!(help.contains(if japanese {
            "導入・更新"
        } else {
            "Install or update"
        }));
        let error = locale("./install.sh").args(["--binary", ""]).output()?;
        assert!(!error.status.success());
        assert!(String::from_utf8(error.stderr)?.contains(if japanese {
            "実行ファイルを指定"
        } else {
            "Specify an executable"
        }));

        let mut child = locale("/bin/sh")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(&get_script)?;
        let error = child.wait_with_output()?;
        assert!(!error.status.success());
        assert!(String::from_utf8(error.stderr)?.contains(if japanese {
            "OtherOS/other 用の配布版"
        } else {
            "No binary release for OtherOS/other"
        }));
    }
    Ok(())
}

#[test]
fn installation_and_path_messages_use_the_selected_language() -> anyhow::Result<()> {
    for (language, installed, path, removed) in [
        (
            "ja_JP",
            "に導入しました",
            "PATH の設定を追加しました",
            "アンインストールしました",
        ),
        (
            "en_US",
            "Installed Viloka",
            "Added PATH settings",
            "Uninstalled Viloka",
        ),
    ] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let binary = fixture(home)?;
        for (args, expected) in [
            (vec!["--binary", &binary], installed),
            (vec!["--path"], path),
            (vec!["--uninstall"], removed),
        ] {
            let result = isolated("./install.sh", home)
                .env("LC_ALL", language)
                .args(args)
                .output()?;
            assert!(result.status.success());
            assert!(String::from_utf8(result.stdout)?.contains(expected));
        }
    }
    Ok(())
}

#[test]
fn path_is_persistent_and_opt_in() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    let profile = home.join(".bash_login");
    fs::write(&profile, "# user settings\n")?;
    assert!(install(home, &["--binary", &binary])?);
    assert!(!home.join(".bashrc").exists());
    assert!(install(home, &["--path"])?);
    let saved = fs::read_to_string(&profile)?;
    assert!(saved.starts_with("# user settings\n"));
    assert!(install(home, &["--path"])?);
    assert_eq!(fs::read_to_string(&profile)?, saved);
    assert!(!home.join(".bash_profile").exists());
    let status = isolated("/bin/bash", home)
        .args(["--noprofile", "--norc", "-c",
            r#". "$HOME/.bash_login"; . "$HOME/.bashrc"; test "$(command -v vl)" = "$HOME/.local/bin/vl""#])
        .status()?;
    assert!(status.success());
    Ok(())
}

#[test]
fn unmanaged_destinations_are_untouched() -> anyhow::Result<()> {
    for kind in ["file", "directory", "symlink", "dangling"] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let binary = fixture(home)?;
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin)?;
        let dest = bin.join("vl");
        let target = home.join("other");
        fs::write(&target, "other command")?;
        match kind {
            "file" => fs::write(&dest, "other command")?,
            "directory" => {
                fs::create_dir(&dest)?;
                fs::write(dest.join("keep"), "other command")?;
            }
            "symlink" => symlink(&target, &dest)?,
            "dangling" => symlink(home.join("missing"), &dest)?,
            _ => unreachable!(),
        }
        for args in [
            vec!["--binary", &binary],
            vec!["--uninstall"],
            vec!["--path"],
        ] {
            assert!(!install(home, &args)?, "{kind}");
        }
        assert_eq!(fs::read_to_string(&target)?, "other command");
        match kind {
            "file" => assert_eq!(fs::read_to_string(&dest)?, "other command"),
            "directory" => assert_eq!(fs::read_to_string(dest.join("keep"))?, "other command"),
            _ => assert!(fs::symlink_metadata(&dest)?.file_type().is_symlink()),
        }
        assert!(!home.join(".local/share/viloka/install.cksum").exists());
    }
    Ok(())
}

#[test]
fn path_collisions_are_rejected_but_managed_symlinks_work() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    let other = home.join("vl");
    executable(&other, "#!/bin/sh\nprintf 'other\\n'\n")?;
    let other_contents = fs::read(&other)?;
    assert!(!install(home, &["--binary", &binary])?);
    assert!(!home.join(".local/bin/vl").exists());
    assert_eq!(fs::read(&other)?, other_contents);
    fs::remove_file(&other)?;
    assert!(install(home, &["--binary", &binary])?);
    let dest = home.join(".local/bin/vl");
    symlink(".local/../.local/bin/vl", &other)?;
    assert!(install(home, &["--binary", &binary])?);
    assert!(install(home, &["--path"])?);
    fs::remove_file(&other)?;
    executable(&other, "#!/bin/sh\nprintf 'other\\n'\n")?;
    let profile = fs::read(home.join(".bashrc"))?;
    assert!(!install(home, &["--binary", &binary])?);
    assert!(!install(home, &["--path"])?);
    assert_eq!(fs::read(home.join(".bashrc"))?, profile);
    assert!(install(home, &["--uninstall"])?);
    assert!(!dest.exists());
    assert!(other.exists());
    Ok(())
}

#[test]
fn modified_files_and_receipts_are_never_replaced_or_removed() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    assert!(install(home, &["--binary", &binary])?);
    let dest = home.join(".local/bin/vl");
    let record = home.join(".local/share/viloka/install.cksum");
    let original = fs::read(&dest)?;
    let receipt = fs::read(&record)?;
    fs::write(&record, [receipt.as_slice(), b"extra\n"].concat())?;
    for args in [
        vec!["--binary", &binary],
        vec!["--uninstall"],
        vec!["--path"],
    ] {
        assert!(!install(home, &args)?);
        assert_eq!(fs::read(&dest)?, original);
    }
    fs::remove_file(&record)?;
    let external = home.join("receipt");
    fs::write(&external, &receipt)?;
    symlink(&external, &record)?;
    assert!(!install(home, &["--binary", &binary])?);
    assert_eq!(fs::read(&external)?, receipt);
    fs::remove_file(&record)?;
    fs::write(&record, &receipt)?;
    let saved = home.join("saved-vl");
    fs::rename(&dest, &saved)?;
    symlink(&saved, &dest)?;
    assert!(!install(home, &["--uninstall"])?);
    assert!(!install(home, &["--binary", &binary])?);
    assert_eq!(fs::read(&saved)?, original);
    fs::remove_file(&dest)?;
    symlink(home.join("missing"), &dest)?;
    assert!(!install(home, &["--uninstall"])?);
    fs::remove_file(&dest)?;
    fs::rename(&saved, &dest)?;
    fs::write(&dest, "changed")?;
    assert!(!install(home, &["--uninstall"])?);
    assert!(!install(home, &["--binary", &binary])?);
    assert_eq!(fs::read_to_string(&dest)?, "changed");
    Ok(())
}

#[test]
fn invalid_binary_leaves_the_managed_copy_intact() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    assert!(install(home, &["--binary", &binary])?);
    let dest = home.join(".local/bin/vl");
    let record = home.join(".local/share/viloka/install.cksum");
    let original = fs::read(&dest)?;
    let receipt = fs::read(&record)?;
    for contents in [
        "#!/bin/sh\nprintf 'Other 1.0.0\\n'\n",
        "#!/bin/sh\nprintf 'Viloka 1.bad\\n'\n",
        "#!/bin/sh\nexit 1\n",
    ] {
        let invalid = home.join("invalid");
        executable(&invalid, contents)?;
        assert!(!install(home, &["--binary", invalid.to_str().unwrap()])?);
        assert_eq!(fs::read(&dest)?, original);
        assert_eq!(fs::read(&record)?, receipt);
    }
    let result = isolated("./install.sh", home)
        .env("VILOKA_INSTALL_VERSION", "9.9.9")
        .args(["--binary", &binary])
        .output()?;
    assert!(!result.status.success());
    assert_eq!(fs::read(&dest)?, original);
    assert_eq!(fs::read(&record)?, receipt);
    Ok(())
}

#[test]
fn replacement_during_version_check_is_preserved() -> anyhow::Result<()> {
    for version in ["1.0.0", "1.0.1"] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let binary = fixture(home)?;
        assert!(install(home, &["--binary", &binary])?);
        let dest = home.join(".local/bin/vl");
        let record = home.join(".local/share/viloka/install.cksum");
        let old_inode = fs::metadata(&dest)?.ino();
        let replacement = home.join("replacement");
        executable(&replacement, &fake_version(version))?;
        let candidate = home.join("candidate");
        executable(
            &candidate,
            r#"#!/bin/sh
set -eu
cp "$TEST_REPLACEMENT" "$TEST_DEST.next"
chmod 755 "$TEST_DEST.next"
mv -f "$TEST_DEST.next" "$TEST_DEST"
printf 'viloka-v1 %s\n' "$(cksum < "$TEST_DEST")" > "$TEST_RECORD.next"
mv -f "$TEST_RECORD.next" "$TEST_RECORD"
printf 'Viloka 1.0.0\n'
"#,
        )?;
        let result = isolated("./install.sh", home)
            .env("TEST_REPLACEMENT", &replacement)
            .env("TEST_DEST", &dest)
            .env("TEST_RECORD", &record)
            .args(["--binary", candidate.to_str().unwrap()])
            .output()?;
        assert!(!result.status.success());
        assert!(String::from_utf8(result.stderr)?.contains("導入先が変更"));
        assert_ne!(fs::metadata(&dest)?.ino(), old_inode);
        assert_eq!(fs::read(&dest)?, fs::read(&replacement)?);
        assert!(install(home, &["--uninstall"])?);
    }
    Ok(())
}

#[test]
fn new_install_does_not_replace_a_competing_file_or_record() -> anyhow::Result<()> {
    for collision in ["vl", "install.cksum"] {
        let dir = tempfile::tempdir()?;
        let home = dir.path();
        let binary = fixture(home)?;
        let dest = home.join(".local/bin/vl");
        let record = home.join(".local/share/viloka/install.cksum");
        let competing = if collision == "vl" { &dest } else { &record };
        executable(
            &home.join("link"),
            r#"#!/bin/sh
if [ "$2" = "$TEST_COLLISION" ]; then
    printf 'another installation\n' > "$2"
fi
PATH=/usr/bin:/bin exec link "$@"
"#,
        )?;
        let result = isolated("./install.sh", home)
            .env("TEST_COLLISION", competing)
            .args(["--binary", &binary])
            .output()?;
        assert!(!result.status.success());
        assert_eq!(fs::read_to_string(competing)?, "another installation\n");
        if collision == "vl" {
            assert!(!record.exists());
        } else {
            assert!(!dest.exists());
        }
    }
    Ok(())
}

#[test]
fn failed_receipt_rename_restores_the_previous_binary() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    assert!(install(home, &["--binary", &binary])?);
    let dest = home.join(".local/bin/vl");
    let record = home.join(".local/share/viloka/install.cksum");
    let previous = fs::read(&dest)?;
    let receipt = fs::read(&record)?;
    let previous_inode = fs::metadata(&dest)?.ino();
    let candidate = home.join("candidate");
    executable(&candidate, "#!/bin/sh\nprintf 'Viloka 1.0.0\\n'\n")?;
    executable(
        &home.join("mv"),
        r#"#!/bin/sh
if [ "$3" = "$TEST_RECORD" ]; then exit 1; fi
exec /bin/mv "$@"
"#,
    )?;
    let result = isolated("./install.sh", home)
        .env("TEST_RECORD", &record)
        .args(["--binary", candidate.to_str().unwrap()])
        .output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8(result.stderr)?.contains("旧版に戻しました"));
    assert_eq!(fs::read(&dest)?, previous);
    assert_eq!(fs::metadata(&dest)?.ino(), previous_inode);
    assert_eq!(fs::read(&record)?, receipt);
    assert_eq!(fs::read_dir(dest.parent().unwrap())?.count(), 1);
    Ok(())
}

#[test]
fn failed_receipt_rename_does_not_undo_a_later_replacement() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let binary = fixture(home)?;
    assert!(install(home, &["--binary", &binary])?);
    let dest = home.join(".local/bin/vl");
    let record = home.join(".local/share/viloka/install.cksum");
    let previous = fs::read(&dest)?;
    let receipt = fs::read(&record)?;
    let candidate = home.join("candidate");
    executable(&candidate, "#!/bin/sh\nprintf 'Viloka 1.0.0\\n'\n")?;
    let other = home.join("other");
    executable(&other, "#!/bin/sh\nprintf 'other command\\n'\n")?;
    executable(
        &home.join("mv"),
        r#"#!/bin/sh
if [ "$3" = "$TEST_RECORD" ]; then
    /bin/mv "$TEST_OTHER" "$TEST_DEST"
    exit 1
fi
exec /bin/mv "$@"
"#,
    )?;
    let result = isolated("./install.sh", home)
        .env("TEST_RECORD", &record)
        .env("TEST_DEST", &dest)
        .env("TEST_OTHER", &other)
        .args(["--binary", candidate.to_str().unwrap()])
        .output()?;
    assert!(!result.status.success());
    assert_eq!(
        fs::read_to_string(&dest)?,
        "#!/bin/sh\nprintf 'other command\\n'\n"
    );
    assert_eq!(fs::read(&record)?, receipt);
    let backup = fs::read_dir(dest.parent().unwrap())?
        .map(|entry| entry.map(|entry| entry.path().join("previous")))
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .find(|path| path.is_file())
        .unwrap();
    assert_eq!(fs::read(backup)?, previous);
    Ok(())
}

#[test]
fn incomplete_release_leaves_the_installed_copy_intact() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    assert!(install(home, &["--binary", env!("CARGO_BIN_EXE_vl")])?);
    let curl = home.join("curl");
    executable(
        &curl,
        r#"#!/bin/sh
echo '{"tag_name":"v999.0.0","draft":false,"prerelease":false,"assets":[]}'
"#,
    )?;
    let vl = home.join(".local/bin/vl");
    let before = fs::read(&vl)?;
    for args in [vec!["update", "--dry-run"], vec!["update"]] {
        let result = isolated(vl.to_str().unwrap(), home).args(args).output()?;
        assert!(!result.status.success());
        assert!(String::from_utf8(result.stderr)?.contains("この環境に対応する配布版がありません"));
        assert_eq!(fs::read(&vl)?, before);
    }
    assert!(install(home, &["--uninstall"])?);
    assert!(!vl.exists());
    Ok(())
}

#[test]
fn uninstall_is_offline_and_purges_managed_data() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    let settings = home.join(".config/viloka/data.toml");
    fs::create_dir_all(settings.parent().unwrap())?;
    fs::write(&settings, "[datasets.example]\n")?;
    let config = home.join("custom-config");
    let cache = home.join("custom-cache");
    let state = home.join("custom-state");
    let external = home.join("external.toml");
    let input = home.join("source.nc");
    fs::write(&external, "language = \"ja\"\n")?;
    fs::write(&input, b"original data")?;
    for dir in [
        config.join("viloka/views"),
        cache.join("viloka/netcdf"),
        state.join("viloka"),
    ] {
        fs::create_dir_all(dir)?;
    }
    symlink(&external, config.join("viloka/config.toml"))?;
    fs::write(config.join("viloka/views/example.vlv"), b"saved view")?;
    fs::write(
        cache.join("viloka/netcdf/0123456789abcdef.header"),
        b"cache",
    )?;
    fs::write(cache.join("viloka/keep.nc"), b"unrelated input")?;
    fs::write(state.join("viloka/history"), b"history")?;
    fs::write(state.join("viloka/history.lock"), b"")?;
    let profile = home.join(".bashrc");
    let profile_target = home.join("shared-bashrc");
    let existing = "export MY_TOOL=1\n";
    fs::write(&profile_target, existing)?;
    symlink(&profile_target, &profile)?;
    assert!(install(home, &["--binary", env!("CARGO_BIN_EXE_vl")])?);
    assert!(install(home, &["--path"])?);
    let marked = fs::read_to_string(&profile)?;
    assert!(marked.contains("# Viloka\n"));
    let exe = home.join(".local/bin/vl");
    let record = home.join(".local/share/viloka/install.cksum");
    let receipt = fs::read(&record)?;
    for tool in ["curl", "ssh", "systemctl"] {
        executable(
            &home.join(tool),
            "#!/bin/sh\ntouch \"$HOME/unexpected\"\nexit 1\n",
        )?;
    }
    #[cfg(target_os = "macos")]
    executable(
        &home.join("launchctl"),
        "#!/bin/sh\n[ \"$1\" = print ] && exit 113\ntouch \"$HOME/unexpected\"\nexit 1\n",
    )?;
    let call = |args: &[&str]| {
        isolated(exe.to_str().unwrap(), home)
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_CACHE_HOME", &cache)
            .env("XDG_STATE_HOME", &state)
            .env("VILOKA_DATA_CONFIG", &external)
            .args(args)
            .output()
    };
    for flags in [
        &["uninstall", "-h"][..],
        &["uninstall", "--dry-run"],
        &["uninstall", "--dry-run", "--keep-data"],
        &["uninstall", "--keep-data", "--dry-run"],
    ] {
        let result = call(flags)?;
        assert!(result.status.success());
        assert!(!String::from_utf8(result.stdout)?.contains("Uninstalled"));
        assert!(exe.exists());
        assert_eq!(fs::read(&record)?, receipt);
        assert_eq!(fs::read_to_string(&profile)?, marked);
        assert!(config.join("viloka/views/example.vlv").exists());
        assert!(cache.join("viloka/netcdf/0123456789abcdef.header").exists());
        assert!(state.join("viloka/history").exists());
    }
    assert!(!call(&["uninstall", "--invalid"])?.status.success());
    fs::write(&record, "not this install")?;
    assert!(!call(&["uninstall"])?.status.success());
    assert!(exe.exists());
    assert_eq!(fs::read_to_string(&profile)?, marked);
    fs::write(&record, receipt)?;
    let kept = call(&["uninstall", "--keep-data"])?;
    assert!(kept.status.success(), "{kept:?}");
    assert!(!exe.exists() && !record.exists());
    assert!(settings.exists() && config.join("viloka/views/example.vlv").exists());
    assert!(cache.join("viloka/netcdf/0123456789abcdef.header").exists());
    assert!(state.join("viloka/history").exists());
    assert!(install(home, &["--binary", env!("CARGO_BIN_EXE_vl")])?);
    assert!(install(home, &["--path"])?);
    let result = call(&["uninstall"])?;
    assert!(result.status.success(), "{:?}", result);
    assert!(String::from_utf8(result.stdout)?.contains("アンインストールしました"));
    assert!(!exe.exists() && !record.exists() && !home.join("unexpected").exists());
    assert_eq!(fs::read_to_string(profile)?, existing);
    assert!(home.join(".bashrc").is_symlink());
    assert_eq!(fs::read_to_string(profile_target)?, existing);
    assert!(!settings.exists());
    assert!(!config.join("viloka/config.toml").exists());
    assert!(!config.join("viloka/views/example.vlv").exists());
    assert!(!cache.join("viloka/netcdf/0123456789abcdef.header").exists());
    assert!(!state.join("viloka").exists());
    assert_eq!(fs::read_to_string(external)?, "language = \"ja\"\n");
    assert_eq!(fs::read(input)?, b"original data");
    assert_eq!(fs::read(cache.join("viloka/keep.nc"))?, b"unrelated input");
    Ok(())
}

#[test]
fn uninstall_uses_running_prefix_and_leaves_shared_path_alone() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path().canonicalize()?;
    let prefix = home.join("custom install");
    let vl = prefix.join("bin/vl");
    let path = home.join(".zshrc");
    let target = home.join("shared-zshrc");
    fs::write(&target, "export MY_TOOL=1\n")?;
    symlink(&target, &path)?;
    for args in [
        &["--binary", env!("CARGO_BIN_EXE_vl")][..],
        &["--path", "zsh"],
    ] {
        assert!(
            isolated("./install.sh", &home)
                .env("PREFIX", &prefix)
                .args(args)
                .status()?
                .success()
        );
    }
    let before = fs::read_to_string(&path)?;
    let other = prefix.join("bin/another");
    executable(&other, "#!/bin/sh\nexit 0\n")?;
    let output = isolated(vl.to_str().unwrap(), &home)
        .env_remove("LC_ALL")
        .env("PREFIX", home.join("elsewhere"))
        .args(["uninstall", "--keep-data"])
        .output()?;
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)?.contains("Uninstalled Viloka"));
    assert!(!vl.exists() && other.exists());
    assert!(path.is_symlink());
    assert_eq!(
        fs::read_to_string(path)?,
        before.replace("\n# Viloka\n", "\n")
    );
    Ok(())
}

#[test]
fn uninstall_does_not_follow_a_linked_data_directory() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let home = dir.path();
    assert!(install(home, &["--binary", env!("CARGO_BIN_EXE_vl")])?);
    let exe = home.join(".local/bin/vl");
    let xdg = home.join("custom");
    let target = home.join("shared");
    fs::create_dir_all(&xdg)?;
    fs::create_dir_all(&target)?;
    fs::write(target.join("config.toml"), "language = \"ja\"\n")?;
    symlink(&target, xdg.join("viloka"))?;
    let call = |args: &[&str]| {
        isolated(exe.to_str().unwrap(), home)
            .env("XDG_CONFIG_HOME", &xdg)
            .args(args)
            .output()
    };
    for args in [&["uninstall", "--dry-run"][..], &["uninstall"]] {
        assert!(!call(args)?.status.success());
        assert!(exe.exists() && xdg.join("viloka").is_symlink());
        assert_eq!(
            fs::read_to_string(target.join("config.toml"))?,
            "language = \"ja\"\n"
        );
    }
    assert!(call(&["uninstall", "--keep-data"])?.status.success());
    assert!(!exe.exists() && xdg.join("viloka").is_symlink());
    assert_eq!(
        fs::read_to_string(target.join("config.toml"))?,
        "language = \"ja\"\n"
    );
    Ok(())
}
