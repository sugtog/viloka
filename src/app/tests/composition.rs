//! 画面と同じコマンド経路で、計算の順序と各レイヤーの独立性を確かめる。
use super::*;
fn temperature() -> Result<(Engine, Control)> {
    let e = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
    let c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    Ok((e, c))
}

#[test]
fn formula_into_analysis_and_back() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    let f = |e: &mut Engine, c: &Control| -> Result<_> {
        Ok(e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values
            .clone())
    };
    c.submit_line("calc heat = c_p*t")?;
    c.submit_line("gradient lon")?;
    let dx = f(&mut e, &c)?;
    c.submit_line("calc doubled = 2*ans")?;
    let twice = f(&mut e, &c)?;
    assert!(dx.iter().any(|x| x.is_finite() && *x != 0.));
    for (&x, &y) in dx.iter().zip(twice.iter()) {
        assert!((x.is_nan() && y.is_nan()) || y == x * 2.);
    }
    c.submit_line("analysis off")?;
    assert_eq!(c.m().name, "t");
    Ok(())
}
#[test]
fn derived_and_raw_layers_do_not_alias() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    let raw = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(0)
        .values
        .clone();
    c.submit_line("calc doubled = 2*t")?;
    c.submit_line("overlay t")?;
    let frame = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_ne!(c.view.overlay, Some(c.view.var));
    let contour = c.view.overlay.unwrap();
    assert_eq!(frame.layer(contour).values, raw);
    let main = frame.layer(c.view.var).values.clone();
    assert!(raw.iter().zip(main.iter()).all(|(x, y)| 2. * x == *y));
    c.submit_line("overlay calc triple = 3*t")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(f.layer(c.view.var).values, main);
    assert!(
        raw.iter()
            .zip(f.layer(c.view.overlay.unwrap()).values.iter())
            .all(|(x, y)| 3. * x == *y)
    );
    c.submit_line("overlay off")?;
    assert!(c.view.overlay.is_none());
    assert_eq!(
        e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values,
        main
    );
    Ok(())
}

#[test]
fn menus_build_a_new_contour_and_presets_keep_both_recipes() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    s.command("gradient lon")?;
    s.keys([Paste("overlay".into()), Enter])?;
    s.event(Event::Tick)?;
    s.snapshot("result-layers")?;
    let key = s
        .app
        .c
        .prompt(1)
        .rows
        .iter()
        .position(|r| r.key == "overlay calc")
        .context("数式で重ねる項目がありません")?;
    s.click_row(key)?;
    s.keys([Paste("slope = dy(t)".into())])?;
    s.event(Event::Tick)?;
    assert!(!s.app.c.prompt(1).error, "{}", s.app.c.prompt(1).note);
    s.snapshot("contour-expression")?;
    s.keys([Enter])?;
    s.event(Event::Tick)?;
    assert_eq!(s.app.c.panels.last().unwrap().id, Menu::Build);
    assert!(s.app.c.view.overlay.is_none());
    s.snapshot("composed-draft")?;
    s.keys([Enter])?;
    s.wait()?;
    s.snapshot("composed")?;
    let c = &s.app.c;
    let contour = c.view.overlay.unwrap();
    assert_eq!(c.info.fields[contour].name, "slope");
    let f = c.shown.as_ref().unwrap();
    let tmp = tempfile::tempdir()?;
    crate::preset::save(tmp.path(), "both", &c.original, &c.info, f)?;
    let (saved, axes) = crate::preset::load(tmp.path(), "both", &c.original)?;
    let g = s.engine.frame(&saved, &mut |_, _| Ok(()))?;
    crate::preset::verify(tmp.path(), "both", &axes, &g)?;
    for i in c.view.layers() {
        assert_eq!(f.layer(i).values, g.layer(i).values);
    }
    s.command("overlay off")?;
    s.command("overlay slope")?;
    assert_eq!(
        s.app.c.info.fields[s.app.c.view.overlay.unwrap()].name,
        "slope"
    );
    Ok(())
}

