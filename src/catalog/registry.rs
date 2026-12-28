//! データ側の data.toml。登録しなくてもパスを直接指定できる。
use super::{Hint, Inventory, Job, Meta};
mod reference;
use crate::config::config_dir;
use crate::{commands, view::Axis};
use anyhow::{Context, Result, ensure};
pub use reference::open_reference;
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    env, fs,
    ops::Range,
    path::{Path, PathBuf},
};

type Roots = BTreeMap<String, BTreeMap<String, String>>;

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Config {
    hosts: Roots,
    datasets: BTreeMap<String, Dataset>,
    /// kochi の [ホスト名] テーブルを明示したときだけ読む。
    kochi: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dataset {
    root: String,
    pattern: String,
    period: Option<Period>,
    #[serde(default)]
    patterns: BTreeMap<String, String>,
    #[serde(default)]
    variables: BTreeMap<String, String>,
    #[serde(default)]
    names: Vec<String>,
    #[serde(default)]
    climate: bool,
    #[serde(default)]
    units: BTreeMap<String, String>,
    #[serde(default)]
    unit_corrections: BTreeMap<String, [String; 2]>,
    bounds_decimals: Option<u8>,
    #[serde(default)]
    standard_names: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Period {
    Bounds([String; 2]),
    Range(String),
}

impl Period {
    fn bounds(&self) -> Result<[String; 2]> {
        match self {
            Self::Bounds(bounds) => Ok(bounds.clone()),
            Self::Range(text) => {
                let (a, b) =
                    commands::endpoints(Axis::Time, text)?.unwrap_or((text.trim(), text.trim()));
                Ok([a.to_owned(), b.to_owned()])
            }
        }
    }
}

impl Dataset {
    fn pattern(&self, var: &str) -> &str {
        self.patterns.get(var).unwrap_or(&self.pattern)
    }
}

fn home(s: &str) -> Result<PathBuf> {
    if s == "~" || s.starts_with("~/") {
        let dir = PathBuf::from(env::var_os("HOME").context("HOME が未設定です。")?);
        return Ok(dir.join(s.strip_prefix("~/").unwrap_or("")));
    }
    Ok(PathBuf::from(s))
}

fn location() -> Result<PathBuf> {
    if let Some(path) = env::var_os("VILOKA_DATA_CONFIG") {
        return Ok(path.into());
    }
    Ok(config_dir()
        .context("HOME または XDG_CONFIG_HOME を指定してください。")?
        .join("data.toml"))
}

fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    let text =
        fs::read_to_string(p).with_context(|| format!("設定を読めません。{}", p.display()))?;
    toml::from_str(&text).with_context(|| format!("設定の書式を確認してください。{}", p.display()))
}

fn host() -> Result<String> {
    let mut buf = [0u8; 256];
    // gethostname は渡したバッファの長さを超えて書き込まない。
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
    ensure!(
        rc == 0,
        "ホスト名を取得できません。{}",
        std::io::Error::last_os_error()
    );
    let end = buf
        .iter()
        .position(|b| *b == 0 || *b == b'.')
        .context("ホスト名が長すぎます。")?;
    Ok(std::str::from_utf8(&buf[..end])?.into())
}

pub fn registered() -> Result<Vec<String>> {
    let p = location()?;
    if !p.try_exists()? {
        return Ok(vec![]);
    }
    Ok(read::<Config>(&p)?.datasets.into_keys().collect())
}

pub(crate) fn required_datasets() -> Result<Vec<String>> {
    let names = registered()?;
    ensure!(
        !names.is_empty(),
        "データセットが未登録です。{} に登録してください。",
        location()?.display()
    );
    Ok(names)
}

pub(super) fn selection(
    name: &str,
    keys: &[String],
    check: &dyn Fn() -> Result<()>,
) -> Result<(Job, Inventory)> {
    let path = location()?;
    let cfg: Config = read(&path)?;
    cfg.selection(&host()?, name, keys, check)
        .with_context(|| format!("{} の datasets.{name}", path.display()))
}

/// データセットを選んでから呼ぶ。起動時に全アーカイブを探索しない。
pub fn registered_vars(name: &str) -> Result<Vec<String>> {
    let path = location()?;
    let cfg: Config = read(&path)?;
    cfg.candidates(&host()?, name, &|| Ok(()))
        .with_context(|| format!("{} の datasets.{name}", path.display()))
}

impl Config {
    fn selection(
        &self,
        host: &str,
        name: &str,
        keys: &[String],
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Job, Inventory)> {
        let mut job = self.resolve(host, name, keys)?;
        let d = self.entry(name)?;
        // 複数変数を収めたファイルを開く場合、候補もその読み取りで得る。
        if !keys.is_empty()
            && d.names.is_empty()
            && d.variables.is_empty()
            && d.patterns.is_empty()
            && !d.pattern.contains("{var}")
        {
            return Ok((
                job,
                Inventory::Dataset {
                    name: name.to_owned(),
                    vars: vec![],
                },
            ));
        }
        let (mut names, preloaded) = self.candidates_with_source(host, name, check)?;
        job.preloaded = preloaded;
        for key in keys {
            if !names.contains(key) {
                names.push(key.clone());
            }
        }
        ensure!(
            !names.is_empty(),
            "{name} の変数が見つかりません。data.toml の names または variables を確認してください"
        );
        let vars = names
            .into_iter()
            .map(|key| {
                let actual = d.variables.get(&key).unwrap_or(&key).clone();
                (key, actual)
            })
            .collect();
        Ok((
            job,
            Inventory::Dataset {
                name: name.to_owned(),
                vars,
            },
        ))
    }

    fn candidates(
        &self,
        host: &str,
        name: &str,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<Vec<String>> {
        Ok(self.candidates_with_source(host, name, check)?.0)
    }

    fn candidates_with_source(
        &self,
        host: &str,
        name: &str,
        check: &dyn Fn() -> Result<()>,
    ) -> Result<(Vec<String>, Option<super::OpenedFile>)> {
        let d = self.entry(name)?;
        let mut names = d.names.clone();
        names.extend(d.variables.keys().cloned());
        let mut preloaded = None;
        if names.is_empty() {
            let root = self.root(host, d)?;
            if let Some((prefix, tail)) = d.pattern.split_once("{var}") {
                names = discover(&root, prefix, tail, check)?;
            } else {
                let pattern = root.join(&d.pattern);
                let pattern = pattern.to_string_lossy();
                let patterns = if Path::new(pattern.as_ref()).is_file() {
                    vec![pattern.into_owned()]
                } else {
                    super::expand_braces(&pattern)?
                };
                for pattern in patterns {
                    let item = if Path::new(&pattern).is_file() {
                        Some(Ok(PathBuf::from(&pattern)))
                    } else {
                        super::glob(&pattern)?.next()
                    };
                    if let Some(item) = item {
                        let path = item?;
                        let fields = crate::open_checked(&path, check)?;
                        names.extend(fields.iter().map(|s| s.meta.name.clone()));
                        preloaded = Some((path, fields));
                        break;
                    }
                }
            }
        }
        names.extend(d.patterns.keys().cloned());
        names.sort();
        names.dedup();
        Ok((names, preloaded))
    }

    fn entry(&self, name: &str) -> Result<&Dataset> {
        self.datasets
            .get(name)
            .with_context(|| format!("未登録のデータセットです。{name}"))
    }

    fn root(&self, host: &str, d: &Dataset) -> Result<PathBuf> {
        let root = if d.root.starts_with(['/', '~']) {
            home(&d.root)?
        } else if let Some(dir) = self.hosts.get(host).and_then(|r| r.get(&d.root)) {
            home(dir)?
        } else if let Some(kochi) = &self.kochi {
            let roots: Roots = read(&home(kochi)?)?;
            home(
                roots
                    .get(host)
                    .and_then(|r| r.get(&d.root))
                    .with_context(|| format!("{kochi} の [{host}] に {} がありません。", d.root))?,
            )?
        } else {
            anyhow::bail!("[hosts.{host}] に {} がありません。", d.root);
        };
        ensure!(
            root.is_absolute(),
            "保存場所は絶対パスか ~/ から指定してください。{}",
            root.display()
        );
        ensure!(
            std::iter::once(&d.pattern)
                .chain(d.patterns.values())
                .all(|p| !p.is_empty() && Path::new(p).is_relative()),
            "pattern と patterns は root からの相対パスを指定してください。"
        );
        Ok(root)
    }
    fn resolve(&self, host: &str, name: &str, vars: &[String]) -> Result<Job> {
        let d = self.entry(name)?;
        let root = self.root(host, d)?;
        let mut patterns = vec![];
        let mut hints = BTreeMap::new();
        for v in vars {
            let name = d.variables.get(v).unwrap_or(v);
            ensure!(!name.is_empty(), "変数 {v} の対応先が空です。");
            let hint = Hint {
                units: d.units.get(v).cloned(),
                unit_correction: d.unit_corrections.get(v).cloned(),
                bounds_decimals: d.bounds_decimals,
                standard_name: d.standard_names.get(v).cloned(),
            };
            if let Some(prev) = hints.insert(name.clone(), hint.clone()) {
                ensure!(
                    prev == hint,
                    "変数 {name} には異なる補足属性が指定されています。"
                );
            }
            let pattern = root.join(d.pattern(v).replace("{var}", v));
            patterns.push((pattern.to_string_lossy().into_owned(), Some(name.clone())));
        }
        Ok(Job {
            patterns,
            period: d.period.as_ref().map(Period::bounds).transpose()?,
            hints,
            preloaded: None,
        })
    }
}

// {var} を含む最初の階層で絞り込む。年月の全階層まで展開しない。
fn discover(
    root: &Path,
    prefix: &str,
    tail: &str,
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<String>> {
    let (parent, head) = prefix.rsplit_once('/').unwrap_or(("", prefix));
    let (end, child) = tail
        .split_once('/')
        .map_or((tail, None), |(a, b)| (a, Some(b)));
    let left = glob::Pattern::new(head)?;
    let suffix = end.replace("{var}", "*");
    let right = glob::Pattern::new(&suffix)?;
    let component = format!(
        "{}*{}",
        head.trim_end_matches('*'),
        suffix.trim_start_matches('*')
    );
    let pattern = root.join(parent).join(component);
    let mut names = Vec::new();
    let mut checked = BTreeMap::<String, Vec<String>>::new();
    for item in super::glob(&pattern.to_string_lossy())? {
        check()?;
        let p = item?;
        if !matches_kind(&p, child.is_some()) {
            continue;
        }
        let Some(s) = p.file_name().and_then(|v| v.to_str()) else {
            continue;
        };
        let boundaries = || {
            s.char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(s.len()))
        };
        let mut choices = Vec::new();
        for i in boundaries().filter(|&i| left.matches(&s[..i])) {
            for j in boundaries().filter(|&j| i < j && right.matches(&s[j..])) {
                let key = &s[i..j];
                // 実在する名前の一部を glob や変数リストとして再解釈しない。
                if key.contains(['*', '?', '[', ']', '{', '}', ','])
                    || key.starts_with('-')
                    || key == ".."
                {
                    continue;
                }
                if end.contains("{var}")
                    && !glob::Pattern::new(&end.replace("{var}", key))?.matches(&s[j..])
                {
                    continue;
                }
                choices.push(key);
            }
        }
        if let Some(child) = child {
            for key in choices {
                if has_child(&p, child, key, check)? {
                    names.push(key.to_owned());
                }
            }
        } else if let [key] = choices.as_slice() {
            names.push((*key).to_owned());
        } else if !choices.is_empty() {
            // era5_t_202501_6hr.nc では t と t_202501 が候補になる。
            // 数字だけ異なる同じ命名規則なら、照合済みの変数名を再利用する。
            let mask = s.replace(|c: char| c.is_ascii_digit(), "#");
            let known = checked.entry(mask).or_default();
            if known.iter().any(|k| choices.contains(&k.as_str())) {
                continue;
            }
            // 別の変数に壊れたファイルがあっても、候補の検索は続ける。
            let Ok(fields) = crate::open_checked(&p, check) else {
                check()?;
                continue;
            };
            for field in fields {
                if choices.contains(&field.meta.name.as_str()) {
                    known.push(field.meta.name.clone());
                    names.push(field.meta.name);
                }
            }
        }
    }
    Ok(names)
}

fn matches_kind(path: &Path, directory: bool) -> bool {
    if directory {
        path.is_dir()
    } else {
        path.is_file()
    }
}

// 直下のファイルまたは次のディレクトリが1件見つかれば十分。
fn has_child(dir: &Path, child: &str, key: &str, check: &dyn Fn() -> Result<()>) -> Result<bool> {
    // **/ は 0 階層にも一致する。直下のファイルを見落とさない。
    let rest = child.trim_start_matches("**/");
    let (name, is_dir) = rest
        .split_once('/')
        .map_or((rest, false), |(a, _)| (a, true));
    let pat = glob::Pattern::new(&name.replace("{var}", key))?;
    for item in fs::read_dir(dir)? {
        check()?;
        let entry = item?;
        let file = entry.file_name();
        if (pat.matches_path_with(Path::new(&file), super::glob_options())
            && matches_kind(&entry.path(), is_dir))
            || (child != rest
                && !file.as_encoded_bytes().starts_with(b".")
                && entry.path().is_dir())
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn period(meta: &Meta, bounds: Option<&[String; 2]>) -> Result<Range<usize>> {
    let Some([start, end]) = bounds else {
        return Ok(0..meta.nt());
    };
    let (start, end) = (start.trim(), end.trim());
    // 地形などの静的場は、同じ登録内の時変量と組み合わせても全期間で共用する。
    if meta.times.is_empty() || start.is_empty() && end.is_empty() {
        return Ok(0..meta.nt());
    }
    // 日付だけの終端はその日の末尾まで含める。Z 付きの日付も同じ扱いにする。
    let date = end.trim_end_matches(['Z', 'z']);
    let end = if (date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()))
        || (date
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '-' | '/'))
            && date.matches(['-', '/']).count() == 2)
    {
        date
    } else {
        end
    };
    let [first, last] = commands::time_range(meta, start, end, 0, 0).with_context(|| {
        format!(
            "{} の指定期間 {start} 〜 {end} を確認してください。",
            meta.name
        )
    })?;
    Ok(first..last + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::load;
    use crate::model::{Plane, Reader, Source};
    use crate::time::Stamp;
    use tempfile::tempdir;

    struct NeverRead;
    impl Reader for NeverRead {
        fn read(&mut self, _: usize, _: usize) -> Result<Plane> {
            panic!("registration must not read any values")
        }
    }

    #[test]
    fn discover_names_without_reading_values() -> Result<()> {
        let d = tempdir()?;
        for name in ["t", "v", "u", "water_vapor"] {
            fs::create_dir(d.path().join(name))?;
            fs::write(d.path().join(name).join(format!("{name}_202501.nc")), [])?;
            fs::write(d.path().join(format!("era5_{name}_202501.nc")), [])?;
            fs::write(d.path().join(format!("{name}_{name}_202501.nc")), [])?;
        }
        fs::create_dir(d.path().join("metadata"))?;
        fs::write(d.path().join("metadata/units.txt"), [])?;
        fs::create_dir(d.path().join("[old"))?;
        let cfg: Config = toml::from_str(&format!(
            r#"
        [hosts.host]
        era5="{}"
        [datasets.daily]
        root="era5"
        pattern="{{var}}/{{var}}_??????.nc"
        [datasets.recursive]
        root="era5"
        pattern="{{var}}/**/{{var}}_??????.nc"
        [datasets.single]
        root="era5"
        pattern="era5_{{var}}_??????.nc"
        [datasets.repeated]
        root="era5"
        pattern="{{var}}_{{var}}_??????.nc"
        [datasets.known]
        root="era5"
        pattern="*.nc"
        names=["q"]
        variables.rain="precipitation"
        "#,
            d.path().display()
        ))?;
        for dataset in ["daily", "recursive", "single", "repeated"] {
            assert_eq!(
                cfg.candidates("host", dataset, &|| Ok(()))?,
                ["t", "u", "v", "water_vapor"]
            );
        }
        let (job, inventory) = cfg.selection("host", "known", &[], &|| Ok(()))?;
        assert!(job.patterns.is_empty());
        assert_eq!(
            inventory,
            Inventory::Dataset {
                name: "known".into(),
                vars: vec![
                    ("q".into(), "q".into()),
                    ("rain".into(), "precipitation".into())
                ],
            }
        );
        Ok(())
    }

    #[test]
    fn wildcard_keeps_date_and_product_suffix_out_of_the_variable() -> Result<()> {
        let d = tempdir()?;
        fs::write(d.path().join("era5_broken_202412_6hr.nc"), [])?;
        fs::copy(
            "tests/data/temp_day.nc",
            d.path().join("era5_t_202412_6hr.nc"),
        )?;
        // 同じ命名規則が続いても全ファイルのヘッダーを読まない。
        fs::write(d.path().join("era5_t_202501_6hr.nc"), [])?;
        let cfg: Config = toml::from_str(&format!(
            r#"[datasets.test]
            root="{}"
            pattern="era5_{{var}}_*.nc"
            "#,
            d.path().display()
        ))?;
        assert_eq!(cfg.candidates("host", "test", &|| Ok(()))?, ["t"]);
        Ok(())
    }

    #[test]
    fn period_end_is_inclusive_and_archive_remains_available() -> Result<()> {
        let dir = tempdir()?;
        fs::write(dir.path().join("all.nc"), [])?;
        let cfg: Config = toml::from_str(&format!(
            r#"
            [hosts.host]
            data="{}"
            [datasets.test]
            root="data"
            pattern="*.nc"
            period=["2021-12-31", "2022-01-01"]
            variables.rain="precipitation"
            units.rain="mm/h"
            standard_names.rain="precipitation_flux"
        "#,
            dir.path().display()
        ))?;
        assert!(cfg.resolve("wrong", "test", &["rain".into()]).is_err());
        let job = cfg.resolve("host", "test", &["rain".into()])?;
        let dates = [
            "2021-12-30",
            "2021-12-31",
            "2022/1/1 11:00Z",
            "2022-01-01T23:59:59Z",
            "2022-01-02",
        ];
        let times = dates
            .iter()
            .map(|s| Stamp::parse(s, Default::default()))
            .collect::<Result<Vec<_>>>()?;
        let c = load(job, |path| {
            Ok(["precipitation", "t"]
                .map(|name| Source {
                    meta: Meta {
                        name: name.to_owned(),
                        times: times.clone().into(),
                        ..Meta::default()
                    },
                    paths: vec![path.into()],
                    reader: Box::new(NeverRead),
                })
                .into())
        })?;
        assert_eq!(c.fields.len(), 1);
        assert_eq!(c.fields[0].meta.name, "precipitation");
        let meta = &c.fields[0].meta;
        assert_eq!(meta.units, "mm/h");
        assert_eq!(meta.standard_name, "precipitation_flux");
        assert_eq!(meta.nt(), 5);
        assert_eq!(c.periods[0], 1..4);
        assert_eq!(period(meta, None)?, 0..5);
        assert_eq!(
            period(meta, Some(&["2021-12-31".into(), "2022/1/1 11:00Z".into()]))?,
            1..3
        );
        assert!(period(meta, Some(&["2022-01-10".into(), "2022-01-20".into()])).is_err());
        assert!(period(meta, Some(&["2022-01-02".into(), "2021-12-31".into()])).is_err());
        Ok(())
    }

    #[test]
    fn registered_periods_use_the_dataset_calendar_and_time_syntax() -> Result<()> {
        use crate::time::Calendar::Day360;

        let dates = [
            "1999-12-30 18:00Z",
            "2000-01-01 00:00Z",
            "2000-01-01 12:00Z",
            "2000-01-30 23:59:59Z",
            "2000-02-01",
            "2000-02-30 18:00Z",
            "2000-03-01",
            "2001-01-01",
        ];
        let meta = Meta {
            name: "t".into(),
            calendar: Day360,
            times: dates
                .iter()
                .map(|s| Stamp::parse(s, Day360))
                .collect::<Result<Vec<_>>>()?
                .into(),
            ..Meta::default()
        };
        for (setting, expected) in [
            (r#"["2000", "2000"]"#, 1..7),
            (r#"["2000-01", "2000-02"]"#, 1..6),
            (r#"["2000-01-01", "2000-01-01Z"]"#, 1..3),
            (r#"["", "2000-01"]"#, 0..4),
            (r#"["2000-02", ""]"#, 4..8),
            (r#"["", ""]"#, 0..8),
            (r#""2000-01..2000-02""#, 1..6),
            (r#""2000-01-01 12:00Z..2000-02-30 18:00Z""#, 2..6),
            (r#""..2000-01""#, 0..4),
            (r#""2000-02..""#, 4..8),
            (r#""2000-01""#, 1..4),
            (r#""2000-01-01T12:00Z:2000-02-30T18:00Z""#, 2..6),
        ] {
            let cfg: Config = toml::from_str(&format!(
                "[datasets.test]\nroot='/data'\npattern='*.nc'\nperiod={setting}"
            ))?;
            let job = cfg.resolve("host", "test", &["t".into()])?;
            assert_eq!(period(&meta, job.period.as_ref())?, expected, "{setting}");
        }
        assert!(period(&meta, Some(&["2000-02-31".into(), "".into()])).is_err());
        assert!(period(&meta, Some(&["2001".into(), "2000".into()])).is_err());
        let static_meta = Meta::default();
        assert_eq!(period(&static_meta, Some(&["".into(), "".into()]))?, 0..1);
        assert_eq!(
            period(&static_meta, Some(&["2000".into(), "".into()]))?,
            0..1
        );
        Ok(())
    }

    #[test]
    fn registered_metadata_fixes_keep_distinct_measurements_separate() -> Result<()> {
        let dir = tempdir()?;
        for year in [1978, 1979, 2025] {
            fs::write(dir.path().join(format!("{year}.nc")), [])?;
        }
        let config: Config = toml::from_str(&format!(
            r#"[datasets.wind]
            root="{}"
            pattern="????.nc"
            period="1979.."
            units.v="m s-1"
            unit_corrections.v=["m", "m s-1"]
            standard_names.v="northward_wind"
            bounds_decimals=1
            "#,
            dir.path().display(),
        ))?;
        let read = |path: &Path| -> Result<Vec<Source>> {
            let year = path.file_stem().unwrap().to_str().unwrap().parse()?;
            let time = Stamp::new(year, 1, 1, 0, 0, 0, Default::default())?;
            let edge = match year {
                1978 => 128.1_f32.next_down() as f64,
                1979 => 128.1_f32 as f64,
                _ => 128.1,
            };
            Ok(vec![Source {
                meta: Meta {
                    name: "v".into(),
                    units: match year {
                        1978 => "m",
                        1979 => "m s-1",
                        _ => "",
                    }
                    .into(),
                    times: vec![time].into(),
                    lon: vec![128.05],
                    lat: vec![0.05],
                    bounds_lon: vec![[128., edge]],
                    bounds_lat: vec![[0., 0.1]],
                    ..Default::default()
                },
                paths: vec![path.into()],
                reader: Box::new(NeverRead),
            }])
        };
        let job = || config.resolve("host", "wind", &["v".into()]);
        let first = load(job()?, read)?;
        assert_eq!(first.fields.len(), 1);
        assert_eq!(first.fields[0].meta.bounds_lon, [[128., 128.1]]);
        assert_eq!(first.fields[0].meta.units, "m s-1");
        assert_eq!(first.periods[0], 1..3);
        fs::write(dir.path().join("2026.nc"), [])?;
        assert_eq!(load(job()?, read)?.periods[0], 1..4);
        let other = load(job()?, |p| {
            let mut f = read(p)?;
            match f[0].meta.times[0].year {
                2025 => f[0].meta.units = "km/h".into(),
                2026 => f[0].meta.bounds_lon[0][1] = 128.101,
                _ => {}
            }
            Ok(f)
        })?;
        assert_eq!(other.fields.len(), 3);
        let mut raw = job()?;
        raw.hints.clear();
        raw.period = None;
        assert_eq!(load(raw, read)?.fields.len(), 3);
        Ok(())
    }

    #[test]
    fn variable_patterns_share_file_reads_and_preserve_selection_order() -> Result<()> {
        let d = tempdir()?;
        fs::create_dir(d.path().join("wind"))?;
        fs::create_dir(d.path().join("humidity"))?;
        fs::write(d.path().join("wind/wind_01.nc"), [])?;
        fs::write(d.path().join("humidity/q_01.nc"), [])?;
        let cfg: Config = toml::from_str(&format!(
            r#"[datasets.test]
            root="{}"
            pattern="wind/wind_*.nc"
            names=["u", "v"]
            variables.u="eastward"
            variables.v="northward"
            patterns.q="humidity/{{var}}_*.nc"
            "#,
            d.path().display()
        ))?;
        assert_eq!(cfg.candidates("host", "test", &|| Ok(()))?, ["q", "u", "v"]);
        let (job, inventory) = cfg.selection(
            "host",
            "test",
            &["v".into(), "q".into(), "u".into()],
            &|| Ok(()),
        )?;
        assert_eq!(
            inventory,
            Inventory::Dataset {
                name: "test".into(),
                vars: vec![
                    ("q".into(), "q".into()),
                    ("u".into(), "eastward".into()),
                    ("v".into(), "northward".into()),
                ],
            }
        );
        let mut reads = Vec::new();
        let catalog = load(job, |path| {
            reads.push(path.to_owned());
            let names = if path.ends_with("wind/wind_01.nc") {
                vec!["eastward", "northward"]
            } else {
                vec!["q"]
            };
            Ok(names
                .into_iter()
                .map(|name| Source {
                    meta: Meta {
                        name: name.into(),
                        ..Meta::default()
                    },
                    paths: vec![path.into()],
                    reader: Box::new(NeverRead),
                })
                .collect())
        })?;
        assert_eq!(reads.len(), 2);
        assert_eq!(
            catalog
                .fields
                .iter()
                .map(|s| s.meta.name.as_str())
                .collect::<Vec<_>>(),
            ["northward", "q", "eastward"]
        );
        Ok(())
    }

    #[test]
    fn pattern_keys_augment_discovered_names_and_require_relative_paths() -> Result<()> {
        let d = tempdir()?;
        fs::copy("tests/data/temp_day.nc", d.path().join("wind.nc"))?;
        let config = |pattern: &str| -> Result<Config> {
            Ok(toml::from_str(&format!(
                "[datasets.test]\nroot='{}'\npattern='wind.nc'\npatterns.q='{pattern}'",
                d.path().display()
            ))?)
        };
        let cfg = config("humidity/*.nc")?;
        assert_eq!(cfg.candidates("host", "test", &|| Ok(()))?, ["q", "t"]);
        let (job, _) = cfg.selection("host", "test", &["t".into()], &|| Ok(()))?;
        let catalog = load(job, |_| {
            panic!("候補検出で開いたファイルを再度読んでいます")
        })?;
        assert_eq!(catalog.fields[0].meta.name, "t");
        let alternatives: Config = toml::from_str(&format!(
            "[datasets.test]\nroot='{}'\npattern='{{wind,other}}.nc'\npatterns.q='humidity/*.nc'",
            d.path().display()
        ))?;
        assert_eq!(
            alternatives.candidates("host", "test", &|| Ok(()))?,
            ["q", "t"]
        );
        assert!(
            config("/other/*.nc")?
                .resolve("host", "test", &["q".into()])
                .is_err()
        );
        assert!(config("")?.resolve("host", "test", &["q".into()]).is_err());
        Ok(())
    }

    #[test]
    fn kochi_roots_are_opt_in_and_do_not_select_another_host() -> Result<()> {
        let d = tempdir()?;
        let p = d.path().join("hosts.toml");
        fs::write(&p, "[host]\nreanalysis = '/data/era5'\n")?;
        let cfg: Config = toml::from_str(&format!(
            r#"
         kochi = "{}"
         [datasets.six]
         root="reanalysis"
         pattern="{{var}}/{{var}}_??????.nc"
         "#,
            p.display()
        ))?;
        assert!(cfg.resolve("other", "six", &["u".into()]).is_err());
        let job = cfg.resolve("host", "six", &["u".into(), "v".into()])?;
        assert_eq!(
            job.patterns[1],
            ("/data/era5/v/v_??????.nc".into(), Some("v".into()))
        );
        Ok(())
    }
}
