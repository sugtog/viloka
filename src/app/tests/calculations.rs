//! コマンド・メニューから実際に式を実行し、表示・保存・再現を往復する。
use super::*;
use crate::{catalog::Inventory, preset, view::Axis};

#[test]
fn formula_screen_and_series_keep_the_bound_field() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    let t = s.app.c.shown.as_ref().unwrap().layer(0).values.clone();
    s.command("calc")?;
    s.snapshot("formula-start")?;
    s.keys([Paste("h = c_p * t".into())])?;
    let p = s.app.c.prompt(1);
    assert!(
        p.formula && !p.error && p.note.contains("J kg⁻¹"),
        "{}",
        p.note
    );
    s.snapshot("formula-preview")?;
    s.keys([BackTab])?;
    s.snapshot("formula-constants")?;
    s.keys([Enter])?;
    s.wait()?;
    let c = &s.app.c;
    let shown = c.shown.as_ref().unwrap();
    assert_eq!(c.m().name, "h");
    assert_eq!(c.original.fields[0].name, "t");
    for (value, raw) in shown.layer(0).values.iter().zip(t.iter()) {
        assert_eq!(*value, (f64::from(*raw) * 1004.) as f32);
    }
    let temp = tempfile::tempdir()?;
    preset::save(temp.path(), "heat", &c.original, &c.info, shown)?;
    let (restored, meta) = preset::load(temp.path(), "heat", &c.original)?;
    let frame = s.engine.frame(&restored, &mut |_, _| Ok(()))?;
    preset::verify(temp.path(), "heat", &meta, &frame)?;
    assert_eq!(frame.layer(0).values, shown.layer(0).values);
    s.command("axes lon time 2.8125N 925")?;
    let section = s.app.c.shown.as_ref().unwrap().clone();
    let reads = s.engine.stores[0].reads();
    s.command("lon 60 150")?;
    assert_eq!(s.engine.stores[0].reads(), reads);
    assert_eq!(
        s.app.c.shown.as_ref().unwrap().layer(0).values,
        section.layer(0).values
    );
    s.command("calc off")?;
    assert_eq!(s.app.c.m().name, "t");
    assert_eq!(s.app.c.view.axes, [Axis::Lon, Axis::Time]);
    Ok(())
}

#[test]
fn initial_window_indices_and_clear_use_the_correct_coordinates() -> Result<()> {
    let mut engine = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let times = &engine.info.fields[0].times;
    engine.info.initial_periods = vec![Some([times[3], times[5]])];
    let mut c = Control::new(
        Arc::new(engine.info.clone()),
        Config::default(),
        History::default(),
    );
    assert_eq!(c.m().nt(), 3);
    c.submit_line("lev 925")?;
    c.submit_line("time #2")?;
    let t = engine
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(0)
        .values
        .clone();
    c.submit_line("calc integral(t,time,#1,#3)")?;
    assert!(c.m().times.is_empty());
    let integrated = engine
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(0)
        .values
        .clone();
    c.submit_line("calc off")?;
    assert_eq!((c.m().nt(), c.view.t, c.view.z), (3, 1, 1));
    assert_eq!(
        engine.frame(&c.view, &mut |_, _| Ok(()))?.layer(0).values,
        t
    );
    c.submit_line("integral time #1..#3")?;
    let direct = engine
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(0)
        .values
        .clone();
    assert_eq!(integrated, direct);
    c.submit_line("analysis off")?;
    c.submit_line("period all")?;
    assert_eq!(c.m().nt(), 8);
    Ok(())
}

#[test]
fn formula_loading_and_wind_selection_share_registered_names() -> Result<()> {
    let mut info = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?.info;
    let t = info.fields[0].clone();
    info.inventory = Inventory::Dataset {
        name: "jra".into(),
        vars: [("t", "t"), ("u", "ugrd"), ("v", "vgrd"), ("omega", "vvel")]
            .map(|(key, name)| (key.into(), name.into()))
            .into(),
    };
    let mut c = Control::new(
        Arc::new(info.clone()),
        Config::default(),
        History::default(),
    );
    let Effect::Calculate(names, task) = c.submit_line("calc speed = sqrt(u^2 + v^2)")? else {
        panic!("expected pending winds")
    };
    assert_eq!(names, ["u", "v"]);
    let p = c.advection_menu(None).prompt();
    assert!(
        p.menu
            .iter()
            .any(|x| x.contains("ugrd") && x.contains("vgrd") && x.contains("vvel"))
    );
    for (name, units) in [("ugrd", "m/s"), ("vgrd", "m/s"), ("vvel", "Pa/s")] {
        info.fields.push(crate::model::Meta {
            name: name.into(),
            units: units.into(),
            standard_name: String::new(),
            long_name: String::new(),
            ..t.clone()
        });
        info.sources.push(format!("{name}.nc"));
    }
    c.original = Arc::new(info);
    c.attach_available();
    c.resume_calculation(*task)?;
    assert_eq!(c.m().name, "speed");
    assert_eq!(c.m().units, "m s⁻¹");
    c.submit_line("calc off")?;
    c.submit_line("advection 3d u v omega")?;
    assert_eq!(c.m().name, "3D advection of t");
    assert_eq!(c.m().units, "K s⁻¹");
    c.submit_line("advection horizontal")?;
    assert_eq!(c.m().name, "Horizontal advection of t");
    let old = c.view.clone();
    Arc::make_mut(&mut c.original).fields[3].units = "m/s".into();
    assert!(c.submit_line("advection vertical omega").is_err());
    assert_eq!(c.view, old);
    Ok(())
}

