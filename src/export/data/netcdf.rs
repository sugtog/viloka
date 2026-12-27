//! CF 座標と物理量を netCDF-C で順不同に書き込む。
use super::Grid;
use crate::{model::Plane, nc::raw::Output, time::Calendar};
use anyhow::{Context, Result, ensure};
use std::borrow::Cow;

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "netCDF の次元長が不正です",
        "Invalid netCDF dimension length",
    ),
    ("netCDF の次元が不明です", "Unknown netCDF dimension"),
    ("netCDF の変数が不明です", "Unknown netCDF variable"),
    ("netCDF の配列形状が不正です", "Invalid netCDF array shape"),
    (
        "netCDF の書き込み範囲が不正です",
        "Invalid netCDF write range",
    ),
    (
        "netCDF の配列が大きすぎます",
        "The netCDF array is too large",
    ),
    (
        "netCDF の処理が中断されました",
        "The netCDF operation was interrupted",
    ),
    (
        "netCDF の座標境界の形状が不正です",
        "Invalid netCDF coordinate bounds shape",
    ),
    (
        "netCDF の変数名が座標名と重複しています",
        "A netCDF variable name conflicts with a coordinate name",
    ),
    (
        "netCDF の格子または変数がありません",
        "The netCDF grid or variables are empty",
    ),
    (
        "netCDF の書き込み範囲を確認してください",
        "Check the netCDF write range",
    ),
    (
        "netCDF の面が重複しているか不足しています",
        "A netCDF plane is duplicated or missing",
    ),
    (
        "netCDF の圧縮機能がありません",
        "This netCDF library does not support compression",
    ),
];

fn calendar(c: Calendar) -> &'static str {
    match c {
        Calendar::Gregorian => "proleptic_gregorian",
        Calendar::NoLeap => "noleap",
        Calendar::AllLeap => "all_leap",
        Calendar::Day360 => "360_day",
        Calendar::Julian => "julian",
    }
}

// 量子化済みの格子では、同じ値の繰り返しを保った方がよく縮むことがある。
// 最初の面・断面から離れた4か所を取る。差が小さければ通常のシャッフルを使う。
fn use_shuffle(values: &[f32], width: usize) -> bool {
    use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};
    const SIDE: usize = 64;
    if values.len() < 65_536 || width < SIDE || values.len() / width < SIDE {
        return true;
    }
    let height = values.len() / width;
    let mut plain = Vec::with_capacity(4 * SIDE * SIDE * 4);
    for k in [1, 3, 5, 7] {
        let x = (width - SIDE) * k / 8;
        let y = (height - SIDE) * k / 8;
        for row in y..y + SIDE {
            let start = row * width + x;
            for &value in &values[start..start + SIDE] {
                plain.extend(if value.is_finite() { value } else { f32::NAN }.to_le_bytes());
            }
        }
    }
    let mut shuffled = Vec::with_capacity(plain.len());
    for byte in 0..4 {
        shuffled.extend(plain[byte..].iter().step_by(4).copied());
    }
    let mut out = vec![0; compress_bound(plain.len())];
    let mut size = |input: &[u8]| {
        let (bytes, status) = compress_slice(&mut out, input, DeflateConfig::best_speed());
        (status == ReturnCode::Ok).then_some(bytes.len())
    };
    match (size(&plain), size(&shuffled)) {
        (Some(raw), Some(grouped)) => raw * 100 >= grouped * 97,
        _ => true,
    }
}