#[test]
fn arithmetic_keeps_existing_filter_and_layers_and_clear_restores_selected_field() -> Result<()> {
    let mut e = Engine::open(&[".qa/fixtures/uvt.nc".into()], false, None)?;
    let mut c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    c.submit_line("vars t")?;
    c.submit_line("overlay u")?;
    c.submit_line("wind u v")?;
    c.submit_line("filter space lon butterworth lowpass 120deg")?;
    let old = e.frame(&c.view, &mut |_, _| Ok(()))?;
    c.submit_line("calc twice = 2 * ans")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(f.layers.len(), 3);
    for (i, (before, now)) in old.layers.iter().zip(&f.layers).enumerate() {
        for (&a, &b) in before.values.iter().zip(now.values.iter()) {
            assert!(
                (a.is_nan() && b.is_nan()) || b == a * if i == 0 { 2. } else { 1. },
                "{i} {a} {b}"
            );
        }
    }
    c.submit_line("layers")?;
    assert!(c.prompt(0).menu.iter().any(|x| x.contains("twice")));
    c.perform(Operation::Back)?;
    c.submit_line("calc off")?;
    c.submit_line("calc speed = sqrt(u^2+v^2)")?;
    c.submit_line("gradient lat")?;
    c.submit_line("analysis off")?;
    assert_eq!(c.m().name, "t");
    Ok(())
}

#[test]
fn reduced_fields_are_aligned_after_their_own_operations() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    c.submit_line("period #2..#7")?;
    c.submit_line("time #3")?;
    c.submit_line("lev 925")?;
    c.submit_line("calc col = integral(t,lev,1000,850)")?;
    let flat = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    assert!(c.m().levels.is_empty());
    c.submit_line("overlay t")?;
    let frame = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(flat, frame.layer(c.view.var).values);
    assert_eq!(c.m().levels[c.view.z], 925.);
    c.submit_line("lev 850")?;
    let next = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(flat, next.layer(c.view.var).values);
    assert_ne!(
        frame.layer(c.view.overlay.unwrap()).values,
        next.layer(c.view.overlay.unwrap()).values
    );
    c.submit_line("overlay off")?;
    let before = c.view.clone();
    assert!(c.submit_line("gradient lev").is_err());
    assert_eq!(c.view, before);
    c.submit_line("calc off")?;
    assert_eq!(c.m().nt(), 6);
    c.submit_line("mean time #1..#3")?;
    c.submit_line("calc mt = ans")?;
    let average = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    assert!(c.m().times.is_empty());
    c.submit_line("overlay t")?;
    for at in ["#1", "#4"] {
        c.submit_line(&format!("time {at}"))?;
        assert_eq!(
            average,
            e.frame(&c.view, &mut |_, _| Ok(()))?
                .layer(c.view.var)
                .values
        );
    }
    Ok(())
}

#[test]
fn shared_subexpressions_keep_planes_across_contour_and_recalculate_after_refresh() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    c.submit_line("calc twice = 2*t")?;
    let raw = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    c.submit_line("overlay t")?;
    let i = c.view.var;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(raw, f.layer(i).values);
    assert_eq!(e.stores[i].reads(), 0);
    c.submit_line("overlay calc twiceAgain = 2*twice")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert!(
        f.layer(c.view.overlay.unwrap())
            .values
            .iter()
            .zip(&*raw)
            .all(|(&x, &y)| x == 2. * y)
    );
    e.clear_stats();
    assert_eq!(
        raw,
        e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values
    );
    Ok(())
}

