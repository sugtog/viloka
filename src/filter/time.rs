//! 1時刻だけ描くときは、格子点ごとにフィルター全体を計算する必要がない。
//! 有効期間が同じ点に対して重みを共有し、元の面を一度ずつ積算する。
use super::{
    Check, Meta, Method, Plane, TimeFilter, butterworth, lanczos, periods_in_samples,
    validate_time_grid,
};
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use std::{collections::HashMap, ops::Range, sync::Arc};

// ARCO ERA5 の時刻間隔は1時間。全時刻表を展開せず取得規模を見積もる。
pub(crate) fn hourly_radius(filter: &TimeFilter) -> usize {
    let first = filter.cutoff / 3600.;
    let second = filter.second.map(|s| s / 3600.);
    match filter.method {
        Method::Lanczos => lanczos::half_width(second.unwrap_or(first)),
        Method::Butterworth => {
            butterworth::Design::new(filter.pass, first, second).map_or(0, |plan| plan.radius())
        }
    }
}

enum Response {
    Lanczos(Vec<f64>),
    Butterworth(butterworth::Design),
}
impl Response {
    fn radius(&self) -> usize {
        match self {
            Self::Lanczos(k) => k.len() / 2,
            Self::Butterworth(d) => d.radius(),
        }
    }

    fn weights(&self, len: usize, target: usize) -> Result<Vec<f64>> {
        let mut w = vec![0.; len];
        match self {
            Self::Lanczos(kernel) => {
                let first = target as isize - (kernel.len() / 2) as isize;
                for (i, &k) in kernel.iter().enumerate() {
                    let j = lanczos::reflect_index(first + i as isize, 0, len - 1);
                    w[j] += k;
                }
            }
            Self::Butterworth(design) => {
                // 往復フィルターの周期畳み込み行列は対称。target に置いた
                // インパルスへの応答を元の標本に折り返すと、その行が得られる。
                let period = (2 * (len - 1)).max(1);
                let mut impulse = vec![0.; period];
                impulse[target] = 1.;
                design.circular(&mut impulse);
                w.copy_from_slice(&impulse[..len]);
                for i in len..period {
                    w[period - i] += impulse[i];
                }
                ensure!(
                    w.iter().all(|v| v.is_finite()),
                    "non-finite Butterworth response"
                );
            }
        }
        Ok(w)
    }
}

// 空間方向に分割しても、各点の積算順と f64 精度は保つ。
fn weighted_sum(samples: &[Plane], window: &Window, n: usize) -> Result<Plane> {
    // 256 MiB 以上の入力を積算する時だけ、効率コアも使えるようにする。
    // 通常の描画用ワーカーと環境変数で指定した並列度は変えない。
    if n.saturating_mul(samples.len()) < 64 * 1024 * 1024 {
        return window.cached(samples, n);
    }
    static WORKERS: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    let pool = WORKERS.get_or_init(|| {
        let threads = std::thread::available_parallelism().ok()?.get().min(6);
        if threads <= rayon::current_num_threads()
            || std::env::var_os("RAYON_NUM_THREADS").is_some()
        {
            return None;
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("viloka-sum-{i}"))
            .start_handler(|_| crate::runtime::interactive(false))
            .build()
            .ok()
    });
    let sum = || window.cached(samples, n);
    match pool {
        Some(p) => p.install(sum),
        None => sum(),
    }
}
// 空間ブロック内では格子点どうしが独立。入力は古い時刻から同じ順に積算する。
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn avx_samples(samples: &[Plane], weights: &[f64], start: usize, sums: &mut [f64]) {
    sum_rows(samples, weights, start, sums)
}
fn accumulate(samples: &[Plane], weights: &[f64], start: usize, sums: &mut [f64]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: x86_64 で AVX2 を実行できることを直前に確認済み。
        return unsafe { avx_samples(samples, weights, start, sums) };
    }
    sum_rows(samples, weights, start, sums)
}
#[inline(always)]
fn sum_rows(samples: &[Plane], weights: &[f64], start: usize, sums: &mut [f64]) {
    let end = start + sums.len();
    const STRIDE: usize = 4;
    let (groups, tail) = samples.as_chunks::<STRIDE>();
    let (blocks, rest) = weights.as_chunks::<STRIDE>();
    for (planes, w) in groups.iter().zip(blocks) {
        let rows = planes.each_ref().map(|data| &data[start..end]);
        for (i, sum) in sums.iter_mut().enumerate() {
            for k in 0..STRIDE {
                *sum += w[k] * f64::from(rows[k][i]);
            }
        }
    }
    for (data, &weight) in tail.iter().zip(rest) {
        for (sum, &value) in sums.iter_mut().zip(&data[start..end]) {
            *sum += weight * f64::from(value);
        }
    }
}

