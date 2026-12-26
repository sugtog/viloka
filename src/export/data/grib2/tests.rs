use super::*;
use crate::{export::data::Field, time::Calendar};

fn grid() -> Grid {
    let cal = Calendar::Gregorian;
    let times = [
        Stamp::new(2024, 2, 29, 12, 0, 0, cal).unwrap(),
        Stamp::new(2024, 3, 1, 12, 0, 0, cal).unwrap(),
    ];
    let bounds_time = times
        .iter()
        .map(|&t| {
            let a = t.seconds(cal) as f64;
            [a - 43200., a + 43200.]
        })
        .collect();
    Grid {
        lon: vec![350., 360., 370.],
        lat: vec![-5., 0., 5.],
        levels: vec![1000., 850.],
        times: times.to_vec(),
        z_unit: "hPa".into(),
        z_down: true,
        calendar: cal,
        bounds_time,
        bounds_z: vec![[975., 1025.], [800., 900.]],
        fields: vec![
            Field {
                name: "q".into(),
                standard_name: "specific_humidity".into(),
                units: "kg kg-1".into(),
                cell_methods: "time: mean level: mean".into(),
                ..Default::default()
            },
            Field {
                name: "MSE".into(),
                long_name: "moist static energy".into(),
                units: "J kg-1".into(),
                derived: true,
                ..Default::default()
            },
        ],
        ..Default::default()
    }
}
fn values(t: usize, z: usize, v: usize) -> Vec<f32> {
    let mut x = (0..9)
        .map(|i| (t * 100 + z * 20 + v * 10 + i) as f32)
        .collect::<Vec<_>>();
    x[0] = 9999.;
    x[4] = f32::NAN;
    x[8] = -1.2345;
    x
}
fn save(g: &Grid) -> Result<NamedTempFile> {
    let tmp = tempfile::Builder::new().suffix(".grib2").tempfile()?;
    let mut w = Writer::create(&tmp, g)?;
    // 入力側は任意順で呼べる。
    for t in (0..g.nt()).rev() {
        for z in (0..g.nz()).rev() {
            for v in (0..g.fields.len()).rev() {
                w.write(g, t, z, v, &values(t, z, v))?;
            }
        }
    }
    w.finish()?;
    Ok(tmp)
}

#[test]
fn sections_and_validation() -> Result<()> {
    let mut g = grid();
    let tmp = save(&g)?;
    let raw = std::fs::read(tmp.path())?;
    let mut p = 0;
    let mut messages = 0;
    while p < raw.len() {
        assert_eq!(&raw[p..p + 4], b"GRIB");
        assert_eq!(raw[p + 7], 2);
        let len = u64::from_be_bytes(raw[p + 8..p + 16].try_into()?) as usize;
        assert_eq!(&raw[p + len - 4..p + len], b"7777");
        let mut at = p + 16;
        for kind in [1, 2, 3, 4, 5, 6, 7] {
            let n = u32::from_be_bytes(raw[at..at + 4].try_into()?) as usize;
            assert_eq!(raw[at + 4], kind);
            at += n;
        }
        assert_eq!(at, p + len - 4);
        p += len;
        messages += 1;
    }
    assert_eq!(messages, g.nt() * g.nz() * g.fields.len());
    g.lon[1] += 0.1;
    assert!(Writer::create(&tmp, &g).is_err());
    g = grid();
    g.times.clear();
    assert!(Writer::create(&tmp, &g).is_err());
    g = grid();
    g.calendar = Calendar::Day360;
    assert!(Writer::create(&tmp, &g).is_err());
    Ok(())
}

#[test]
#[ignore = "requires ecCodes"]
fn round_trip_values_coordinates_and_metadata() -> Result<()> {
    let g = grid();
    let tmp = save(&g)?;
    assert_eq!(crate::open_file(tmp.path())?.len(), 2);
    for (v, f) in g.fields.iter().enumerate() {
        let mut sources = crate::open_file(tmp.path())?;
        let source = sources.iter_mut().find(|s| s.meta.name == f.name).unwrap();
        let s = &source.meta;
        assert_eq!(s.units, f.units);
        assert_eq!(s.standard_name, f.standard_name);
        assert_eq!(&*s.times, &g.times);
        assert_eq!(s.levels, g.levels);
        assert_eq!(s.bounds_time, g.bounds_time);
        assert_eq!(s.bounds_z, g.bounds_z);
        assert_eq!(s.lon, g.lon);
        assert_eq!(s.lat, g.lat);
        for t in 0..g.nt() {
            for z in 0..g.nz() {
                let actual = source.read(t, z)?;
                assert!(
                    actual
                        .iter()
                        .zip(values(t, z, v))
                        .all(|(a, b)| a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan())
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires ecCodes"]
fn all_missing_and_column_without_vertical_axis() -> Result<()> {
    let mut g = grid();
    g.times.truncate(1);
    g.bounds_time.truncate(1);
    g.levels.clear();
    g.bounds_z.clear();
    g.fields.truncate(1);
    g.fields[0] = Field {
        name: "tcwv".into(),
        standard_name: "atmosphere_mass_content_of_water_vapor".into(),
        units: "kg m-2".into(),
        ..Default::default()
    };
    assert_eq!(parameter(&g.fields[0], &g), (0, 1, 3));
    g.fields[0].derived = true;
    assert_eq!(parameter(&g.fields[0], &g), (0, 192, 192));
    let tmp = tempfile::Builder::new().suffix(".grib2").tempfile()?;
    let mut w = Writer::create(&tmp, &g)?;
    w.write(&g, 0, 0, 0, &[f32::NAN; 9])?;
    w.finish()?;
    let mut sources = crate::open_file(tmp.path())?;
    assert!(sources[0].meta.levels.is_empty());
    assert!(sources[0].meta.z_unit.is_empty());
    assert!(sources[0].read(0, 0)?.iter().all(|v| v.is_nan()));
    Ok(())
}

#[test]
#[ignore = "requires ecCodes"]
fn large_packed_field_round_trips() -> Result<()> {
    let mut g = grid();
    g.lon = (0..360).map(f64::from).collect();
    g.lat = (-90..=90).map(f64::from).collect();
    g.times.truncate(1);
    g.bounds_time.truncate(1);
    g.levels.clear();
    g.bounds_z.clear();
    g.fields.truncate(1);
    let values: Vec<f32> = (0..g.nx() * g.ny())
        .map(|i| {
            if i % 197 == 0 {
                return f32::NAN;
            }
            let x = (i % g.nx()) as f64 * 0.017;
            let y = (i / g.nx()) as f64 * 0.031;
            (280. + (1000. * (x.sin() + y.cos())).round() / 1000.) as f32
        })
        .collect();
    let tmp = tempfile::Builder::new().suffix(".grib2").tempfile()?;
    let mut w = Writer::create(&tmp, &g)?;
    w.write(&g, 0, 0, 0, &values)?;
    w.finish()?;
    assert!(tmp.as_file().metadata()?.len() < 4 * values.len() as u64);
    let bytes = std::fs::read(tmp.path())?;
    let mut section = 16;
    while bytes[section + 4] != 5 {
        section += u32::from_be_bytes(bytes[section..section + 4].try_into()?) as usize;
    }
    let template = u16::from_be_bytes(bytes[section + 9..section + 11].try_into()?);
    assert!(matches!(template, 0 | 42));
    eprintln!("GRIB2 data representation template 5.{template}");
    let mut sources = crate::open_file(tmp.path())?;
    let actual = sources[0].read(0, 0)?;
    assert!(
        actual
            .iter()
            .zip(&values)
            .all(|(a, b)| a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan())
    );
    Ok(())
}
