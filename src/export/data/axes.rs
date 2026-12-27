//! 図の軸順と出力の軸順を分離する。表示範囲による切り出しは計算の後で行う。
use super::Grid;
use crate::{
    analysis::Analysis,
    commands,
    export::{Batch, DataRange},
    model::{Meta, Plane},
    render::geometry,
    time::Stamp,
    view::{
        Axis::{self, *},
        Dimension, Frame, Pick, View,
    },
};
use anyhow::{Context, Result, ensure};
use std::ops::Range;

const EMPTY: &str = "指定した範囲に格子点がありません";
const INVALID: &str = "保存範囲が座標軸と一致しません";
const SHAPE: &str = "保存する格子の形状が一致しません";

impl DataRange {
    /// 表示軸の範囲は各フレームから抜き出す。固定していた軸だけを動かす。
    pub(crate) fn frames(self, v: &View) -> Batch {
        Batch {
            time: self.time.filter(|_| !v.varies(Time)),
            level: self.level.filter(|_| !v.varies(Z)),
        }
    }

    pub(crate) fn indices(self, v: &View, m: &Meta, a: Axis) -> Result<Range<usize>> {
        let (explicit, len) = if a == Time {
            (self.time, m.times.len())
        } else {
            (self.level, m.levels.len())
        };
        if let Some([first, last]) = explicit {
            ensure!(
                first <= last
                    && last < len
                    && !v.analysis.integrates(a)
                    && (v.varies(a) || matches!(v.pick(a), Pick::Point(_))),
                "{INVALID}"
            );
            return Ok(first..last + 1);
        }
        if v.varies(a) {
            let selected = commands::axis_window(v, m, a);
            ensure!(!selected.is_empty(), "{EMPTY}");
            return Ok(selected);
        }
        if len == 0 {
            return Ok(0..0);
        }
        let p = v.pick(a);
        ensure!(p.last() < len && p.first() <= p.last(), "{INVALID}");
        Ok(p.first()..p.last() + 1)
    }

    pub(crate) fn horizontal(self, v: &View, m: &Meta, a: Axis) -> Result<(Vec<usize>, Vec<f64>)> {
        let (explicit, src, k) = if a == Lon {
            (self.lon, &m.lon, 0)
        } else {
            (self.lat, &m.lat, 2)
        };
        if !v.varies(a) {
            ensure!(explicit.is_none(), "{INVALID}");
            return Ok((vec![0], vec![]));
        }
        let mut sub = v.clone();
        if let Some([lo, mut hi]) = explicit {
            if a == Lon && hi < lo {
                hi += 360.;
            }
            ensure!(
                lo.is_finite()
                    && hi.is_finite()
                    && lo <= hi
                    && if a == Lon {
                        hi - lo <= 360.
                    } else {
                        lo >= -90. && hi <= 90.
                    },
                "{INVALID}"
            );
            sub.region[k] = lo;
            sub.region[k + 1] = hi;
        }
        let mut indices: Vec<_> = (0..src.len())
            .filter(|&i| commands::visible(&sub, m, a, i))
            .collect();
        ensure!(!indices.is_empty(), "{EMPTY}");
        let west = sub.region[0];
        let unwrap = |i: usize| {
            if a != Lon || (explicit.is_none() && sub.region[1] - west >= 360.) {
                return src[i];
            }
            // 指定範囲の中心に最も近い経度を使い、日付変更線をまたぐ軸を連続にする。
            let center = (west + sub.region[1]) / 2.;
            let x = src[i] + 360. * ((center - src[i]) / 360.).round();
            if x >= west + 360. { x - 360. } else { x }
        };
        if a == Lon
            && let Some(i) = indices.windows(2).position(|w| unwrap(w[0]) > unwrap(w[1]))
        {
            indices.rotate_left(i + 1);
        }
        let coords = indices.iter().copied().map(unwrap).collect::<Vec<_>>();
        ensure!(coords.windows(2).all(|w| w[0] < w[1]), "{INVALID}");
        Ok((indices, coords))
    }

