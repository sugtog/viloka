use super::*;
use crate::{
    config::ThemeMode,
    engine::Engine,
    export::{DataRange, alternative},
    view::{Axis::*, Pick, Playback},
};
use std::fs;
use tempfile::NamedTempFile;

fn spec(dir: &Path, format: Format) -> Save {
    Save {
        path: dir.join(format!("sample.{}", format.suffix())),
        format,
        dpi: 150,
        inches: 8.,
        theme: ThemeMode::Light,
        playback: Playback::full(3),
        movie_size: 1920,
        overwrite: false,
        batch: None,
        ranges: Default::default(),
    }
}

fn meta() -> Meta {
    let mut m = Meta {
        name: "q".into(),
        units: "kg kg-1".into(),
        lon: vec![0., 90., 180., 270.],
        lat: vec![-30., 0., 30.],
        cyclic: true,
        levels: vec![1000., 850., 700.],
        z_unit: "hPa".into(),
        z_down: true,
        ..Meta::default()
    };
    m.times = (0..4)
        .map(|i| Stamp::default().add_seconds(i * 3600, m.calendar).unwrap())
        .collect::<Vec<_>>()
        .into();
    m
}

#[test]
fn crop_exact_gridpoints_and_reorder_transposed_axes() -> Result<()> {
    let m = meta();
    let mut v = View {
        axes: [Time, Lon],
        region: [270., 450., -90., 90.],
        ..Default::default()
    };
    v.picks[Lat as usize] = Some(Pick::Mean(0, 2));
    v.zoom[Time as usize] = Some([3600., 7200.]);
    let dims = v.axes.map(|axis| crate::view::Dimension {
        axis,
        values: axis.coords(&m),
        ..Default::default()
    });
    let mut f = crate::view::Frame {
        view: v.clone(),
        dims,
        ..Default::default()
    };
    f.layers.push(crate::view::Layer {
        values: (0..16).map(|i| i as f32).collect::<Vec<_>>().into(),
        ..Default::default()
    });
    let r = DataRange::default();
    let g = Grid::new(&v, std::slice::from_ref(&m), r)?;
    assert_eq!(g.lon, [270., 360., 450.]);
    assert_eq!(g.lat, [0.]);
    assert_eq!(g.bounds_lat, [[-45., 45.]]);
    assert_eq!(g.times, m.times[1..3]);
    assert_eq!(g.fields[0].units, "g kg-1");
    assert_eq!(g.fields[0].cell_methods, "latitude: mean");
    assert_eq!(
        &**r.extract(&f, &m)?.first().unwrap(),
        &vec![13., 1., 5., 14., 2., 6.]
    );
    let explicit = DataRange {
        time: Some([0, 0]),
        lon: Some([90., 180.]),
        ..r
    };
    assert_eq!(*explicit.extract(&f, &m)?[0], [4., 8.]);
    let mut wrong = explicit;
    wrong.lat = Some([-10., 10.]);
    assert!(wrong.extract(&f, &m).is_err());
    Ok(())
}

#[test]
fn multiple_times_and_pressure_levels_share_one_file() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut e = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let mut v = View::default();
    v.transform.unit = Some("C".into());
    let fields = e.info.fields.clone();
    let m = &fields[0];
    let mut save = spec(tmp.path(), Format::NetCdf);
    save.ranges = DataRange {
        lon: Some([m.lon[2], m.lon[5]]),
        lat: Some([m.lat[1], m.lat[3]]),
        level: Some([0, 1]),
        time: Some([2, 5]),
        arco: true,
        split: None,
    };
    let steps = save.ranges.frames(&v);
    write_checked(
        &save,
        &v,
        &fields,
        |i, _| e.data_values(&steps.view(&v, m, i)?, save.ranges, &mut |_, _| Ok(())),
        &|| Ok(()),
    )?;
    let mut copied = crate::open_file(&save.path)?.remove(0);
    assert_eq!(copied.meta.times[..], m.times[2..=5]);
    assert_eq!(copied.meta.levels, m.levels[..2]);
    assert_eq!(copied.meta.units, "degC");
    for t in 0..4 {
        for z in 0..2 {
            let view = View {
                t: t + 2,
                z,
                ..v.clone()
            };
            let frame = e.frame(&view, &mut |_, _| Ok(()))?;
            let data = copied.read(t, z)?;
            for j in 0..3 {
                for i in 0..4 {
                    let want = frame.layers[0].values[(j + 1) * m.nx() + i + 2];
                    assert_eq!(data[j * 4 + i].to_bits(), want.to_bits());
                }
            }
        }
    }
    Ok(())
}

#[test]
fn temporal_processing_does_not_inherit_accumulation_or_incompatible_bounds() -> Result<()> {
    let mut m = meta();
    m.cell_methods = "time: sum".into();
    m.bounds_time = (0..4)
        .map(|i| [3600. * (i - 1) as f64, 3600. * i as f64])
        .collect();
    let mut v = View::default();
    v.filters
        .apply_command(&["time", "lanczos", "lowpass", "4h"])?;
    let r = DataRange::default();
    let g = Grid::new(&v, std::slice::from_ref(&m), r)?;
    assert!(g.fields[0].cell_methods.is_empty());
    assert!(g.history.contains("time: sum"));
    let mut other = m.clone();
    other.name = "rain".into();
    other.bounds_time[0][0] = -1800.;
    v.overlay = Some(1);
    assert!(Grid::new(&v, &[m, other], r).is_err());
    Ok(())
}

