//! 連続した出力時刻で共有する入力。時間処理を各格子点で終えてから
//! 平均する。平均値だけを先にフィルターすると時変欠測や丸めで別の値になる。
use super::*;
use crate::{
    filter::time::Schedule,
    model::{Meta, Plane},
};
use rayon::prelude::*;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::Arc,
};

/// 同一の地図で時刻だけを送るとき、全期間の間隔検査と係数設計を繰り返さない。
pub(super) struct MapPlan {
    filter: crate::filter::TimeFilter,
    times: crate::model::TimeAxis,
    calendar: crate::time::Calendar,
    hourly: bool,
    schedule: Schedule,
}

impl MapPlan {
    pub fn get<'a>(
        cached: &'a mut Option<Self>,
        filter: &crate::filter::TimeFilter,
        m: &Meta,
        hourly: bool,
    ) -> Result<&'a mut Schedule> {
        if cached.as_ref().is_none_or(|p| {
            p.filter != *filter
                || p.calendar != m.calendar
                || p.hourly != hourly
                || !Arc::ptr_eq(&p.times, &m.times)
        }) {
            *cached = Some(Self {
                filter: filter.clone(),
                times: m.times.clone(),
                calendar: m.calendar,
                hourly,
                schedule: Schedule::new(filter, m, hourly)?,
            });
        }
        Ok(&mut cached.as_mut().unwrap().schedule)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Band {
    pub rows: Range<usize>,
    // 日付変更線をまたぐときは end が nx を超える。
    cols: Range<usize>,
}

impl Band {
    pub fn selected(v: &View, m: &Meta) -> Result<Self> {
        let select = |axis, n| -> Result<Range<usize>> {
            if v.varies(axis) {
                return Ok(0..n);
            }
            let a = v.pick(axis);
            let (first, last) = (a.first(), a.last());
            ensure!(
                first < n && last < n && (first <= last || axis == Axis::Lon),
                "{} の範囲を確認してください",
                axis.name()
            );
            Ok(first..last + 1 + if first > last { n } else { 0 })
        };
        let mut rows = select(Axis::Lat, m.ny())?;
        let cols = if v.analysis.horizontal_derivative() {
            // 緯度方向の中央差分は両隣、緯度軸の端では内側2行を含める。
            // 経度は周期の継ぎ目を含む元の全列で微分する。
            if v.analysis != Analysis::Gradient(Axis::Lon) {
                rows.start = rows.start.saturating_sub(1).min(m.ny().saturating_sub(3));
                rows.end = (rows.end + 1).max(3).min(m.ny());
            }
            0..m.nx()
        } else {
            select(Axis::Lon, m.nx())?
        };
        Ok(Self { rows, cols })
    }

    pub fn width(&self) -> usize {
        self.cols.len()
    }
    pub fn packed(&self, nx: usize) -> bool {
        self.cols != (0..nx)
    }
    pub fn cells(&self) -> usize {
        self.width() * self.rows.len()
    }

    fn select<T: Copy>(&self, input: &[T], nx: usize) -> Vec<T> {
        let mut values = Vec::with_capacity(self.cells());
        for row in input.chunks_exact(nx) {
            values.extend_from_slice(&row[self.cols.start..nx.min(self.cols.end)]);
            if self.cols.end > nx {
                values.extend_from_slice(&row[..self.cols.end - nx]);
            }
        }
        values
    }

    pub fn columns(&self, values: Plane, nx: usize) -> Plane {
        if self.cols == (0..nx) {
            values
        } else {
            self.select(&values, nx).into()
        }
    }

    pub fn trim(&self, layers: &mut [Layer], m: &Meta, rows: &Range<usize>) -> Result<()> {
        let nx = m.nx();
        for layer in layers {
            ensure!(
                layer.values.len() == rows.len() * nx,
                "水平面の形状・変数が一致しません"
            );
            if self.cols == (0..nx) {
                continue;
            }
            layer.values = self.select(&layer.values, nx).into();
            if let Some(counts) = &mut layer.counts {
                *counts = self.select(counts, nx);
            }
        }
        Ok(())
    }
}

// 時間断面の表示直後にフィルターをかける場合に備え、並列に取得した
// 元の格子値を1件だけ保持する。キーの時刻は元のファイルでの添字。
pub(super) struct Native {
    var: usize,
    z: usize,
    times: Range<usize>,
    band: Band,
    values: Arc<Vec<Plane>>,
}

pub(super) struct Samples {
    values: Arc<Vec<Plane>>,
    offset: usize,
    width: usize,
    local: Band,
}

