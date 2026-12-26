//! 直接指定のファイルを、明示的に関連付けた同一製品の収録期間に拡げる。
use super::{Config, host, location, read};
use crate::catalog::{Catalog, align, expand_braces, glob_options, load, merge, open};
use crate::model::Source;
use anyhow::{Context, Result, ensure};
use glob::Pattern;
use std::{
    collections::BTreeMap,
    path::{Path, absolute},
};

/// 気候値または偏差を求める段階でのみ呼ぶ。返す変数番号と層は open(args) と同じ。
/// 表示中の時刻番号はここでは使わず、呼び出し側が対象の日時を照合する。
pub fn open_reference(args: &[String]) -> Result<Option<Catalog>> {
    // -d は全収録期間を保持する。ローカルのパスに紐づく登録はクラウドには適用しない。
    if args.first().is_some_and(|s| s == "-d") || crate::cloud::requested(args) {
        return Ok(None);
    }
    let p = location()?;
    if !p.try_exists()? {
        return Ok(None);
    }
    let cfg: Config = read(&p)?;
    if !cfg.datasets.values().any(|d| d.climate) {
        return Ok(None);
    }
    cfg.references(&host()?, open(args)?, crate::open_file)
        .with_context(|| format!("気候値の参照元を確認してください。{}", p.display()))
}

impl Config {
    fn references(
        &self,
        host: &str,
        mut current: Catalog,
        mut reader: impl FnMut(&Path) -> Result<Vec<Source>>,
    ) -> Result<Option<Catalog>> {
        let mut jobs = BTreeMap::<&str, Vec<(usize, String)>>::new();
        for (i, s) in current.fields.iter().enumerate() {
            if s.meta.times.is_empty() {
                continue;
            }
            let ctl = s.paths.iter().any(|p| is_ctl(p));
            let paths = s
                .paths
                .iter()
                .filter(|p| !ctl || is_ctl(p))
                .map(absolute)
                .collect::<std::io::Result<Vec<_>>>()?;
            let mut previous = None;
            for (name, d) in self.datasets.iter().filter(|(_, d)| d.climate) {
                // 同一設定を複数ホストで共有しても、別ホストの場所は一切使わない。
                let Ok(root) = self.root(host, d) else {
                    continue;
                };
                let mut aliases: Vec<_> = d
                    .variables
                    .iter()
                    .filter_map(|(alias, internal)| (internal == &s.meta.name).then_some(alias))
                    .collect();
                // 対応する登録名がない変数だけ、実変数名で既定のパターンを使う。
                if aliases.is_empty()
                    && d.variables
                        .get(&s.meta.name)
                        .is_none_or(|internal| internal == &s.meta.name)
                {
                    aliases.push(&s.meta.name);
                }
                for var in aliases {
                    let pattern = d.pattern(var);
                    if pattern.contains("{var}")
                        && (var == ".." || var.contains(['/', '*', '?', '[', ']', '{', '}']))
                    {
                        continue;
                    }
                    let pattern = root.join(pattern.replace("{var}", var));
                    let matches = expand_braces(&pattern.to_string_lossy())?
                        .into_iter()
                        .map(|s| Pattern::new(&s))
                        .collect::<Result<Vec<_>, _>>()?;
                    if !paths.iter().all(|p| {
                        matches
                            .iter()
                            .any(|g| g.matches_path_with(p, glob_options()))
                    }) {
                        continue;
                    }
                    if let Some(other) = previous {
                        anyhow::bail!("{} の参照先が重複しています。{other}, {name}", s.meta.name);
                    }
                    previous = Some(name);
                    jobs.entry(name).or_default().push((i, var.clone()));
                    break;
                }
            }
        }
        if jobs.is_empty() {
            return Ok(None);
        }
        for (name, ids) in jobs {
            let vars: Vec<_> = ids.iter().map(|(_, v)| v.clone()).collect();
            let mut job = self.resolve(host, name, &vars)?;
            job.period = None;
            // 直接指定時の属性を維持する。-d 専用の補足設定で別系列と判定しない。
            job.hints.clear();
            let mut full = load(job, &mut reader)?;
            current.warnings.append(&mut full.warnings);
            for (i, _) in ids {
                let field = &current.fields[i].meta;
                let found: Vec<_> = full
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| {
                        merge::same_series(field, &s.meta)
                            && field.levels.iter().all(|z| s.meta.levels.contains(z))
                            && field
                                .times
                                .iter()
                                .all(|t| s.meta.times.binary_search(t).is_ok())
                    })
                    .map(|(n, _)| n)
                    .collect();
                ensure!(
                    found.len() == 1,
                    "{name} 内に {} と一致する参照系列が {} 件あります。{}",
                    field.name,
                    found.len(),
                    current.warnings.join("\n")
                );
                let reference =
                    align::reference_levels(full.fields.swap_remove(found[0]), &field.levels);
                current.periods[i] = 0..reference.meta.nt();
                current.fields[i] = reference;
            }
        }
        Ok(Some(current))
    }
}