#[test]
fn humidity_integral_keeps_water_depth_when_adding_contours() -> Result<()> {
    let mut e = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?;
    let mut c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    c.submit_line("vars q")?;
    c.submit_line("integral lev 1000..850")?;
    c.submit_line("unit mm")?;
    let expected = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    c.submit_line("overlay calc flow = integral(u*q,lev,1000,850)")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(expected, f.layer(c.view.var).values);
    assert_eq!(crate::units::unit(c.m(), &c.view, c.view.var), "mm");
    assert_eq!(c.info.fields[c.view.overlay.unwrap()].units, "kg m⁻¹ s⁻¹");
    c.submit_line("calc pw = integral(q,lev,1000,850)")?;
    c.submit_line("unit mm")?;
    assert_eq!(crate::units::unit(c.m(), &c.view, c.view.var), "mm");
    c.submit_line("anomaly")?;
    assert_eq!(
        crate::color::default_palette(c.m(), &c.view, None),
        "mpl.BrBG"
    );
    Ok(())
}
#[test]
fn projection_keeps_reduced_axes_out_of_later_derivatives() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    c.submit_line("mean lat 10S..10N")?;
    c.submit_line("calc doubled = 2*ans")?;
    e.frame(&c.view, &mut |_, _| Ok(()))?;
    let before = c.view.clone();
    for line in ["gradient lat", "calc dy(ans)", "integral lat 10S..10N"] {
        assert!(c.submit_line(line).is_err(), "{line}");
        assert_eq!(c.view, before);
    }
    c.submit_line("calc difference = 2*t - ans")?;
    c.submit_line("gradient lat")?;
    e.frame(&c.view, &mut |_, _| Ok(()))?;
    Ok(())
}

#[test]
fn extension_does_not_rebind_a_named_expression_to_a_new_input() -> Result<()> {
    let args = ["tests/data/temp_6h.nc".to_owned()];
    let (mut e, mut c) = temperature()?;
    c.submit_line("calc first = 2*t")?;
    c.submit_line("gradient lon")?;
    c.submit_line("overlay calc second = 3*t")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    let mut more = Engine::open(
        &crate::catalog::extend(&args, &["tests/data/rain_30m.nc".into()])?,
        false,
        None,
    )?;
    more.check_extension(&c.original)?;
    c.original = Arc::new(more.info.clone());
    c.attach_available();
    let g = more.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(c.info.fields[1].name, c.original.fields[1].name);
    for (x, y) in f.layers.iter().zip(&g.layers) {
        assert_eq!(x.values, y.values);
    }
    c.submit_line("overlay off")?;
    c.submit_line("overlay second")?;
    let h = more.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(
        g.layer(g.view.overlay.unwrap()).values,
        h.layer(h.view.overlay.unwrap()).values
    );
    c.submit_line("calc fourth = first + first")?;
    let _ = more.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(c.m().name, "fourth");
    Ok(())
}

#[test]
fn named_components_allow_flux_convergence_and_vector_overlay() -> Result<()> {
    let mut e = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?;
    let mut c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    for cmd in [
        "vars q",
        // 2 番目は南北風。緯度だけに依存する q のフラックスの発散は 0 にならない。
        "time #2",
        "calc fx = integral(q*u,lev,1000,850)",
        "calc fy = integral(q*v,lev,1000,850)",
        "convergence fx fy",
        "wind fx fy",
        "overlay calc water = integral(q,lev,1000,850)",
    ] {
        c.submit_line(cmd)?;
    }
    let [x, y] = c.view.wind.unwrap();
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(f.layers.len(), 4);
    assert_eq!(c.info.fields[x].name, "fx");
    assert_eq!(c.info.fields[y].name, "fy");
    assert_eq!(c.m().units, "kg m⁻² s⁻¹");
    assert_eq!(c.info.fields[x].units, "kg m⁻¹ s⁻¹");
    let a = f.layer(c.view.var).values.clone();
    assert!(a.iter().any(|x| x.is_finite() && *x != 0.));
    let old = c.view.clone();
    assert!(c.submit_line("wind water fx").is_err());
    assert_eq!(c.view, old);
    c.submit_line("divergence fx fy")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert!(
        a.iter()
            .zip(f.layer(c.view.var).values.iter())
            .all(|(&minus, &plus)| minus == -plus || minus.is_nan() && plus.is_nan())
    );
    c.submit_line("curl fx fy")?;
    assert_eq!(c.m().units, "kg m⁻² s⁻¹");
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert!(f.layer(c.view.var).values.iter().any(|x| x.is_finite()));
    Ok(())
}

