//! 連続区間の長さと境界条件が同じときは、空間・時間の係数を共有する。
use super::{
    Check, Meta, Method, Pass, TimeFilter, butterworth, finite_segments, lanczos,
    periods_in_samples, validate_time_grid,
};
use anyhow::Result;
use rayon::prelude::*;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

enum Design {
    Lanczos(lanczos::Design),
    Butterworth(butterworth::Design),
}

impl Design {
    fn new(
        method: Method,
        pass: Pass,
        first: f64,
        second: Option<f64>,
        n: usize,
        cyclic: bool,
    ) -> Result<Self> {
        Ok(match method {
            Method::Lanczos => Self::Lanczos(lanczos::Design::new(n, pass, first, second, cyclic)?),
            Method::Butterworth => {
                Self::Butterworth(butterworth::Design::new(pass, first, second)?)
            }
        })
    }

    fn bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::Lanczos(d) => d.bytes(),
                Self::Butterworth(d) => d.bytes(),
            }
    }

    fn apply(&self, values: &[f64], cyclic: bool) -> Result<Vec<f64>> {
        match self {
            Self::Lanczos(d) => Ok(d.apply(values)),
            Self::Butterworth(d) => d.line(values, cyclic),
        }
    }
}

type Key = (Method, Pass, u64, Option<u64>, usize, bool);

#[derive(Default)]
struct Designs {
    entries: HashMap<Key, Arc<Design>>,
    bytes: usize,
}

/// 要求ごとに破棄する。異なる km 指定の緯度行も係数が一致する場合だけ共有する。
#[derive(Default)]
pub(super) struct Lines {
    designs: Mutex<Designs>,
}

impl Lines {
    fn design(
        &self,
        method: Method,
        pass: Pass,
        first: f64,
        second: Option<f64>,
        n: usize,
        cyclic: bool,
    ) -> Result<Arc<Design>> {
        // Butterworth の係数は区間長と周期境界に依存しない。
        let (length, boundary) = if method == Method::Lanczos {
            (n, cyclic)
        } else {
            (0, false)
        };
        let key = (
            method,
            pass,
            first.to_bits(),
            second.map(f64::to_bits),
            length,
            boundary,
        );
        if let Some(d) = self.designs.lock().unwrap().entries.get(&key) {
            return Ok(d.clone());
        }
        let design = Arc::new(Design::new(method, pass, first, second, n, cyclic)?);
        const BUDGET: usize = 16 * 1024 * 1024;
        let bytes = design.bytes();
        if bytes <= BUDGET {
            let mut cache = self.designs.lock().unwrap();
            if let Some(d) = cache.entries.get(&key) {
                return Ok(d.clone());
            }
            if cache.bytes + bytes > BUDGET || cache.entries.len() >= 4096 {
                cache.entries.clear();
                cache.bytes = 0;
            }
            cache.bytes += bytes;
            cache.entries.insert(key, design.clone());
        }
        Ok(design)
    }

    pub(super) fn runs(
        &self,
        values: &mut [f64],
        method: Method,
        pass: Pass,
        first: f64,
        second: Option<f64>,
        periodic: bool,
    ) -> Result<()> {
        let filter_segment = |line: &mut [f64], cyclic| -> Result<()> {
            let design = self.design(method, pass, first, second, line.len(), cyclic)?;
            let result = design.apply(line, cyclic)?;
            line.copy_from_slice(&result);
            Ok(())
        };
        // 全球経度の欠測位置を切れ目にし、日付変更線をつなぐ。
        let Some(gap) = values.iter().position(|x| !x.is_finite()) else {
            return filter_segment(values, periodic);
        };
        if periodic {
            values.rotate_left(gap);
        }
        for (start, end) in finite_segments(values) {
            filter_segment(&mut values[start..=end], false)?;
        }
        if periodic {
            values.rotate_right(gap);
        }
        Ok(())
    }
}

