//! 直接指定した系列と同じ命名規則の風ファイルを、操作時に限って探す。
use crate::color::{Kind, classify};
use crate::model::Meta;
use anyhow::Result;
use glob::{MatchOptions, Pattern};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

fn extension(path: &Path) -> &str {
    path.extension().and_then(|s| s.to_str()).unwrap_or("")
}

fn matches(pattern: &str, path: &Path) -> bool {
    Pattern::new(pattern).is_ok_and(|p| {
        p.matches_path_with(
            path,
            MatchOptions {
                require_literal_separator: true,
                require_literal_leading_dot: true,
                ..MatchOptions::new()
            },
        )
    })
}

// 区切り文字に挟まれた変数名だけを置換する。
fn replace_token(text: &str, from: &str, to: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    let mut found = lower.match_indices(from).filter(|(i, _)| {
        let end = i + from.len();
        let boundary = |b: u8| matches!(b, b'_' | b'-' | b'.');
        (*i == 0 || boundary(lower.as_bytes()[i - 1]))
            && (end == lower.len() || boundary(lower.as_bytes()[end]))
    });
    let (start, _) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let end = start + from.len();
    let replacement = if text[start..end].bytes().all(|b| b.is_ascii_uppercase()) {
        to.to_ascii_uppercase()
    } else {
        to.to_owned()
    };
    Some(format!("{}{replacement}{}", &text[..start], &text[end..]))
}

#[derive(Clone, Copy)]
enum Layout {
    File,
    Directory,
    Child,
}

fn substitute(path: &Path, from: &str, to: &str, layout: Layout) -> Option<PathBuf> {
    let parent = path.parent()?;
    let file = path.file_name()?.to_str()?;
    let renamed = replace_token(file, from, to);
    let directory = parent.file_name().and_then(|n| n.to_str());
    let same_dir = directory.is_some_and(|n| n.eq_ignore_ascii_case(from));
    match layout {
        Layout::File => Some(parent.join(renamed?)),
        Layout::Directory if same_dir => {
            let root = parent.parent()?;
            let directory = replace_token(directory?, from, to)?;
            Some(
                root.join(directory)
                    .join(renamed.as_deref().unwrap_or(file)),
            )
        }
        Layout::Child if !same_dir => Some(parent.join(to).join(renamed?)),
        _ => None,
    }
}

fn role(meta: &Meta) -> Option<char> {
    match classify(meta) {
        Kind::U if super::wind_unit(&meta.units).is_some() => Some('u'),
        Kind::V if super::wind_unit(&meta.units).is_some() => Some('v'),
        Kind::Vertical if super::vertical_component(meta).is_some() => Some('w'),
        _ => None,
    }
}

fn compatible_sample(current: &Meta, wind: &Meta) -> bool {
    super::same_grid(current, wind)
        && current.calendar == wind.calendar
        && current.variant == wind.variant
        && (super::surface_pair(current, wind)
            || (current.z_unit == wind.z_unit
                && current.z_down == wind.z_down
                && (current.levels.is_empty() == wind.levels.is_empty())
                && (current.levels.is_empty()
                    || wind.levels.iter().any(|z| current.levels.contains(z)))))
        && current.times.is_empty() == wind.times.is_empty()
        && (current.times.is_empty()
            || wind
                .times
                .iter()
                .any(|t| current.times.binary_search(t).is_ok()))
        && current.cell_methods == wind.cell_methods
}

