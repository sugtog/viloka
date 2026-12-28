//! 表示時の前処理を、数式や独立した重ね描きで使う1変数の面として読み出す。
use crate::{
    climate::Climate,
    filter::{Filters, time::Schedule},
    model::{Meta, Plane, Reader, Source},
    resample::{self, Resample},
    store::Store,
    time::Stamp,
    view::{Operation, View, opened},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Processing {
    filters: Filters,
    op: Operation,
    baseline: [i32; 2],
    smooth: bool,
    resample: Option<Resample>,
    resample_input: Option<[Stamp; 2]>,
    /// リサンプリング後の表示期間。変数ごとの時刻番号に依存させない。
    window: Option<[Stamp; 2]>,
}

impl Processing {
    pub(crate) fn from_view(v: &View, m: &Meta) -> Option<Self> {
        if !v.filters.active() && v.op == Operation::Raw && v.resample.is_none() {
            return None;
        }
        Some(Self {
            filters: v.filters.clone(),
            op: v.op,
            baseline: v.baseline,
            smooth: v.smooth,
            resample: v.resample,
            resample_input: v.resample_input,
            window: v
                .time_limits
                .and_then(|_| Some([*m.times.first()?, *m.times.last()?])),
        })
    }

    pub(crate) fn needs_reference(&self) -> bool {
        self.op != Operation::Raw
    }

    pub(crate) fn signed(&self) -> bool {
        self.view().difference()
    }

    pub(crate) fn history(&self) -> String {
        let mut steps = Vec::new();
        if let Some(spec) = self.resample {
            if let Some([first, last]) = self.resample_input {
                steps.push(format!("input {first}–{last}"));
            }
            steps.push(format!("{} {}", spec.interval, spec.method));
        }
        if let Some([first, last]) = self.window {
            steps.push(format!("period {first}–{last}"));
        }
        if self.needs_reference() {
            let op = match self.op {
                Operation::Climate => "climatology",
                Operation::Anomaly => "anomaly",
                Operation::Raw => unreachable!(),
            };
            let [first, last] = self.baseline;
            let smooth = if self.smooth { ", smoothed" } else { "" };
            steps.push(format!("{op} {first}–{last}{smooth}"));
        }
        if self.filters.active() {
            steps.push(self.filters.label());
        }
        steps.join(" → ")
    }

    fn view(&self) -> View {
        View {
            filters: self.filters.clone(),
            op: self.op,
            baseline: self.baseline,
            smooth: self.smooth,
            ..View::default()
        }
    }

    fn resample_source(
        &self,
        mut input: Source,
        reference: bool,
        generation: Option<Arc<AtomicU64>>,
    ) -> Result<Source> {
        if let Some(spec) = self.resample {
            let mut period = 0..input.meta.nt();
            input = resample::wrap(
                input,
                &mut period,
                spec,
                if reference { None } else { self.resample_input },
                generation,
            )?;
        }
        Ok(input)
    }

    fn scope(&self, m: &Meta) -> Result<(Meta, usize)> {
        let Some([first, last]) = self.window else {
            return Ok((m.clone(), 0));
        };
        let start = m
            .times
            .binary_search(&first)
            .ok()
            .context("処理期間の開始時刻がありません")?;
        let end = m
            .times
            .binary_search(&last)
            .ok()
            .context("処理期間の終了時刻がありません")?
            + 1;
        ensure!(start < end, "処理期間を確認してください");
        let mut scoped = opened(m, start..end);
        scoped.area.clone_from(&m.area);
        Ok((scoped, start))
    }

    fn output_meta(&self, mut m: Meta) -> Meta {
        let kind = crate::color::classify(&m);
        m.moisture_difference =
            crate::color::moisture_difference(&m).map(|difference| difference || self.signed());
        let temperature_difference = self.signed() || crate::color::anomaly(&m);
        let history = self.history();
        let suffix = history
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("_")
            .to_ascii_lowercase();
        let mut label = crate::render::names::Label::default();
        label.projected(&m);
        let difference = if self.signed() { " difference" } else { "" };
        let long_name = format!("{}{difference} ({history})", label.text);
        m.name = format!("{}_{}", m.name, suffix);
        m.long_name = long_name;
        m.title_italic = label.italic;
        if self.signed() {
            // 温度の差では摂氏の原点を持たない。数値の差はそのまま K で表せる。
            if crate::units::display(&m.units) == "°C" {
                m.units = "K".into();
            }
            // 偏差・差分は元の CF 物理量と同じ standard_name を持たない。
            m.standard_name.clear();
        }
        m.temperature_difference = matches!(crate::units::canonical(&m.units), Some("K" | "°C"))
            .then_some(temperature_difference);
        // 対応成分の判定には方位を残す。変換前の CF 名は保存時に除く。
        use crate::color::Kind;
        match kind {
            Kind::U => m.standard_name = "eastward_wind".into(),
            Kind::V => m.standard_name = "northward_wind".into(),
            Kind::Vertical if m.standard_name.is_empty() => {
                m.standard_name = match crate::units::canonical(&m.units) {
                    Some("m/s") => "upward_air_velocity".into(),
                    _ => "lagrangian_tendency_of_air_pressure".into(),
                }
            }
            Kind::Moisture
                if crate::units::canonical(&m.units)
                    .is_some_and(|u| matches!(u, "kg/kg" | "g/kg")) =>
            {
                m.standard_name = "specific_humidity".into()
            }
            _ => {}
        }
        m
    }

    /// 元の1面が出力1面に必要とする読み取り面数の上限も返す。
    pub(crate) fn project(&self, input: &Meta) -> Result<(Meta, usize)> {
        let source = Source {
            meta: input.clone(),
            paths: vec![],
            reader: Box::new(MetaOnly),
        };
        let sampled = self.resample_source(source, false, None)?.meta;
        let group = if self.resample.is_some() {
            sampled
                .bounds_time
                .iter()
                .map(|&[a, b]| {
                    resample::lower_bound(input, b as i64)
                        .saturating_sub(resample::lower_bound(input, a as i64))
                })
                .max()
                .unwrap_or(1)
                .max(1)
        } else {
            1
        };
        let (scoped, _) = self.scope(&sampled)?;
        let window = self
            .filters
            .time
            .as_ref()
            .map(|f| Schedule::new(f, &scoped, false).map(|s| s.max_len()))
            .transpose()?
            .unwrap_or(1);
        // 平滑化と閏日の補間は複数の暦日の平年値を使う。
        let planes = if self.needs_reference() {
            input
                .nt()
                .saturating_mul(2)
                .saturating_add(if self.op == Operation::Anomaly {
                    group
                } else {
                    0
                })
        } else {
            group
        };
        Ok((self.output_meta(scoped), planes.saturating_mul(window)))
    }

    /// 入力は未制限の元系列。登録された気候値参照系列があれば別に渡す。
    pub(crate) fn source_with_reference(
        &self,
        input: Source,
        reference: Option<Source>,
        generation: Option<Arc<AtomicU64>>,
    ) -> Result<Source> {
        let (input, reference) = if self.needs_reference()
            && reference.is_none()
            && self.resample.is_some()
            && self.resample_input.is_some()
        {
            // 部分区間の実値と全区間の平年値は、同じ元 Reader を共有する。
            let shared = Shared::new(input);
            (shared.source(), Some(shared.source()))
        } else {
            (input, reference)
        };
        let observed = self.resample_source(input, false, generation.clone())?;
        let (scoped, offset) = self.scope(&observed.meta)?;
        let paths = observed.paths.clone();
        let schedule = self
            .filters
            .time
            .as_ref()
            .map(|f| Schedule::new(f, &scoped, false))
            .transpose()?;
        let meta = self.output_meta(scoped.clone());
        let mut paths = paths;
        let (mut main, mut observations) = (observed, None);
        if let Some(reference) = reference.filter(|_| self.needs_reference()) {
            let reference = self.resample_source(reference, true, generation.clone())?;
            let catalog = crate::catalog::Catalog {
                fields: vec![reference],
                ..Default::default()
            };
            let reference = catalog
                .climate_fields(std::slice::from_ref(&main.meta))?
                .remove(0);
            ensure!(
                scoped
                    .times
                    .iter()
                    .all(|t| reference.meta.times.binary_search(t).is_ok()),
                "気候値参照系列に対象時刻がありません"
            );
            for path in &reference.paths {
                if !paths.contains(path) {
                    paths.push(path.clone());
                }
            }
            observations = Some(Store::new(main, None));
            main = reference;
        }
        let mut store = Store::new(main, None);
        store.set_budget((96 * 1024 * 1024).min(crate::runtime::time_cache_limit()));
        Ok(Source {
            meta,
            paths,
            reader: Box::new(Processed {
                store,
                observations,
                scoped,
                offset,
                view: self.view(),
                schedule,
                climate: Climate::default(),
                generation,
            }),
        })
    }
}

struct MetaOnly;
impl Reader for MetaOnly {
    fn read(&mut self, _: usize, _: usize) -> Result<Plane> {
        anyhow::bail!("メタデータ専用です")
    }
}

#[derive(Clone)]
struct Shared(Arc<Mutex<Store>>);
impl Shared {
    fn new(source: Source) -> Self {
        Self(Arc::new(Mutex::new(Store::new(source, None))))
    }
    fn source(&self) -> Source {
        let store = self.0.lock().unwrap();
        Source {
            meta: store.meta.clone(),
            paths: store.paths.clone(),
            reader: Box::new(self.clone()),
        }
    }
}
impl Reader for Shared {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.0.lock().unwrap().read_for_display(t, z)
    }
    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        self.0.lock().unwrap().rows(t, z, rows).map(Some)
    }
    fn clear_cache(&mut self) {
        self.0.lock().unwrap().clear_stats();
    }
}