/// 点または固定位置の時間断面を連続区間ごとに処理する。
pub(super) fn section(
    filter: &TimeFilter,
    meta: &Meta,
    time_first: bool,
    values: &mut [f32],
    check: &mut Check<'_>,
) -> Result<()> {
    let grid = validate_time_grid(meta)?;
    let (first, second) = periods_in_samples(filter, grid.dt)?;
    let nt = grid.coords.len();
    let count = values.len() / nt;
    let mut stops = (1..nt)
        .filter(|&i| grid.coords[i] - grid.coords[i - 1] > 1.5 * grid.dt)
        .collect::<Vec<_>>();
    stops.push(nt);
    let lines = Lines::default();
    let apply = |line: &mut [f64]| -> Result<()> {
        let mut start = 0;
        for &end in &stops {
            lines.runs(
                &mut line[start..end],
                filter.method,
                filter.pass,
                first,
                second,
                false,
            )?;
            start = end;
        }
        Ok(())
    };

    // 各列の計算は独立する。進捗を確認する間隔は計算量で区切り、
    // 時間が縦軸の場合だけ小さなブロックを転置して連続した列にする。
    let width = match filter.method {
        Method::Lanczos => lanczos::half_width(second.unwrap_or(first))
            .saturating_mul(2)
            .saturating_add(1)
            .min(nt.saturating_mul(2)),
        Method::Butterworth => 16,
    };
    let work = nt.saturating_mul(width).max(1);
    let parallel =
        count >= 4 && work.saturating_mul(count) >= 1_000_000 && rayon::current_num_threads() > 1;
    let memory_lines = ((16 * 1024 * 1024) / nt.saturating_mul(size_of::<f64>()).max(1)).max(1);
    let batch = if parallel {
        (16_000_000 / work)
            .clamp(rayon::current_num_threads().min(64), 64)
            .min(memory_lines)
    } else {
        1
    };
    let mut scratch = Vec::new();
    for start in (0..count).step_by(batch) {
        check(start, count)?;
        let end = (start + batch).min(count);
        if time_first && parallel && end - start > 1 {
            values[start * nt..end * nt]
                .par_chunks_mut(nt)
                .try_for_each_init(
                    || vec![0.; nt],
                    |line, row| -> Result<()> {
                        for (x, &v) in line.iter_mut().zip(row.iter()) {
                            *x = f64::from(v);
                        }
                        apply(line)?;
                        for (v, &x) in row.iter_mut().zip(line.iter()) {
                            *v = x as f32;
                        }
                        Ok(())
                    },
                )?;
        } else if !time_first && parallel && end - start > 1 {
            let size = (end - start) * nt;
            scratch.resize(size, 0.);
            for t in 0..nt {
                for i in start..end {
                    scratch[(i - start) * nt + t] = f64::from(values[t * count + i]);
                }
            }
            scratch.par_chunks_mut(nt).try_for_each(apply)?;
            for t in 0..nt {
                for i in start..end {
                    values[t * count + i] = scratch[(i - start) * nt + t] as f32;
                }
            }
        } else {
            scratch.resize(nt, 0.);
            for i in start..end {
                let at = |t| {
                    if time_first {
                        i * nt + t
                    } else {
                        t * count + i
                    }
                };
                for (t, x) in scratch.iter_mut().enumerate() {
                    *x = f64::from(values[at(t)]);
                }
                apply(&mut scratch)?;
                for (t, &x) in scratch.iter().enumerate() {
                    values[at(t)] = x as f32;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        filter::TimeUnit,
        time::{Calendar, Stamp},
    };

    #[test]
    fn section_matches_serial_with_gaps_and_cancels_between_batches() -> Result<()> {
        let nt = 129;
        let count = 200;
        let meta = Meta {
            times: (0..nt)
                .map(|i| {
                    let day = i + usize::from(i >= 40) + 2 * usize::from(i >= 100);
                    Stamp::default()
                        .add_seconds(day as i64 * 86_400, Calendar::Gregorian)
                        .unwrap()
                })
                .collect::<Vec<_>>()
                .into(),
            calendar: Calendar::Gregorian,
            ..Default::default()
        };
        let filter = TimeFilter {
            method: Method::Lanczos,
            pass: Pass::Bandpass,
            cutoff: 4. * 86_400.,
            second: Some(10. * 86_400.),
            unit: TimeUnit::Day,
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(3)
            .build()
            .unwrap();
        for time_first in [false, true] {
            let at = |i, t| {
                if time_first {
                    i * nt + t
                } else {
                    t * count + i
                }
            };
            let mut values = vec![0.; nt * count];
            for i in 0..count {
                for t in 0..nt {
                    values[at(i, t)] = if (i + 3 * t) % 97 == 0 {
                        f32::NAN
                    } else {
                        ((i * 37 + t * 19) as f32 * 0.13).sin()
                    };
                }
            }
            let mut expected = values.clone();
            let lines = Lines::default();
            for i in 0..count {
                for range in [0..40, 40..100, 100..nt] {
                    let mut line: Vec<_> = range
                        .clone()
                        .map(|t| f64::from(expected[at(i, t)]))
                        .collect();
                    lines.runs(&mut line, filter.method, filter.pass, 4., Some(10.), false)?;
                    for (t, x) in range.zip(line) {
                        expected[at(i, t)] = x as f32;
                    }
                }
            }
            pool.install(|| section(&filter, &meta, time_first, &mut values, &mut |_, _| Ok(())))?;
            assert!(
                values
                    .iter()
                    .zip(&expected)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
            let mut checks = 0;
            let result = pool.install(|| {
                section(&filter, &meta, time_first, &mut values, &mut |_, _| {
                    checks += 1;
                    if checks > 1 {
                        anyhow::bail!("cancelled");
                    }
                    Ok(())
                })
            });
            assert!(result.is_err() && checks == 2);
        }
        Ok(())
    }

    #[test]
    fn shared_designs_match_independent_lines_at_gaps_and_boundaries() -> Result<()> {
        let lines = Lines::default();
        for method in [Method::Lanczos, Method::Butterworth] {
            for pass in [Pass::Lowpass, Pass::Highpass, Pass::Bandpass] {
                for periodic in [false, true] {
                    for n in [1, 2, 5, 36, 137] {
                        for gaps in [false, true] {
                            let input: Vec<_> = (0..n)
                                .map(|i| {
                                    if gaps && i % 17 == 7 {
                                        f64::NAN
                                    } else {
                                        (i as f64 * 0.31).sin()
                                    }
                                })
                                .collect();
                            let second = (pass == Pass::Bandpass).then_some(11.);
                            let mut expected = input.clone();
                            let one = |line: &mut [f64], cyclic| -> Result<()> {
                                let result = match method {
                                    Method::Lanczos => {
                                        lanczos::line(line, pass, 4., second, cyclic)?
                                    }
                                    Method::Butterworth => {
                                        butterworth::line(line, pass, 4., second, cyclic)?
                                    }
                                };
                                line.copy_from_slice(&result);
                                Ok(())
                            };
                            if let Some(gap) = expected.iter().position(|x| !x.is_finite()) {
                                if periodic {
                                    expected.rotate_left(gap);
                                }
                                for (a, b) in finite_segments(&expected) {
                                    one(&mut expected[a..=b], false)?;
                                }
                                if periodic {
                                    expected.rotate_right(gap);
                                }
                            } else {
                                one(&mut expected, periodic)?;
                            }
                            let mut actual = input;
                            lines.runs(&mut actual, method, pass, 4., second, periodic)?;
                            for (x, y) in actual.iter().zip(expected) {
                                assert!(
                                    x.to_bits() == y.to_bits(),
                                    "{method:?} {pass:?} {periodic} n={n}: {x} {y}"
                                );
                            }
                        }
                    }
                }
            }
        }
        assert!(lines.designs.lock().unwrap().entries.len() > 1);
        Ok(())
    }
}
