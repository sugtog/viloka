use super::*;
use crate::{
    filter::{Method, Pass, TimeFilter, TimeUnit},
    model::{Reader, Source},
    view::{Axis::*, Pick::*},
};

fn filter(method: Method, hours: f64) -> TimeFilter {
    TimeFilter {
        method,
        pass: Pass::Lowpass,
        cutoff: hours * 3600.,
        second: None,
        unit: TimeUnit::Hour,
    }
}

#[test]
fn averaged_section_reuses_native_samples_but_respects_level_period_and_refresh() -> Result<()> {
    let args = ["src/nc/coords.nc".to_owned()];
    let mut engine = Engine::open(&args, false, None)?;
    let mut source = crate::open_file(std::path::Path::new(&args[0]))?.remove(0);
    let mut check = |_, _| Ok(());
    for (axes, series) in [
        ([Lon, Time], false),
        ([Time, Lat], false),
        ([Time, Z], true),
    ] {
        engine.clear_stats();
        let mut v = View {
            axes,
            series,
            picks: [Some(Mean(3, 1)), Some(Mean(0, 1)), None, None],
            ..View::default()
        };
        let before = engine.stores[0].reads();
        engine.frame_source(&v, None, &mut check)?;
        let after = engine.stores[0].reads();
        assert_eq!(after - before, source.meta.nt());
        v.filters.time = Some(filter(Method::Lanczos, 4.));
        v.time_limits = Some([2, 41]);
        let f = engine.frame_source(&v, None, &mut check)?;
        assert_eq!(engine.stores[0].reads(), after);
        let m = &engine.info.fields[0];
        let expected =
            crate::reduce::slice(&v, &engine.info.fields, &engine.areas, &mut |t, z| {
                Ok(vec![Layer {
                    values: v
                        .filters
                        .apply(|s| source.read(s + 2, z), m, t, &mut check)?,
                    ..Default::default()
                }])
            })?;
        assert_eq!(f.layers[0].samples, expected[0].samples);
        assert!(
            f.layers[0]
                .values
                .iter()
                .map(|x| x.to_bits())
                .eq(expected[0].values.iter().map(|x| x.to_bits()))
        );
        let cached = engine.retained.input.as_ref().unwrap();
        let mut point = v.clone();
        point.axes = [Time, Z];
        point.series = true;
        point.filters.time = None;
        point.picks[Lat as usize] = Some(Point(1));
        point.picks[Lon as usize] = Some(Point(0));
        let subset = Band::selected(&point, m)?;
        let hit = cached.subset(&point, &(2..42), &subset, m.nx()).unwrap();
        assert_eq!(
            hit.plane(0)[0].to_bits(),
            source.read(2, 0)?[m.nx()].to_bits()
        );
        point.picks[Z as usize] = Some(Point(1));
        assert!(cached.subset(&point, &(2..42), &subset, m.nx()).is_none());
        point.picks[Z as usize] = None;
        engine.frame_source(&point, None, &mut check)?;
        assert_eq!(engine.stores[0].reads(), after);
        engine.clear_stats();
        assert!(engine.retained.input.is_none());
    }
    Ok(())
}

struct Missing;
impl Reader for Missing {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        Ok((0..35)
            .map(|i| {
                if i == 1 || (i * 17 + t + 7 * z) % 37 == 3 {
                    f32::NAN
                } else {
                    (i + 37 * z + (t * t) % 53) as f32 / 13.
                }
            })
            .collect::<Vec<_>>()
            .into())
    }
    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        Ok(Some(
            self.read(t, z)?[rows.start * 7..rows.end * 7]
                .to_vec()
                .into(),
        ))
    }
}

