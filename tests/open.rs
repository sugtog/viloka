use anyhow::Result;
use viloka::{
    commands,
    engine::Engine,
    view::{Axis, View},
};

#[test]
fn dataset_list_uses_the_data_hosts_registry_without_reading_files() -> Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_vl"))
            .env_clear()
            .env("HOME", root)
            .env("PATH", root)
            .env("VILOKA_HEADLESS", "1")
            .env("VILOKA_DATA_CONFIG", root.join("local.toml"))
            .env("WORKER", env!("CARGO_BIN_EXE_vl"))
            .args(args)
            .output()
    };
    let empty = run(&["-d"])?;
    assert!(!empty.status.success());
    assert!(String::from_utf8(empty.stderr)?.contains("No datasets registered"));
    fs::write(
        root.join("local.toml"),
        "[datasets.local]\nroot='~/missing'\npattern='*.nc'\n",
    )?;
    let local = run(&["-d"])?;
    assert!(local.status.success());
    assert_eq!(local.stdout, b"local\n");

    // 実際のワーカーを別の設定で起動し、名前だけを標準入出力の通信路で受け取る。
    let ssh = root.join("ssh");
    fs::write(
        &ssh,
        "#!/bin/sh\nexport VILOKA_DATA_CONFIG=$HOME/server.toml\nprintf vl1W\nexec \"$WORKER\" __worker\n",
    )?;
    fs::set_permissions(&ssh, fs::Permissions::from_mode(0o700))?;
    fs::write(
        root.join("server.toml"),
        "[datasets.ocean]\nroot='~/unmounted'\npattern='*.nc'\n[datasets.'air temperature']\nroot='~/offline'\npattern='*.nc'\n",
    )?;
    let remote = run(&["lab:", "-d"])?;
    assert!(
        remote.status.success(),
        "{}",
        String::from_utf8_lossy(&remote.stderr)
    );
    assert_eq!(remote.stdout, b"air temperature\nocean\n");
    Ok(())
}

#[test]
fn first_frame_step_and_revisit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let open = || {
        Engine::open(
            &["tests/data/temp_6h.nc".into()],
            false,
            Some(dir.path().into()),
        )
    };
    let mut engine = open()?;
    let mut v = View::default();
    let first = engine.frame(&v, &mut |_, _| Ok(()))?;
    let m = &engine.info.fields[0];
    assert_eq!((m.nx(), m.ny(), m.nz(), m.nt()), (64, 32, 3, 8));
    assert_eq!(m.levels, [1000., 925., 850.]);
    assert_eq!(m.times[0].to_string(), "2022-12-31 00:00Z");
    assert_eq!(engine.stores[0].reads(), 8);
    let range = |f: &viloka::view::Frame| (f.layer(0).min, f.layer(0).max);
    commands::step(&mut v, m, Axis::Time, 1)?;
    let second = engine.frame(&v, &mut |_, _| Ok(()))?;
    assert_eq!(range(&first), range(&second));
    assert_ne!(&first.layers[0].values, &second.layers[0].values);
    commands::apply(&mut v, &engine.info.fields[0], "lon 60 150", 1)?;
    commands::apply(&mut v, &engine.info.fields[0], "lev 850", 1)?;
    let high = engine.frame(&v, &mut |_, _| Ok(()))?;
    assert_ne!(range(&first), range(&high));
    assert_eq!(v.region, [60., 150., -90., 90.]);
    assert_eq!(v.z, 2);
    assert_eq!(v.t, 1);
    let mut reopened = open()?;
    let again = reopened.frame(&View::default(), &mut |_, _| Ok(()))?;
    assert_eq!(range(&first), range(&again));
    assert_eq!(reopened.stores[0].reads(), 1);
    Ok(())
}

#[test]
fn last_half_hour_is_in_initial_scale() -> Result<()> {
    let mut engine = Engine::open(&["tests/data/rain_30m.nc".into()], false, None)?;
    let mut v = View::default();
    let mut extrema = vec![];
    for i in 0..2 {
        v.t = i;
        let frame = engine.frame(&v, &mut |_, _| Ok(()))?;
        let field = frame.layer(0);
        assert!(
            field
                .values
                .iter()
                .filter(|x| x.is_finite())
                .all(|&x| (field.min..=field.max).contains(&(x as f64)))
        );
        extrema.push((field.min, field.max));
    }
    assert_eq!(extrema[0], extrema[1]);
    assert_eq!(extrema[0].0, 0.);
    Ok(())
}

#[test]
fn shared_display_times_do_not_remove_climate_samples() -> Result<()> {
    use viloka::view::Operation;
    let dir = tempfile::tempdir()?;
    let write = |name: &str, z: &str, t: &str, unit: &str, data: &[f32]| -> Result<String> {
        let file = dir.path().join(format!("{name}.ctl"));
        let nz = z.split_whitespace().count();
        std::fs::write(
            &file,
            format!(
                "dset ^{name}.dat\nundef -9999\noptions little_endian\n\
                 xdef 1 linear 0 1\nydef 1 linear 0 1\nzdef {nz} levels {z}\n\
                 tdef {} linear 0z1jan2001 {t}\nvars 1\n{name} {nz} 99 {name} [{unit}]\nendvars\n",
                data.len() / nz
            ),
        )?;
        std::fs::write(
            file.with_extension("dat"),
            data.iter()
                .flat_map(|n| n.to_le_bytes())
                .collect::<Vec<_>>(),
        )?;
        Ok(file.display().to_string())
    };
    // 850 hPa のみが共通。2002年の v がなくても、気温ではこの年を使う。
    let full = [99., 2., 99., 10., 99., 6.];
    let args = [
        write("t", "1000 850", "1yr", "K", &full)?,
        write("u", "1000 850", "1yr", "m/s", &full)?,
        write("v", "850", "2yr", "m/s", &[40., 80.])?,
    ];
    let mut engine = Engine::open(&args, false, None)?;
    let mut v = View {
        op: Operation::Climate,
        wind: Some([1, 2]),
        ..Default::default()
    };
    let climate = engine.frame(&v, &mut |_, _| Ok(()))?;
    assert_eq!(engine.info.fields[0].nt(), 2);
    assert_eq!(engine.info.fields[0].levels, [850.]);
    assert_eq!(climate.layer(0).reference_years, [2001, 2002, 2003]);
    assert_eq!(climate.layer(1).reference_years, [2001, 2003]);
    assert_eq!(climate.layer(0).values[0], 6.);
    assert_eq!(climate.layer(1).values[0], 4.);
    assert_eq!(climate.layer(2).values[0], 60.);
    v.op = Operation::Anomaly;
    let anomaly = engine.frame(&v, &mut |_, _| Ok(()))?;
    assert_eq!(anomaly.layer(0).values[0], -4.);
    assert_eq!(anomaly.layer(1).values[0], -2.);
    assert_eq!(anomaly.layer(2).values[0], -20.);
    Ok(())
}