// GrADS の記述子だけを読み、DSET やそのテンプレートには触れない。
fn ctl_fields(path: &Path) -> Option<Vec<Meta>> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(1 << 20)
        .read_to_string(&mut text)
        .ok()?;
    let mut fields = Vec::<Meta>::new();
    let mut in_vars = false;
    for line in text.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        let Some(key) = words.next() else { continue };
        if key.starts_with(['*', '#', '@']) {
            continue;
        }
        if key.eq_ignore_ascii_case("endvars") {
            for attr in text.lines().map(str::trim) {
                let mut parts = attr.split_whitespace();
                if parts.next() != Some("@") {
                    continue;
                }
                let Some(name) = parts.next() else { continue };
                if !parts
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("string"))
                {
                    continue;
                }
                let Some(key) = parts.next() else { continue };
                if let Some(field) = fields
                    .iter_mut()
                    .find(|f| f.name.eq_ignore_ascii_case(name))
                {
                    let value = parts
                        .collect::<Vec<_>>()
                        .join(" ")
                        .trim_matches('"')
                        .to_owned();
                    match key.to_ascii_lowercase().as_str() {
                        "standard_name" => field.standard_name = value,
                        "long_name" => field.long_name = value,
                        "units" => field.units = value,
                        _ => (),
                    }
                }
            }
            return Some(fields);
        }
        if key.eq_ignore_ascii_case("vars") {
            in_vars = true;
        } else if in_vars {
            words.next()?.parse::<usize>().ok()?;
            words.next()?;
            let desc = words.collect::<Vec<_>>().join(" ");
            let (long_name, units) = desc
                .strip_suffix(']')
                .and_then(|s| s.rsplit_once('['))
                .unwrap_or((&desc, ""));
            fields.push(Meta {
                name: key.into(),
                long_name: long_name.trim().into(),
                units: units.trim().into(),
                ..Meta::default()
            });
        }
    }
    None
}

fn targets(token: &str) -> &'static [(char, &'static str)] {
    match token {
        "t2m" | "2t" | "2d" | "q2m" | "d2m" | "rh2m" => &[
            ('u', "u10"),
            ('v', "v10"),
            ('u', "10u"),
            ('v', "10v"),
            ('*', "wind"),
        ],
        "spfh" | "tmp" | "hgt" | "rh" => {
            &[('u', "ugrd"), ('v', "vgrd"), ('w', "vvel"), ('*', "wind")]
        }
        "hus" | "huss" | "ta" | "zg" => &[('u', "ua"), ('v', "va"), ('w', "wap"), ('*', "wind")],
        "sphum" => &[('u', "uwnd"), ('v', "vwnd"), ('w', "omega"), ('*', "wind")],
        _ => &[
            ('u', "u"),
            ('v', "v"),
            ('w', "w"),
            ('w', "omega"),
            ('*', "wind"),
        ],
    }
}