#[test]
fn math_syntax_does_not_split_commands_or_modify_the_plot_on_error() -> Result<()> {
    let info = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?.info;
    let mut c = Control::new(Arc::new(info), Config::default(), History::default());
    let prev = c.view.clone();
    for bad in [
        "calc unknown * t",
        "calc 1.2.3*t",
        "calc t + g",
        "calc integral(integral(t,time,#1,#4),time,#1,#4)",
    ] {
        assert!(c.submit_line(bad).is_err(), "{bad}");
        assert_eq!(c.view, prev);
    }
    let Effect::Chain(_, _, tail) = c.submit_line(r"calc \left|t\right| | time latest")? else {
        panic!("expected two commands")
    };
    assert_eq!(tail, ["time latest"]);
    assert_eq!(c.m().name, "abs(t)");
    assert_eq!(
        crate::editor::command_parts("calc `a;b|c` * t; lev 925").count(),
        2
    );
    Ok(())
}

#[test]
fn remote_expression_round_trips_through_the_display_protocol() -> Result<()> {
    use crate::ssh::Link;
    use std::os::unix::net::UnixStream;
    let link = |socket: UnixStream| -> Result<Link> {
        Ok(Link {
            reader: Box::new(socket.try_clone()?),
            writer: Box::new(socket),
        })
    };
    let (a, b) = UnixStream::pair()?;
    let client: channel::Client = channel::remote(link(a)?, Reply::End);
    let server = channel::remote(link(b)?, Request::Disconnected);
    let worker = std::thread::spawn(move || crate::service::serve(server, None, true, false));
    let reply = || client.rx.recv_timeout(Duration::from_secs(10));
    client
        .tx
        .send(Request::Start(vec!["tests/data/temp_6h.nc".into()]))?;
    let Reply::Ready(info, _) = reply()? else {
        anyhow::bail!("missing remote metadata")
    };
    assert!(info.remote);
    let mut c = Control::new(info, Config::default(), History::default());
    c.submit_line("calc heat = c_pT")?;
    client.tx.send(Request::Fetch(1, c.view.clone()))?;
    let Reply::Frame(1, frame, false) = reply()? else {
        anyhow::bail!("missing remote calculation")
    };
    assert_eq!(frame.view, c.view);
    let value = frame.layer(0).values[0];
    assert!(value > 200_000.);
    client.tx.send(Request::WindSources(2, 0))?;
    assert!(matches!(reply()?, Reply::WindSources(2, Ok(_))));
    c.submit_line("calc off")?;
    client.tx.send(Request::Fetch(3, c.view))?;
    let Reply::Frame(3, raw, false) = reply()? else {
        anyhow::bail!("missing original field")
    };
    assert_eq!(value, (f64::from(raw.layer(0).values[0]) * 1004.) as f32);
    client.tx.send(Request::Exit)?;
    worker.join().unwrap()?;
    Ok(())
}

#[test]
fn adding_a_file_returns_to_the_same_expression_and_cursor() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    let c = &mut s.app.c;
    c.open(Menu::Formula);
    c.key(Paste("sqrt(t*)".into()), 1)?;
    c.key(Left, 1)?;
    let panel = c.panels.last_mut().unwrap();
    let add = panel
        .prompt()
        .menu
        .iter()
        .position(|r| r.contains("ファイル"))
        .unwrap();
    let op = panel.click(add).unwrap();
    c.perform(op)?;
    assert_eq!(c.panels.last().unwrap().id, Menu::AddFile);
    let mut info = (*c.original).clone();
    let mut field = info.fields[0].clone();
    field.name = "b".into();
    info.fields.push(field);
    info.sources.push("b.nc".into());
    s.app.extended(
        Arc::new(info),
        crate::app::sources::Want {
            role: crate::app::sources::Role::Path,
            names: vec!["b.nc".into()],
        },
    )?;
    let p = s.app.c.panels.last_mut().unwrap();
    assert_eq!(p.id, Menu::Formula);
    p.key(Tab);
    assert_eq!(p.values(), ["sqrt(t*b)"]);
    Ok(())
}