// 地図は各時刻・層を独立に読み、断面や地点系列は時間方向もまとめる。
// 1チャンクを最大約64 KiBにして、部分読み込みの展開量を抑える。
fn chunks(grid: &Grid) -> Vec<usize> {
    let large = grid.nx().min(grid.ny()) > 16 && grid.nx().saturating_mul(grid.ny()) > 16_384;
    let (y, x) = if large {
        (grid.ny().min(64), grid.nx().min(128))
    } else {
        (grid.ny().min(256), grid.nx().min(256))
    };
    let capacity = (16_384 / (x * y).max(1)).max(1);
    let mut shape = Vec::new();
    if !grid.times.is_empty() {
        let time = if grid.nt() > 1 && !large {
            grid.nt()
                .min(capacity)
                .min(if x == 1 && y == 1 { 4096 } else { 32 })
        } else {
            1
        };
        shape.push(time);
    }
    if !grid.levels.is_empty() {
        let level = if grid.nt() <= 1 && !large {
            grid.nz().min(capacity).min(256)
        } else {
            1
        };
        shape.push(level);
    }
    shape.extend([y, x]);
    shape
}

fn extent(
    out: &Output,
    name: &str,
    values: &[f64],
    bounds: &[[f64; 2]],
    units: &str,
) -> Result<()> {
    let (mut min, mut max) = (f64::INFINITY, f64::NEG_INFINITY);
    if bounds.is_empty() {
        for &value in values {
            min = min.min(value);
            max = max.max(value);
        }
    } else {
        for &value in bounds.iter().flatten() {
            min = min.min(value);
            max = max.max(value);
        }
    }
    if name == "lat" {
        min = min.max(-90.);
        max = max.min(90.);
    }
    if min.is_finite() && max.is_finite() {
        out.number(-1, &format!("geospatial_{name}_min"), min)?;
        out.number(-1, &format!("geospatial_{name}_max"), max)?;
        out.text(-1, &format!("geospatial_{name}_units"), units)?;
    }
    Ok(())
}

pub(super) struct Writer {
    output: Output,
    vars: Vec<i32>,
    time: bool,
    level: bool,
    nt: usize,
    nz: usize,
    plane: usize,
    written: Vec<bool>,
}

// CF の座標変数を定義し、実値と境界は enddef 後にまとめて書く。
fn coordinate(
    out: &mut Output,
    name: &str,
    values: Vec<f64>,
    attrs: &[(&str, &str)],
    bounds: &[[f64; 2]],
    nv: Option<i32>,
    pending: &mut Vec<(i32, Vec<f64>)>,
) -> Result<i32> {
    ensure!(
        bounds.is_empty() || bounds.len() == values.len(),
        "netCDF の座標境界の形状が不正です"
    );
    let dim = out.dimension(name, values.len())?;
    let var = out.variable(name, true, &[dim])?;
    // 長い時系列では、時刻と区間境界の倍精度配列が格子値よりも大きくなる。
    let chunk = values.len().min(16_384);
    if values.len() >= 1024 {
        out.compress(var, &[chunk], 256 << 10, true)?;
    }
    for &(key, value) in attrs {
        out.text(var, key, value)?;
    }
    if !bounds.is_empty() {
        let bound_name = format!("{name}_bounds");
        let bound = out.variable(
            &bound_name,
            true,
            &[dim, nv.context("netCDF の次元が不明です")?],
        )?;
        if values.len() >= 1024 {
            out.compress(bound, &[chunk, 2], 256 << 10, true)?;
        }
        out.text(var, "bounds", &bound_name)?;
        pending.push((bound, bounds.iter().flatten().copied().collect()));
    }
    pending.push((var, values));
    Ok(dim)
}

