//! 端末から起動するコマンドの表示言語。プロセスごとに環境を分ける。
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn cli_respects_locale_and_explicit_language() -> anyhow::Result<()> {
    let home = tempfile::tempdir()?;
    let dir = home.path().join(".config/viloka");
    fs::create_dir_all(&dir)?;
    let config = dir.join("config.toml");
    fs::write(&config, "index_base = 0\n")?;
    let curl = home.path().join("curl");
    fs::write(
        &curl,
        r#"#!/bin/sh
echo '{"tag_name":"v1.0.0","draft":false,"prerelease":false,"assets":[]}'
"#,
    )?;
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o700))?;
    let cli = |args: &[&str], all: &str, messages: &str, lang: &str| -> anyhow::Result<String> {
        let out = Command::new(env!("CARGO_BIN_EXE_vl"))
            .env_clear()
            .env("HOME", home.path())
            .env("PATH", home.path())
            .env("LC_ALL", all)
            .env("LC_MESSAGES", messages)
            .env("LANG", lang)
            .args(args)
            .output()?;
        assert!(out.status.success(), "{:?}", out.stderr);
        Ok(String::from_utf8(out.stdout)?)
    };
    for (all, messages, lang, ja) in [
        ("ja_JP.UTF-8", "en_US", "C", true),
        ("", "JA-jp", "C", true),
        ("", "", "ja", true),
        ("C", "ja", "ja", false),
        ("", "en_US", "ja", false),
        ("", "", "fr_FR", false),
        ("", "", "", false),
    ] {
        assert!(cli(&["--help"], all, messages, lang)?.contains(if ja {
            "数式の入力"
        } else {
            "Build a formula"
        }));
        assert!(
            cli(&["setup", "--help"], all, messages, lang)?.contains(if ja {
                "転送設定を登録"
            } else {
                "Set up or update"
            })
        );
        assert_eq!(
            cli(&["--version"], all, messages, lang)?,
            concat!("Viloka ", env!("CARGO_PKG_VERSION"), "\n")
        );
        assert!(
            cli(&["update", "--dry-run"], all, messages, lang)?.contains(if ja {
                "更新不要"
            } else {
                "up to date"
            })
        );
    }
    fs::write(&config, "language = 'en'\n")?;
    assert!(cli(&["--help"], "ja_JP", "", "")?.contains("Build a formula"));
    fs::write(&config, "language = 'ja'\n")?;
    assert!(cli(&["--help"], "C", "", "")?.contains("数式の入力"));
    Ok(())
}
