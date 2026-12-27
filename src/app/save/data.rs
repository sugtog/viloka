//! 格子値の保存範囲。空欄は現在の図の範囲と固定位置を使う。
use super::*;
use crate::{
    commands,
    export::{DataRange, Split},
    model::Meta,
    render::labels,
    view::{Axis, Pick, View},
};
use anyhow::{Context, Result, bail, ensure};

pub(crate) const DATA_MESSAGES: &[(&str, &str)] = &[
    (
        "格子値の保存範囲を確認してください",
        "Check the data export range",
    ),
    (
        "この軸は保存範囲を変更できません",
        "This axis cannot be changed for this export",
    ),
    (
        "保存範囲を重複して指定しています",
        "An export range was specified more than once",
    ),
    (
        "指定した保存範囲に格子点がありません",
        "The selected export range contains no grid points",
    ),
    (
        "経度の保存範囲は東向きに360°以内で指定してください",
        "Specify an eastward longitude range of at most 360 degrees",
    ),
    (
        "領域は region 西 東 南 北 または region all で指定してください",
        "Specify region west east south north or region all",
    ),
    (
        "保存形式と拡張子が一致しません",
        "The file extension does not match the export format",
    ),
    (
        "分割は year、month、day のいずれかを指定してください",
        "Choose year, month or day to split the data",
    ),
    (
        "分割には時刻軸が必要です",
        "Splitting requires an uncollapsed time axis",
    ),
];

const AXES: [Axis; 4] = [Axis::Lon, Axis::Lat, Axis::Time, Axis::Z];

fn axis_of(s: &str) -> Option<Axis> {
    match s.to_ascii_lowercase().as_str() {
        "lon" => Some(Axis::Lon),
        "lat" => Some(Axis::Lat),
        "time" => Some(Axis::Time),
        "lev" | "plev" => Some(Axis::Z),
        _ => None,
    }
}

fn option(s: &str) -> bool {
    axis_of(s).is_some() || s.eq_ignore_ascii_case("region") || s.eq_ignore_ascii_case("split")
}

fn split_value(s: &str) -> Result<Option<Split>> {
    Ok(Some(match s.trim().to_ascii_lowercase().as_str() {
        "" => return Ok(None),
        "year" | "年" => Split::Year,
        "month" | "月" => Split::Month,
        "day" | "日" => Split::Day,
        _ => bail!("分割は year、month、day のいずれかを指定してください"),
    }))
}

fn split_name(split: Split) -> &'static str {
    match split {
        Split::Year => "year",
        Split::Month => "month",
        Split::Day => "day",
    }
}

fn format_name(s: &str) -> Option<Format> {
    match s.to_ascii_lowercase().as_str() {
        "nc" | "netcdf" => Some(Format::NetCdf),
        "grib2" | "grb2" => Some(Format::Grib2),
        "ctl" | "grads" => Some(Format::Grads),
        _ => None,
    }
}

fn file_format(s: &str) -> Option<Format> {
    let ext = std::path::Path::new(s).extension()?.to_str()?;
    match ext.to_ascii_lowercase().as_str() {
        "nc" => Some(Format::NetCdf),
        "grib2" | "grb2" => Some(Format::Grib2),
        "ctl" => Some(Format::Grads),
        _ => None,
    }
}

fn available(view: &View, m: &Meta, axis: Axis) -> bool {
    match axis {
        Axis::Lon | Axis::Lat => view.varies(axis),
        Axis::Time | Axis::Z => {
            let n = if axis == Axis::Time {
                m.times.len()
            } else {
                m.levels.len()
            };
            n > 0
                && !view.analysis.integrates(axis)
                && (view.varies(axis) || matches!(view.pick(axis), Pick::Point(_)))
        }
    }
}