#[test]
fn switching_formulas_reuses_inputs_but_not_computed_values() -> Result<()> {
    let mut engine = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let mut c = Control::new(
        Arc::new(engine.info.clone()),
        Config::default(),
        History::default(),
    );
    let mut frame = |c: &Control| -> Result<_> {
        let f = engine.frame(&c.view, &mut |_, _| Ok(()))?;
        Ok((f.layer(0).values.clone(), engine.stores[0].reads()))
    };
    let (raw, initial_reads) = frame(&c)?;
    assert!(initial_reads > 0);
    for k in [2, 3, 7] {
        c.submit_line(&format!("calc scaled = {k}*t"))?;
        let (result, _) = frame(&c)?;
        assert_eq!(result[5], raw[5] * k as f32);
    }
    c.submit_line("calc off")?;
    let (after, reads) = frame(&c)?;
    assert_eq!(after, raw);
    assert_eq!(reads, 0);
    Ok(())
}

#[test]
fn first_calculation_can_select_registered_inputs_and_open_period() -> Result<()> {
    let mut loaded = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?.info;
    let times = &loaded.fields[0].times;
    loaded.initial_periods = vec![Some([times[2], times[4]])];
    loaded.inventory = Inventory::Dataset {
        name: "era5".into(),
        vars: vec![("t".into(), "t".into())],
    };
    let mut empty = loaded.clone();
    empty.fields.clear();
    empty.sources.clear();
    empty.initial_periods.clear();
    let mut c = Control::new(Arc::new(empty), Config::default(), History::default());
    c.key(Paste("calc".into()), 1)?;
    c.key(Enter, 1)?;
    assert!(c.prompt(1).formula);
    c.key(Paste("energy = c_pT".into()), 1)?;
    let Effect::Calculate(add, apply) = c.key(Enter, 1)? else {
        panic!("expected to add t")
    };
    assert_eq!(add, ["t"]);
    c.original = Arc::new(loaded);
    c.attach_available();
    c.resume_calculation(*apply)?;
    assert!(c.chosen && c.panels.is_empty());
    assert_eq!(
        (c.m().name.as_str(), c.m().units.as_str(), c.m().nt()),
        ("energy", "J kg⁻¹", 3)
    );
    c.submit_line("period all")?;
    assert_eq!(c.m().nt(), 8);
    Ok(())
}

#[test]
fn advection_panel_offers_unloaded_components_and_only_opens_the_selection() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    let c = &mut s.app.c;
    Arc::make_mut(&mut c.original).inventory = Inventory::Dataset {
        name: "ERA5".into(),
        vars: ["t", "u", "v", "w", "u10", "v10"]
            .map(|x| (x.into(), x.into()))
            .into(),
    };
    c.info = c.original.clone();
    c.active = 1;
    c.open(Menu::Group(super::super::menu::Group::Analysis));
    let choice = c
        .prompt(1)
        .rows
        .iter()
        .position(|r| r.key == "advection")
        .unwrap();
    s.event(Event::Tick)?;
    s.click_row(choice)?;
    s.event(Event::Tick)?;
    let prompt = s.app.c.prompt(1);
    assert!(prompt.status.contains("ERA5"));
    assert_eq!(prompt.menu.len(), 5);
    assert!(prompt.menu.iter().any(|label| label.contains("ω (w)")));
    for (direction, wind) in [("zonal", "u"), ("meridional", "v")] {
        let cmd = format!("advection {direction} {wind}");
        assert!(prompt.rows.iter().any(|r| r.key == cmd));
        let Effect::Calculate(add, _) = s.app.c.submit_line(&cmd)? else {
            panic!("expected to load the requested component")
        };
        assert_eq!(add, [wind]);
    }
    s.snapshot("advection-load")?;
    let j = prompt
        .rows
        .iter()
        .position(|r| r.key == "advection horizontal u v")
        .unwrap();
    s.click_row(j)?;
    let requested = s.server.rx.try_iter().find_map(|req| {
        if let Request::Extend(_, names) = req {
            Some(names)
        } else {
            None
        }
    });
    assert_eq!(requested.unwrap(), ["u", "v"]);
    Ok(())
}