    /// 加工前の地図は、緯度帯だけ読み、経度を絞ってから単位換算できる。
    pub(crate) fn read_map(
        self,
        v: &View,
        m: &Meta,
        read: impl FnOnce(Range<usize>) -> Result<Vec<crate::view::Layer>>,
    ) -> Result<Vec<crate::view::Layer>> {
        let (x, _) = self.horizontal(v, m, Lon)?;
        let (y, _) = self.horizontal(v, m, Lat)?;
        let mut layers = read(y[0]..y[y.len() - 1] + 1)?;
        for layer in &mut layers {
            ensure!(layer.values.len() == m.nx() * y.len(), "{SHAPE}");
            if x.len() == m.nx() && x[0] == 0 {
                continue;
            }
            let mut values = Vec::with_capacity(x.len() * y.len());
            for row in layer.values.chunks_exact(m.nx()) {
                values.extend(x.iter().map(|&col| row[col]));
            }
            layer.values = values.into();
        }
        Ok(layers)
    }

    /// サーバーからも必要な範囲の実数値だけを送る。各変数を time, level, lat, lon 順にそろえる。
    pub(crate) fn extract(self, frame: &Frame, m: &Meta) -> Result<Vec<Plane>> {
        ensure!(frame.display.is_none(), "{SHAPE}");
        let v = &frame.view;
        let (x, _) = self.horizontal(v, m, Lon)?;
        let (y, _) = self.horizontal(v, m, Lat)?;
        let span = |axis| {
            if v.varies(axis) {
                self.indices(v, m, axis)
            } else {
                Ok(0..1)
            }
        };
        let t = span(Time)?;
        let z = span(Z)?;
        let width = frame.nx();
        let cells = width.checked_mul(frame.ny()).context(SHAPE)?;
        let offset = |axis, i: usize| {
            if !v.varies(axis) {
                0
            } else if v.axes[0] == axis {
                i
            } else {
                width * i
            }
        };
        let total = x
            .len()
            .checked_mul(y.len())
            .and_then(|n| n.checked_mul(z.len()))
            .and_then(|n| n.checked_mul(t.len()))
            .context(SHAPE)?;
        let nx = if v.varies(v.axes[0]) {
            size(m, v.axes[0])
        } else {
            1
        };
        let ny = if v.varies(v.axes[1]) {
            size(m, v.axes[1])
        } else {
            1
        };
        ensure!(width == nx && frame.ny() == ny && total <= cells, "{SHAPE}");
        let whole_map = v.map() && total == cells && x[0] == 0;
        let columns = x.into_iter().map(|i| offset(Lon, i)).collect::<Vec<_>>();
        v.layers()
            .into_iter()
            .map(|id| {
                let src = &frame
                    .layers
                    .iter()
                    .find(|l| l.var == id)
                    .context(SHAPE)?
                    .values;
                ensure!(src.len() == cells, "{SHAPE}");
                if whole_map {
                    return Ok(src.clone());
                }
                let mut dst = Vec::with_capacity(total);
                for it in t.clone() {
                    for iz in z.clone() {
                        let base = offset(Time, it) + offset(Z, iz);
                        for &iy in &y {
                            let start = base + offset(Lat, iy);
                            dst.extend(columns.iter().map(|&ix| src[start + ix]));
                        }
                    }
                }
                Ok(dst.into())
            })
            .collect()
    }
}

fn size(m: &Meta, a: Axis) -> usize {
    match a {
        Lon => m.nx(),
        Lat => m.ny(),
        Time => m.nt(),
        Z => m.nz(),
    }
}

fn mean(v: &View, a: Axis) -> bool {
    !v.varies(a) && matches!(v.pick(a), Pick::Mean(..))
}