impl Writer {
    pub(super) fn create(
        tmp: &tempfile::NamedTempFile,
        grid: &Grid,
        samples: &[Plane],
    ) -> Result<Self> {
        ensure!(
            grid.nx() > 0 && grid.ny() > 0 && !grid.fields.is_empty(),
            "netCDF の格子または変数がありません"
        );
        let plane = grid
            .nx()
            .checked_mul(grid.ny())
            .context("netCDF の配列が大きすぎます")?;
        let mut out = Output::create(tmp.path())?;
        out.text(-1, "Conventions", "CF-1.10")?;
        out.text(-1, "title", &grid.title)?;
        out.text(-1, "source", &grid.source)?;
        out.text(-1, "history", &grid.history)?;
        extent(&out, "lon", &grid.lon, &grid.bounds_lon, "degrees_east")?;
        extent(&out, "lat", &grid.lat, &grid.bounds_lat, "degrees_north")?;
        if let Some(attribution) = &grid.attribution {
            out.text(-1, "attribution", attribution)?;
        }
        let nv = if [
            !grid.bounds_lon.is_empty(),
            !grid.bounds_lat.is_empty(),
            !grid.bounds_z.is_empty(),
            !grid.bounds_time.is_empty(),
        ]
        .into_iter()
        .any(|b| b)
        {
            Some(out.dimension("nv", 2)?)
        } else {
            None
        };
        let mut pending = Vec::new();
        let lon = coordinate(
            &mut out,
            "longitude",
            grid.lon.clone(),
            &[
                ("standard_name", "longitude"),
                ("units", "degrees_east"),
                ("axis", "X"),
            ],
            &grid.bounds_lon,
            nv,
            &mut pending,
        )?;
        let lat = coordinate(
            &mut out,
            "latitude",
            grid.lat.clone(),
            &[
                ("standard_name", "latitude"),
                ("units", "degrees_north"),
                ("axis", "Y"),
            ],
            &grid.bounds_lat,
            nv,
            &mut pending,
        )?;
        let mut dims = Vec::new();
        if !grid.times.is_empty() {
            let values = grid
                .times
                .iter()
                .map(|t| t.seconds(grid.calendar) as f64)
                .collect();
            let dim = coordinate(
                &mut out,
                "time",
                values,
                &[
                    ("standard_name", "time"),
                    ("axis", "T"),
                    ("units", "seconds since 1970-01-01 00:00:00"),
                    ("calendar", calendar(grid.calendar)),
                ],
                &grid.bounds_time,
                nv,
                &mut pending,
            )?;
            dims.push(dim);
        }
        if !grid.levels.is_empty() {
            let positive = if grid.z_down { "down" } else { "up" };
            extent(&out, "vertical", &grid.levels, &grid.bounds_z, &grid.z_unit)?;
            out.text(-1, "geospatial_vertical_positive", positive)?;
            let mut attrs = vec![
                ("axis", "Z"),
                ("units", grid.z_unit.as_str()),
                ("positive", positive),
            ];
            if matches!(
                grid.z_unit.to_ascii_lowercase().as_str(),
                "pa" | "hpa" | "mb" | "mbar"
            ) {
                attrs.push(("standard_name", "air_pressure"));
            }
            let dim = coordinate(
                &mut out,
                "level",
                grid.levels.clone(),
                &attrs,
                &grid.bounds_z,
                nv,
                &mut pending,
            )?;
            dims.push(dim);
        }
        dims.extend([lat, lon]);
        let mut vars = Vec::with_capacity(grid.fields.len());
        let chunks = chunks(grid);
        let cache = ((32 << 20) / grid.fields.len()).clamp(64 << 10, 8 << 20);
        for field in &grid.fields {
            // 座標との名前衝突は netCDF-C の定義時にも検出される。
            ensure!(
                ![
                    "longitude",
                    "latitude",
                    "time",
                    "level",
                    "longitude_bounds",
                    "latitude_bounds",
                    "time_bounds",
                    "level_bounds",
                    "nv"
                ]
                .contains(&field.name.as_str()),
                "netCDF の変数名が座標名と重複しています"
            );
            let var = out.variable(&field.name, false, &dims)?;
            let width = if grid.nx() == 1 { grid.ny() } else { grid.nx() };
            let shuffle = samples
                .get(vars.len())
                .is_none_or(|v| use_shuffle(v, width));
            out.compress(var, &chunks, cache, shuffle)?;
            out.nan_fill(var)?;
            for (key, value) in [
                ("long_name", field.long_name.as_str()),
                ("standard_name", field.standard_name.as_str()),
                ("units", field.units.as_str()),
                ("cell_methods", field.cell_methods.as_str()),
            ] {
                out.text(var, key, value)?;
            }
            vars.push(var);
        }
        out.end_definition()?;
        for (var, values) in pending {
            out.doubles(var, &values)?;
        }
        let n = grid
            .nt()
            .checked_mul(grid.nz())
            .and_then(|n| n.checked_mul(vars.len()))
            .context("netCDF の配列が大きすぎます")?;
        Ok(Self {
            output: out,
            vars,
            time: !grid.times.is_empty(),
            level: !grid.levels.is_empty(),
            nt: grid.nt(),
            nz: grid.nz(),
            plane,
            written: vec![false; n],
        })
    }