impl Samples {
    pub fn plane(&self, t: usize) -> Plane {
        let p = &self.values[t + self.offset];
        if self.local.cols.start == 0 && self.local.cells() == p.len() {
            return p.clone();
        }
        let rows = &self.local.rows;
        self.local
            .select(
                &p[rows.start * self.width..rows.end * self.width],
                self.width,
            )
            .into()
    }
}

impl Native {
    // 同じ期間・帯を狭めた場合は、丸め済みの平均を流用せず、保存した元格子から抽出する。
    fn subset(&self, v: &View, times: &Range<usize>, band: &Band, nx: usize) -> Option<Samples> {
        let width = self.band.width();
        let west = (band.cols.start + nx - self.band.cols.start) % nx;
        let east = west + band.width();
        if v.var != self.var
            || v.pick(Axis::Z).first() != self.z
            || self.times.start > times.start
            || times.end > self.times.end
            || self.band.rows.start > band.rows.start
            || band.rows.end > self.band.rows.end
            || (width < nx && east > width)
        {
            return None;
        }
        let first = band.rows.start - self.band.rows.start;
        Some(Samples {
            values: self.values.clone(),
            offset: times.start - self.times.start,
            width,
            local: Band {
                rows: first..first + band.rows.len(),
                cols: west..east,
            },
        })
    }
}

impl Engine {
    pub(super) fn native_band(
        &mut self,
        v: &View,
        band: &Band,
        check: &mut Check<'_>,
    ) -> Result<Option<Samples>> {
        if self.retained.prefetch
            || v.op != Operation::Raw
            || (v.analysis.derived() && v.analysis != Analysis::Gradient(Axis::Time))
            || !v.varies(Axis::Time)
            || v.varies(Axis::Z)
            || matches!(v.pick(Axis::Z), Pick::Mean(..))
            || v.wind.is_some()
            || v.overlay.is_some()
        {
            return Ok(None);
        }
        let times = self.periods[v.var].clone();
        let nx = self.info.fields[v.var].nx();
        if let Some(cached) = &self.retained.input
            && let Some(samples) = cached.subset(v, &times, band, nx)
        {
            return Ok(Some(samples));
        }
        if ![Axis::Lat, Axis::Lon]
            .into_iter()
            .any(|a| !v.varies(a) && matches!(v.pick(a), Pick::Mean(..)))
        {
            return Ok(None);
        }
        let bytes =
            (size_of::<Plane>() + band.cells() * size_of::<f32>()).saturating_mul(times.len());
        if bytes > (192 << 20).min(crate::runtime::window_limit(0) / 2) {
            return Ok(None);
        }
        let Some(planes) =
            self.stores[v.var].native_section(v, &self.info.fields[v.var], times.clone(), check)?
        else {
            return Ok(None);
        };
        let data = Native {
            var: v.var,
            z: v.pick(Axis::Z).first(),
            times,
            band: band.clone(),
            values: Arc::new(planes),
        };
        let samples = data.subset(v, &data.times, band, nx);
        self.retained.input = Some(data);
        Ok(samples)
    }
}

/// 入力窓は時刻の進行に合わせてずらし、末尾に必要な面だけ追加する。
/// 大きな水平面でも全期間×全格子の配列は作らない。
pub(super) struct Rolling {
    plan: Schedule,
    levels: BTreeMap<usize, Queue>,
    max_levels: usize,
    pool: std::sync::OnceLock<Option<rayon::ThreadPool>>,
    row: usize,
    cols: usize,
    pub height: usize,
    batch: usize,
    until: usize,
}

#[derive(Default)]
struct Queue {
    first: usize,
    input: VecDeque<Vec<Layer>>,
    output: VecDeque<(usize, Vec<Layer>)>,
}