// 同一格子の重ね描きでは全成分が同じ時刻・応答を使う。
pub(crate) struct Window {
    target: usize,
    start: usize,
    end: usize,
    n: usize,
    response: Arc<Response>,
    weights: Arc<[f64]>,
}

// 複数時刻を描く間、時刻軸の検査と応答設計は 1 回だけ行う。
// 欠けた時刻は境界とし、窓の端は従来どおり個別に折り返す。
pub(crate) struct Schedule {
    nt: usize,
    gaps: Vec<usize>,
    response: Arc<Response>,
    middle: Option<Arc<[f64]>>,
}

impl Schedule {
    pub(crate) fn new(filter: &TimeFilter, meta: &Meta, arco: bool) -> Result<Self> {
        // ARCO の座標は Dataset::period が連続する毎正時として生成済み。
        // ファイル入力では間隔を検査し、時刻の抜けをまたがない。
        let grid = (!arco).then(|| validate_time_grid(meta)).transpose()?;
        let nt = meta.times.len();
        ensure!(nt >= 2, "time filtering needs at least two samples");
        let (first, second) = periods_in_samples(filter, grid.as_ref().map_or(3600., |g| g.dt))?;
        let response = match filter.method {
            Method::Lanczos => Response::Lanczos(lanczos::kernel(filter.pass, first, second)?),
            Method::Butterworth => {
                Response::Butterworth(butterworth::Design::new(filter.pass, first, second)?)
            }
        };
        let mut gaps = Vec::new();
        if let Some(grid) = grid {
            for (i, pair) in grid.coords.windows(2).enumerate() {
                if pair[1] - pair[0] >= 1.5 * grid.dt {
                    gaps.push(i + 1);
                }
            }
        }
        Ok(Self {
            nt,
            gaps,
            response: Arc::new(response),
            middle: None,
        })
    }

    pub(crate) fn max_len(&self) -> usize {
        self.nt
            .min(self.response.radius().saturating_mul(2).saturating_add(1))
    }

    pub(crate) fn times(&self, target: usize) -> Range<usize> {
        let r = self.response.radius();
        let k = self.gaps.partition_point(|&i| i <= target);
        let start = if k == 0 { 0 } else { self.gaps[k - 1] };
        let end = self.gaps.get(k).copied().unwrap_or(self.nt);
        start.max(target.saturating_sub(r))..end.min(target.saturating_add(r).saturating_add(1))
    }

    pub(crate) fn window(&mut self, target: usize, n: usize) -> Result<Window> {
        ensure!(target < self.nt, "time index out of range");
        ensure!(n > 0, "time filtering needs a horizontal grid");
        let Range { start, end } = self.times(target);
        let full = end - start == self.response.radius().saturating_mul(2).saturating_add(1);
        let weights = if full && let Some(weights) = &self.middle {
            weights.clone()
        } else {
            let w: Arc<[f64]> = self.response.weights(end - start, target - start)?.into();
            if full {
                self.middle = Some(w.clone());
            }
            w
        };
        Ok(Window {
            target,
            start,
            end,
            n,
            response: self.response.clone(),
            weights,
        })
    }
}