#[test]
fn existing_binary_causes_a_pair_conflict_and_cancellation_preserves_both() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut save = spec(tmp.path(), Format::Grads);
    let bin = save.path.with_extension("dat");
    fs::write(&bin, "existing data")?;
    assert_eq!(alternative(&save)?, Some(tmp.path().join("sample_2.ctl")));
    fs::write(&save.path, "existing descriptor")?;
    save.overwrite = true;
    save.ranges.time = Some([0, 2]);
    let err = write_checked(
        &save,
        &View::default(),
        &[meta()],
        |i, len| {
            ensure!(i == 0, "cancel");
            Ok(vec![vec![1.; len].into()])
        },
        &|| Ok(()),
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "cancel");
    assert_eq!(fs::read_to_string(&save.path)?, "existing descriptor");
    assert_eq!(fs::read_to_string(&bin)?, "existing data");
    assert_eq!(fs::read_dir(tmp.path())?.count(), 2);
    // .dat の更新後に .ctl の確定が失敗しても、旧ペアを失わない。
    let ctl = NamedTempFile::new_in(tmp.path())?;
    let dat = NamedTempFile::new_in(tmp.path())?;
    fs::remove_file(ctl.path())?;
    let files = vec![
        files::Pending::new(dat, bin.clone())?,
        files::Pending::new(ctl, save.path.clone())?,
    ];
    assert!(files::publish(files, &save, &|| Ok(())).is_err());
    assert_eq!(fs::read_to_string(&save.path)?, "existing descriptor");
    assert_eq!(fs::read_to_string(&bin)?, "existing data");
    Ok(())
}

#[test]
fn split_uses_calendar_labels_and_keeps_selected_levels_in_every_file() -> Result<()> {
    use crate::export::Split;
    let dir = tempfile::tempdir()?;
    let mut m = meta();
    m.calendar = Calendar::Day360;
    let start = Stamp::new(2019, 12, 30, 18, 0, 0, m.calendar)?;
    m.times = (0..7)
        .map(|i| start.add_seconds(i * 6 * 3600, m.calendar))
        .collect::<Result<Vec<_>>>()?
        .into();
    let mut save = spec(dir.path(), Format::NetCdf);
    save.ranges.time = Some([0, 6]);
    save.ranges.level = Some([1, 2]);
    let v = View::default();
    for (split, labels) in [
        (Split::Year, vec!["2019", "2020"]),
        (Split::Month, vec!["201912", "202001"]),
        (Split::Day, vec!["20191230", "20200101", "20200102"]),
    ] {
        save.ranges.split = Some(split);
        let mut seen = vec![];
        write_checked(
            &save,
            &v,
            std::slice::from_ref(&m),
            |page, len| {
                seen.push(page);
                Ok(vec![vec![page as f32; len].into()])
            },
            &|| Ok(()),
        )?;
        seen.sort_unstable();
        assert_eq!(seen, (0..14).collect::<Vec<_>>());
        let mut first = 0;
        for label in labels {
            let mut entry =
                crate::open_file(&dir.path().join(format!("sample_{label}.nc")))?.remove(0);
            assert_eq!(entry.meta.levels, [850., 700.]);
            assert_eq!(entry.meta.calendar, Calendar::Day360);
            for t in 0..entry.meta.nt() {
                assert_eq!(entry.meta.times[t], m.times[first + t]);
                for z in 0..2 {
                    assert_eq!(entry.read(t, z)?[0], (z * 7 + first + t) as f32);
                }
            }
            first += entry.meta.nt();
        }
        assert_eq!(first, 7);
        assert!(!save.path.exists());
    }
    Ok(())
}