#[test]
fn pressure_weighted_advection_matches_an_explicit_tendency_expression() -> Result<()> {
    let mut e = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?;
    let mut c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    let mut calculate = |steps: &[&str]| -> Result<_> {
        c.submit_line("vars q")?;
        // 最初の時刻は一様な東西風で、比湿の東西勾配がゼロ。
        c.submit_line("time latest")?;
        for &line in steps {
            c.submit_line(line)?;
        }
        assert_eq!(c.m().units, "kg m⁻² s⁻¹");
        Ok(e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values
            .clone())
    };
    let direct = calculate(&["advection horizontal u v", "integral lev 1000..850"])?;
    assert!(direct.iter().any(|x| x.is_finite() && *x != 0.));
    let zonal = calculate(&["advection zonal u", "integral lev 1000..850"])?;
    let north = calculate(&["advection meridional v", "integral lev 1000..850"])?;
    for (part, expr) in [(&zonal, "calc -(u*dx(q))"), (&north, "calc -(v*dy(q))")] {
        let expected = calculate(&[expr, "integral lev 1000..850"])?;
        for (&a, &b) in part.iter().zip(expected.iter()) {
            assert!(a == b || a.is_nan() && b.is_nan());
        }
    }
    for ((&x, &y), &h) in zonal.iter().zip(north.iter()).zip(direct.iter()) {
        if h.is_finite() {
            assert!((x + y - h).abs() <= 2e-6 * (x.abs() + y.abs()).max(1e-10));
        } else {
            assert!(x.is_nan() || y.is_nan());
        }
    }
    let as_formula = calculate(&[
        "advection horizontal u v",
        "calc integral(ans,lev,1000,850)",
    ])?;
    let explicit = calculate(&["calc -(u*dx(q)+v*dy(q))", "integral lev 1000..850"])?;
    for ((&a, &b), &x) in direct.iter().zip(as_formula.iter()).zip(explicit.iter()) {
        if a.is_nan() {
            assert!(b.is_nan() && x.is_nan())
        } else {
            assert_eq!(a, b);
            assert_eq!(a, x)
        }
    }
    Ok(())
}

#[test]
fn explicit_advection_of_a_result_uses_its_spatial_gradient() -> Result<()> {
    let mut e = Engine::open(&[".qa/fixtures/uvq.nc".into()], false, None)?;
    let info = Arc::new(e.info.clone());
    let mut calculate = |second: &str| -> Result<_> {
        let mut c = Control::new(info.clone(), Config::default(), History::default());
        c.submit_line("vars q")?;
        // 最初の時刻は一様な東西風で、比湿の東西勾配がゼロ。
        c.submit_line("time latest")?;
        c.submit_line("advection horizontal u v")?;
        c.submit_line(second)?;
        let frame = e.frame(&c.view, &mut |_, _| Ok(()))?;
        Ok((c.m().units.clone(), frame.layer(c.view.var).values.clone()))
    };
    let (unit, derived) = calculate("advection horizontal u v")?;
    let (expected_unit, expected) = calculate("calc -(u*dx(ans)+v*dy(ans))")?;
    assert_eq!(unit, expected_unit);
    assert!(expected.iter().any(|x| x.is_finite() && *x != 0.));
    for (&x, &y) in derived.iter().zip(expected.iter()) {
        assert!(x == y || x.is_nan() && y.is_nan());
    }
    Ok(())
}