// ドラッグした枠の端ではなく、保存処理が実際に選ぶ最初と最後の格子を示す。
fn range_hint(view: &View, m: &Meta, axis: Axis) -> Result<String> {
    let r = DataRange::default();
    let (first, last) = match axis {
        Axis::Lon | Axis::Lat => {
            let (_, coords) = r.horizontal(view, m, axis)?;
            let a = coords[0];
            let b = coords[coords.len() - 1];
            let angle = |x| {
                if axis == Axis::Lon && b - a > 180. {
                    format!("{}°", number(commands::decimal_angle(x)))
                } else {
                    labels::degree(x, axis == Axis::Lon)
                }
            };
            (angle(a), angle(b))
        }
        Axis::Z | Axis::Time => {
            let span = r.indices(view, m, axis)?;
            let (a, b) = (span.start, span.end - 1);
            if axis == Axis::Time {
                return Ok(labels::time_span(m, a, b));
            }
            (labels::level(m, a), labels::level(m, b))
        }
    };
    Ok(if first == last {
        first
    } else {
        format!("{first} – {last}")
    })
}

fn spatial_range(m: &Meta, axis: Axis, text: &str, base: usize) -> Result<[f64; 2]> {
    let coords = if axis == Axis::Lon { &m.lon } else { &m.lat };
    let (a, b) = match commands::endpoints(axis, text)? {
        Some(("", "")) => (coords[0], *coords.last().unwrap()),
        Some((a, b)) => (
            if a.is_empty() {
                coords[0]
            } else {
                commands::numeric(m, axis, a, base)?
            },
            if b.is_empty() {
                *coords.last().unwrap()
            } else {
                commands::numeric(m, axis, b, base)?
            },
        ),
        None => {
            let i = commands::locate(m, axis, text, base)?;
            (coords[i], coords[i])
        }
    };
    let mut range = [a, b];
    let mut view = View::default();
    if axis == Axis::Lon {
        if range[1] < range[0] {
            range[1] += 360.;
        }
        ensure!(
            range[1] - range[0] <= 360.,
            "経度の保存範囲は東向きに360°以内で指定してください"
        );
        view.region[0..2].copy_from_slice(&range);
    } else {
        if range[1] < range[0] {
            range.swap(0, 1);
        }
        view.region[2..4].copy_from_slice(&range);
    }
    ensure!(
        (0..coords.len()).any(|i| commands::visible(&view, m, axis, i)),
        "指定した保存範囲に格子点がありません"
    );
    Ok(range)
}

fn ranges(
    view: &View,
    m: &Meta,
    base: usize,
    values: &[(Axis, String)],
    arco: bool,
) -> Result<DataRange> {
    let mut result = DataRange {
        arco,
        ..Default::default()
    };
    let mut seen = [false; 4];
    for (axis, text) in values {
        if text.trim().is_empty() {
            continue;
        }
        ensure!(
            available(view, m, *axis),
            "この軸は保存範囲を変更できません"
        );
        ensure!(!seen[*axis as usize], "保存範囲を重複して指定しています");
        seen[*axis as usize] = true;
        match axis {
            Axis::Lon => result.lon = Some(spatial_range(m, *axis, text, base)?),
            Axis::Lat => result.lat = Some(spatial_range(m, *axis, text, base)?),
            Axis::Time => {
                let (a, b) = commands::endpoints(*axis, text)?.unwrap_or((text, text));
                result.time = Some(commands::time_range(m, a, b, base, view.t)?);
            }
            Axis::Z => {
                let pick = commands::fixed_pick(m, *axis, text, base)?;
                result.level = Some([pick.first(), pick.last()]);
            }
        }
    }
    Ok(result)
}