#[test]
fn directional_advection_needs_only_its_own_wind_and_survives_a_saved_view() -> Result<()> {
    let raw = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?.info;
    let dir = tempfile::tempdir()?;
    for (direction, wind, other, title) in [
        ("zonal", "u", "v", "Zonal advection of q"),
        ("meridional", "v", "u", "Meridional advection of q"),
    ] {
        let mut info = raw.clone();
        info.fields.retain(|m| m.name != other);
        let info = Arc::new(info);
        let mut c = Control::new(info.clone(), japanese(), History::default());
        c.submit_line("vars q")?;
        let prompt = c.advection_menu(None).prompt();
        let cmd = format!("advection {direction} {wind}");
        assert!(prompt.rows.iter().any(|r| r.key == cmd));
        assert!(
            !prompt
                .rows
                .iter()
                .any(|r| r.key.starts_with("advection horizontal"))
        );
        assert!(
            c.submit_line(&format!("advection {direction} {wind} {wind}"))
                .is_err()
        );
        c.submit_line(&cmd)?;
        assert_eq!(c.m().name, title);
        let f = c.view.analysis.formula().unwrap();
        assert_eq!(f.ids.len(), 2);
        assert_eq!(
            f.export_operation(&info.fields, usize::MAX),
            format!("{cmd} of q")
        );
        let frame = Frame {
            view: c.view.clone(),
            layers: vec![crate::view::Layer {
                var: c.view.var,
                min: -1.,
                max: 1.,
                ..Default::default()
            }],
            ..Default::default()
        };
        preset::save(dir.path(), direction, &info, &c.info, &frame)?;
        let (restored, projected) = preset::load(dir.path(), direction, &info)?;
        assert_eq!(restored.analysis, c.view.analysis);
        assert_eq!(projected.fields[restored.var].name, title);
    }
    Ok(())
}

#[test]
fn advection_direction_survives_a_pending_wind_selection() -> Result<()> {
    let mut info = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?.info;
    let i = info.fields.iter().position(|m| m.name == "v").unwrap();
    let wind = info.fields.remove(i);
    let source = info.sources.remove(i);
    info.inventory = Inventory::Dataset {
        name: "daily".into(),
        vars: ["q", "u", "v"].map(|s| (s.into(), s.into())).into(),
    };
    let mut c = Control::new(Arc::new(info.clone()), japanese(), History::default());
    c.submit_line("vars q")?;
    assert!(c.submit_line("advection meridional u").is_err());
    c.submit_line("advection zonal u")?;
    assert_eq!(c.m().name, "Zonal advection of q");
    c.submit_line("advection meridional")?;
    let p = c.prompt(c.active);
    assert_eq!(p.menu.len(), 1);
    assert_eq!(p.rows[0].key, "advection meridional v");
    let Effect::Calculate(names, after) = c.key(Enter, 1)? else {
        panic!("expected pending meridional wind")
    };
    assert_eq!(names, ["v"]);
    info.fields.push(wind);
    info.sources.push(source);
    c.original = Arc::new(info);
    c.attach_available();
    c.resume_calculation(*after)?;
    assert_eq!(c.m().name, "Meridional advection of q");
    Ok(())
}

#[test]
fn surface_advection_annotates_the_two_heights_without_extra_confirmation() -> Result<()> {
    let mut info = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?.info;
    let t = &mut info.fields[0];
    t.levels.clear();
    t.z_unit.clear();
    t.bounds_z.clear();
    t.name = "t2m".into();
    info.inventory = Inventory::Dataset {
        name: "surface".into(),
        vars: ["u10", "v10"].map(|n| (n.into(), n.into())).into(),
    };
    let mut c = Control::new(
        Arc::new(info.clone()),
        Config::default(),
        History::default(),
    );
    let pending = c.menu_prompt(&c.advection_menu(None));
    assert!(
        pending
            .rows
            .iter()
            .any(|r| r.key == "advection horizontal u10 v10")
    );
    assert!(pending.note.contains("2 m") && pending.note.contains("10 m"));
    for name in ["u10", "v10"] {
        let m = crate::model::Meta {
            name: name.into(),
            units: "m/s".into(),
            standard_name: String::new(),
            long_name: String::new(),
            ..info.fields[0].clone()
        };
        info.fields.push(m);
    }
    for explicit in [false, true] {
        if explicit {
            for (m, h) in info.fields.iter_mut().zip([2., 10., 10.]) {
                m.levels = vec![h];
                m.z_unit = "m".into();
                m.z_down = false;
            }
        }
        c.original = Arc::new(info.clone());
        c.info = c.original.clone();
        assert!(matches!(
            c.submit_line("advection horizontal u10 v10")?,
            Effect::Draw
        ));
        assert!(c.panels.is_empty());
        assert!(c.notice.contains("2 m") && c.notice.contains("10 m"));
        assert!(c.m().name.contains("2 m field, 10 m wind"));
        assert_eq!(c.m().units, "K s⁻¹");
        c.submit_line("analysis off")?;
    }
    Ok(())
}
