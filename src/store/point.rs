//! 長い時系列。netCDF-C の大域ロックは外さず、重い展開だけを別プロセスに分ける。
use super::{Plane, Store};
use crate::{
    engine::Check,
    model::Meta,
    nc::PointBlock,
    reduce::section::{Plan, Rows},
    runtime::ReadBudget,
    view::{Axis, Layer, Pick, View},
};
use anyhow::{Context, Result, ensure};
use bincode::Options;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::OnceLock,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) static EXE: OnceLock<PathBuf> = OnceLock::new();

/// ライブラリの呼び出し元を誤って再起動しないよう、Viloka 自身が起動時に登録する。
pub fn point_workers(executable: PathBuf) {
    let _ = EXE.set(executable);
}

pub(crate) const LIMIT: u64 = 32 * 1024 * 1024;
pub(crate) fn codec() -> impl Options {
    bincode::DefaultOptions::new().with_limit(LIMIT)
}

#[derive(Serialize, Deserialize)]
pub(crate) enum Task {
    Series(Vec<PointBlock>, Option<Plan>),
    Stats(Vec<PointBlock>),
}

fn respond<T: Serialize>(result: Result<T>) -> Result<()> {
    let values = result.map_err(|e| format!("{e:#}").chars().take(512).collect::<String>());
    codec().serialize_into(std::io::stdout().lock(), &values)?;
    Ok(())
}

pub fn point_worker() -> Result<()> {
    match codec().deserialize_from(std::io::stdin().lock())? {
        Task::Series(blocks, plan) => respond(series(&blocks, plan.as_ref())),
        Task::Stats(blocks) => respond(super::scan::batch_statistics(&blocks)),
    }
}

fn series(blocks: &[PointBlock], plan: Option<&Plan>) -> Result<Rows> {
    let mut out = Rows::points(Vec::new());
    for block in blocks {
        let rows = match plan {
            Some(p) => p.read(block)?,
            None => Rows::points(block.read()?),
        };
        out.values.extend(rows.values);
        out.samples.extend(rows.samples);
    }
    Ok(out)
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // 途中の時刻でのエラー、次の図への切り替え、Ctrl+C でも全員を回収する。
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub(crate) struct Job {
    child: Process,
    output: Option<JoinHandle<io::Result<Vec<u8>>>>,
    pub(crate) range: Range<usize>,
}
impl Job {
    pub(crate) fn start(exe: &Path, task: &Task, start: usize) -> Result<Self> {
        let len: usize = match task {
            Task::Series(blocks, _) => blocks.iter().map(PointBlock::len).sum(),
            Task::Stats(blocks) => blocks.iter().map(PointBlock::len).sum(),
        };
        Self::spawn(
            exe,
            "__point",
            &codec().serialize(task)?,
            start..start + len,
        )
    }
    pub(crate) fn spawn(exe: &Path, mode: &str, data: &[u8], range: Range<usize>) -> Result<Self> {
        let mut child = Process(
            Command::new(exe)
                .arg(mode)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?,
        );
        child.0.stdin.take().unwrap().write_all(data)?;
        // 断面がパイプ容量を超えても、子の終了を待つ間に出力を回収する。
        let stdout = child.0.stdout.take().unwrap();
        let output = thread::Builder::new().spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(LIMIT + 1).read_to_end(&mut bytes)?;
            Ok(bytes)
        })?;
        Ok(Self {
            child,
            range,
            output: Some(output),
        })
    }

    pub(crate) fn collect<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        let Some(status) = self.child.0.try_wait()? else {
            return Ok(None);
        };
        ensure!(
            status.success(),
            "時系列の読み取りに失敗しました（{status}）"
        );
        let bytes = self
            .output
            .take()
            .unwrap()
            .join()
            .map_err(|_| anyhow::anyhow!("計算結果を受け取れません"))??;
        let result: Result<T, String> = codec().deserialize(&bytes)?;
        Ok(Some(result.map_err(anyhow::Error::msg)?))
    }
}

