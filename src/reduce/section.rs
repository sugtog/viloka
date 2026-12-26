//! 時刻ごとに独立な断面。面積の重み、欠測、風向の平均は通常の集計と共通にする。
use super::{Axis, Kind, Layer, Mean, Meta, Sample, View, averaging, classify, select};
use crate::nc::PointBlock;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct Plan {
    cols: Vec<Sample>,
    rows: Vec<Sample>,
    pub width: usize,
    pub average: bool,
    direction: bool,
    native: bool,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Rows {
    pub values: Vec<f32>,
    pub samples: Vec<u32>,
}
impl Rows {
    pub fn points(values: Vec<f32>) -> Self {
        Self {
            values,
            samples: vec![],
        }
    }
}
impl Plan {
    pub fn new(v: &View, m: &Meta) -> Result<Self> {
        let cols = select(v, m, Axis::Lon, 1, false)?;
        let rows = select(v, m, Axis::Lat, 1, false)?;
        let width = if v.varies(Axis::Lon) {
            m.nx()
        } else if v.varies(Axis::Lat) {
            m.ny()
        } else {
            1
        };
        Ok(Self {
            cols,
            rows,
            width,
            average: averaging(v, Axis::Lon) || averaging(v, Axis::Lat),
            direction: classify(m) == Kind::Direction,
            native: false,
        })
    }

    /// 時間処理の後に平均するため、選択した格子点を未集計のまま返す。
    pub(crate) fn native(v: &View, m: &Meta) -> Result<Self> {
        let cols = select(v, m, Axis::Lon, 1, true)?;
        let rows = select(v, m, Axis::Lat, 1, true)?;
        Ok(Self {
            width: cols.len() * rows.len(),
            cols,
            rows,
            average: false,
            direction: false,
            native: true,
        })
    }

    pub fn axis_len(&self) -> usize {
        self.cols.len() + self.rows.len()
    }

    pub(crate) fn latitudes(&self) -> std::ops::Range<usize> {
        self.rows.first().unwrap().index..self.rows.last().unwrap().index + 1
    }

    pub fn read(&self, block: &PointBlock) -> Result<Rows> {
        let x: Vec<_> = self.cols.iter().map(|p| p.index).collect();
        let y: Vec<_> = self.rows.iter().map(|p| p.index).collect();
        self.reduce(block.len(), None, |visit| {
            block.for_each_window(Some([&x, &y]), visit)
        })
    }

    /// 全面または緯度帯のキャッシュから、読み出し時と同じ順序で集計する。
    pub(crate) fn cached(&self, plane: &[f32], nx: usize, first: usize) -> Result<Rows> {
        ensure!(
            nx > 0
                && plane.len().is_multiple_of(nx)
                && self
                    .rows
                    .iter()
                    .all(|r| r.index >= first && r.index - first < plane.len() / nx)
                && self.cols.iter().all(|c| c.index < nx),
            "キャッシュの格子の形状が不正です"
        );
        self.reduce(1, Some((nx, first)), |visit| visit(plane))
    }

    fn reduce(
        &self,
        n: usize,
        cached: Option<(usize, usize)>,
        visit: impl FnOnce(&mut dyn FnMut(&[f32]) -> Result<()>) -> Result<()>,
    ) -> Result<Rows> {
        ensure!(
            self.width > 0
                && self.width.saturating_mul(n) <= 1 << 20
                && !self.cols.is_empty()
                && !self.rows.is_empty(),
            "断面の形状が不正です"
        );
        let size = n * self.width;
        let index = |iy: usize, ix: usize| match cached {
            Some((nx, first)) => (self.rows[iy].index - first) * nx + self.cols[ix].index,
            None => iy * self.cols.len() + ix,
        };
        if self.native {
            ensure!(
                self.cols.len().checked_mul(self.rows.len()) == Some(self.width),
                "断面の形状が不正です"
            );
            let mut values = Vec::with_capacity(size);
            visit(&mut |plane| {
                if cached.is_none() {
                    values.extend_from_slice(plane);
                } else {
                    for iy in 0..self.rows.len() {
                        for ix in 0..self.cols.len() {
                            values.push(plane[index(iy, ix)]);
                        }
                    }
                }
                Ok(())
            })?;
            return Ok(Rows::points(values));
        }
        let mut values = vec![f32::NAN; size];
        let mut mean = self.average.then(|| Mean::new(size, self.direction));
        let mut offset = 0;
        visit(&mut |plane| {
            for (iy, row) in self.rows.iter().enumerate() {
                for (ix, col) in self.cols.iter().enumerate() {
                    let v = plane[index(iy, ix)];
                    if v.is_finite() {
                        let i = offset + row.offset + col.offset;
                        if let Some(acc) = &mut mean {
                            acc.add(i, f64::from(v), col.weight * row.weight)
                        } else {
                            values[i] = v;
                        }
                    }
                }
            }
            offset += self.width;
            Ok(())
        })?;
        Ok(if let Some(acc) = mean {
            let mut layer = Layer::default();
            acc.finish(&mut layer, false);
            Rows {
                values: Arc::unwrap_or_clone(layer.values),
                samples: layer.samples.unwrap(),
            }
        } else {
            Rows::points(values)
        })
    }
}