// 拡張子までをファイル名とし、その後に軸名と範囲を受け取る。
// 空白を含むファイル名も、拡張子があればそのまま保存できる。
type DataCommand = (Format, String, Vec<(Axis, String)>, Option<Split>);
fn parse_command(rest: &str) -> Result<Option<DataCommand>> {
    let rest = rest.trim();
    let (first, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let explicit = format_name(first);
    if explicit.is_none()
        && matches!(
            first.to_ascii_lowercase().as_str(),
            "png" | "pdf" | "h264" | "h265" | "gif" | "theme" | "destination" | "default"
        )
    {
        return Ok(None);
    }
    let body = if explicit.is_some() {
        tail.trim_start()
    } else {
        rest
    };
    if body.is_empty() {
        return Ok(None);
    }
    let boundaries = body
        .char_indices()
        .filter_map(|(i, c)| c.is_whitespace().then_some(i))
        .chain(std::iter::once(body.len()));
    let file = boundaries
        .filter_map(|i| {
            let path = body[..i].trim_end();
            file_format(path).map(|f| (f, path, body[i..].trim_start()))
        })
        .next();
    let (format, path, options) = if let Some((f, path, options)) = file {
        ensure!(
            explicit.is_none_or(|want| want == f),
            "保存形式と拡張子が一致しません"
        );
        (f, path, options)
    } else if let Some(f) = explicit {
        let split = body
            .char_indices()
            .filter(|(i, c)| *i > 0 && c.is_whitespace())
            .find_map(|(i, _)| {
                let rest = body[i..].trim_start();
                let word = rest.split_whitespace().next()?;
                option(word).then_some(i)
            })
            .unwrap_or(body.len());
        (f, body[..split].trim_end(), body[split..].trim_start())
    } else {
        return Ok(None);
    };
    ensure!(!path.is_empty(), "保存ファイル名を確認してください");
    let mut groups = Vec::new();
    let mut split = None;
    let mut tokens = options.split_whitespace().peekable();
    while let Some(key) = tokens.next() {
        let values = std::iter::from_fn(|| {
            if tokens.peek().is_some_and(|t| !option(t)) {
                tokens.next()
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
        if key.eq_ignore_ascii_case("split") {
            ensure!(split.is_none(), "保存範囲を重複して指定しています");
            ensure!(
                values.len() == 1,
                "分割は year、month、day のいずれかを指定してください"
            );
            split = split_value(values[0])?;
            continue;
        }
        if key.eq_ignore_ascii_case("region") {
            match values.as_slice() {
                [all] if all.eq_ignore_ascii_case("all") => {
                    groups.push((Axis::Lon, "all".into()));
                    groups.push((Axis::Lat, "all".into()));
                }
                [w, e, s, n] => {
                    groups.push((Axis::Lon, format!("{w}~{e}")));
                    groups.push((Axis::Lat, format!("{s}~{n}")));
                }
                _ => bail!("領域は region 西 東 南 北 または region all で指定してください"),
            }
        } else {
            let axis = axis_of(key).context("格子値の保存範囲を確認してください")?;
            ensure!(!values.is_empty(), "格子値の保存範囲を確認してください");
            groups.push((axis, values.join(" ")));
        }
    }
    Ok(Some((format, path.to_owned(), groups, split)))
}

impl Control {
    fn data_axes(&self) -> Vec<Axis> {
        AXES.into_iter()
            .filter(|&a| available(&self.view, self.m(), a))
            .collect()
    }

    pub(super) fn data_menu(&self, id: Menu, format: Format) -> Panel {
        let en = self.english();
        let stem = export::data::stem(&self.view, &self.info.fields);
        let mut fields = vec![(
            tr(en, "ファイル名", "File"),
            format!("{stem}.{}", format.suffix()),
        )];
        let axes = self.data_axes();
        for &axis in &axes {
            let label = match axis {
                Axis::Lon => tr(en, "経度 (lon)", "Longitude (lon)"),
                Axis::Lat => tr(en, "緯度 (lat)", "Latitude (lat)"),
                Axis::Time => tr(en, "時刻 (time)", "Time (time)"),
                Axis::Z => tr(en, "高度・気圧面 (lev)", "Level (lev)"),
            };
            fields.push((label, String::new()));
        }
        let can_split = axes.contains(&Axis::Time);
        if can_split {
            fields.push((tr(en, "分割", "Split"), String::new()));
        }
        let hint = tr(
            en,
            "空欄は現在の表示範囲の全格子",
            "Blank ranges use the current view.",
        );
        let mut panel = Panel::form(
            id,
            &format!("{}    {}", codec(format), self.location()),
            &hint,
            fields
                .iter()
                .map(|(label, value)| (label.as_str(), value.clone()))
                .collect(),
        );
        for (i, &axis) in axes.iter().enumerate() {
            let hint = range_hint(&self.view, self.m(), axis)
                .unwrap_or_else(|_| tr(en, "範囲内に格子なし", "No grid points in view"));
            panel.set_placeholder(i + 1, hint);
        }
        if can_split {
            panel.set_options(
                1 + axes.len(),
                vec![
                    (String::new(), tr(en, "分割しない", "None")),
                    ("year".into(), tr(en, "年ごと", "Yearly")),
                    ("month".into(), tr(en, "月ごと", "Monthly")),
                    ("day".into(), tr(en, "日ごと", "Daily")),
                ],
            );
        }
        panel
    }

    pub(in crate::app) fn split_preview(&self, panel: &Panel, prompt: &mut Prompt, format: Format) {
        let Some(choice) = prompt.rows.last().and_then(|row| row.choice) else {
            return;
        };
        let pattern = match choice {
            1 => "YYYY",
            2 => "YYYYMM",
            3 => "YYYYMMDD",
            _ => return,
        };
        let values = panel.values();
        let name = std::path::Path::new(&values[0]);
        let stem = name.file_stem().and_then(|s| s.to_str()).unwrap_or("data");
        let extension = name
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or(format.suffix());
        let file = format!("{}_{pattern}.{extension}", middle_ellipsis(stem, 18));
        prompt.note.push_str(&format!("    {file}"));
    }

    pub(super) fn data_command(&self, rest: &str) -> Result<Option<(Format, Vec<String>)>> {
        let Some((format, path, groups, split)) = parse_command(rest)? else {
            return Ok(None);
        };
        let axes = self.data_axes();
        ensure!(
            split.is_none() || axes.contains(&Axis::Time),
            "分割には時刻軸が必要です"
        );
        let mut seen = [false; 4];
        let mut values = vec![path];
        for (axis, _) in &groups {
            ensure!(axes.contains(axis), "この軸は保存範囲を変更できません");
            ensure!(!seen[*axis as usize], "保存範囲を重複して指定しています");
            seen[*axis as usize] = true;
        }
        for axis in axes {
            values.push(
                groups
                    .iter()
                    .find(|(a, _)| *a == axis)
                    .map_or_else(String::new, |(_, v)| v.clone()),
            );
        }
        if available(&self.view, self.m(), Axis::Time) {
            values.push(split.map_or("", split_name).into());
        }
        Ok(Some((format, values)))
    }

    pub(super) fn save_data_form(&self, format: Format, values: &[String]) -> Result<Effect> {
        let axes = self.data_axes();
        let can_split = axes.contains(&Axis::Time);
        ensure!(
            values.len() == axes.len() + 1 + usize::from(can_split) && !values[0].trim().is_empty(),
            "保存ファイル名を確認してください"
        );
        let mut path = self.folder().join(&values[0]);
        if path.extension().is_none() {
            path.set_extension(format.suffix());
        }
        ensure!(
            file_format(&path.to_string_lossy()) == Some(format),
            "保存形式と拡張子が一致しません"
        );
        let groups = axes
            .into_iter()
            .zip(values[1..].iter().cloned())
            .collect::<Vec<_>>();
        let mut ranges = ranges(
            &self.view,
            self.m(),
            self.config.index_base,
            &groups,
            self.cloud(),
        )?;
        ranges.split = if can_split {
            split_value(values.last().unwrap())?
        } else {
            None
        };
        Ok(Effect::Write(Save {
            path,
            format,
            theme: self.save_theme,
            dpi: self.config.png_dpi,
            inches: self.config.width_inches,
            playback: self.playback.clone(),
            movie_size: self.config.movie_size,
            overwrite: false,
            batch: None,
            ranges,
        }))
    }
}

#[cfg(test)]
mod tests;