#[test]
fn filters_resampling_and_anomalies_follow_the_requested_scalar_operation() -> Result<()> {
    for (path, after) in [
        (
            ".qa/fixtures/uvt.nc",
            "filter space lon butterworth lowpass 120deg",
        ),
        (".qa/fixtures/uvt.nc", "resample 1d mean"),
        (".qa/fixtures/daily.nc", "anomaly"),
    ] {
        let mut e = Engine::open(&[path.into()], false, None)?;
        let info = Arc::new(e.info.clone());
        let mut calculate = |explicit: bool| -> Result<_> {
            let mut c = Control::new(info.clone(), Config::default(), History::default());
            c.submit_line("vars t")?;
            c.submit_line("gradient mag")?;
            if explicit {
                c.submit_line("calc ans")?;
            }
            c.submit_line(after)?;
            let frame = e.frame(&c.view, &mut |_, _| Ok(()))?;
            Ok(frame.layer(c.view.var).values.clone())
        };
        let actual = calculate(false)?;
        let expected = calculate(true)?;
        assert_eq!(actual.len(), expected.len());
        assert!(expected.iter().any(|x| x.is_finite()), "{after}");
        for (&x, &y) in actual.iter().zip(expected.iter()) {
            assert!(x == y || x.is_nan() && y.is_nan(), "{after}: {x} / {y}");
        }
    }
    Ok(())
}

#[test]
fn analysis_menu_keeps_result_without_redrawing_or_changing_the_field() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    s.command("gradient lon")?;
    let old = s.app.c.view.clone();
    let original = s
        .app
        .c
        .shown
        .as_ref()
        .unwrap()
        .layer(old.var)
        .values
        .clone();
    let reads = s.engine.stores[0].reads();
    s.command("analysis")?;
    s.event(Event::Tick)?;
    s.snapshot("name-analysis")?;
    let row = s
        .app
        .c
        .prompt(1)
        .rows
        .iter()
        .position(|r| r.key == "name")
        .context("計算結果に名前を付ける項目がありません")?;
    s.click_row(row)?;
    assert!(s.app.c.panels.last().unwrap().allows_ime());
    s.keys([Paste("tx".into())])?;
    s.event(Event::Tick)?;
    s.snapshot("name-form")?;
    s.keys([Enter])?;
    assert!(s.app.c.panels.is_empty() && !s.app.busy);
    assert_eq!(s.app.c.view, old);
    assert_eq!(s.engine.stores[0].reads(), reads);
    assert!(s.app.c.named_result("tx"));
    let items = s.app.c.result_items();
    assert!(
        items
            .iter()
            .any(|(key, value)| key == "tx" && value.contains("K m⁻¹"))
    );
    s.command("analysis off")?;
    s.command("calc")?;
    s.keys([Down])?;
    s.event(Event::Tick)?;
    s.snapshot("name-results")?;
    s.keys([Tab])?;
    assert_eq!(s.app.c.prompt(1).line, "tx");
    s.keys([Esc])?;
    s.command("main tx")?;
    let c = &s.app.c;
    assert_eq!(c.m().name, "tx");
    assert_eq!(c.shown.as_ref().unwrap().layer(c.view.var).values, original);
    Ok(())
}

