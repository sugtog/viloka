//! GRIB2 の正規緯度経度格子。値は IEEE binary32 とビットマップで保存する。
//! 定義済みの物理量は WMO 表を使用し、それ以外はローカル節に名称と単位を記録する。
//! https://codes.ecmwf.int/grib/format/grib2/templates/3/0/
//! https://codes.ecmwf.int/grib/format/grib2/templates/5/4/
use super::Grid;
use crate::{
    grib::viloka::{Local, MAGIC},
    time::{Calendar, Stamp},
};
use anyhow::{Context, Result, bail, ensure};
use std::io::{BufWriter, Write};
use tempfile::NamedTempFile;

mod aec;
mod packing;

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "GRIB2 には時刻座標が必要です。NetCDF を使用してください",
        "GRIB2 requires a time coordinate. Use NetCDF instead",
    ),
    (
        "GRIB2 はグレゴリオ暦のみ対応しています。NetCDF を使用してください",
        "GRIB2 requires the Gregorian calendar. Use NetCDF instead",
    ),
    (
        "GRIB2 には等間隔の緯度経度格子が必要です。NetCDF を使用してください",
        "GRIB2 requires a regular latitude/longitude grid. Use NetCDF instead",
    ),
    ("GRIB2 の節が大きすぎます", "GRIB2 section is too large"),
    (
        "GRIB2 の角度精度（0.000001°）で表せません。NetCDF を使用してください",
        "Coordinates exceed GRIB2's 0.000001-degree precision. Use NetCDF instead",
    ),
    ("GRIB2 の座標が不正です", "Invalid GRIB2 coordinates"),
    (
        "GRIB2 の緯度経度の範囲が不正です",
        "Invalid GRIB2 latitude/longitude range",
    ),
    ("GRIB2 の格子が大きすぎます", "GRIB2 grid is too large"),
    (
        "GRIB2 の鉛直座標は非負である必要があります",
        "GRIB2 vertical coordinates must be nonnegative",
    ),
    (
        "GRIB2 で鉛直座標を正確に表せません。NetCDF を使用してください",
        "The vertical coordinate cannot be represented exactly in GRIB2. Use NetCDF instead",
    ),
    (
        "GRIB2 の時間境界は秒単位で昇順に指定してください",
        "GRIB2 time bounds must increase in whole seconds",
    ),
    (
        "GRIB2 の時間統計には時間境界が必要です。NetCDF を使用してください",
        "GRIB2 time statistics require time bounds. Use NetCDF instead",
    ),
    (
        "GRIB2 の時間範囲が大きすぎます",
        "GRIB2 time interval is too large",
    ),
    (
        "GRIB2 のローカル節が大きすぎます",
        "GRIB2 local section is too large",
    ),
    ("GRIB2 の変数がありません", "No GRIB2 fields"),
    (
        "GRIB2 のローカル変数が多すぎます",
        "Too many GRIB2 local fields",
    ),
    ("GRIB2 の面数が大きすぎます", "Too many GRIB2 fields"),
    ("GRIB2 の面番号が不正です", "Invalid GRIB2 field index"),
    (
        "GRIB2 の面番号または格子が不正です",
        "Invalid GRIB2 field index or grid",
    ),
    ("GRIB2 の面が大きすぎます", "GRIB2 field is too large"),
    (
        "GRIB2 の未保存の面があります",
        "Some GRIB2 fields were not written",
    ),
    (
        "Viloka GRIB2 ローカル節が大きすぎます",
        "Viloka GRIB2 local section is too large",
    ),
];

fn u16be(out: &mut Vec<u8>, x: u16) {
    out.extend(x.to_be_bytes());
}
fn u32be(out: &mut Vec<u8>, x: u32) {
    out.extend(x.to_be_bytes());
}

// GRIB の符号付き整数は二の補数ではなく符号絶対値。
fn signed(out: &mut Vec<u8>, x: i32) {
    out.extend(
        (if x < 0 {
            x.unsigned_abs() | (1 << 31)
        } else {
            x as u32
        })
        .to_be_bytes(),
    );
}
fn section(n: u8, body: &[u8]) -> Result<Vec<u8>> {
    let len = u32::try_from(
        body.len()
            .checked_add(5)
            .context("GRIB2 の節が大きすぎます")?,
    )?;
    let mut out = Vec::with_capacity(len as usize);
    u32be(&mut out, len);
    out.push(n);
    out.extend(body);
    Ok(out)
}

