//! 重ねる変数だけを主変数の格子点へ双線形補間する。入力は南から北、経度は昇順。
use super::{Catalog, align::same_grid};
use crate::{
    color::{Kind, classify},
    model::{Meta, Plane, Reader},
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct Span {
    lo: usize,
    hi: usize,
    weight: f64,
}

fn span(axis: &[f64], mut p: f64, longitude: bool, cyclic: bool) -> Option<Span> {
    let first = *axis.first()?;
    let last = axis.len() - 1;
    // 地域格子でも 350..370° と -10..10° は同じ範囲。端同士をつなぐのは全球だけ。
    // 360.1° から 360° を引いた際の丸めだけを吸収する。
    let eps = if longitude {
        4. * 360. * f64::EPSILON
    } else {
        0.
    };
    if longitude {
        p -= 360. * ((p - first + eps) / 360.).floor();
    }
    let hi = axis.partition_point(|&v| v < p - eps);
    let (lo, hi, a, b) = if hi == axis.len() && cyclic {
        (last, 0, axis[last], first + 360.)
    } else if hi < axis.len() && (p - axis[hi]).abs() <= eps {
        // 重みゼロの隣接点が欠測でも、その格子点の値は保持する。
        return Some(Span {
            lo: hi,
            hi,
            weight: 0.,
        });
    } else {
        let lo = hi.checked_sub(1)?;
        (lo, hi, axis[lo], *axis.get(hi)?)
    };
    Some(Span {
        lo,
        hi,
        weight: (p - a) / (b - a),
    })
}

struct Grid {
    nx: usize,
    ny: usize,
    x: Vec<Option<Span>>,
    y: Vec<Option<Span>>,
    direction: bool,
}

impl Grid {
    fn new(src: &Meta, dst: &Meta) -> Result<Self> {
        let x: Vec<_> = dst
            .lon
            .iter()
            .map(|&p| span(&src.lon, p, true, src.cyclic))
            .collect();
        let y: Vec<_> = dst
            .lat
            .iter()
            .map(|&p| span(&src.lat, p, false, false))
            .collect();
        ensure!(
            x.iter().any(Option::is_some) && y.iter().any(Option::is_some),
            "{} と {} の水平格子に補間できる共通領域がありません。",
            dst.name,
            src.name
        );
        Ok(Self {
            nx: src.nx(),
            ny: src.ny(),
            x,
            y,
            direction: classify(src) == Kind::Direction,
        })
    }

    fn interpolate(&self, values: &[f32], x: Span, y: Span) -> f32 {
        if x.lo == x.hi && y.lo == y.hi {
            return values[y.lo * self.nx + x.lo];
        }
        let at = |i, j| f64::from(values[j * self.nx + i]);
        let v = [
            at(x.lo, y.lo),
            at(x.hi, y.lo),
            at(x.lo, y.hi),
            at(x.hi, y.hi),
        ];
        let mix = |[a, b, c, d]: [f64; 4]| {
            let lo = a + x.weight * (b - a);
            let hi = c + x.weight * (d - c);
            lo + y.weight * (hi - lo)
        };
        // 欠測を飛ばして重みを付け直すと、海岸などで存在しない値を作ってしまう。
        if !self.direction {
            return mix(v) as f32;
        }
        // 風向は 0° をまたぐ。合成ベクトルが相殺されたときは方向を決めない。
        let unit = v.map(|deg| deg.to_radians().sin_cos());
        let s = mix(unit.map(|p| p.0));
        let c = mix(unit.map(|p| p.1));
        if s.hypot(c) <= 1e-12 {
            return f32::NAN;
        }
        let angle = s.atan2(c).to_degrees().rem_euclid(360.) as f32;
        if angle == 360. { 0. } else { angle }
    }

    fn remap(&self, data: &[f32], first: usize, rows: std::ops::Range<usize>) -> Result<Plane> {
        let size = self
            .x
            .len()
            .checked_mul(rows.len())
            .context("配列が大きすぎます")?;
        let mut out = vec![f32::NAN; size];
        let ys = &self.y[rows];
        let fill = |(row, &y): (&mut [f32], &Option<Span>)| {
            if let Some(y) = y {
                let y = Span {
                    lo: y.lo - first,
                    hi: y.hi - first,
                    ..y
                };
                for (cell, &x) in row.iter_mut().zip(&self.x) {
                    if let Some(x) = x {
                        *cell = self.interpolate(data, x, y);
                    }
                }
            }
        };
        if size >= 512 * 1024
            && let threads @ 2.. = crate::runtime::bulk_threads()
        {
            out.par_chunks_exact_mut(self.x.len())
                .zip(ys)
                .with_min_len((ys.len() / threads).max(1))
                .for_each(fill);
        } else {
            out.chunks_exact_mut(self.x.len()).zip(ys).for_each(fill);
        }
        Ok(out.into())
    }
}

struct Regridded {
    source: Box<dyn Reader>,
    grid: Grid,
}

impl Reader for Regridded {
    fn clear_cache(&mut self) {
        self.source.clear_cache();
    }

    fn source_part(&self, t: usize, z: usize) -> Option<&[PathBuf]> {
        self.source.source_part(t, z)
    }

    fn read_rows(
        &mut self,
        t: usize,
        z: usize,
        rows: std::ops::Range<usize>,
    ) -> Result<Option<Plane>> {
        ensure!(
            !rows.is_empty() && rows.end <= self.grid.y.len(),
            "緯度行が範囲外です"
        );
        // 補間に必要な両側の元の緯度行を読む。欠測の扱いは通常の面と同じ。
        let mut spans = self.grid.y[rows.clone()].iter().flatten();
        let Some(first) = spans.next() else {
            return Ok(None);
        };
        let (lo, hi) = spans.fold((first.lo, first.hi), |(lo, hi), span| {
            (lo.min(span.lo), hi.max(span.hi))
        });
        let Some(data) = self.source.read_rows(t, z, lo..hi + 1)? else {
            return Ok(None);
        };
        ensure!(
            self.grid.nx.checked_mul(hi + 1 - lo) == Some(data.len()),
            "格子と読み取った値の数が一致しません"
        );
        self.grid.remap(&data, lo, rows).map(Some)
    }

    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        let data = self.source.read(t, z)?;
        let grid = &self.grid;
        ensure!(
            grid.nx.checked_mul(grid.ny) == Some(data.len()),
            "格子と読み取った値の数が一致しません"
        );
        grid.remap(&data, 0, 0..grid.y.len())
    }
}