/// 名前が対応する少数の代表ファイルのみ確認する。選択後に全系列を照合する。
pub(crate) fn candidates(
    args: &[String],
    current: &Meta,
    paths: &[PathBuf],
    check: &dyn Fn() -> Result<()>,
) -> Result<Vec<(String, char, Vec<String>)>> {
    if args.first().is_none_or(|s| s == "-d" || s == "-g") {
        return Ok(vec![]);
    }
    let Some(first) = paths.first() else {
        return Ok(vec![]);
    };
    let ext = extension(first).to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "nc" | "nc4" | "cdf" | "ctl" | "grb" | "grb1" | "grb2" | "grib" | "grib1" | "grib2"
    ) {
        return Ok(vec![]);
    }
    // ctl の paths には記述子と DSET が含まれる。
    let paths = paths
        .iter()
        .filter(|p| extension(p).eq_ignore_ascii_case(&ext))
        .collect::<Vec<_>>();
    let name = current
        .name
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let mut tokens = vec![name.as_str()];
    if matches!(
        name.as_str(),
        "q" | "hus" | "huss" | "sphum" | "spfh" | "specific_humidity"
    ) || current
        .standard_name
        .eq_ignore_ascii_case("specific_humidity")
    {
        tokens.extend(["q", "spfh", "hus", "huss", "sphum", "specific_humidity"]);
    }
    let Some(token) = tokens.into_iter().find(|s| {
        !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && (first
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| replace_token(n, s, "_"))
                .is_some()
                || first
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(s)))
    }) else {
        return Ok(vec![]);
    };

    let mut result = Vec::new();
    let mut seen = HashSet::new();
    // 明示入力と元系列の両端の実体を照合し、リンクによる重複も避ける。
    let identity = |p: &Path| p.metadata().ok().map(|m| (m.dev(), m.ino()));
    let input_ids = args
        .iter()
        .filter(|s| *s != "--" && !s.contains(['*', '?', '[']))
        .filter_map(|s| identity(Path::new(s)))
        .chain(paths.first().and_then(|p| identity(p)))
        .chain(paths.last().and_then(|p| identity(p)))
        .collect::<HashSet<_>>();
    // glob は元の期間パターンを保ち、個別指定のときだけパス列を作る。
    let pattern = args
        .iter()
        .find(|arg| arg.contains(['*', '?', '[']) && paths.iter().all(|p| matches(arg, p)));
    for &(expected, target) in targets(token) {
        for layout in [Layout::File, Layout::Directory, Layout::Child] {
            check()?;
            let Some(sample) = substitute(first, token, target, layout) else {
                continue;
            };
            let Some(last) = paths
                .last()
                .and_then(|p| substitute(p, token, target, layout))
            else {
                continue;
            };
            // 全パスのディレクトリ走査は行わず、先頭と末尾の対応だけ確認する。
            if !sample.is_file()
                || !last.is_file()
                || identity(&sample).is_some_and(|id| input_ids.contains(&id))
                || args
                    .iter()
                    .filter(|s| *s != "--")
                    .any(|s| matches(s, &sample))
            {
                continue;
            }
            if !seen.insert(sample.clone()) {
                continue;
            }
            let additions = if let Some(pattern) =
                pattern.and_then(|arg| substitute(Path::new(arg), token, target, layout))
            {
                vec![pattern.to_string_lossy().into_owned()]
            } else {
                let Some(samples) = paths
                    .iter()
                    .map(|p| substitute(p, token, target, layout))
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                samples
                    .iter()
                    .map(|p| p.to_string_lossy().into_owned())
                    .collect()
            };

            if matches!(ext.as_str(), "nc" | "nc4" | "cdf") {
                // 物理量の面は読まず、座標と属性だけを取得する。
                let fields = crate::nc::open_with_cache(&sample, None);
                check()?;
                let Ok(fields) = fields else { continue };
                for field in fields {
                    let Ok(field) = crate::grid::normalize(field) else {
                        continue;
                    };
                    let meta = &field.meta;
                    if let Some(r) = role(meta)
                        && (expected == '*' || expected == r)
                        && compatible_sample(current, meta)
                    {
                        result.push((meta.name.clone(), r, additions.clone()));
                    }
                }
            } else if ext == "ctl" {
                let fields = ctl_fields(&sample);
                check()?;
                for meta in fields.into_iter().flatten() {
                    if let Some(r) = role(&meta)
                        && (expected == '*' || expected == r)
                    {
                        result.push((meta.name, r, additions.clone()));
                    }
                }
            } else if expected != '*' {
                // GRIB の索引作成は全メッセージを走査する。一般的な shortName を仮提案し、選択時に検証する。
                result.push((expected.to_string(), expected, additions));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn humidity(path: &Path) -> Result<Meta> {
        let fields = crate::nc::open_with_cache(path, None)?;
        for field in fields {
            let field = crate::grid::normalize(field)?;
            if field.meta.name == "q" {
                return Ok(field.meta);
            }
        }
        anyhow::bail!("q がありません")
    }

    #[test]
    fn names_and_layouts_are_limited() {
        assert_eq!(
            replace_token("era5_q_2018.nc", "q", "u").as_deref(),
            Some("era5_u_2018.nc")
        );
        assert_eq!(
            replace_token("Q_2018.nc", "q", "u").as_deref(),
            Some("U_2018.nc")
        );
        assert!(replace_token("squall_2018.nc", "q", "u").is_none());
        assert!(replace_token("q_q.nc", "q", "u").is_none());
        assert_eq!(
            substitute(Path::new("q/q_2018.nc"), "q", "u", Layout::Directory).unwrap(),
            Path::new("u/u_2018.nc")
        );
        assert_eq!(
            substitute(Path::new("q_*.nc"), "q", "wind", Layout::Child).unwrap(),
            Path::new("wind/wind_*.nc")
        );
        assert_eq!(
            substitute(Path::new("q_2018.nc"), "q", "u", Layout::File).unwrap(),
            Path::new("u_2018.nc")
        );
    }

    #[test]
    fn split_and_combined_netcdf_candidates() -> Result<()> {
        let dir = tempdir()?;
        for name in ["q", "u", "v", "wind"] {
            fs::create_dir(dir.path().join(name))?;
            for year in ["2018", "2019"] {
                fs::copy(
                    ".qa/fixtures/uvq.nc",
                    dir.path().join(name).join(format!("{name}_{year}.nc")),
                )?;
            }
        }
        let q = dir.path().join("q/q_2018.nc");
        let paths = vec![q.clone(), dir.path().join("q/q_2019.nc")];
        let current = humidity(&q)?;
        let args = vec![format!("{}/q/q_*.nc", dir.path().display())];
        let found = candidates(&args, &current, &paths, &|| Ok(()))?;
        for (name, role) in [("u", 'u'), ("v", 'v')] {
            assert!(found.iter().any(|(n, r, p)| n == name
                && *r == role
                && p == &[format!("{}/{name}/{name}_*.nc", dir.path().display())]));
        }
        for (name, role) in [("u", 'u'), ("v", 'v')] {
            assert!(found.iter().any(|(n, r, p)| n == name
                && *r == role
                && p == &[format!("{}/wind/wind_*.nc", dir.path().display())]));
        }
        assert!(!found.iter().any(|(_, r, _)| *r == 'w'));
        let mut args = args;
        args.push(format!("{}/u/u_*.nc", dir.path().display()));
        let found = candidates(&args, &current, &paths, &|| Ok(()))?;
        assert!(
            !found
                .iter()
                .any(|(_, _, p)| p == &[format!("{}/u/u_*.nc", dir.path().display())])
        );
        Ok(())
    }

    #[test]
    fn grib_names_are_tentative_and_do_not_read_data() -> Result<()> {
        let dir = tempdir()?;
        for name in ["spfh", "ugrd", "vgrd", "vvel"] {
            fs::create_dir(dir.path().join(name))?;
            fs::write(dir.path().join(name).join(format!("{name}_2018.grb")), [])?;
        }
        let q = dir.path().join("spfh/spfh_2018.grb");
        let current = Meta {
            name: "q".into(),
            ..Meta::default()
        };
        let args = vec![q.to_string_lossy().into_owned()];
        let found = candidates(&args, &current, &[q], &|| Ok(()))?;
        assert_eq!(
            found.iter().map(|(_, r, _)| *r).collect::<Vec<_>>(),
            ['u', 'v', 'w']
        );
        assert_eq!(
            found.iter().map(|(n, _, _)| n.as_str()).collect::<Vec<_>>(),
            ["u", "v", "w"]
        );
        Ok(())
    }

    #[test]
    fn ctl_reads_only_the_descriptor() -> Result<()> {
        let dir = tempdir()?;
        let ctl = dir.path().join("wind.ctl");
        fs::write(
            &ctl,
            "dset ^missing.dat\nvars 2\nu  2  99  Eastward wind [m/s]\nv 2 99 Northward wind [m/s]\nendvars\n",
        )?;
        let fields = ctl_fields(&ctl).unwrap();
        assert_eq!(
            fields.iter().filter_map(role).collect::<Vec<_>>(),
            ['u', 'v']
        );
        Ok(())
    }

    #[test]
    fn rejects_different_axes_and_stops_on_cancel() -> Result<()> {
        let dir = tempdir()?;
        let q = dir.path().join("q.nc");
        let u = dir.path().join("u.nc");
        fs::copy(".qa/fixtures/uvq.nc", &q)?;
        fs::copy(".qa/fixtures/uvq.nc", &u)?;
        let current = humidity(&q)?;
        let mut different = current.clone();
        different.lon[0] += 1.;
        assert!(!compatible_sample(&current, &different));
        different = current.clone();
        different.z_unit = "m".into();
        assert!(!compatible_sample(&current, &different));
        let args = vec![q.to_string_lossy().into_owned()];
        assert!(candidates(&args, &current, &[q], &|| anyhow::bail!("中止")).is_err());
        Ok(())
    }

    #[test]
    fn does_not_propose_an_alias_of_an_open_file() -> Result<()> {
        let dir = tempdir()?;
        let q = dir.path().join("q.nc");
        fs::copy(".qa/fixtures/uvq.nc", &q)?;
        fs::hard_link(&q, dir.path().join("u.nc"))?;
        let current = humidity(&q)?;
        let args = vec![q.to_string_lossy().into_owned()];
        assert!(candidates(&args, &current, &[q], &|| Ok(()))?.is_empty());
        Ok(())
    }
}