fn degrees(x: f64) -> Result<i32> {
    let scaled = x * 1e6;
    ensure!(
        scaled.is_finite()
            && scaled.abs() <= i32::MAX as f64
            && (scaled - scaled.round()).abs() <= 1e-5,
        "GRIB2 の角度精度（0.000001°）で表せません。NetCDF を使用してください"
    );
    Ok(scaled.round() as i32)
}
fn axis(a: &[f64]) -> Result<i32> {
    ensure!(
        !a.is_empty() && a.iter().all(|v| v.is_finite()),
        "GRIB2 の座標が不正です"
    );
    let d = if a.len() > 1 {
        (a[a.len() - 1] - a[0]) / (a.len() - 1) as f64
    } else {
        0.
    };
    ensure!(
        (a.len() == 1 || d > 0.)
            && a.iter()
                .enumerate()
                .all(|(i, x)| (x - (a[0] + i as f64 * d)).abs() < 1e-8),
        "GRIB2 には等間隔の緯度経度格子が必要です。NetCDF を使用してください"
    );
    degrees(d)
}
fn grid_section(g: &Grid) -> Result<Vec<u8>> {
    let dx = axis(&g.lon)?;
    let dy = axis(&g.lat)?;
    ensure!(
        g.lat[0] >= -90.
            && *g.lat.last().unwrap() <= 90.
            && g.lon.last().unwrap() - g.lon[0] < 360.,
        "GRIB2 の緯度経度の範囲が不正です"
    );
    let n = g
        .nx()
        .checked_mul(g.ny())
        .context("GRIB2 の格子が大きすぎます")?;
    let mut b = Vec::new();
    b.push(0); // 格子定義はこの節にある
    u32be(&mut b, n.try_into()?);
    b.extend([0, 0]); // 可変長の点数表なし
    u16be(&mut b, 0); // 3.0
    b.push(6); // WMO 球面地球、半径 6371229 m
    b.extend([255; 15]); // 地球の任意半径・長短軸は未指定
    u32be(&mut b, g.nx().try_into()?);
    u32be(&mut b, g.ny().try_into()?);
    u32be(&mut b, 0);
    u32be(&mut b, u32::MAX);
    signed(&mut b, degrees(g.lat[0])?);
    signed(&mut b, degrees(g.lon[0].rem_euclid(360.))?);
    b.push(0x30); // i,j 間隔あり、地理座標成分
    signed(&mut b, degrees(*g.lat.last().unwrap())?);
    signed(&mut b, degrees(g.lon.last().unwrap().rem_euclid(360.))?);
    u32be(&mut b, dx.try_into()?);
    u32be(&mut b, dy.try_into()?);
    b.push(0x40); // 西から東、南から北
    section(3, &b)
}

// 単位と CF standard_name が一致する未加工量だけを WMO の表に対応させる。
// 計算値にはローカル番号を使い、意味は Viloka のローカル節に記録する。
fn parameter(f: &super::Field, g: &Grid) -> (u8, u8, u8) {
    // CF が全大気柱と明示した水蒸気量だけを可降水量に対応させる。
    if !f.derived
        && g.levels.is_empty()
        && f.standard_name == "atmosphere_mass_content_of_water_vapor"
        && matches!(f.units.as_str(), "kg m-2" | "kg/m2")
    {
        return (0, 1, 3);
    }
    if !f.derived {
        match (f.standard_name.as_str(), f.units.as_str()) {
            ("air_temperature", "K") => return (0, 0, 0),
            ("specific_humidity", "kg kg-1" | "kg/kg") => return (0, 1, 0),
            ("eastward_wind", "m s-1" | "m/s") => return (0, 2, 2),
            ("northward_wind", "m s-1" | "m/s") => return (0, 2, 3),
            ("geopotential", "m2 s-2" | "m^2 s^-2" | "m2/s2") => return (0, 3, 4),
            ("geopotential_height", "m") => return (0, 3, 5),
            _ => (),
        }
    }
    (0, 192, 192)
}

fn stamp_bytes(out: &mut Vec<u8>, t: Stamp) -> Result<()> {
    u16be(out, t.year.try_into()?);
    out.extend([t.month, t.day, t.hour, t.minute, t.second]);
    Ok(())
}