// Block のパス・格子順序も通信量に含める。配列長の符号化分を残しておく。
pub(super) fn add_block(
    blocks: &mut Vec<PointBlock>,
    size: &mut u64,
    block: PointBlock,
) -> Result<bool> {
    let bytes = codec().serialized_size(&block)?;
    if size.saturating_add(bytes) > LIMIT {
        ensure!(!blocks.is_empty(), "時系列の入力が大きすぎます");
        return Ok(false);
    }
    *size += bytes;
    blocks.push(block);
    Ok(true)
}

#[derive(PartialEq)]
pub(super) struct Point {
    times: Range<usize>,
    xyz: [usize; 3],
}

impl Store {
    pub(crate) fn point_series(
        &mut self,
        times: Range<usize>,
        xyz: [usize; 3],
        check: &mut Check<'_>,
    ) -> Result<Option<Plane>> {
        let key = Point { times, xyz };
        if let Some((prev, values)) = &self.point
            && *prev == key
        {
            return Ok(Some(values.clone()));
        }
        let mut out = vec![f32::NAN; key.times.len()];
        let complete = self.time_blocks(key.times.clone(), xyz, None, check, |at, rows| {
            out[at].copy_from_slice(&rows.values);
        })?;
        if !complete {
            return Ok(None);
        }
        let values: Plane = out.into();
        self.point = Some((key, values.clone()));
        Ok(Some(values))
    }

    pub(crate) fn time_section(
        &mut self,
        v: &View,
        m: &Meta,
        area: &[f64],
        times: Range<usize>,
        check: &mut Check<'_>,
    ) -> Result<Option<Layer>> {
        // 複数層を合わせた平均と明示面積は、通常の集計器で全標本をまとめる。
        if !area.is_empty()
            || !m.area.is_empty()
            || (!v.varies(Axis::Z) && matches!(v.pick(Axis::Z), Pick::Mean(..)))
            || times.len() != m.nt()
            || times.len() < 16
        {
            return Ok(None);
        }
        let plan = Plan::new(v, m)?;
        if plan.width > 32768 || plan.axis_len() > 100_000 {
            return Ok(None);
        }
        let levels = if v.varies(Axis::Z) {
            0..m.nz()
        } else {
            let z = v.pick(Axis::Z).first();
            z..z + 1
        };
        // 公開データ・再格子化など、部分読み非対応の入力で巨大な出力を先に確保しない。
        if self
            .reader
            .point_block(times.start..times.start + 1, levels.start, 0, 0)?
            .is_none()
        {
            return Ok(None);
        }
        let total = times.len() * levels.len();
        let mut values = vec![f32::NAN; total * plan.width];
        let mut samples = plan.average.then(|| vec![0; values.len()]);
        for (i, z) in levels.clone().enumerate() {
            let mut progress = |t, _| check(i * times.len() + t, total);
            let complete = self.time_blocks(
                times.clone(),
                [0, 0, z],
                Some(&plan),
                &mut progress,
                |at, rows| {
                    for (local_t, t) in at.enumerate() {
                        for j in 0..plan.width {
                            let src = local_t * plan.width + j;
                            let row = i * plan.width + j;
                            let dst = if v.axes[0] == Axis::Time {
                                row * times.len() + t
                            } else {
                                t * plan.width * levels.len() + row
                            };
                            values[dst] = rows.values[src];
                            if let Some(counts) = &mut samples {
                                counts[dst] = rows.samples[src]
                            }
                        }
                    }
                },
            )?;
            if !complete {
                return Ok(None);
            }
        }
        Ok(Some(Layer {
            var: v.var,
            values: values.into(),
            samples,
            ..Default::default()
        }))
    }