struct Processed {
    store: Store,
    observations: Option<Store>,
    scoped: Meta,
    offset: usize,
    view: View,
    schedule: Option<Schedule>,
    climate: Climate,
    generation: Option<Arc<AtomicU64>>,
}

impl Processed {
    fn at(
        &mut self,
        t: usize,
        z: usize,
        rows: Option<Range<usize>>,
        check: &mut crate::engine::Check<'_>,
    ) -> Result<Plane> {
        if self.view.op == Operation::Raw {
            let store = self.observations.as_mut().unwrap_or(&mut self.store);
            return match rows {
                Some(rows) => store.rows(self.offset + t, z, rows),
                None => store.read_for_display(self.offset + t, z),
            };
        }
        let when = *self
            .scoped
            .times
            .get(t)
            .context("気候値には時刻軸が必要です")?;
        let observations = self.observations.as_mut().map(std::slice::from_mut);
        let store = std::slice::from_mut(&mut self.store);
        let layers = match rows {
            Some(rows) => self.climate.evaluate_rows(
                store,
                observations,
                &self.view,
                (when, z),
                rows,
                check,
            )?,
            None => self.climate.evaluate_with_observations(
                store,
                observations,
                &self.view,
                when,
                z,
                check,
            )?,
        };
        Ok(layers
            .into_iter()
            .next()
            .context("気候値の面がありません")?
            .values)
    }
    fn plane(&mut self, t: usize, z: usize, rows: Option<Range<usize>>) -> Result<Plane> {
        ensure!(
            t < self.scoped.nt() && z < self.scoped.nz(),
            "時刻または層が範囲外です"
        );
        let generation = self.generation.clone();
        let current = || generation.as_ref().map(|g| g.load(Ordering::Acquire));
        let id = current();
        let verify = || {
            ensure!(current() == id, "中止しました");
            Ok(())
        };
        let mut check = |_, _| verify();
        let cells = self.scoped.nx() * rows.as_ref().map_or(self.scoped.ny(), Range::len);
        let window = self
            .schedule
            .as_mut()
            .map(|s| s.window(t, cells))
            .transpose()?;
        // 気候値・偏差、時間フィルター、水平フィルターの順は表示処理と同じ。
        let plane = if let Some(window) = window {
            window.apply(
                |s| self.at(s, z, rows.clone(), &mut |_, _| verify()),
                &mut check,
                false,
            )?
        } else {
            self.at(t, z, rows.clone(), &mut check)?
        };
        if rows.is_some() {
            Ok(plane)
        } else {
            self.view
                .filters
                .apply_space(&plane, &self.scoped, t, &mut check)
        }
    }
}