#[test]
fn split_time_section_is_fetched_once_per_level_and_uses_consistent_names() -> Result<()> {
    use crate::export::Split;
    let dir = tempfile::tempdir()?;
    let mut m = meta();
    let start = Stamp::new(2024, 2, 28, 0, 0, 0, m.calendar)?;
    m.times = (0..4)
        .map(|i| start.add_seconds(i * 86400, m.calendar))
        .collect::<Result<Vec<_>>>()?
        .into();
    let mut v = View {
        axes: [Lon, Time],
        ..Default::default()
    };
    v.picks[Lat as usize] = Some(Pick::Mean(0, 2));
    v.filters
        .apply_command(&["time", "lanczos", "lowpass", "4d"])?;
    let mut save = spec(dir.path(), Format::Grads);
    save.ranges.split = Some(Split::Month);
    save.ranges.level = Some([1, 2]);
    let existing = dir.path().join("sample_202403.dat");
    fs::write(&existing, b"old")?;
    let other = alternative_for_view(&save, &v, &m)?.unwrap();
    assert_eq!(other, dir.path().join("sample_2.ctl"));
    save.path = other;
    let mut count = 0;
    write_checked(
        &save,
        &v,
        std::slice::from_ref(&m),
        |i, len| {
            count += 1;
            Ok(vec![
                (0..len)
                    .map(|x| (i * 100 + x) as f32)
                    .collect::<Vec<_>>()
                    .into(),
            ])
        },
        &|| Ok(()),
    )?;
    assert_eq!(count, 2);
    assert_eq!(fs::read(&existing)?, b"old");
    for (i, month) in ["202402", "202403"].iter().enumerate() {
        let path = dir.path().join(format!("sample_2_{month}.ctl"));
        let mut out = crate::open_file(&path)?.remove(0);
        assert_eq!(out.meta.times[..], m.times[i * 2..i * 2 + 2]);
        for t in 0..2 {
            for z in 0..2 {
                assert_eq!(out.read(t, z)?[3], (z * 100 + i * 8 + t * 4 + 3) as f32);
            }
        }
    }
    save.overwrite = true;
    let original = fs::read(dir.path().join("sample_2_202403.dat"))?;
    let stopped = write_checked(
        &save,
        &v,
        &[m],
        |i, len| {
            ensure!(i == 0, "cancel");
            Ok(vec![vec![0.; len].into()])
        },
        &|| Ok(()),
    );
    assert!(stopped.is_err());
    assert_eq!(original, fs::read(dir.path().join("sample_2_202403.dat"))?);
    Ok(())
}

#[test]
fn netcdf_time_height_split_reuses_one_section_and_preserves_both_axes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut m = meta();
    let start = Stamp::new(2020, 2, 29, 12, 0, 0, m.calendar)?;
    m.times = (0..6)
        .map(|i| start.add_seconds(i * 21600, m.calendar))
        .collect::<Result<Vec<_>>>()?
        .into();
    let view = View {
        axes: [Z, Time],
        picks: [Some(Pick::Point(1)), Some(Pick::Point(0)), None, None],
        ..Default::default()
    };
    let mut save = spec(dir.path(), Format::NetCdf);
    save.ranges.split = Some(crate::export::Split::Month);
    let mut calls = 0;
    write_checked(
        &save,
        &view,
        std::slice::from_ref(&m),
        |page, count| {
            calls += 1;
            assert_eq!((page, count), (0, 6 * m.nz()));
            Ok(vec![
                (0..count).map(|x| x as f32).collect::<Vec<_>>().into(),
            ])
        },
        &|| Ok(()),
    )?;
    assert_eq!(calls, 1);
    for (prefix, times) in [("202002", 0..2), ("202003", 2..6)] {
        let path = dir.path().join(format!("sample_{prefix}.nc"));
        let mut field = crate::open_file(&path)?.remove(0);
        assert_eq!(field.meta.times[..], m.times[times.clone()]);
        assert_eq!(field.meta.levels, m.levels);
        for (t, source_t) in times.enumerate() {
            for z in 0..m.nz() {
                assert_eq!(field.read(t, z)?[0], (source_t * m.nz() + z) as f32);
            }
        }
    }
    Ok(())
}

#[test]
fn large_time_sections_use_bounded_temporary_storage() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let n = 20001;
    let mut series = series::Series::collect(
        2,
        2,
        n,
        dir.path(),
        0,
        |i| {
            Ok(vec![
                vec![i as f32; n].into(),
                (0..n).map(|x| x as f32).collect::<Vec<_>>().into(),
            ])
        },
        &|| Ok(()),
    )?;
    let sub = series.part(1, 16000..18001, &|| Ok(()))?;
    assert_eq!(sub[0].as_slice(), vec![1.; 2001]);
    assert_eq!(sub[1][2000], 18000.);
    drop(series);
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}

#[test]
fn uncached_raw_time_height_uses_only_requested_planes_and_restores_period() -> Result<()> {
    let args = ["tests/data/temp_6h.nc".into()];
    for axes in [[Time, Z], [Z, Time]] {
        let mut engine = Engine::open(&args, false, None)?;
        let mut reference = Engine::open(&args, false, None)?;
        let v = View {
            axes,
            t: 4,
            time_limits: Some([1, 6]),
            picks: [Some(Pick::Point(3)), Some(Pick::Mean(10, 12)), None, None],
            ..Default::default()
        };
        let r = DataRange {
            time: Some([2, 3]),
            level: Some([1, 2]),
            ..Default::default()
        };
        let f = reference.frame(&v, &mut |_, _| Ok(()))?;
        let expected = r.extract(&f, &reference.info.fields[0])?;
        let got = engine.data_values(&v, r, &mut |_, _| Ok(()))?;
        assert_eq!(engine.stores[0].reads(), 4);
        assert_eq!(engine.periods, reference.periods);
        assert_eq!(engine.info.fields, reference.info.fields);
        assert_eq!(got[0].as_slice(), expected[0].as_slice());
    }
    Ok(())
}