    /// 連続期間を複数の NetCDF ファイルから読むときは、既存のプロセス分割を使う。
    pub(crate) fn native_section(
        &mut self,
        v: &View,
        m: &Meta,
        times: Range<usize>,
        check: &mut Check<'_>,
    ) -> Result<Option<Vec<Plane>>> {
        let z = v.pick(Axis::Z).first();
        if times.len() < 16
            || self
                .reader
                .point_block(times.start..times.start + 1, z, 0, 0)?
                .is_none()
        {
            return Ok(None);
        }
        let plan = Plan::native(v, m)?;
        if plan.width > 1 << 20 || plan.axis_len() > 100_000 {
            return Ok(None);
        }
        let mut data = vec![Plane::default(); times.len()];
        let complete = self.time_blocks(times, [0, 0, z], Some(&plan), check, |range, rows| {
            for (slot, values) in data[range]
                .iter_mut()
                .zip(rows.values.chunks_exact(plan.width))
            {
                *slot = values.to_vec().into();
            }
        })?;
        Ok(complete.then_some(data))
    }

    fn time_blocks(
        &mut self,
        times: Range<usize>,
        [x, y, z]: [usize; 3],
        plan: Option<&Plan>,
        check: &mut Check<'_>,
        mut emit: impl FnMut(Range<usize>, Rows),
    ) -> Result<bool> {
        let n = times.len();
        ensure!(
            times.end <= self.meta.nt()
                && z < self.meta.nz()
                && (plan.is_some() || (x < self.meta.nx() && y < self.meta.ny())),
            "時刻・層・格子の範囲外です"
        );
        let rows = plan.map_or(y..y + 1, Plan::latitudes);
        // 保存済みの全面・緯度帯から、要求した行を含む時刻だけを拾う。
        // 同時刻に複数の帯があれば全面を優先する。
        let mut cached: Vec<(usize, Plane, usize)> = Vec::new();
        for (&(t, level, band), (plane, _)) in self
            .planes
            .data
            .range((times.start, 0, None)..(times.end, 0, None))
        {
            if level != z || cached.last().is_some_and(|(time, ..)| *time == t) {
                continue;
            }
            let first = match band {
                None => 0,
                Some([a, b]) if a <= rows.start && rows.end <= b => a,
                Some(_) => continue,
            };
            cached.push((t, plane.clone(), first));
        }
        let misses = n - cached.len();
        let mut cached = cached.into_iter().peekable();
        let mut jobs: Vec<Job> = Vec::new();
        let mut budget = ReadBudget::new();
        let mut next = 0;
        let mut done = 0;
        let since = Instant::now();
        let width = (n / 16)
            .clamp(4, 128)
            .min((1 << 20) / plan.map_or(1, |p| p.width));
        // ファイル境界ごとに子を起動すると、1時刻ずつのファイル群で起動費用が支配する。
        // 入力メタデータも含めて通信上限を守り、複数の連続ブロックをまとめる。
        let header = codec().serialized_size(&Task::Series(Vec::new(), plan.cloned()))?;
        // 1プロセスのライブラリ、チャンクキャッシュと圧縮・展開用領域の見積もり。
        let bytes = (96 << 20) + 16 * self.meta.nx() * self.meta.ny();
        while done < n {
            check(done, n)?;
            let slow = done > 0
                && n >= 128
                && since.elapsed().as_millis() * ((n - done) as u128) >= 300 * (done as u128);
            let target = budget.probe(jobs.len().max(1), bytes, slow);
            // 短い処理は親だけで済ませる。残りが長く、CPU・メモリに余力があるときだけ増やす。
            let parallel = EXE.get().filter(|_| {
                target > 1
                    && (slow || since.elapsed() >= Duration::from_millis(200))
                    && (!jobs.is_empty() || n - next >= 32)
            });
            while next < n && jobs.len() < target {
                let at = times.start + next;
                if cached.peek().is_some_and(|(t, ..)| *t == at) {
                    check(done, n)?;
                    let (_, plane, first) = cached.next().unwrap();
                    let rows = match plan {
                        Some(plan) => plan.cached(&plane, self.meta.nx(), first)?,
                        None => {
                            let index = (y - first) * self.meta.nx() + x;
                            Rows::points(vec![
                                *plane.get(index).context("キャッシュの格子が範囲外です")?,
                            ])
                        }
                    };
                    emit(next..next + 1, rows);
                    next += 1;
                    done += 1;
                    continue;
                }
                let count = if parallel.is_some() {
                    width
                } else {
                    width.min(if plan.is_some() { 4 } else { 16 })
                };
                let end_limit = (next + count)
                    .min(n)
                    .min(cached.peek().map_or(n, |(t, ..)| t - times.start));
                if let Some(exe) = parallel {
                    let mut blocks = Vec::new();
                    let mut end = next;
                    let mut size = header + 16; // ベクター長の符号化分を見込む
                    while end < end_limit {
                        let range = times.start + end..times.start + end_limit;
                        let Some(block) = self.reader.point_block(range, z, x, y)? else {
                            if blocks.is_empty() {
                                return Ok(false);
                            }
                            break;
                        };
                        let len = block.len();
                        ensure!(len > 0 && end + len <= n, "時系列の範囲が不正です");
                        if !add_block(&mut blocks, &mut size, block)? {
                            break;
                        }
                        end += len;
                    }
                    let task = Task::Series(blocks, plan.cloned());
                    jobs.push(Job::start(exe, &task, next).context("時系列の並列読み取り")?);
                    next = end;
                } else {
                    let range = times.start + next..times.start + end_limit;
                    let Some(block) = self.reader.point_block(range, z, x, y)? else {
                        return Ok(false);
                    };
                    let end = next + block.len();
                    ensure!(end > next && end <= n, "時系列の範囲が不正です");
                    let rows = series(&[block], plan)?;
                    emit(next..end, rows);
                    done += end - next;
                    next = end;
                    break;
                }
            }
            let mut finished = false;
            for i in (0..jobs.len()).rev() {
                if let Some(rows) = jobs[i].collect::<Rows>()? {
                    let range = jobs.swap_remove(i).range;
                    let len = range.len() * plan.map_or(1, |p| p.width);
                    ensure!(
                        rows.values.len() == len
                            && (plan.is_none_or(|p| !p.average) || rows.samples.len() == len),
                        "時系列の長さが一致しません"
                    );
                    done += range.len();
                    emit(range, rows);
                    finished = true;
                }
            }
            if !finished && !jobs.is_empty() {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        self.reads += misses;
        Ok(true)
    }
}

#[cfg(test)]
#[test]
fn native_sections_match_full_planes_in_both_orders() -> Result<()> {
    use crate::view::{Axis::*, Pick::*};
    let mut source = crate::open_file(Path::new("src/nc/coords.nc"))?.remove(0);
    let times = 2..42;
    let m = crate::view::opened(&source.meta, times.clone());
    let mut fast = Store::new(
        crate::open_file(Path::new("src/nc/coords.nc"))?.remove(0),
        None,
    );
    for (axes, series) in [
        ([Time, Z], true),
        ([Lon, Time], false),
        ([Time, Lat], false),
        ([Z, Time], false),
    ] {
        let v = View {
            axes,
            series,
            picks: [Some(Mean(3, 1)), Some(Mean(0, 1)), None, None],
            ..Default::default()
        };
        let old = crate::reduce::slice(&v, std::slice::from_ref(&m), &[], &mut |t, z| {
            Ok(vec![Layer {
                values: source.read(t + times.start, z)?,
                ..Default::default()
            }])
        })?;
        let new = fast
            .time_section(&v, &m, &[], times.clone(), &mut |_, _| Ok(()))?
            .unwrap();
        assert_eq!(new.samples, old[0].samples);
        assert!(
            new.values
                .iter()
                .map(|x| x.to_bits())
                .eq(old[0].values.iter().map(|x| x.to_bits()))
        );
    }
    for (axes, series, picks, xs, ys) in [
        (
            [Lon, Time],
            false,
            [None, Some(Mean(0, 1)), None, None],
            vec![0, 1, 2, 3],
            vec![0, 1],
        ),
        (
            [Time, Lat],
            false,
            [Some(Mean(3, 1)), None, None, None],
            vec![3, 0, 1],
            vec![0, 1],
        ),
        (
            [Time, Z],
            true,
            [Some(Point(2)), Some(Point(1)), None, None],
            vec![2],
            vec![1],
        ),
    ] {
        let v = View {
            axes,
            series,
            picks,
            ..Default::default()
        };
        let planes = fast
            .native_section(&v, &m, times.clone(), &mut |_, _| Ok(()))?
            .unwrap();
        assert_eq!(planes.len(), times.len());
        let nx = m.nx();
        for (t, plane) in times.clone().zip(planes) {
            let full = source.read(t, 0)?;
            let expected = ys.iter().flat_map(|&y| xs.iter().map(move |&x| y * nx + x));
            assert!(
                plane
                    .iter()
                    .map(|v| v.to_bits())
                    .eq(expected.map(|i| full[i].to_bits()))
            );
        }
    }
    // 経度が緯度より先のファイルでも、子プロセスで読む時刻と軸順を保つ。
    let mut raw = crate::open_file(Path::new("tests/data/temp_6h.nc"))?.remove(0);
    let block = raw.reader.point_block(1..4, 1, 0, 0)?.unwrap();
    let mut t = 1;
    block.for_each_plane(|plane| {
        assert_eq!(plane, raw.read(t, 1)?.as_slice());
        t += 1;
        Ok(())
    })?;
    assert_eq!(t, 4);
    Ok(())
}

#[test]
fn batched_series_matches_individual_blocks() -> Result<()> {
    use crate::view::{Axis::*, Pick::*};
    let mut store = Store::new(
        crate::open_file(Path::new("src/nc/coords.nc"))?.remove(0),
        None,
    );
    let m = store.meta.clone();
    let blocks = [1..4, 6..7, 9..13]
        .into_iter()
        .map(|times| store.reader.point_block(times, 0, 1, 0).map(Option::unwrap))
        .collect::<Result<Vec<_>>>()?;
    let points = series(&blocks, None)?;
    let stats = super::scan::batch_statistics(&blocks)?;
    let expected_stats = blocks
        .iter()
        .map(super::scan::statistics)
        .collect::<Result<Vec<_>>>()?
        .concat();
    assert_eq!(stats, expected_stats);
    let expected = blocks
        .iter()
        .map(PointBlock::read)
        .collect::<Result<Vec<_>>>()?
        .concat();
    assert!(
        points
            .values
            .iter()
            .map(|v| v.to_bits())
            .eq(expected.iter().map(|v| v.to_bits()))
    );
    let v = View {
        axes: [Lon, Time],
        picks: [None, Some(Mean(0, 1)), None, None],
        ..Default::default()
    };
    let plan = Plan::new(&v, &m)?;
    let sections = series(&blocks, Some(&plan))?;
    let expected = blocks
        .iter()
        .map(|b| plan.read(b))
        .collect::<Result<Vec<_>>>()?;
    assert_eq!(
        sections.samples,
        expected
            .iter()
            .flat_map(|r| r.samples.iter().copied())
            .collect::<Vec<_>>()
    );
    assert!(
        sections.values.iter().map(|v| v.to_bits()).eq(expected
            .iter()
            .flat_map(|r| r.values.iter().map(|v| v.to_bits())))
    );
    Ok(())
}

#[test]
fn time_blocks_reuse_full_and_covering_bands_without_reading_them() -> Result<()> {
    use crate::view::{Axis::*, Pick::*};
    let path = Path::new("src/nc/coords.nc");
    let mut source = crate::open_file(path)?.remove(0);
    let times = 2..42;
    let m = crate::view::opened(&source.meta, times.clone());
    let seeded = || -> Result<Store> {
        let mut store = Store::new(crate::open_file(path)?.remove(0), None);
        store.rows(3, 0, 0..1)?;
        store.read_for_display(3, 0)?;
        store.rows(5, 0, 0..2)?;
        store.rows(7, 0, 0..1)?;
        store.rows(9, 0, 1..2)?;
        Ok(store)
    };
    let mut store = seeded()?;
    let before = store.reads();
    let values = store
        .point_series(times.clone(), [2, 1, 0], &mut |_, _| Ok(()))?
        .unwrap();
    assert_eq!(store.reads() - before, times.len() - 3);
    for (t, value) in times.clone().zip(values.iter()) {
        assert_eq!(value.to_bits(), source.read(t, 0)?[m.nx() + 2].to_bits());
    }
    for native in [false, true] {
        let mut store = seeded()?;
        let before = store.reads();
        let view = View {
            axes: [Lon, Time],
            picks: [None, Some(Mean(1, 1)), None, None],
            ..Default::default()
        };
        if native {
            let planes = store
                .native_section(&view, &m, times.clone(), &mut |_, _| Ok(()))?
                .unwrap();
            assert_eq!(store.reads() - before, times.len() - 3);
            for (t, plane) in times.clone().zip(planes) {
                let full = source.read(t, 0)?;
                assert!(
                    plane
                        .iter()
                        .map(|x| x.to_bits())
                        .eq(full[m.nx()..2 * m.nx()].iter().map(|x| x.to_bits()))
                );
            }
        } else {
            let actual = store
                .time_section(&view, &m, &[], times.clone(), &mut |_, _| Ok(()))?
                .unwrap();
            assert_eq!(store.reads() - before, times.len() - 3);
            let expected =
                crate::reduce::slice(&view, std::slice::from_ref(&m), &[], &mut |t, z| {
                    Ok(vec![Layer {
                        values: source.read(times.start + t, z)?,
                        ..Default::default()
                    }])
                })?;
            assert_eq!(actual.samples, expected[0].samples);
            assert!(
                actual
                    .values
                    .iter()
                    .map(|x| x.to_bits())
                    .eq(expected[0].values.iter().map(|x| x.to_bits()))
            );
        }
    }
    // 日付変更線をまたぐ列の順序と、複数緯度行を含む帯の判定。
    let mut store = seeded()?;
    let before = store.reads();
    let view = View {
        axes: [Time, Z],
        series: true,
        picks: [Some(Mean(3, 1)), Some(Mean(0, 1)), None, None],
        ..Default::default()
    };
    let plan = Plan::native(&view, &m)?;
    let planes = store
        .native_section(&view, &m, times.clone(), &mut |_, _| Ok(()))?
        .unwrap();
    assert_eq!(store.reads() - before, times.len() - 2);
    for (t, actual) in times.clone().zip(planes) {
        let block = source.reader.point_block(t..t + 1, 0, 0, 0)?.unwrap();
        let expected = plan.read(&block)?;
        assert!(
            actual
                .iter()
                .map(|x| x.to_bits())
                .eq(expected.values.iter().map(|x| x.to_bits()))
        );
    }
    let mut store = seeded()?;
    let cancelled = store.point_series(times, [2, 1, 0], &mut |done, _| {
        ensure!(done < 1, "中止");
        Ok(())
    });
    assert!(cancelled.is_err());
    Ok(())
}

#[test]
fn time_blocks_do_not_reuse_other_levels() -> Result<()> {
    let mut store = Store::new(
        crate::open_file(Path::new("tests/data/temp_6h.nc"))?.remove(0),
        None,
    );
    store.read_for_display(0, 1)?;
    store.rows(1, 1, 0..2)?;
    let before = store.reads();
    let actual = store
        .point_series(0..8, [2, 1, 0], &mut |_, _| Ok(()))?
        .unwrap();
    assert_eq!(store.reads() - before, 8);
    for (t, value) in actual.iter().enumerate() {
        assert_eq!(
            value.to_bits(),
            store.reader.read(t, 0)?[store.meta.nx() + 2].to_bits()
        );
    }
    Ok(())
}
