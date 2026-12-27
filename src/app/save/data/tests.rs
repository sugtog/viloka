use super::*;
use crate::time::Stamp;

fn metadata() -> Meta {
    let mut m = Meta {
        lon: vec![0., 90., 180., 270.],
        lat: vec![-30., 0., 30.],
        levels: vec![1000., 850., 700.],
        z_unit: "hPa".into(),
        z_down: true,
        cyclic: true,
        ..Default::default()
    };
    m.times = (0..4)
        .map(|i| Stamp::default().add_seconds(i * 86400, m.calendar).unwrap())
        .collect::<Vec<_>>()
        .into();
    m
}

#[test]
fn commands_resolve_formats_paths_and_ranges() -> Result<()> {
    for (command, expected, path, axes) in [
        ("output file.nc", Format::NetCdf, "output file.nc", 0),
        (
            "nc output file lon 270:90 lat -30 30 time #1:#3 lev 1000:700",
            Format::NetCdf,
            "output file",
            4,
        ),
        ("x.grb2 region 270 90 -30 30", Format::Grib2, "x.grb2", 2),
        ("ctl x.ctl region all", Format::Grads, "x.ctl", 2),
    ] {
        let (f, p, groups, split) = parse_command(command)?.unwrap();
        assert_eq!((f, p.as_str(), groups.len()), (expected, path, axes));
        assert!(split.is_none());
    }
    assert!(parse_command("png output.nc")?.is_none());
    assert!(parse_command("nc output.grib2").is_err());
    assert!(parse_command("out.nc region 1 2").is_err());
    Ok(())
}

#[test]
fn split_options_accept_both_languages_and_any_order() -> Result<()> {
    for (text, expected) in [
        ("year", Split::Year),
        ("MONTH", Split::Month),
        ("day", Split::Day),
        ("年", Split::Year),
        ("月", Split::Month),
        ("日", Split::Day),
    ] {
        for command in [
            format!("a file.nc split {text} time #1 #3 region 270 90 -30 30"),
            format!("nc a file split {text} region 270 90 -30 30 time #1 #3"),
            format!("a file.nc time #1 #3 region 270 90 -30 30 split {text}"),
        ] {
            let (_, path, groups, split) = parse_command(&command)?.unwrap();
            assert!(matches!(
                (split, expected),
                (Some(Split::Year), Split::Year)
                    | (Some(Split::Month), Split::Month)
                    | (Some(Split::Day), Split::Day)
            ));
            assert!(matches!(path.as_str(), "a file" | "a file.nc"));
            assert_eq!(groups.len(), 3);
        }
    }
    assert!(parse_command("a.nc split").is_err());
    assert!(parse_command("a.nc split fortnight").is_err());
    assert!(parse_command("a.nc split month split day").is_err());
    assert!(parse_command("a.nc split month extra").is_err());
    assert!(split_value("")?.is_none());
    Ok(())
}