fn plans<'a>(
    ids: &[usize],
    field: impl Fn(usize) -> Option<&'a Meta>,
) -> Result<Vec<(usize, Grid)>> {
    let (&main, others) = ids.split_first().context("重ねる変数を選んでください。")?;
    let dst = field(main).context("変数の番号が範囲外です。")?;
    let mut plans = Vec::new();
    for &i in others {
        let src = field(i).context("変数の番号が範囲外です。")?;
        if !same_grid(src, dst) {
            plans.push((i, Grid::new(src, dst)?));
        }
    }
    Ok(plans)
}

fn copy_grid(src: &mut Meta, dst: &Meta) {
    src.lon.clone_from(&dst.lon);
    src.lat.clone_from(&dst.lat);
    src.bounds_lon.clone_from(&dst.bounds_lon);
    src.bounds_lat.clone_from(&dst.bounds_lat);
    src.area.clone_from(&dst.area);
    src.cyclic = dst.cyclic;
}

pub(super) fn metadata(fields: &mut [Meta], ids: &[usize]) -> Result<()> {
    for (i, _) in plans(ids, |i| fields.get(i))? {
        let [src, dst] = fields.get_disjoint_mut([i, ids[0]])?;
        copy_grid(src, dst);
    }
    Ok(())
}

pub(super) fn prepare(c: &mut Catalog, ids: &[usize]) -> Result<()> {
    let mut maps = plans(ids, |i| c.fields.get(i).map(|src| &src.meta))?;
    if maps.is_empty() {
        return Ok(());
    }
    for &(i, _) in &maps {
        let [src, dst] = c.fields.get_disjoint_mut([i, ids[0]])?;
        copy_grid(&mut src.meta, &dst.meta);
    }
    for (i, mut field) in std::mem::take(&mut c.fields).into_iter().enumerate() {
        if let Some(j) = maps.iter().position(|p| p.0 == i) {
            field.reader = Box::new(Regridded {
                source: field.reader,
                grid: maps.swap_remove(j).1,
            });
        }
        c.fields.push(field);
    }
    Ok(())
}

#[cfg(test)]
mod band_tests {
    use super::*;