#[test]
fn named_advection_components_can_be_combined_and_overlaid() -> Result<()> {
    // 比湿は緯度・気圧に対して線形。南北風と鉛直 p 速度は一様。
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("fields.ctl");
    std::fs::write(
        &path,
        "dset ^fields.dat
undef -9999
options little_endian
xdef 4 linear 0 90
ydef 3 linear -30 30
zdef 3 levels 1000 750 500
tdef 1 linear 00z01jan2018 6hr
vars 4
q 3 99 q [kg kg-1]
u 3 99 u [m/s]
v 3 99 v [m/s]
w 3 99 w [Pa/s]
endvars
",
    )?;
    let mut bytes = vec![];
    for n in 0..4 {
        for p in [1000., 750., 500.] {
            for lat in [-30., 0., 30.] {
                let q = 0.004_f32 + 2e-6 * p + 2e-5 * lat;
                let v = [q, 0., 2., 0.05][n];
                for _ in 0..4 {
                    bytes.extend(v.to_le_bytes())
                }
            }
        }
    }
    std::fs::write(path.with_extension("dat"), bytes)?;
    let mut e = Engine::open(&[path.to_string_lossy().into_owned()], false, None)?;
    let mut c = Control::new(
        Arc::new(e.info.clone()),
        Config::default(),
        History::default(),
    );
    for line in [
        "vars q",
        "lev 750",
        "advection horizontal u v",
        "name hadv",
        "vars q",
        "advection vertical w",
        "name vadv",
        "main hadv",
        "overlay vadv",
    ] {
        c.submit_line(line)?;
    }
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    let (a, b) = (c.view.var, c.view.overlay.unwrap());
    assert_eq!(c.info.fields[a].name, "hadv");
    assert_eq!(c.info.fields[b].name, "vadv");
    let h = &f.layer(a).values;
    let v = &f.layer(b).values;
    let analytic_h = -2. * 2e-5 * 180. / (std::f64::consts::PI * crate::analysis::RADIUS);
    let analytic_v = -0.05 * 2e-6 / 100.;
    assert!((f64::from(h[4]) - analytic_h).abs() < 1e-14);
    assert!((f64::from(v[4]) - analytic_v).abs() < 1e-14);
    c.submit_line("overlay off")?;
    c.submit_line("calc total = hadv + vadv")?;
    assert_eq!(c.m().units, "kg kg⁻¹ s⁻¹");
    let sum = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(
        crate::render::scale(&sum, &c.info.fields, c.view.var)?.palette,
        "mpl.BrBG"
    );
    c.submit_line("vars q")?;
    c.submit_line("advection 3d u v w")?;
    let direct = e.frame(&c.view, &mut |_, _| Ok(()))?;
    assert_eq!(
        crate::render::scale(&direct, &c.info.fields, c.view.var)?.palette,
        "mpl.BrBG"
    );
    for (i, &x) in sum.layer(sum.view.var).values.iter().enumerate() {
        assert_eq!(x, h[i] + v[i]);
        assert!((x - direct.layer(c.view.var).values[i]).abs() < 1e-14);
    }
    c.submit_line("vars q")?;
    c.submit_line("advection horizontal u v")?;
    c.submit_line("integral lev 1000..500")?;
    let mut label = crate::render::names::Label::default();
    label.result(&c.view, &c.info.fields, c.view.var);
    assert_eq!(
        label.text,
        "Vertical integral of Horizontal advection of q (1000–500 hPa)"
    );
    assert_eq!(label.italic.len(), 1);
    assert_eq!(&label.text[label.italic[0].clone()], "q");
    Ok(())
}

#[test]
fn naming_rejects_ambiguous_keys_and_preserves_earlier_bindings() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    assert!(c.submit_line("name raw").is_err());
    c.submit_line("period #2..#6")?;
    c.submit_line("mean time #1..#3")?;
    let values = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    for key in [
        "ans", "t", "where", "calc", "off", "g", "dx", "3days", "a b", "a+b",
    ] {
        assert!(c.submit_line(&format!("name {key}")).is_err(), "{key}");
    }
    assert!(c.results.named.is_empty());
    c.submit_line("name 平均_3")?;
    c.submit_line("analysis off")?;
    c.submit_line("period all")?;
    c.submit_line("calc saved = 2*平均_3")?;
    c.submit_line("vars t")?;
    c.submit_line("gradient lon")?;
    c.submit_line("name 平均_3")?;
    c.submit_line("main saved")?;
    assert!(c.m().times.is_empty());
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    for (&x, &y) in f.layer(c.view.var).values.iter().zip(values.iter()) {
        assert_eq!(x, 2. * y);
    }
    Ok(())
}