// 古い全面・各時刻別のフィルターと比較。複数バッチ、時刻欠落、
// 時変欠測、経度の折り返し、不均一なセル面積、鉛直積分を一緒に通す。
#[test]
fn rolling_filters_read_each_hour_once_before_weighting() -> Result<()> {
    let mut e = Engine::open(&["tests/data/temp_6h.nc".to_owned()], false, None)?;
    let mut m = Meta {
        name: "q".into(),
        units: "kg kg-1".into(),
        lon: (0..7).map(|i| i as f64 * 360. / 7.).collect(),
        lat: vec![-60., -30., 0., 30., 60.],
        levels: vec![1000., 850., 700.],
        z_unit: "hPa".into(),
        cyclic: true,
        ..Default::default()
    };
    m.times = (0..151)
        .map(|i| Stamp::default().add_seconds((i + i64::from(i > 54)) * 3600, m.calendar))
        .collect::<Result<Vec<_>>>()?
        .into();
    e.info.fields[0] = m.clone();
    e.areas[0] = (1..=35).map(f64::from).collect();
    e.periods[0] = 0..m.nt();
    e.stores[0] = Store::new(
        Source {
            meta: m.clone(),
            paths: vec![],
            reader: Box::new(Missing),
        },
        None,
    );
    e.stores[0].set_budget(0);
    for (axis, analysis) in [
        (Lat, Analysis::None),
        (Lon, Analysis::Gradient(Time)),
        (Lat, Analysis::Gradient(Z)),
        (
            Lat,
            Analysis::Integral {
                axis: Z,
                bounds: [700., 1000.],
            },
        ),
    ] {
        for method in [Method::Lanczos, Method::Butterworth] {
            let mut v = View {
                axes: [axis, Time],
                picks: [Some(Mean(5, 1)), Some(Mean(1, 3)), None, None],
                analysis: analysis.clone(),
                ..View::default()
            };
            v.filters.time = Some(filter(method, 5.));
            let before = e.stores[0].reads();
            let got = e.compute_values(&v, &mut |_, _| Ok(()), false, 32 << 20)?;
            let levels = if matches!(analysis, Analysis::Gradient(Z) | Analysis::Integral { .. }) {
                3
            } else {
                1
            };
            assert_eq!(
                e.stores[0].reads() - before,
                levels * m.nt(),
                "{analysis:?}"
            );
            let mut input = |t, z| {
                Ok(vec![Layer {
                    values: v
                        .filters
                        .apply(|s| Missing.read(s, z), &m, t, &mut |_, _| Ok(()))?,
                    ..Default::default()
                }])
            };
            let expected = crate::reduce::slice(&v, &e.info.fields, &e.areas, &mut |t, z| {
                if matches!(analysis, Analysis::Gradient(_)) {
                    crate::analysis::differentiate(&v, &m, &m.lat, t, z, &mut input)
                } else {
                    input(t, z)
                }
            })?;
            assert!(
                bincode::serialize(&got)? == bincode::serialize(&expected)?,
                "{analysis:?}, {method:?}"
            );
            // 2行分しか保持できないときにも、部分平均を作らず加算順を保つ。
            let width = Schedule::new(v.filters.time.as_ref().unwrap(), &m, false)?.max_len();
            let band = Band::selected(&v, &m)?;
            let bytes = levels * (width + 1) * (size_of::<Layer>() + band.width() * 2 * 4);
            let before = e.stores[0].reads();
            let tiled = e.compute_values(&v, &mut |_, _| Ok(()), false, bytes)?;
            assert_eq!(
                e.stores[0].reads() - before,
                levels * m.nt() * band.rows.len().div_ceil(2)
            );
            assert!(bincode::serialize(&tiled)? == bincode::serialize(&expected)?);
            if analysis == Analysis::None {
                let streamed = e.compute_values(&v, &mut |_, _| Ok(()), false, 0)?;
                assert!(bincode::serialize(&streamed)? == bincode::serialize(&expected)?);
            }
        }
    }
    Ok(())
}

#[test]
fn map_steps_reuse_the_window_even_when_only_the_center_fits() -> Result<()> {
    let args = ["src/nc/coords.nc".to_owned()];
    let mut engine = Engine::open(&args, false, None)?;
    let mut v = View {
        t: 20,
        ..View::default()
    };
    let filter = filter(Method::Lanczos, 2.);
    v.filters.time = Some(filter.clone());
    let m = engine.info.fields[0].clone();
    let points = m.nx() * m.ny();
    let width = Schedule::new(&filter, &m, false)?.max_len();
    let mut check = |_, _| Ok(());
    for keep in [width, 5] {
        engine.clear_stats();
        engine.cached_layers = (vec![0], keep * points * size_of::<f32>());
        engine.stores[0].set_budget(engine.cached_layers.1);
        let mut previous = None;
        for t in [20, 21, 20] {
            let before = engine.stores[0].reads();
            v.t = t;
            let got = engine.filtered_map(&v, &filter, &mut check, |_| None)?;
            // 順送りでは、中央部分を入れ替える前に左端の旧キャッシュも参照できる。
            let count = if previous.is_none() {
                width
            } else if keep < width && t == 21 {
                width - keep
            } else {
                width - keep + 1
            };
            assert_eq!(engine.stores[0].reads() - before, count);
            if t == 20 {
                let values = bincode::serialize(&got)?;
                if let Some(ref prev) = previous {
                    assert_eq!(prev, &values);
                }
                previous = Some(values);
            }
        }
    }
    Ok(())
}

#[test]
fn horizontal_differences_keep_the_neighbors_at_both_latitude_edges() -> Result<()> {
    let mut e = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let mut source = crate::open_file(std::path::Path::new("tests/data/temp_6h.nc"))?.remove(0);
    let m = source.meta.clone();
    for lat in [0, 1, m.ny() / 2, m.ny() - 1] {
        for op in [
            Analysis::Gradient(Lon),
            Analysis::Gradient(Lat),
            Analysis::GradMag,
        ] {
            let v = View {
                axes: [Time, Lon],
                analysis: op,
                picks: [None, Some(Point(lat)), None, None],
                ..View::default()
            };
            let band = Band::selected(&v, &m)?;
            let n = if v.analysis == Analysis::Gradient(Lon) {
                1
            } else {
                3
            };
            assert_eq!(band.rows.len(), n);
            let seen = e.compute_values(&v, &mut |_, _| Ok(()), false, 0)?;
            let all = crate::reduce::slice(&v, &e.info.fields, &e.areas, &mut |t, z| {
                crate::analysis::differentiate(&v, &m, &m.lat, t, z, &mut |t, z| {
                    Ok(vec![Layer {
                        values: source.read(t, z)?,
                        ..Default::default()
                    }])
                })
            })?;
            assert!(bincode::serialize(&seen)? == bincode::serialize(&all)?);
        }
    }
    Ok(())
}