impl Reader for Processed {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.plane(t, z, None)
    }

    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        // 水平フィルターは全格子を使うため、行だけの計算にはしない。
        if self.view.filters.space != Default::default() {
            return Ok(None);
        }
        ensure!(
            !rows.is_empty() && rows.end <= self.scoped.ny(),
            "緯度行が範囲外です"
        );
        self.plane(t, z, Some(rows)).map(Some)
    }

    fn clear_cache(&mut self) {
        self.store.clear_stats();
        if let Some(store) = &mut self.observations {
            store.clear_stats();
        }
        self.climate.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{engine::Engine, time::Calendar};

    struct Values(Vec<f32>);
    impl Reader for Values {
        fn read(&mut self, t: usize, _: usize) -> Result<Plane> {
            Ok(vec![self.0[t]].into())
        }
    }

    fn series(years: &[i32], values: &[f32]) -> Result<Source> {
        let times = years
            .iter()
            .map(|&y| Stamp::new(y, 1, 1, 0, 0, 0, Calendar::Gregorian))
            .collect::<Result<Vec<_>>>()?;
        Ok(Source {
            meta: Meta {
                name: "t".into(),
                units: "degC".into(),
                lon: vec![0.],
                lat: vec![0.],
                times: times.into(),
                ..Meta::default()
            },
            paths: vec![],
            reader: Box::new(Values(values.to_vec())),
        })
    }

    #[test]
    fn limits_alone_are_not_processing_and_reference_is_separate() -> Result<()> {
        let input = series(&[2020], &[6.])?;
        let mut view = View {
            time_limits: Some([0, 0]),
            ..View::default()
        };
        assert!(Processing::from_view(&view, &input.meta).is_none());
        view.op = Operation::Anomaly;
        view.baseline = [2019, 2020];
        let processing = Processing::from_view(&view, &input.meta).unwrap();
        let (meta, count) = processing.project(&input.meta)?;
        assert_eq!(meta.units, "K");
        assert_eq!(meta.temperature_difference, Some(true));
        assert!(crate::color::anomaly(&meta));
        assert!(processing.signed() && processing.needs_reference() && count >= 2);
        let mut output = processing.source_with_reference(
            input,
            Some(series(&[2019, 2020], &[2., 6.])?),
            None,
        )?;
        assert_eq!(output.meta, meta);
        assert_eq!(output.read(0, 0)?[0], 2.);
        Ok(())
    }

    #[test]
    fn reference_levels_follow_the_displayed_coordinates() -> Result<()> {
        struct Levels([[f32; 2]; 2]);
        impl Reader for Levels {
            fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
                Ok(vec![self.0[t][z]].into())
            }
        }

        let mut input = series(&[2020], &[6.])?;
        input.meta.levels = vec![850.];
        input.meta.z_unit = "hPa".into();
        input.meta.z_down = true;
        let mut reference = series(&[2019, 2020], &[0., 0.])?;
        reference.meta.levels = vec![1000., 850.];
        reference.meta.z_unit = "hPa".into();
        reference.meta.z_down = true;
        reference.reader = Box::new(Levels([[10., 2.], [20., 6.]]));
        let view = View {
            op: Operation::Anomaly,
            baseline: [2019, 2020],
            ..View::default()
        };
        let processing = Processing::from_view(&view, &input.meta).unwrap();
        let mut output = processing.source_with_reference(input, Some(reference), None)?;
        assert_eq!(output.read(0, 0)?[0], 2.);
        Ok(())
    }

    #[test]
    fn processed_planes_match_display_for_scoped_filters_and_partial_bins() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let ctl = dir.path().join("field.ctl");
        std::fs::write(
            &ctl,
            "dset ^field.dat\nundef -999\noptions little_endian\nxdef 8 linear 0 10\nydef 4 linear -30 20\nzdef 1 levels 1000\ntdef 4384 linear 00z1jan2019 6hr\nvars 1\nx 1 99 Sample\nendvars\n",
        )?;
        let values: Vec<_> = (0..4384)
            .flat_map(|t| {
                (0..32).flat_map(move |x| {
                    let value = (t / 1460) as f32 * 3.
                        + (t % 4) as f32
                        + (t as f32 / 17.).sin()
                        + (x * x) as f32 / 50.;
                    value.to_le_bytes()
                })
            })
            .collect();
        std::fs::write(dir.path().join("field.dat"), values)?;
        let path = ctl.display().to_string();
        let mut engine = Engine::open(std::slice::from_ref(&path), false, None)?;
        let times = engine.info.fields[0].times.clone();
        for resampled in [false, true] {
            for op in [Operation::Raw, Operation::Climate, Operation::Anomaly] {
                let mut view = View {
                    op,
                    baseline: [2019, 2021],
                    time_limits: Some(if resampled { [0, 8] } else { [2932, 2964] }),
                    resample: resampled.then(|| Resample {
                        interval: "1d".parse().unwrap(),
                        method: resample::Method::Mean,
                    }),
                    resample_input: resampled.then_some([times[2925], times[3002]]),
                    ..View::default()
                };
                view.filters
                    .apply_command(&["time", "lanczos", "lowpass", "4d"])?;
                view.filters
                    .apply_command(&["space", "lon", "lanczos", "lowpass", "30deg"])?;
                engine.prepare(&view)?;
                let processing = Processing::from_view(&view, &engine.info.fields[0]).unwrap();
                let input = crate::open_file(std::path::Path::new(&path))?.remove(0);
                let (projected, count) = processing.project(&input.meta)?;
                assert_eq!(projected.times, engine.info.fields[0].times);
                assert!(count > 1);
                let mut source = processing.source_with_reference(input, None, None)?;
                assert_eq!(source.meta, projected);
                for t in [0, 3, 8] {
                    view.t = t;
                    let expected = engine.values(&view, &mut |_, _| Ok(()))?.remove(0).values;
                    let actual = source.read(t, 0)?;
                    for (&a, &b) in actual.iter().zip(expected.iter()) {
                        assert!(
                            a == b || (a.is_nan() && b.is_nan()),
                            "{op:?} {resampled} {t}: {a} != {b}"
                        );
                    }
                }
                assert!(source.reader.read_rows(3, 0, 1..3)?.is_none());
                view.filters.space = Default::default();
                view.t = 3;
                engine.prepare(&view)?;
                let processing = Processing::from_view(&view, &engine.info.fields[0]).unwrap();
                let input = crate::open_file(std::path::Path::new(&path))?.remove(0);
                let mut source = processing.source_with_reference(input, None, None)?;
                let expected = engine.values(&view, &mut |_, _| Ok(()))?.remove(0).values;
                let actual = source.reader.read_rows(3, 0, 1..3)?.unwrap();
                for (&a, &b) in actual.iter().zip(&expected[8..24]) {
                    assert!(a == b || (a.is_nan() && b.is_nan()));
                }
            }
        }
        Ok(())
    }
}