    pub(super) fn write(
        &mut self,
        grid: &Grid,
        [t, z]: [usize; 2],
        [nt, nz]: [usize; 2],
        var: usize,
        values: &[f32],
    ) -> Result<()> {
        ensure!(
            nt > 0
                && nz > 0
                && nt <= self.nt.saturating_sub(t)
                && nz <= self.nz.saturating_sub(z)
                && var < self.vars.len()
                && (nt * nz).checked_mul(self.plane) == Some(values.len())
                && grid.nx().checked_mul(grid.ny()) == Some(self.plane),
            "netCDF の書き込み範囲を確認してください"
        );
        let index = |i: usize, j: usize| (i * self.nz + j) * self.vars.len() + var;
        for i in t..t + nt {
            for j in z..z + nz {
                ensure!(
                    !self.written[index(i, j)],
                    "netCDF の面が重複しているか不足しています"
                );
            }
        }
        let mut start = Vec::with_capacity(4);
        let mut count = Vec::with_capacity(4);
        if self.time {
            start.push(t);
            count.push(nt);
        }
        if self.level {
            start.push(z);
            count.push(nz);
        }
        start.extend([0, 0]);
        count.extend([grid.ny(), grid.nx()]);
        // 有限の f32 はそのまま保持し、無限大だけ欠測と同じ NaN にそろえる。
        let values = if values.iter().any(|v| v.is_infinite()) {
            Cow::Owned(
                values
                    .iter()
                    .map(|&v| if v.is_finite() { v } else { f32::NAN })
                    .collect::<Vec<_>>(),
            )
        } else {
            Cow::Borrowed(values)
        };
        self.output
            .floats(self.vars[var], &start, &count, &values)?;
        for i in t..t + nt {
            for j in z..z + nz {
                self.written[index(i, j)] = true;
            }
        }
        Ok(())
    }

    pub(super) fn finish(self) -> Result<()> {
        ensure!(
            self.written.iter().all(|&written| written),
            "netCDF の面が重複しているか不足しています"
        );
        self.output.close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        export::data::{Field, Grid},
        time::Stamp,
    };

    #[test]
    fn chunks_follow_maps_sections_and_series() {
        let mut grid = Grid {
            lon: vec![0.; 1440],
            lat: vec![0.; 721],
            times: vec![Stamp::default(); 256],
            levels: vec![1000.; 37],
            ..Default::default()
        };
        assert_eq!(chunks(&grid), [1, 1, 64, 128]);
        grid.lat.truncate(1);
        assert_eq!(chunks(&grid), [32, 1, 1, 256]);
        grid.lon.truncate(1);
        grid.times.resize(8192, Stamp::default());
        assert_eq!(chunks(&grid), [4096, 1, 1, 1]);
    }