// GRIB の scaled value は value = integer * 10^(-scale)。
fn scaled(v: f64) -> Result<(u8, u32)> {
    ensure!(
        v.is_finite() && v >= 0.,
        "GRIB2 の鉛直座標は非負である必要があります"
    );
    for scale in 0..=9 {
        let x = v * 10_f64.powi(scale);
        if x < u32::MAX as f64 && (x - x.round()).abs() <= 1e-7_f64.max(x.abs() * 2e-15) {
            return Ok((scale as u8, x.round() as u32));
        }
    }
    bail!("GRIB2 で鉛直座標を正確に表せません。NetCDF を使用してください")
}
fn surface(out: &mut Vec<u8>, kind: u8, value: Option<f64>) -> Result<()> {
    out.push(kind);
    if let Some(v) = value {
        let (scale, n) = scaled(v)?;
        out.push(scale);
        u32be(out, n);
    } else {
        out.push(255);
        u32be(out, u32::MAX);
    }
    Ok(())
}
fn statistical(method: &str) -> Option<u8> {
    let lower = method.to_ascii_lowercase();
    let (_, op) = lower.split_once("time:")?;
    match op.split_whitespace().next()? {
        "mean" => Some(0),
        "sum" => Some(1),
        "maximum" => Some(2),
        "minimum" => Some(3),
        "standard_deviation" => Some(6),
        _ => None,
    }
}
fn time_bound(b: [f64; 2]) -> Result<[Stamp; 2]> {
    ensure!(
        b.iter()
            .all(|x| x.is_finite() && x.fract() == 0. && x.abs() < i64::MAX as f64)
            && b[0] < b[1],
        "GRIB2 の時間境界は秒単位で昇順に指定してください"
    );
    let cal = Calendar::Gregorian;
    Ok([
        Stamp::default().add_seconds(b[0] as i64, cal)?,
        Stamp::default().add_seconds(b[1] as i64, cal)?,
    ])
}

fn ident(t: Stamp) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    u16be(&mut b, 65535); // 生成機関は未指定。既存機関のコードを流用しない
    u16be(&mut b, 0);
    b.extend([32, 1, 3]); // master table 32、local table 1、観測時刻
    stamp_bytes(&mut b, t)?;
    b.extend([255, 255]); // production status / processed data 未指定
    section(1, &b)
}