impl Window {
    pub(crate) fn new(filter: &TimeFilter, meta: &Meta, target: usize, arco: bool) -> Result<Self> {
        Schedule::new(filter, meta, arco)?.window(target, meta.nx() * meta.ny())
    }
    pub(crate) fn times(&self) -> std::ops::Range<usize> {
        self.start..self.end
    }
    /// 予算が足りないときも、前後の画面で重なる中央部分を残す。
    pub(crate) fn retained_times(&self, bytes: usize) -> Range<usize> {
        let len = (bytes / size_of::<f32>() / self.n).min(self.end - self.start);
        let first = self
            .target
            .saturating_sub(len / 2)
            .clamp(self.start, self.end - len);
        first..first + len
    }
    /// 取得済みの窓だけで完結する経路。海陸マスクがあっても、窓内の欠測で
    /// 応答が変わる点だけ補正する。対象時刻での欠測はそのまま出力する。
    pub(crate) fn cached(&self, samples: &[Plane], n: usize) -> Result<Plane> {
        debug_assert_eq!(samples.len(), self.weights.len());
        debug_assert!(samples.iter().all(|p| p.len() == n));
        let mut output = vec![0_f32; n];
        let center = self.target - self.start;
        const BLOCK: usize = 2048;
        output
            .par_chunks_mut(BLOCK)
            .enumerate()
            .try_for_each(|(chunk, dst)| -> Result<()> {
                let start = chunk * BLOCK;
                if samples[center][start..start + dst.len()]
                    .iter()
                    .all(|v| !v.is_finite())
                {
                    dst.fill(f32::NAN);
                    return Ok(());
                }
                let mut buf = [0_f64; BLOCK];
                let sums = &mut buf[..dst.len()];
                accumulate(samples, &self.weights, start, sums);
                let mut finite = true;
                for (d, &sum) in dst.iter_mut().zip(sums.iter()) {
                    finite &= sum.is_finite();
                    *d = sum as f32;
                }
                if finite {
                    return Ok(());
                }
                let mut weights = HashMap::new();
                let mut size = 0;
                for (i, (&sum, d)) in sums.iter().zip(dst.iter_mut()).enumerate() {
                    if sum.is_finite() {
                        continue;
                    }
                    let k = start + i;
                    if !samples[center][k].is_finite() {
                        *d = f32::NAN;
                        continue;
                    }
                    let lo = samples[..center]
                        .iter()
                        .rposition(|p| !p[k].is_finite())
                        .map_or(0, |pos| pos + 1);
                    let hi = samples[center..]
                        .iter()
                        .position(|p| !p[k].is_finite())
                        .map_or(samples.len(), |pos| pos + center);
                    if (lo, hi) == (0, samples.len()) {
                        continue;
                    }
                    if size >= 128 * 1024 {
                        weights.clear();
                        size = 0;
                    }
                    let w = match weights.entry((lo, hi)) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            size += hi - lo;
                            e.insert(self.response.weights(hi - lo, center - lo)?)
                        }
                    };
                    let mut corrected = 0.;
                    for (plane, &weight) in samples[lo..hi].iter().zip(w.iter()) {
                        corrected += weight * f64::from(plane[k]);
                    }
                    *d = corrected as f32;
                }
                Ok(())
            })?;
        Ok(output.into())
    }

    pub(crate) fn apply(
        &self,
        read: impl FnMut(usize) -> Result<Plane>,
        check: &mut Check<'_>,
        keep: bool,
    ) -> Result<Plane> {
        self.apply_at(read, check, keep, None)
    }

    // 空間演算がなければ先に格子点を選べる。欠測の処理・積算順は全面と共通。
    pub(crate) fn apply_at(
        &self,
        mut read: impl FnMut(usize) -> Result<Plane>,
        check: &mut Check<'_>,
        keep: bool,
        points: Option<&[u32]>,
    ) -> Result<Plane> {
        let Self {
            target,
            start,
            end,
            n: cells,
            ref response,
            ref weights,
        } = *self;
        if let Some(indices) = points {
            ensure!(
                indices.iter().all(|&i| (i as usize) < cells),
                "grid point out of bounds"
            );
        }
        let n = points.map_or(cells, <[u32]>::len);
        let mut read_plane = |t: usize| {
            let p = read(t).with_context(|| format!("reading time sample {t}"))?;
            ensure!(p.len() == cells, "plane size does not match metadata");
            Ok::<_, anyhow::Error>(match points {
                None => p,
                Some(indices) => indices
                    .iter()
                    .map(|&i| p[i as usize])
                    .collect::<Vec<_>>()
                    .into(),
            })
        };
        if keep {
            let mut samples = Vec::with_capacity(end - start);
            for t in start..end {
                check(t - start, end - start)?;
                samples.push(read_plane(t)?);
            }
            let values = weighted_sum(&samples, self, n)?;
            check(end - start - 1, end - start)?;
            return Ok(values);
        }
        let mut plane = |t: usize| {
            check(t - start, end - start)?;
            read_plane(t)
        };
        let mut sums = vec![0.; n];
        let mut gaps = None;
        for (t, &weight) in (start..end).zip(weights.iter()) {
            let data = plane(t)?;
            for (sum, &x) in sums.iter_mut().zip(data.iter()) {
                *sum += weight * f64::from(x);
            }
            if data.iter().any(|v| !v.is_finite()) {
                let limits = gaps.get_or_insert_with(|| vec![(start, end); n]);
                for (bounds, &x) in limits.iter_mut().zip(data.iter()) {
                    if !x.is_finite() {
                        if t < target {
                            bounds.0 = t + 1;
                        } else {
                            bounds.1 = bounds.1.min(t);
                        }
                    }
                }
            }
        }
        // 海陸マスクのように対象時刻も欠測の点はここで確定。一時的な欠測の
        // 影響を受ける点だけ、直近の欠測までを有効区間として重みを作り直す。
        if let Some(limits) = gaps {
            let mut groups = HashMap::<_, Vec<usize>>::new();
            for (i, (a, b)) in limits.into_iter().enumerate() {
                if b == target {
                    sums[i] = f64::NAN;
                } else if (a, b) != (start, end) {
                    groups.entry((a, b)).or_default().push(i);
                    sums[i] = 0.;
                }
            }
            // 有効期間が格子点ごとに違っても重みの一時領域は約16 MiBずつに分ける。
            let mut remaining = groups.into_iter();
            loop {
                let (mut lo, mut hi, mut count) = (end, start, 0);
                let mut batch = vec![];
                for ((a, b), ids) in remaining.by_ref() {
                    batch.push((a, response.weights(b - a, target - a)?, ids));
                    lo = lo.min(a);
                    hi = hi.max(b);
                    count += b - a;
                    if count >= 2 * 1024 * 1024 {
                        break;
                    }
                }
                if batch.is_empty() {
                    break;
                }
                for t in lo..hi {
                    let data = plane(t)?;
                    for (a, weights, ids) in &batch {
                        if let Some(&w) = weights.get(t.wrapping_sub(*a)) {
                            for &i in ids {
                                sums[i] += w * f64::from(data[i]);
                            }
                        }
                    }
                }
            }
        }
        Ok(sums
            .into_iter()
            .map(|v| v as f32)
            .collect::<Vec<_>>()
            .into())
    }
}