    #[test]
    fn bands_match_full_interpolation() -> Result<()> {
        struct Values(Vec<f32>);
        impl Reader for Values {
            fn read(&mut self, _: usize, _: usize) -> Result<Plane> {
                Ok(self.0.clone().into())
            }
            fn read_rows(
                &mut self,
                _: usize,
                _: usize,
                rows: std::ops::Range<usize>,
            ) -> Result<Option<Plane>> {
                Ok(Some(self.0[rows.start * 3..rows.end * 3].to_vec().into()))
            }
        }
        let src = Meta {
            lon: vec![0., 90., 180.],
            lat: vec![-1., 0., 1.],
            ..Meta::default()
        };
        let dst = Meta {
            lon: vec![0., 45., 90., 135., 180.],
            lat: vec![-2., -1., -0.5, 0.5, 1., 2.],
            ..Meta::default()
        };
        let mut reader = Regridded {
            source: Box::new(Values(vec![
                0.,
                10.,
                20.,
                30.,
                40.,
                f32::NAN,
                60.,
                70.,
                80.,
            ])),
            grid: Grid::new(&src, &dst)?,
        };
        for direction in [false, true] {
            reader.grid.direction = direction;
            let full = reader.read(0, 0)?;
            for rows in [1..2, 2..4, 3..5, 0..6] {
                let band = reader.read_rows(0, 0, rows.clone())?.unwrap();
                let expected = &full[rows.start * dst.nx()..rows.end * dst.nx()];
                assert_eq!(band.len(), expected.len());
                assert!(
                    band.iter()
                        .zip(expected)
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
            }
            assert!(reader.read_rows(0, 0, 0..1)?.is_none());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Source;

    struct Values(Vec<f32>);
    impl Reader for Values {
        fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
            assert_eq!((t, z), (0, 1));
            Ok(self.0.clone().into())
        }
    }

    #[test]
    fn region_across_zero_preserves_data_and_respects_missing_neighbors() -> Result<()> {
        let coincident = span(&[0.1, 0.2], 360.1, true, false).unwrap();
        assert_eq!((coincident.lo, coincident.hi), (0, 0));
        let src = Meta {
            name: "t".into(),
            units: "K".into(),
            levels: vec![1000., 850.],
            lon: vec![350., 358., 370.],
            lat: vec![0., 4.],
            area: vec![4.; 6],
            ..Default::default()
        };
        let dst = Meta {
            name: "precipitation".into(),
            lon: vec![1., 10., 15., 354., 358.],
            lat: vec![0., 3., 5.],
            bounds_lat: vec![[-1., 1.], [1., 4.], [4., 6.]],
            area: vec![1.; 15],
            ..Default::default()
        };
        let mut fields = [src, dst];
        let mut catalog = Catalog {
            fields: fields
                .iter()
                .zip([vec![f32::NAN, 4., 8., 0., 12., 24.], vec![2.; 15]])
                .map(|(m, v)| Source {
                    meta: m.clone(),
                    reader: Box::new(Values(v)),
                    paths: vec![],
                })
                .collect(),
            ..Default::default()
        };
        metadata(&mut fields, &[1, 0])?;
        prepare(&mut catalog, &[1, 0])?;
        assert_eq!(fields[0], catalog.fields[0].meta);
        assert!(same_grid(&fields[0], &fields[1]));
        assert_eq!(fields[0].area, fields[1].area);
        assert_eq!(fields[0].units, "K");
        let plane = catalog.fields[0].read(0, 1)?;
        // 1° は 358..370° の1/4、3° は 0..4° の3/4に位置する。
        assert_eq!((plane[0], plane[5]), (5., 12.5));
        assert_eq!((plane[1], plane[4]), (8., 4.));
        assert!(plane[2].is_nan() && plane[3].is_nan() && plane[10..].iter().all(|v| v.is_nan()));
        fields[1].lat = vec![10.];
        assert!(metadata(&mut fields, &[1, 0]).is_err());
        Ok(())
    }

    #[test]
    fn cyclic_longitude_and_circular_values() -> Result<()> {
        let src = Meta {
            name: "wdir".into(),
            lon: vec![45., 135., 225., 315.],
            lat: vec![0.],
            cyclic: true,
            ..Default::default()
        };
        let dst = Meta {
            lon: vec![0., 90.],
            lat: vec![0.],
            ..Default::default()
        };
        let grid = Grid::new(&src, &dst)?;
        let read = |i: usize| {
            grid.interpolate(
                &[10., 190., 90., 350.],
                grid.x[i].unwrap(),
                grid.y[0].unwrap(),
            )
        };
        assert_eq!(read(0), 0.);
        assert!(read(1).is_nan());
        Ok(())
    }
}
