//! 計算結果の保存。表示用の間引きや描画色は格子値に反映しない。
use crate::time::{Calendar, Stamp};
pub(crate) mod grads;
pub(crate) mod grib2;
pub(crate) mod netcdf;

#[derive(Clone, Debug, Default)]
pub(crate) struct Grid {
    pub lon: Vec<f64>,
    pub lat: Vec<f64>,
    pub levels: Vec<f64>,
    pub times: Vec<Stamp>,
    pub z_unit: String,
    pub z_down: bool,
    pub calendar: Calendar,
    pub bounds_lon: Vec<[f64; 2]>,
    pub bounds_lat: Vec<[f64; 2]>,
    pub bounds_z: Vec<[f64; 2]>,
    // 1970-01-01 から元の暦で数えた秒
    pub bounds_time: Vec<[f64; 2]>,
    pub fields: Vec<Field>,
    pub title: String,
    pub source: String,
    pub history: String,
    pub attribution: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Field {
    pub name: String,
    pub long_name: String,
    pub standard_name: String,
    pub units: String,
    pub cell_methods: String,
    pub derived: bool,
}

impl Grid {
    pub fn nx(&self) -> usize {
        self.lon.len()
    }
    pub fn ny(&self) -> usize {
        self.lat.len()
    }
    pub fn nz(&self) -> usize {
        self.levels.len().max(1)
    }
    pub fn nt(&self) -> usize {
        self.times.len().max(1)
    }
}

mod axes;
mod files;
mod series;
pub(crate) use files::{alternative as alternative_for_view, label};
mod metadata;
pub(crate) use metadata::stem;

use crate::{
    export::{Save, output_file},
    model::{Meta, Plane},
    view::{Axis, Format, View},
};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "保存する格子の形状が一致しません",
        "Data grid dimensions do not match",
    ),
    (
        "{} と {} の座標または区間境界が異なります。別々に保存してください",
        "{} and {} have different coordinates or cell bounds. Save them separately.",
    ),
    (
        "保存範囲が座標軸と一致しません",
        "The export range does not match the available coordinates",
    ),
    ("出力形式を確認してください", "Check the output format"),
    (
        "分割保存には時刻軸が必要です",
        "A time axis is required to split the output",
    ),
    (
        "保存先のファイルが変更されました。{}",
        "The destination file changed. {}",
    ),
    (
        "保存先は通常のファイルを指定してください。{}",
        "Choose a regular file as the destination. {}",
    ),
    (
        "元のデータを復元できません。退避先は {} です",
        "The original data could not be restored. The backup is in {}",
    ),
];

enum Writer {
    NetCdf(netcdf::Writer),
    Grib2(grib2::Writer),
    Grads(Box<grads::Writer>),
}

impl Writer {
    fn write(&mut self, grid: &Grid, t: usize, z: usize, var: usize, values: &[f32]) -> Result<()> {
        match self {
            Self::NetCdf(w) => w.write(grid, t, z, var, values),
            Self::Grib2(w) => w.write(grid, t, z, var, values),
            Self::Grads(w) => w.write(grid, t, z, var, values),
        }
    }
    fn finish(self) -> Result<()> {
        match self {
            Self::NetCdf(w) => w.finish(),
            Self::Grib2(w) => w.finish(),
            Self::Grads(w) => w.finish(),
        }
    }
}

/// 計算は開いている期間のままで行い、出力時だけ時刻ラベルで暦年・月・日に分ける。
pub(crate) fn write_checked(
    spec: &Save,
    v: &View,
    fields: &[Meta],
    mut fetch: impl FnMut(usize, usize) -> Result<Vec<Plane>>,
    check: &dyn Fn() -> Result<()>,
) -> Result<()> {
    check()?;
    let mut grid = Grid::new(v, fields, spec.ranges)?;
    let groups = files::groups(&grid, spec)?;
    let pages = spec.ranges.frames(v);
    let n = grid
        .nx()
        .checked_mul(grid.ny())
        .context("保存する格子の形状が一致しません")?;
    let nt = if v.varies(Axis::Time) { grid.nt() } else { 1 };
    let nz = if v.varies(Axis::Z) { grid.nz() } else { 1 };
    let len = n
        .checked_mul(nt)
        .and_then(|k| k.checked_mul(nz))
        .context("保存する格子の形状が一致しません")?;
    let mut series = if groups.len() > 1 && v.varies(Axis::Time) {
        let dir = spec
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Some(series::Series::collect(
            pages.count(),
            grid.fields.len(),
            len,
            dir,
            (128 << 20).min(crate::runtime::window_limit(0)),
            |i| fetch(i, len),
            check,
        )?)
    } else {
        None
    };
    let times = std::mem::take(&mut grid.times);
    let bounds = std::mem::take(&mut grid.bounds_time);
    let mut pending = Vec::new();
    for (span, path) in groups {
        check()?;
        if !times.is_empty() {
            grid.times = times[span.clone()].to_vec();
        }
        if !bounds.is_empty() {
            grid.bounds_time = bounds[span.clone()].to_vec();
        }
        let one = Save {
            path,
            ..spec.clone()
        };
        write_file(&one, &grid, &mut pending, check, |writer| {
            let steps = if v.varies(Axis::Time) {
                0..1
            } else {
                span.clone()
            };
            for level in 0..pages.count() / pages.times() {
                for (t0, t) in steps.clone().enumerate() {
                    check()?;
                    let page = level * pages.times() + t;
                    let planes = match &mut series {
                        Some(held) => {
                            held.part(page, span.start * n * nz..span.end * n * nz, check)?
                        }
                        None => fetch(page, len)?,
                    };
                    ensure!(
                        planes.len() == grid.fields.len(),
                        "保存する格子の形状が一致しません"
                    );
                    let count = if v.varies(Axis::Time) { span.len() } else { 1 };
                    for (id, values) in planes.iter().enumerate() {
                        ensure!(
                            values.len() == n * nz * count,
                            "保存する格子の形状が一致しません"
                        );
                        for (k, plane) in values.chunks_exact(n).enumerate() {
                            check()?;
                            writer.write(&grid, t0 + k / nz, level + k % nz, id, plane)?;
                        }
                    }
                }
            }
            Ok(())
        })?;
    }
    check()?;
    files::publish(pending, spec, check)
}

fn write_file(
    spec: &Save,
    grid: &Grid,
    pending: &mut Vec<files::Pending>,
    check: &dyn Fn() -> Result<()>,
    write: impl FnOnce(&mut Writer) -> Result<()>,
) -> Result<()> {
    let tmp = output_file(spec)?;
    let mut binary = None;
    let mut writer = match spec.format {
        Format::NetCdf => Writer::NetCdf(netcdf::Writer::create(&tmp, grid)?),
        Format::Grib2 => Writer::Grib2(grib2::Writer::create(&tmp, grid)?),
        Format::Grads => {
            let dest = spec.path.with_extension("dat");
            let dat = output_file(&Save {
                path: dest.clone(),
                ..spec.clone()
            })?;
            let w = grads::Writer::create(&tmp, &dat, &dest, grid)?;
            binary = Some(dat);
            Writer::Grads(Box::new(w))
        }
        _ => bail!("出力形式を確認してください"),
    };
    write(&mut writer)?;
    writer.finish()?;
    check()?;
    // GrADS はバイナリを先に置き、記述子を最後に公開する。
    if let Some(dat) = binary {
        pending.push(files::Pending::new(dat, spec.path.with_extension("dat"))?);
    }
    pending.push(files::Pending::new(tmp, spec.path.clone())?);
    Ok(())
}

#[cfg(test)]
mod tests;