fn is_ctl(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ctl"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Meta, Plane, Reader};
    use crate::time::{Calendar, Stamp};
    use tempfile::tempdir;

    struct Values(i32);
    impl Reader for Values {
        fn read(&mut self, _: usize, z: usize) -> Result<Plane> {
            Ok(vec![self.0 as f32 + z as f32].into())
        }
    }

    fn fake(path: &Path) -> Result<Vec<Source>> {
        let date = path
            .file_stem()
            .unwrap()
            .to_str()
            .unwrap()
            .split_once('_')
            .unwrap()
            .1;
        let t = Stamp::parse(date, Calendar::Gregorian)?;
        Ok(vec![Source {
            meta: Meta {
                name: "temperature".into(),
                times: vec![t].into(),
                levels: vec![1000., 850.],
                z_unit: "hPa".into(),
                z_down: true,
                ..Meta::default()
            },
            reader: Box::new(Values(t.year)),
            paths: vec![path.to_owned()],
        }])
    }

    fn wind_and_humidity(path: &Path) -> Result<Vec<Source>> {
        let stem = path.file_stem().unwrap().to_str().unwrap();
        let (product, date) = stem.split_once('_').unwrap();
        let time = Stamp::parse(date, Calendar::Gregorian)?;
        let names: &[&str] = if product == "wind" {
            &["eastward", "northward"]
        } else {
            &["q"]
        };
        Ok(names
            .iter()
            .map(|name| Source {
                meta: Meta {
                    name: (*name).into(),
                    times: vec![time].into(),
                    ..Meta::default()
                },
                reader: Box::new(Values(time.year)),
                paths: vec![path.to_owned()],
            })
            .collect())
    }

    #[test]
    fn references_follow_variable_patterns_and_read_shared_files_once() -> Result<()> {
        let root = tempdir()?;
        std::fs::create_dir(root.path().join("wind"))?;
        std::fs::create_dir(root.path().join("humidity"))?;
        for year in [2000, 2001] {
            for (dir, product) in [("wind", "wind"), ("humidity", "q")] {
                std::fs::write(
                    root.path().join(format!("{dir}/{product}_{year}0101.nc")),
                    [],
                )?;
            }
        }
        let args = ["wind/wind_20000101.nc", "humidity/q_20000101.nc"]
            .map(|p| root.path().join(p).display().to_string());
        let direct = load(crate::catalog::Job::direct(&args), wind_and_humidity)?;
        let cfg: Config = toml::from_str(&format!(
            r#"[datasets.test]
            root="{}"
            pattern="wind/wind_*.nc"
            patterns.q="humidity/{{var}}_*.nc"
            variables.u="eastward"
            variables.v="northward"
            climate=true
            period="2050..2051"
            "#,
            root.path().display()
        ))?;
        let mut reads = BTreeMap::<_, usize>::new();
        let mut full = cfg
            .references("host", direct, |path| {
                *reads.entry(path.to_owned()).or_default() += 1;
                wind_and_humidity(path)
            })?
            .unwrap();
        assert_eq!(reads.len(), 4);
        assert!(reads.values().all(|&n| n == 1));
        assert_eq!(full.periods, [0..2, 0..2, 0..2]);
        for field in &mut full.fields {
            assert_eq!(field.meta.times[1].year, 2001);
            assert_eq!(field.read(1, 0)?[0], 2001.);
        }
        Ok(())
    }

    #[test]
    fn a_variable_override_cannot_link_to_the_default_product() -> Result<()> {
        let root = tempdir()?;
        let path = root.path().join("wind_20000101.nc");
        std::fs::write(&path, [])?;
        let direct = load(
            crate::catalog::Job::direct(&[path.display().to_string()]),
            wind_and_humidity,
        )?;
        let cfg: Config = toml::from_str(&format!(
            r#"[datasets.test]
            root="{}"
            pattern="wind_*.nc"
            variables.u="eastward"
            variables.v="northward"
            patterns.u="other/*.nc"
            patterns.v="other/*.nc"
            climate=true
            "#,
            root.path().display()
        ))?;
        assert!(cfg.references("host", direct, wind_and_humidity)?.is_none());
        Ok(())
    }

    #[test]
    fn explicit_links_keep_gap_years_and_ignore_default_period() -> Result<()> {
        let root = tempdir()?;
        let mut paths = Vec::new();
        for year in 2000..=2002 {
            let p = root.path().join(format!("t_{year}0101.nc"));
            std::fs::write(&p, [])?;
            paths.push(p);
        }
        let direct = || {
            load(
                crate::catalog::Job::direct(&[
                    paths[0].display().to_string(),
                    paths[2].display().to_string(),
                ]),
                fake,
            )
        };
        let toml = format!(
            r#"
         [datasets.test]
         root="{}"
         pattern="{{var}}_????????.nc"
         variables.t="temperature"
         climate=true
         period=["2010-01-01","2020-12-31"]
        "#,
            root.path().display()
        );
        let mut cfg: Config = toml::from_str(&toml)?;
        assert_eq!(direct()?.fields[0].meta.nt(), 2);
        let mut full = cfg.references("here", direct()?, fake)?.unwrap();
        assert_eq!(full.periods[0], 0..3);
        assert_eq!(full.fields[0].read(1, 1)?[0], 2002.);
        assert_eq!(full.fields[0].meta.times[1].year, 2001);
        cfg.datasets.get_mut("test").unwrap().climate = false;
        assert!(cfg.references("here", direct()?, fake)?.is_none());
        let twice: Config =
            toml::from_str(&(toml.clone() + &toml.replace("datasets.test", "datasets.other")))?;
        assert!(twice.references("here", direct()?, fake).is_err());
        Ok(())
    }
}