#[test]
fn ranges_preserve_wrapping_dates_and_fixed_axes() -> Result<()> {
    let m = metadata();
    let view = View::default();
    let groups = vec![
        (Axis::Lon, "270:90".into()),
        (Axis::Lat, "30S:30N".into()),
        (Axis::Time, "#1:#3".into()),
        (Axis::Z, "1000:700".into()),
    ];
    let r = ranges(&view, &m, 1, &groups, true)?;
    assert_eq!(r.lon, Some([270., 450.]));
    assert_eq!(r.lat, Some([-30., 30.]));
    assert_eq!(r.time, Some([0, 2]));
    assert_eq!(r.level, Some([0, 2]));
    assert!(r.arco);
    let r = ranges(&view, &m, 1, &[(Axis::Lon, "90".into())], false)?;
    assert_eq!(r.lon, Some([90., 90.]));
    assert!(ranges(&view, &m, 1, &[(Axis::Lat, "10:20".into())], false).is_err());
    assert!(
        ranges(
            &view,
            &m,
            1,
            &[(Axis::Time, "all".into()), (Axis::Time, "all".into())],
            false
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn collapsed_axes_cannot_be_expanded() -> Result<()> {
    let m = metadata();
    let view = View {
        axes: [Axis::Lon, Axis::Time],
        picks: [None, Some(Pick::Mean(0, 2)), None, None],
        ..Default::default()
    };
    assert!(ranges(&view, &m, 1, &[(Axis::Lat, "all".into())], false).is_err());
    assert!(ranges(&view, &m, 1, &[(Axis::Time, "#1:#2".into())], false).is_ok());
    assert!(ranges(&view, &m, 1, &[(Axis::Z, "850".into())], false).is_ok());
    Ok(())
}

#[test]
fn hints_follow_exported_points_fixed_slices_and_zoom() -> Result<()> {
    let mut m = metadata();
    let mut v = View {
        region: [-95., 95., -4., 27.],
        t: 1,
        z: 1,
        ..Default::default()
    };
    assert_eq!(range_hint(&v, &m, Axis::Lon)?, "90°W – 90°E");
    assert_eq!(range_hint(&v, &m, Axis::Lat)?, "0°");
    assert_eq!(range_hint(&v, &m, Axis::Z)?, "850 hPa");
    assert_eq!(range_hint(&v, &m, Axis::Time)?, "1970-01-02 00:00 UTC");
    m.cell_methods = "time: mean".into();
    v.axes = [Axis::Time, Axis::Z];
    v.op = crate::view::Operation::Climate;
    v.zoom[Axis::Time as usize] = Some([3600., 172800.]);
    v.zoom[Axis::Z as usize] = Some([690., 950.]);
    assert_eq!(range_hint(&v, &m, Axis::Time)?, "1970-01-02 – 1970-01-03");
    assert_eq!(range_hint(&v, &m, Axis::Z)?, "850 hPa – 700 hPa");
    Ok(())
}

#[test]
fn form_and_command_leave_the_view_unchanged() -> Result<()> {
    let mut engine = crate::engine::Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let mut c = Control::new(
        std::sync::Arc::new(engine.info.clone()),
        crate::config::Config {
            language: "en".into(),
            ..Default::default()
        },
        crate::editor::History::default(),
    );
    c.view = View::default();
    c.chosen = true;
    let before = c.view.clone();
    assert!(c.menu_command("save nc").is_some());
    assert!(c.menu_command("save grib2").is_some());
    assert!(c.menu_command("save ctl").is_some());
    let page = c.save_menu(Menu::SaveAs(Format::NetCdf)).prompt();
    assert!(page.note.contains("current view"));
    assert_eq!(page.menu.len(), 6);
    assert!(page.menu.last().unwrap().contains("Split"));
    assert!(!page.note.contains("YYYYMM"));
    let effect = c.submit_line("save result.nc time #1:#3 split month lev #1:#2")?;
    let Effect::Write(spec) = effect else {
        panic!("expected a data export")
    };
    assert_eq!(spec.format, Format::NetCdf);
    assert_eq!(spec.ranges.time, Some([0, 2]));
    assert_eq!(spec.ranges.level, Some([0, 1]));
    assert!(matches!(spec.ranges.split, Some(Split::Month)));
    let mut page = c.save_menu(Menu::SaveAs(Format::NetCdf));
    assert_eq!(
        page.prompt().rows[5].choices,
        ["None", "Yearly", "Monthly", "Daily"]
    );
    page.key(Key::BackTab);
    page.key(Key::Left);
    assert!(c.menu_prompt(&page).note.contains("t_YYYYMMDD.nc"));
    let fields = page.values();
    assert_eq!(fields[1..], ["", "", "", "", "day"]);
    let Effect::Write(spec) = c.save_data_form(Format::NetCdf, &fields)? else {
        panic!("expected a data export")
    };
    assert!(matches!(spec.ranges.split, Some(Split::Day)));
    assert_eq!(c.view, before);
    c.view.axes = [Axis::Lon, Axis::Lat];
    c.view.picks[Axis::Time as usize] = Some(Pick::Mean(0, 2));
    assert!(c.submit_line("save result.nc split day").is_err());
    assert!(c.save_menu(Menu::SaveAs(Format::NetCdf)).values().len() < fields.len());
    engine.clear_stats();
    Ok(())
}
