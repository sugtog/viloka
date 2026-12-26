//! 対象日時と同じ月・日・時刻の多年平均。各格子で気候値・偏差を求めてから断面を作る。
mod cycle;
mod daily;
pub use daily::worker;
mod field;

use crate::{
    engine::Check,
    model::Meta,
    store::Store,
    time::Stamp,
    view::{Axis, Layer, Operation, Pick, View},
};
use anyhow::{Context, Result, ensure};
use cycle::Cycle;
use field::Field;
use std::{
    collections::{BTreeMap, HashMap, hash_map::Entry},
    f64::consts::PI,
    ops::Range,
    sync::{Arc, LazyLock},
};

const BUDGET: usize = 128 * 1024 * 1024;
const HALF: usize = 60;
const TAPS: usize = HALF * 2 + 1;

// kochi の低域通過 Lanczos と同じ重み。遮断周期60日、窓の半幅60日。
static KERNEL: LazyLock<[f64; TAPS]> = LazyLock::new(|| {
    let sinc = |x: f64| {
        if x == 0. {
            1.
        } else {
            (PI * x).sin() / (PI * x)
        }
    };
    let weights: [f64; TAPS] = std::array::from_fn(|i| {
        let k = i as f64 - HALF as f64;
        sinc(2. * k / 60.) * sinc(k / (HALF + 1) as f64)
    });
    let sum = weights.iter().sum::<f64>();
    weights.map(|w| w / sum)
});

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct Target {
    var: usize,
    other: Option<usize>,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct Key {
    target: Target,
    z: usize,
    slot: usize,
    smooth: bool,
    rows: Option<[usize; 2]>,
}

/// 同じ月日・時刻をまとめて走査し、他の年でも同じ気候値を使う。
/// 元の時刻列は変えない。時間平均は隣り合う窓どうしで標本を再利用する。
pub fn scan_order(v: &View, m: &Meta, nt: usize) -> Vec<usize> {
    let mut order: Vec<_> = (0..nt).collect();
    if nt > 1
        && v.op != Operation::Raw
        && !v.axes.contains(&Axis::Time)
        && matches!(v.pick(Axis::Time), Pick::Point(_))
    {
        order.sort_by_key(|&i| {
            let t = m.times[i];
            (t.month, t.day, t.hour, t.minute, t.second)
        });
    }
    order
}

/// 気候値だけを保持し、異なる年の同じ日や偏差の計算に再利用する。
/// 参照先を入れ替えた場合は clear する。
#[derive(Default)]
pub struct Climate {
    baseline: [i32; 2],
    indices: HashMap<Target, Arc<Cycle>>,
    fields: HashMap<Key, (Arc<Field>, u64)>,
    order: BTreeMap<u64, Key>,
    age: u64,
    bytes: usize,
}

impl Climate {
    pub fn clear(&mut self) {
        *self = Self::default()
    }

    pub fn evaluate(
        &mut self,
        stores: &mut [Store],
        v: &View,
        when: Stamp,
        z: usize,
        check: &mut Check<'_>,
    ) -> Result<Vec<Layer>> {
        self.evaluate_with_observations(stores, None, v, when, z, check)
    }

    /// 一部だけ開いた日や月では、偏差の実値に開いていない時刻を混ぜない。
    pub(crate) fn evaluate_with_observations(
        &mut self,
        stores: &mut [Store],
        observed: Option<&mut [Store]>,
        v: &View,
        when: Stamp,
        z: usize,
        check: &mut Check<'_>,
    ) -> Result<Vec<Layer>> {
        self.evaluate_region(stores, observed, v, (when, z), None, check)
    }

    /// 気候値・偏差を指定した緯度行だけで求める。行番号は共通の元格子に対する位置。
    /// 呼び出し側は stores と observed の水平格子が一致することを確認する。
    pub(crate) fn evaluate_rows(
        &mut self,
        stores: &mut [Store],
        observed: Option<&mut [Store]>,
        v: &View,
        at: (Stamp, usize),
        rows: Range<usize>,
        check: &mut Check<'_>,
    ) -> Result<Vec<Layer>> {
        let ny = stores[v.var].meta.ny();
        ensure!(
            rows.start < rows.end && rows.end <= ny,
            "緯度行が範囲外です"
        );
        let rows = (rows != (0..ny)).then_some([rows.start, rows.end]);
        self.evaluate_region(stores, observed, v, at, rows, check)
    }

    fn evaluate_region(
        &mut self,
        stores: &mut [Store],
        mut observed: Option<&mut [Store]>,
        v: &View,
        (when, z): (Stamp, usize),
        rows: Option<[usize; 2]>,
        check: &mut Check<'_>,
    ) -> Result<Vec<Layer>> {
        ensure!(v.op != Operation::Raw, "気候値または偏差を選択してください");
        if self.baseline != v.baseline {
            self.clear();
            self.baseline = v.baseline;
        }
        let ids = v.layers();
        let mut out: Vec<Layer> = vec![];
        // 風の2成分は同じ観測を同時に集計する。
        let targets = ids.len() - usize::from(v.wind.is_some());
        let mut done = 0;
        for &var in &ids {
            if out.iter().any(|l| l.var == var) {
                continue;
            }
            let target = match v.wind {
                Some([u, w]) if var == u || var == w => Target {
                    var: u,
                    other: Some(w),
                },
                _ => Target { var, other: None },
            };
            let cycle = match self.indices.entry(target) {
                Entry::Occupied(e) => e.get().clone(),
                Entry::Vacant(e) => {
                    let c = Cycle::new(stores, target, v.baseline)
                        .with_context(|| format!("変数 {}", stores[target.var].meta.name))?;
                    e.insert(Arc::new(c)).clone()
                }
            };
            check(done, targets)?;
            if v.smooth {
                cycle
                    .validate_smoothing()
                    .with_context(|| format!("変数 {}", stores[var].meta.name))?;
            }
            let leap = cycle.interpolate(when);
            let mut at = |date, part| {
                self.field(
                    stores,
                    &cycle,
                    Key {
                        target,
                        z,
                        slot: cycle.slot(date),
                        smooth: v.smooth,
                        rows,
                    },
                    if v.smooth {
                        crate::runtime::window_limit(self.bytes)
                    } else {
                        BUDGET.min(crate::runtime::time_cache_limit())
                    },
                    v.smooth,
                    &mut |i, n| {
                        if targets > 1 {
                            check(done, targets)
                        } else if leap {
                            check(part, 2)
                        } else {
                            check(i, n)
                        }
                    },
                )
            };
            let mean = if leap {
                // 2月29日は年周期から除外し、平滑化後の2月28日と3月1日で復元する。
                let feb = at(Stamp { day: 28, ..when }, 0)?;
                let mar = at(
                    Stamp {
                        month: 3,
                        day: 1,
                        ..when
                    },
                    1,
                )?;
                let mut leap = feb.as_ref().clone();
                leap.add_delta(&mar, &feb, 0.5);
                if cycle.direction {
                    leap.normalize()
                }
                Arc::new(leap)
            } else {
                at(when, 0)?
            };
            done += 1;
            out.extend(mean.output(
                observed.as_deref_mut().unwrap_or(stores),
                &cycle,
                when,
                z,
                v.op == Operation::Anomaly,
                rows,
            )?);
        }
        out.sort_by_key(|l| ids.iter().position(|&id| id == l.var));
        Ok(out)
    }

    fn field(
        &mut self,
        stores: &mut [Store],
        cycle: &Cycle,
        key: Key,
        budget: usize,
        keep_days: bool,
        check: &mut Check<'_>,
    ) -> Result<Arc<Field>> {
        // 平滑化中は日別の原点を含む窓を保ち、前日の平滑化結果を先に解放する。
        self.reserve(0, budget, keep_days);
        if let Some((field, age)) = self.fields.get_mut(&key) {
            self.order.remove(age);
            self.age += 1;
            *age = self.age;
            self.order.insert(self.age, key);
            return Ok(field.clone());
        }
        if let Some([first, end]) = key.rows
            && let Some((full, _)) = self.fields.get(&Key { rows: None, ..key })
        {
            let nx = stores[cycle.target.var].meta.nx();
            let field = Arc::new(full.slice(first * nx..end * nx));
            self.remember(key, field.clone(), budget, keep_days);
            return Ok(field);
        }
        if !key.smooth {
            let mean = Arc::new(if key.rows.is_none() {
                Field::mean(cycle, stores, key.slot, key.z, check)?
            } else {
                Field::mean_rows(cycle, stores, key.slot, key.z, key.rows, check)?
            });
            self.remember(key, mean.clone(), budget, keep_days);
            return Ok(mean);
        }
        // 小さい格子は平滑化前の窓を保持する。窓が入らない場合は、複数日の
        // 加重和を同時に更新し、日付が1日進むたびの121日分の読み直しを避ける。
        let n_values = if cycle.direction || cycle.target.other.is_some() {
            2
        } else {
            1
        };
        let cell_bytes = size_of::<u16>() + n_values * size_of::<f64>();
        let full_bytes = cycle.n * cell_bytes;
        let bytes = key.rows.map_or(full_bytes, |[first, end]| {
            (end - first) * stores[cycle.target.var].meta.nx() * cell_bytes
        });
        // 従来の128 MiB基準のブロックと原点を維持する。原点が変わると
        // 同じ数式でも f64 の丸め順が変わるため、予算拡張は保存だけに使う。
        let capacity = BUDGET / full_bytes;
        let reuse = capacity >= TAPS + 2;
        let block = if reuse {
            1
        } else {
            (capacity / 2).clamp(1, 16)
        };
        let first = key.slot / block * block;
        let n = block.min(cycle.days - first);
        let scratch = (n + 2) * bytes;
        let daily_budget = budget.saturating_sub(scratch);
        let cache_days = reuse || daily_budget / bytes >= TAPS + n - 1;
        if !reuse {
            // 窓の原点、加算中の面、各出力日の加重和を置く領域を空ける。
            self.reserve(scratch, budget, true);
        }
        // 進捗は平滑化に使う日数で数える。各年の読み込み中も中止を受け付ける。
        let days = n + 2 * HALF;
        // 原点の日を先に、その後は窓の左端から順に処理する。
        let slots: Vec<_> = std::iter::once(first)
            .chain(
                (0..days)
                    .filter(|&k| k != HALF)
                    .map(|k| (first + cycle.days + k - HALF) % cycle.days),
            )
            .collect();
        let mut window = (!cache_days && key.rows.is_none()).then(|| daily::Window::new(bytes));
        let mut daily = |step: usize| {
            let slot = slots[step];
            check(step, days)?;
            if let Some(window) = &mut window
                && let Some(field) =
                    window.next(cycle, stores, &slots[step..], key.z, &mut || {
                        check(step, days)
                    })?
            {
                return Ok(Arc::new(field));
            }
            let check = &mut |_, _| check(step, days);
            if cache_days {
                self.field(
                    stores,
                    cycle,
                    Key {
                        slot,
                        smooth: false,
                        ..key
                    },
                    daily_budget,
                    true,
                    check,
                )
            } else {
                Field::mean_rows(cycle, stores, slot, key.z, key.rows, check).map(Arc::new)
            }
        };
        let origin = daily(0)?;
        let mut sums = vec![origin.as_ref().clone(); n];
        for k in 0..days {
            if k == HALF {
                continue;
            }
            let day = daily(k + usize::from(k < HALF))?;
            for (j, sum) in sums
                .iter_mut()
                .enumerate()
                .take(k + 1)
                .skip(k.saturating_sub(2 * HALF))
            {
                sum.add_delta(&day, &origin, KERNEL[k - j])
            }
        }
        let mut selected = None;
        for (j, mut sum) in sums.into_iter().enumerate() {
            if cycle.direction {
                sum.normalize()
            }
            let slot = first + j;
            let result = Arc::new(sum);
            if slot == key.slot {
                selected = Some(result.clone())
            }
            self.remember(Key { slot, ..key }, result, budget, true);
        }
        selected.context("平滑化する日付が範囲外です")
    }

    fn reserve(&mut self, size: usize, budget: usize, keep_days: bool) {
        while self.bytes > budget.saturating_sub(size) {
            let old_age = if keep_days {
                self.order
                    .iter()
                    .find_map(|(&age, key)| key.smooth.then_some(age))
            } else {
                None
            };
            let (_, old) = old_age
                .and_then(|age| self.order.remove_entry(&age))
                .or_else(|| self.order.pop_first())
                .unwrap();
            self.bytes -= self.fields.remove(&old).unwrap().0.bytes()
        }
    }
    fn remember(&mut self, key: Key, field: Arc<Field>, budget: usize, keep_days: bool) {
        let size = field.bytes();
        if size > budget {
            return;
        }
        if let Some((prev, age)) = self.fields.remove(&key) {
            self.order.remove(&age);
            self.bytes -= prev.bytes();
        }
        self.reserve(size, budget, keep_days);
        self.age += 1;
        self.order.insert(self.age, key);
        self.fields.insert(key, (field, self.age));
        self.bytes += size;
    }
}

#[cfg(test)]
mod tests;