fn product(g: &Grid, t: usize, z: usize, var: usize) -> Result<(Vec<u8>, Vec<u8>)> {
    let f = &g.fields[var];
    let bounds = g.bounds_time.get(t).copied();
    let stat = statistical(&f.cell_methods);
    if stat.is_some() && bounds.is_none() {
        bail!("GRIB2 の時間統計には時間境界が必要です。NetCDF を使用してください");
    }
    let span = match (stat, bounds) {
        (Some(_), Some(b)) => Some(time_bound(b)?),
        _ => None,
    };
    let reference = span.map_or(g.times[t], |p| p[0]);
    let identification = ident(reference)?;
    let (category, number) = {
        let (_, c, n) = parameter(f, g);
        // 別の計算量が外部のリーダーでも同じパラメータとして統合されないようにする。
        if c == 192 {
            ensure!(var < 63 * 63, "GRIB2 のローカル変数が多すぎます");
            (192 + (var / 63) as u8, 192 + (var % 63) as u8)
        } else {
            (c, n)
        }
    };
    let mut b = Vec::new();
    u16be(&mut b, 0); // 垂直座標の追加パラメータなし
    u16be(&mut b, if span.is_some() { 8 } else { 0 });
    b.extend([category, number, 255, 255, 255]); // 生成過程は未指定
    u16be(&mut b, 65535);
    b.push(255);
    b.push(13); // 秒
    u32be(&mut b, 0); // 開始時刻からの予報時間
    if let Some(&level) = g.levels.get(z) {
        let scale = match g.z_unit.to_ascii_lowercase().as_str() {
            "hpa" | "mb" | "mbar" => Some(100.),
            "pa" => Some(1.),
            _ => None,
        };
        let kind = if scale.is_some() { 100 } else { 192 };
        // 座標境界だけでは点の値か層平均かを判断できない。
        // 鉛直方向の統計が明示された場合に限り、二つの固定面を符号化する。
        let layer = f
            .cell_methods
            .split_whitespace()
            .zip(f.cell_methods.split_whitespace().skip(1))
            .any(|(axis, op)| {
                matches!(axis, "level:" | "pressure:" | "height:")
                    && matches!(op, "mean" | "sum" | "maximum" | "minimum")
            });
        if layer && let Some([a, bnd]) = g.bounds_z.get(z).copied() {
            let s = scale.unwrap_or(1.);
            let (lo, hi) = (a.min(bnd) * s, a.max(bnd) * s);
            surface(
                &mut b,
                kind,
                if lo < 0. && scale.is_none() {
                    None
                } else {
                    Some(lo)
                },
            )?;
            surface(
                &mut b,
                kind,
                if hi < 0. && scale.is_none() {
                    None
                } else {
                    Some(hi)
                },
            )?;
        } else {
            let v = level * scale.unwrap_or(1.);
            surface(
                &mut b,
                kind,
                if v < 0. && scale.is_none() {
                    None
                } else {
                    Some(v)
                },
            )?;
            surface(&mut b, 255, None)?;
        }
    } else {
        // 全大気柱と明示された水蒸気量だけに全大気の表面型を付ける。
        let kind = if parameter(f, g) == (0, 1, 3) {
            10
        } else {
            255
        };
        surface(&mut b, kind, None)?;
        surface(&mut b, 255, None)?;
    }
    if let Some([start, end]) = span {
        stamp_bytes(&mut b, end)?;
        b.push(1);
        u32be(&mut b, u32::MAX);
        b.extend([stat.unwrap(), 255, 13]); // 統計種別、増分の種類は未指定、秒
        let sec = end.seconds(Calendar::Gregorian) - start.seconds(Calendar::Gregorian);
        u32be(
            &mut b,
            sec.try_into().context("GRIB2 の時間範囲が大きすぎます")?,
        );
        b.push(13);
        u32be(&mut b, u32::MAX); // 入力標本の間隔は元データから判定できない
    }
    let mut local = MAGIC.to_vec();
    let meta = Local {
        name: f.name.clone(),
        long_name: f.long_name.clone(),
        standard_name: f.standard_name.clone(),
        units: f.units.clone(),
        cell_methods: f.cell_methods.clone(),
        derived: f.derived,
        z_unit: g.z_unit.clone(),
        z_down: g.z_down,
        level: g.levels.get(z).copied(),
        level_bounds: g.bounds_z.get(z).copied(),
        time: g.times[t],
        time_bounds: bounds,
        lon_bounds: g.bounds_lon.clone(),
        lat_bounds: g.bounds_lat.clone(),
        title: g.title.clone(),
        source: g.source.clone(),
        history: g.history.clone(),
        attribution: g.attribution.clone(),
    };
    serde_json::to_writer(&mut local, &meta)?;
    ensure!(
        local.len() < 16 * 1024 * 1024 - 5,
        "GRIB2 のローカル節が大きすぎます"
    );
    Ok((
        identification,
        [section(2, &local)?, section(4, &b)?].concat(),
    ))
}