/// 点の時系列と、残りの軸を点で固定した時間断面。点の抽出と時間
/// フィルターは交換できるため、必要な断面だけを保持して全時刻を一度で処理する。
pub(crate) fn section(
    filter: &TimeFilter,
    meta: &Meta,
    time_first: bool,
    values: &mut [f32],
    check: &mut Check<'_>,
) -> Result<()> {
    super::lines::section(filter, meta, time_first, values, check)
}

#[test]
fn tiled_sums_preserve_each_cells_time_order() {
    // 最後の空間タイル、時間窓の端数、重みがゼロの欠測を含める。
    let n = 32_768 + 7;
    let weights = [1., 1., -1., 0., -0.7, 1.03, -0.3, 0.19];
    let mut data = (0..weights.len())
        .map(|t| {
            let plane = (0..n)
                .map(|i| match t {
                    0 | 2 => 1.0e16,
                    _ => ((i + t) % 193) as f32 / 37.,
                })
                .collect::<Vec<_>>();
            Plane::new(plane)
        })
        .collect::<Vec<_>>();
    for m in 4..=8 {
        let mut result = vec![0_f64; n];
        accumulate(&data[..m], &weights[..m], 0, &mut result);
        for (i, value) in result.iter().enumerate() {
            let mut expected = 0.;
            for t in 0..m {
                expected += weights[t] * f64::from(data[t][i]);
            }
            assert_eq!(value.to_bits(), expected.to_bits());
        }
    }
    std::sync::Arc::make_mut(&mut data[3])[n - 1] = f32::NAN;
    let mut sum = [0.];
    accumulate(&data, &weights, n - 1, &mut sum);
    assert!(sum[0].is_nan());
}