impl Rolling {
    pub fn new(
        v: &View,
        m: &Meta,
        band: Option<&Band>,
        layers: usize,
        limit: usize,
    ) -> Result<Option<Self>> {
        let Some(filter) = &v.filters.time else {
            return Ok(None);
        };
        let until = if v.varies(Axis::Time) {
            m.nt()
        } else {
            v.pick(Axis::Time).last() + 1
        };
        let plan = Schedule::new(filter, m, false)?;
        let width = plan.max_len();
        let (cols, rows) = band.map_or((m.nx(), m.ny()), |b| (b.width(), b.rows.len()));
        let bytes_per_cell = if v.op == Operation::Raw { 4 } else { 6 };
        // 鉛直積分・鉛直微分は時刻を1つ進めるまでに複数の層を往復する。
        // 同時に必要な層をまとめて予算に含める。
        let levels = match v.analysis {
            Analysis::Gradient(Axis::Z) => m.nz().min(3),
            Analysis::Integral {
                axis: Axis::Z,
                bounds,
            } => crate::analysis::integral::weights(m, Axis::Z, bounds)?.len(),
            _ => 1,
        };
        // 時間窓が大きいときは、面積平均に使う緯度帯を北へ順に処理する。
        // 読み込み・計算は格子ごとに1回で、途中の平均値は作らない。
        let per_level = limit / levels.max(1) / layers.max(1);
        let fits = (per_level / (width + 1)).saturating_sub(size_of::<Layer>())
            / bytes_per_cell
            / cols.max(1);
        let can_split =
            v.varies(Axis::Time) && band.is_some() && !v.analysis.horizontal_derivative();
        if fits == 0 || (fits < rows && !can_split) {
            return Ok(None);
        }
        // 端の1行だけのために巨大な帯を再度開かないよう、ほぼ等分にする。
        let height = rows.div_ceil(rows.div_ceil(fits).max(1));
        let cells = cols * height;
        let single = cells * bytes_per_cell + size_of::<Layer>();
        let per_plane = single.saturating_mul(layers);
        let room = per_level / single;
        let bytes = per_plane.saturating_add(width * size_of::<f64>());
        let ops = cells.saturating_mul(width).saturating_mul(layers);
        let batch = (64usize
            .min((1 + room - width).div_ceil(2))
            .min((32 << 20) / bytes.max(1))
            .min((128 << 20) / ops.max(1)))
        .max(1);
        Ok(Some(Self {
            plan,
            levels: BTreeMap::new(),
            max_levels: levels,
            pool: Default::default(),
            row: usize::MAX,
            cols,
            height,
            batch,
            until,
        }))
    }

    pub fn read(
        &mut self,
        t: usize,
        z: usize,
        rows: &Range<usize>,
        check: &mut Check<'_>,
        mut read: impl FnMut(usize, usize, &mut Check<'_>) -> Result<Vec<Layer>>,
    ) -> Result<Vec<Layer>> {
        if self.row != rows.start {
            self.levels.clear();
            self.row = rows.start;
        }
        let n = self.cols * rows.len();
        if self.levels.len() == self.max_levels && !self.levels.contains_key(&z) {
            // 外側のループは層番号の昇順。鉛直差分の3層も順に入れ替わる。
            self.levels.pop_first();
        }
        let queue = self.levels.entry(z).or_default();
        if queue.output.front().is_some_and(|(i, _)| *i == t) {
            return Ok(queue.output.pop_front().unwrap().1);
        }
        queue.output.clear();
        let end = (t + self.batch).min(self.until).max(t + 1);
        let range = self.plan.times(t).start..self.plan.times(end - 1).end;
        let start = queue.first.max(range.start);
        let stop = (queue.first + queue.input.len()).min(range.end);
        let kept = if start < stop {
            queue.input.drain(..start - queue.first);
            queue.input.truncate(stop - start);
            start..stop
        } else {
            queue.input.clear();
            range.start..range.start
        };
        queue.first = range.start;
        for i in (range.start..kept.start).rev().chain(kept.end..range.end) {
            let layers = read(i, z, check)?;
            ensure!(
                layers.iter().all(|l| l.values.len() == n),
                "水平面の形状・変数が一致しません"
            );
            if i < kept.start {
                queue.input.push_front(layers);
            } else {
                queue.input.push_back(layers);
            }
        }
        check(0, 1)?;
        let windows = (t..end)
            .map(|i| self.plan.window(i, n))
            .collect::<Result<Vec<_>>>()?;
        for i in t..end {
            queue
                .output
                .push_back((i, queue.input[i - queue.first].clone()));
        }
        // 同一格子の矢印・等値線・偏差も同時刻の評価結果を共有する。
        for k in 0..queue.input[0].len() {
            let samples: Vec<_> = queue
                .input
                .iter()
                .map(|layers| layers[k].values.clone())
                .collect();
            let compute = |win: &crate::filter::time::Window| {
                let r = win.times();
                win.cached(&samples[r.start - queue.first..r.end - queue.first], n)
            };
            let work = n
                .saturating_mul(samples.len())
                .saturating_mul(windows.len());
            let planes = if windows.len() > 1 && work >= 65536 {
                let sum = || windows.par_iter().map(compute).collect::<Result<Vec<_>>>();
                if work >= 16 << 20
                    && let Some(pool) = self.pool.get_or_init(crate::runtime::time_pool)
                {
                    pool.install(sum)?
                } else {
                    sum()?
                }
            } else {
                windows.iter().map(compute).collect::<Result<Vec<_>>>()?
            };
            check(0, 1)?;
            for ((_, layers), plane) in queue.output.iter_mut().zip(planes) {
                layers[k].values = plane;
            }
        }
        Ok(queue.output.pop_front().unwrap().1)
    }
}

#[cfg(test)]
mod tests;