// 平均位置の座標は区間の中央、境界は平均に使った格子の外縁。先頭の格子の値としては扱わない。
fn spatial(v: &View, m: &Meta, a: Axis, r: DataRange) -> Result<(Vec<f64>, Vec<[f64; 2]>)> {
    let (src, edges) = match a {
        Lon => (&m.lon, &m.bounds_lon),
        Lat => (&m.lat, &m.bounds_lat),
        Z => (&m.levels, &m.bounds_z),
        Time => unreachable!(),
    };
    let (indices, coords) = if a == Z {
        let range = r.indices(v, m, a)?;
        if src.is_empty() || v.analysis.integrates(Z) {
            return Ok((vec![], vec![]));
        }
        (range.clone().collect(), src[range].to_vec())
    } else {
        r.horizontal(v, m, a)?
    };
    if let Analysis::Integral {
        axis,
        bounds: [lo, mut hi],
    } = v.analysis
        && axis == a
    {
        if a == Lon && hi < lo {
            hi += 360.;
        }
        return Ok((vec![(lo + hi) / 2.], vec![[lo.min(hi), lo.max(hi)]]));
    }
    if mean(v, a) {
        let p = v.pick(a);
        let (first, last) = (p.first(), p.last());
        ensure!(first < src.len() && last < src.len(), "{INVALID}");
        let cells = geometry::bounds(&Dimension {
            axis: a,
            values: src.clone(),
            bounds: edges.clone(),
            cyclic: a == Lon && m.cyclic,
        });
        let mut pair = [
            cells[first][0].min(cells[last][0]),
            cells[first][1].max(cells[last][1]),
        ];
        if a == Lon && last < first {
            pair = [cells[first][0], cells[last][1] + 360.];
        }
        if a == Lat {
            pair = [pair[0].max(-90.), pair[1].min(90.)];
        }
        return Ok((vec![(pair[0] + pair[1]) / 2.], vec![pair]));
    }
    let (indices, coords) = if a != Z && !v.varies(a) {
        let i = v.pick(a).first();
        (vec![i], vec![*src.get(i).context(INVALID)?])
    } else {
        (indices, coords)
    };
    let mut bounds = Vec::new();
    if !edges.is_empty() {
        ensure!(edges.len() == src.len(), "{INVALID}");
        for (&i, &x) in indices.iter().zip(&coords) {
            let shift = x - src[i];
            bounds.push(edges[i].map(|p| p + shift));
        }
    }
    Ok((coords, bounds))
}

pub(super) fn time(v: &View, m: &Meta, r: DataRange) -> Result<(Vec<Stamp>, Vec<[f64; 2]>)> {
    let range = r.indices(v, m, Time)?;
    if range.is_empty() {
        return Ok((vec![], vec![]));
    }
    let cells = if m.bounds_time.is_empty() {
        crate::analysis::integral::time_cells(m).unwrap_or_default()
    } else {
        std::borrow::Cow::Borrowed(m.bounds_time.as_slice())
    };
    ensure!(
        cells.is_empty() || cells.len() == m.times.len(),
        "{INVALID}"
    );
    let span = match v.analysis {
        Analysis::Integral {
            axis: Time,
            bounds: [a, b],
        } => Some([a.min(b), a.max(b)]),
        _ if mean(v, Time) => {
            let t = &m.times[range.clone()];
            let pair = if cells.is_empty() {
                [
                    t[0].seconds(m.calendar) as f64,
                    t[t.len() - 1].seconds(m.calendar) as f64,
                ]
            } else {
                [cells[range.start][0], cells[range.end - 1][1]]
            };
            (pair[0] < pair[1]).then_some(pair)
        }
        _ => None,
    };
    if let Some([a, b]) = span {
        let middle = Stamp::default().add_seconds(((a + b) / 2.).round() as i64, m.calendar)?;
        return Ok((vec![middle], vec![[a, b]]));
    }
    Ok((
        m.times[range.clone()].to_vec(),
        if cells.is_empty() {
            vec![]
        } else {
            cells[range].to_vec()
        },
    ))
}

impl Grid {
    pub(super) fn coordinates(v: &View, m: &Meta, r: DataRange) -> Result<Self> {
        let (lon, bounds_lon) = spatial(v, m, Lon, r)?;
        let (lat, bounds_lat) = spatial(v, m, Lat, r)?;
        let (levels, bounds_z) = spatial(v, m, Z, r)?;
        let (times, bounds_time) = time(v, m, r)?;
        Ok(Self {
            lon,
            lat,
            levels,
            times,
            z_unit: m.z_unit.clone(),
            z_down: m.z_down,
            calendar: m.calendar,
            bounds_lon,
            bounds_lat,
            bounds_z,
            bounds_time,
            ..Default::default()
        })
    }
}