#[test]
fn adding_an_input_cannot_hide_a_named_analysis() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    let args = crate::catalog::extend(
        &["tests/data/temp_6h.nc".into()],
        &["tests/data/rain_30m.nc".into()],
    )?;
    let mut more = Engine::open(&args, false, None)?;
    let key = more.info.fields[1].name.clone();
    c.submit_line("gradient lat")?;
    let values = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    c.submit_line(&format!("name {key}"))?;
    c.submit_line(&format!("name {key}_"))?;
    c.original = Arc::new(more.info.clone());
    c.attach_available();
    let new = format!("{key}__");
    assert!(c.notice.contains(&new));
    assert!(c.named_result(&format!("{key}_")));
    assert!(!c.named_result(&key));
    c.submit_line(&format!("main {new}"))?;
    assert_eq!(c.m().name, new);
    assert_eq!(
        more.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values,
        values
    );
    Ok(())
}

#[test]
fn ans_follows_calculations_not_the_display() -> Result<()> {
    let (mut e, mut c) = temperature()?;
    assert!(c.submit_line("calc ans + ans").is_err());
    c.submit_line("gradient lon")?;
    let first = e
        .frame(&c.view, &mut |_, _| Ok(()))?
        .layer(c.view.var)
        .values
        .clone();
    assert!(c.named_result("ans"));
    c.submit_line("vars t")?;
    c.submit_line("name tx")?;
    c.submit_line("gradient lat")?;
    c.submit_line("calc double_y = 2 * ans")?;
    c.submit_line("main tx")?;
    c.submit_line("overlay ans")?;
    let f = e.frame(&c.view, &mut |_, _| Ok(()))?;
    let second = f.layer(c.view.overlay.unwrap()).values.clone();
    assert_eq!(f.layer(c.view.var).values, first);
    assert_ne!(second, first);
    assert!(c.submit_line("calc ans + t").is_err());
    c.submit_line("vars t")?;
    c.submit_line("main ans")?;
    assert_eq!(
        e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values,
        second
    );
    c.submit_line("calc diff = ans - double_y")?;
    assert!(
        e.frame(&c.view, &mut |_, _| Ok(()))?
            .layer(c.view.var)
            .values
            .iter()
            .all(|&x| x == 0.)
    );
    Ok(())
}

#[test]
fn cancelled_calculation_does_not_replace_ans_or_explicit_names() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    s.command("calc twice = 2*t")?;
    let before = s
        .app
        .c
        .shown
        .as_ref()
        .unwrap()
        .layer(s.app.c.view.var)
        .values
        .clone();
    s.keys([Paste("calc twice = 3*t".into()), Enter])?;
    assert!(s.app.busy);
    s.keys([Ctrl('c')])?;
    assert!(!s.app.busy);
    s.command("vars t")?;
    s.command("main ans")?;
    let c = &s.app.c;
    assert_eq!(c.shown.as_ref().unwrap().layer(c.view.var).values, before);
    s.command("calc diff = ans - twice")?;
    let c = &s.app.c;
    assert!(
        c.shown
            .as_ref()
            .unwrap()
            .layer(c.view.var)
            .values
            .iter()
            .all(|&x| x == 0.)
    );
    Ok(())
}

#[test]
fn contour_calculation_becomes_ans_only_after_confirmation() -> Result<()> {
    let mut s = Session::new()?;
    s.wait()?;
    s.command("gradient lon")?;
    s.command("overlay calc")?;
    s.keys([Paste("3*t".into()), Enter])?;
    assert!(s.app.busy);
    assert!(s.app.c.result_items()[0].1.contains("gradient"));
    s.wait()?;
    let id = s.app.c.view.overlay.unwrap();
    let before = s.app.c.shown.as_ref().unwrap().layer(id).values.clone();
    s.command("vars t")?;
    s.command("name result")?;
    s.command("calc diff = ans - result")?;
    let c = &s.app.c;
    assert!(
        c.shown
            .as_ref()
            .unwrap()
            .layer(c.view.var)
            .values
            .iter()
            .all(|&x| x == 0.)
    );
    s.command("main result")?;
    let c = &s.app.c;
    assert_eq!(c.shown.as_ref().unwrap().layer(c.view.var).values, before);
    Ok(())
}