pub(super) struct Writer {
    file: BufWriter<std::fs::File>,
    grid_section: Vec<u8>,
    seen: Vec<bool>,
    fields: usize,
    levels: usize,
}
impl Writer {
    pub(super) fn create(tmp: &NamedTempFile, g: &Grid) -> Result<Self> {
        ensure!(
            !g.times.is_empty(),
            "GRIB2 には時刻座標が必要です。NetCDF を使用してください"
        );
        ensure!(
            g.calendar == Calendar::Gregorian,
            "GRIB2 はグレゴリオ暦のみ対応しています。NetCDF を使用してください"
        );
        ensure!(!g.fields.is_empty(), "GRIB2 の変数がありません");
        let n = g
            .nt()
            .checked_mul(g.nz())
            .and_then(|x| x.checked_mul(g.fields.len()))
            .context("GRIB2 の面数が大きすぎます")?;
        Ok(Self {
            file: BufWriter::new(tmp.reopen()?),
            grid_section: grid_section(g)?,
            seen: vec![false; n],
            fields: g.fields.len(),
            levels: g.nz(),
        })
    }
    pub(super) fn write(
        &mut self,
        g: &Grid,
        t: usize,
        z: usize,
        var: usize,
        values: &[f32],
    ) -> Result<()> {
        let idx = t
            .checked_mul(self.levels)
            .and_then(|x| x.checked_add(z))
            .and_then(|x| x.checked_mul(self.fields))
            .and_then(|x| x.checked_add(var))
            .context("GRIB2 の面番号が不正です")?;
        ensure!(
            t < g.nt()
                && z < self.levels
                && var < self.fields
                && !self.seen[idx]
                && values.len() == g.nx() * g.ny(),
            "GRIB2 の面番号または格子が不正です"
        );
        let (id, sections) = product(g, t, z, var)?;
        let (count, min, max) = values.iter().copied().filter(|x| x.is_finite()).fold(
            (0usize, f32::INFINITY, f32::NEG_INFINITY),
            |(n, lo, hi), x| (n + 1, lo.min(x), hi.max(x)),
        );
        let mut simple = packing::choose(values, min, max, count);
        let ccsds = simple.and_then(|p| aec::encode(p, values, count));
        // 5.0 で十分小さくならず CCSDS も有効でなければ IEEE に戻す。
        if ccsds.is_none() && simple.is_some_and(|p| p.bits > 27) {
            simple = None;
        }
        let mut b = Vec::new();
        u32be(&mut b, count.try_into()?);
        match simple {
            Some(p) => {
                u16be(&mut b, if ccsds.is_some() { 42 } else { 0 });
                b.extend(p.reference.to_be_bytes());
                b.extend(packing::signed16(p.binary));
                b.extend(packing::signed16(p.decimal));
                b.extend([p.bits, 0]); // 浮動小数点の元データ
                if ccsds.is_some() {
                    b.extend([aec::FLAGS, aec::BLOCK]);
                    u16be(&mut b, aec::RSI);
                }
            }
            None => {
                u16be(&mut b, 4);
                b.push(1);
            } // IEEE binary32
        }
        let data = section(5, &b)?;
        let bitmap = if count == values.len() {
            section(6, &[255])?
        } else {
            let mut bits = vec![0u8; values.len().div_ceil(8)];
            for (i, x) in values.iter().enumerate() {
                if x.is_finite() {
                    bits[i / 8] |= 1 << (7 - i % 8);
                }
            }
            let mut b = vec![0];
            b.extend(bits);
            section(6, &b)?
        };
        let data_len = if let Some(bytes) = &ccsds {
            bytes.len()
        } else if let Some(p) = simple {
            count
                .checked_mul(usize::from(p.bits))
                .context("GRIB2 の面が大きすぎます")?
                .div_ceil(8)
        } else {
            count.checked_mul(4).context("GRIB2 の面が大きすぎます")?
        };
        let len7 = u32::try_from(
            data_len
                .checked_add(5)
                .context("GRIB2 の面が大きすぎます")?,
        )?;
        let total = 16_u64
            + id.len() as u64
            + sections.len() as u64
            + self.grid_section.len() as u64
            + data.len() as u64
            + bitmap.len() as u64
            + len7 as u64
            + 4;
        self.file.write_all(b"GRIB")?;
        self.file.write_all(&[0, 0, 0, 2])?;
        self.file.write_all(&total.to_be_bytes())?;
        self.file.write_all(&id)?;
        // section 2 precedes grid definition and product definition.
        let split = u32::from_be_bytes(sections[..4].try_into()?) as usize;
        self.file.write_all(&sections[..split])?;
        self.file.write_all(&self.grid_section)?;
        self.file.write_all(&sections[split..])?;
        self.file.write_all(&data)?;
        self.file.write_all(&bitmap)?;
        self.file.write_all(&len7.to_be_bytes())?;
        self.file.write_all(&[7])?;
        if let Some(bytes) = ccsds {
            self.file.write_all(&bytes)?;
        } else if let Some(p) = simple {
            packing::write(p, values, &mut self.file)?;
        } else {
            for x in values.iter().filter(|x| x.is_finite()) {
                self.file.write_all(&x.to_be_bytes())?;
            }
        }
        self.file.write_all(b"7777")?;
        self.seen[idx] = true;
        Ok(())
    }
    pub(super) fn finish(mut self) -> Result<()> {
        ensure!(self.seen.iter().all(|&x| x), "GRIB2 の未保存の面があります");
        self.file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