    #[test]
    fn writes_cf_grid_in_any_order() -> Result<()> {
        let calendar = Calendar::Day360;
        let start = Stamp::new(2001, 1, 30, 0, 0, 0, calendar)?;
        let grid = Grid {
            lon: vec![70., 71., 72.],
            lat: vec![-1., 0.],
            levels: vec![1000., 850.],
            times: vec![start, start.add_seconds(86_400, calendar)?],
            z_unit: "hPa".into(),
            z_down: true,
            calendar,
            bounds_lon: vec![[69.5, 70.5], [70.5, 71.5], [71.5, 72.5]],
            bounds_lat: vec![[-1.5, -0.5], [-0.5, 0.5]],
            bounds_z: vec![[950., 1050.], [800., 900.]],
            bounds_time: vec![
                [
                    start.seconds(calendar) as f64,
                    start.seconds(calendar) as f64 + 43_200.,
                ],
                [
                    start.seconds(calendar) as f64 + 86_400.,
                    start.seconds(calendar) as f64 + 129_600.,
                ],
            ],
            fields: vec![
                Field {
                    name: "q".into(),
                    long_name: "Specific humidity".into(),
                    standard_name: "specific_humidity".into(),
                    units: "kg kg-1".into(),
                    cell_methods: "time: mean".into(),
                    ..Default::default()
                },
                Field {
                    name: "temperature".into(),
                    units: "K".into(),
                    ..Default::default()
                },
            ],
            title: "Test".into(),
            history: "Computed by Viloka".into(),
            ..Default::default()
        };
        let dir = tempfile::tempdir()?;
        let tmp = tempfile::Builder::new()
            .suffix(".nc")
            .tempfile_in(dir.path())?;
        let mut writer = Writer::create(&tmp, &grid, &[])?;
        let values = [9999., f32::MAX, f32::NAN, 0., -1., f32::INFINITY];
        for t in (0..2).rev() {
            for z in (0..2).rev() {
                for var in (0..2).rev() {
                    writer.write(&grid, [t, z], [1, 1], var, &values)?;
                }
            }
        }
        writer.finish()?;
        let sources = crate::open_file(tmp.path())?;
        assert_eq!(sources.len(), 2);
        for mut source in sources {
            assert_eq!(source.meta.lon, grid.lon);
            assert_eq!(source.meta.lat, grid.lat);
            assert_eq!(source.meta.levels, grid.levels);
            assert_eq!(&*source.meta.times, &grid.times);
            assert_eq!(source.meta.calendar, calendar);
            assert_eq!(source.meta.bounds_lon, grid.bounds_lon);
            assert_eq!(source.meta.bounds_lat, grid.bounds_lat);
            assert_eq!(source.meta.bounds_z, grid.bounds_z);
            assert_eq!(source.meta.bounds_time, grid.bounds_time);
            for t in 0..2 {
                for z in 0..2 {
                    let got = source.reader.read(t, z)?;
                    assert_eq!(got[0], 9999.);
                    assert_eq!(got[1], f32::MAX);
                    assert!(got[2].is_nan());
                    assert_eq!(got[3], 0.);
                    assert_eq!(got[4], -1.);
                    assert!(got[5].is_nan());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn writes_static_grid_without_fake_time_or_level() -> Result<()> {
        let grid = Grid {
            lon: vec![15.],
            lat: vec![5.],
            fields: vec![Field {
                name: "q".into(),
                units: "kg kg-1".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let dir = tempfile::tempdir()?;
        let tmp = tempfile::Builder::new()
            .suffix(".nc")
            .tempfile_in(dir.path())?;
        let mut writer = Writer::create(&tmp, &grid, &[])?;
        assert!(writer.write(&grid, [1, 0], [1, 1], 0, &[1.]).is_err());
        writer.write(&grid, [0, 0], [1, 1], 0, &[42.])?;
        writer.finish()?;
        let mut sources = crate::open_file(tmp.path())?;
        assert_eq!(sources.len(), 1);
        let source = &mut sources[0];
        assert!(source.meta.times.is_empty());
        assert!(source.meta.levels.is_empty());
        assert_eq!(&*source.reader.read(0, 0)?, &[42.]);
        Ok(())
    }
}
