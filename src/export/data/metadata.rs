//! 保存時の物理量・単位・処理履歴。データを開いた端末のパスやユーザー名は保存しない。
use super::{Field, Grid};
use crate::{
    analysis::Analysis,
    export::DataRange,
    model::Meta,
    units,
    view::{Axis, Operation, Pick, View},
};
use anyhow::{Context, Result, ensure};
use std::collections::HashSet;

// 画面の上付き文字を、CF で扱う単位の表記に戻す。
fn unit_name(s: &str) -> String {
    let digits = "⁰¹²³⁴⁵⁶⁷⁸⁹";
    s.replace("°C", "degC")
        .replace("°F", "degF")
        .replace('°', "degree")
        .replace(['⁻', '−'], "-")
        .replace('⁺', "+")
        .chars()
        .map(|c| {
            digits
                .chars()
                .position(|d| c == d)
                .map_or(c, |i| (b'0' + i as u8) as char)
        })
        .collect()
}

fn variable(name: &str, used: &mut HashSet<String>) -> String {
    let mut key = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if key.is_empty() && c.is_ascii_digit() {
                key.push_str("var_");
            }
            key.push(c);
        } else if !key.is_empty() && !key.ends_with('_') {
            key.push('_');
        }
        if key.len() >= 120 {
            break;
        }
    }
    if key.ends_with('_') {
        key.pop();
    }
    if key.is_empty() {
        key.push_str("field");
    }
    if used.insert(key.clone()) {
        return key;
    }
    for i in 2.. {
        let candidate = format!("{key}_{i}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!()
}

pub(crate) fn stem(v: &View, fields: &[Meta]) -> String {
    field(v, fields, v.var, &mut HashSet::new())
        .map(|f| f.name)
        .unwrap_or_else(|_| "result".into())
}

fn field(v: &View, fields: &[Meta], id: usize, used: &mut HashSet<String>) -> Result<Field> {
    let m = fields.get(id).context("変数が見つかりません")?;
    let computed = v.analysis.plan().is_some_and(|p| p.derived(id));
    let mut key = if computed {
        m.name.clone()
    } else {
        m.name.rsplit('/').next().unwrap_or(&m.name).to_owned()
    };
    let converted = units::converted_name(m, v, id);
    let mut name = converted
        .unwrap_or(if m.long_name.is_empty() {
            &m.name
        } else {
            &m.long_name
        })
        .to_owned();
    let mut derived = converted.is_some() || computed;
    if id == v.var {
        derived |= (v.analysis.plan().is_none() && v.analysis.derived())
            || v.transform.factor != 1.
            || v.transform.offset != 0.;
        match &v.analysis {
            Analysis::None | Analysis::Mean(_) | Analysis::Computed(_) => {}
            Analysis::Formula(f) => {
                key = m.name.clone();
                name = m.name.clone();
                if f.title == m.name && f.title != f.text {
                    name = f.text.clone();
                }
            }
            Analysis::Integral { axis, .. } => {
                key = format!("{key}_{}_integral", axis.name());
                name = format!("Integral of {name} along {}", axis.name());
            }
            Analysis::Gradient(a) => {
                key = format!("d{key}_d{}", a.name());
                name = format!("Derivative of {name} along {}", a.name());
            }
            Analysis::GradMag => {
                key = format!("{key}_gradmag");
                name = format!("Horizontal gradient magnitude of {name}");
            }
            Analysis::Divergence(j) | Analysis::Convergence(j) | Analysis::Curl(j) => {
                let other = fields.get(*j).context("変数が見つかりません")?;
                let (code, title) = match v.analysis {
                    Analysis::Curl(_) => ("curl", "Vertical component of curl"),
                    Analysis::Divergence(_) => ("divergence", "Horizontal divergence"),
                    _ => ("convergence", "Horizontal convergence"),
                };
                key = code.to_owned();
                name = format!("{title} of ({}, {})", m.name, other.name);
            }
        }
    }
    if v.op != Operation::Raw {
        let op = if v.op == Operation::Anomaly {
            "anomaly"
        } else {
            "climatology"
        };
        key.push_str(&format!("_{op}"));
        name.push_str(&format!(" {op} ({}-{})", v.baseline[0], v.baseline[1]));
        derived = true;
    }
    if v.filters.active() {
        name.push_str(&format!(" ({})", v.filters.label()));
        derived = true;
    }
    let mut methods = Vec::new();
    // 時間フィルター後の信号や時間微分を元データの日積算値などとして扱わない。
    if v.analysis.integrates(Axis::Time) {
        methods.push("time: sum".to_owned());
    } else if !m.times.is_empty()
        && v.op == Operation::Raw
        && v.filters.time.is_none()
        && !matches!(
            v.analysis,
            Analysis::Gradient(Axis::Time) | Analysis::Formula(_)
        )
        && !v
            .analysis
            .plan()
            .is_some_and(|p| p.formula_at(id).is_some())
        && (v.varies(Axis::Time) || !matches!(v.pick(Axis::Time), Pick::Mean(..)))
        && let Some(method) = m.time_method()
    {
        let method = match (
            units::canonical(&m.units),
            units::canonical(&units::unit(m, v, id)),
        ) {
            (Some("J/m²"), Some("W/m²")) => "mean",
            (Some("W/m²"), Some("J/m²")) => "sum",
            _ => method,
        };
        methods.push(format!("time: {method}"));
    }
    for (a, coord) in [
        (Axis::Lon, "longitude"),
        (Axis::Lat, "latitude"),
        (Axis::Z, "level"),
        (Axis::Time, "time"),
    ] {
        if !v.varies(a) && !v.analysis.integrates(a) && matches!(v.pick(a), Pick::Mean(..)) {
            methods.push(format!("{coord}: mean"));
            derived = true;
        }
    }
    // 計算側が保存した標準名は、平均などで物理量が保たれた場合に限られる。
    let unchanged_result = computed
        && converted.is_none()
        && v.op == Operation::Raw
        && !v.filters.active()
        && (id != v.var || (v.transform.factor == 1. && v.transform.offset == 0.))
        && !Axis::ALL
            .into_iter()
            .any(|a| !v.varies(a) && matches!(v.pick(a), Pick::Mean(..)));
    let standard_name = if derived && !unchanged_result {
        String::new()
    } else {
        m.standard_name.clone()
    };
    Ok(Field {
        name: variable(&key, used),
        long_name: name,
        standard_name,
        units: unit_name(&units::unit(m, v, id)),
        cell_methods: methods.join(" "),
        derived,
    })
}

impl Grid {
    pub(super) fn new(v: &View, fields: &[Meta], r: DataRange) -> Result<Self> {
        let m = fields.get(v.var).context("変数が見つかりません")?;
        let mut grid = Self::coordinates(v, m, r)?;
        // 描画では中心座標が一致すれば重ねられるが、保存先の座標境界は全変数で共有する。
        for id in v.layers().into_iter().filter(|&id| id != v.var) {
            let other = fields.get(id).context("変数が見つかりません")?;
            let axes = Self::coordinates(v, other, r)?;
            ensure!(
                axes.lon == grid.lon
                    && axes.lat == grid.lat
                    && axes.levels == grid.levels
                    && axes.times == grid.times
                    && axes.calendar == grid.calendar
                    && axes.bounds_lon == grid.bounds_lon
                    && axes.bounds_lat == grid.bounds_lat
                    && axes.bounds_time == grid.bounds_time
                    && axes.bounds_z == grid.bounds_z
                    && (grid.levels.is_empty()
                        || (axes.z_down == grid.z_down && axes.z_unit == grid.z_unit)),
                "{} と {} の座標または区間境界が異なります。別々に保存してください",
                m.name,
                other.name
            );
        }
        let mut used = [
            "longitude",
            "latitude",
            "time",
            "level",
            "longitude_bounds",
            "latitude_bounds",
            "time_bounds",
            "level_bounds",
            "nv",
        ]
        .map(String::from)
        .into_iter()
        .collect();
        grid.fields = v
            .layers()
            .iter()
            .map(|&id| field(v, fields, id, &mut used))
            .collect::<Result<_>>()?;
        grid.title = grid.fields[0].long_name.clone();
        let mut ops = vec![format!("Viloka {} grid export", env!("CARGO_PKG_VERSION"))];
        let mut source_ids = Vec::new();
        for id in v.layers() {
            let inputs = v
                .analysis
                .plan()
                .map_or_else(|| vec![id], |p| p.sources(id));
            for input in inputs {
                if !source_ids.contains(&input) {
                    source_ids.push(input);
                }
            }
        }
        for &id in &source_ids {
            let f = &fields[id];
            if !f.cell_methods.is_empty() {
                ops.push(format!("{} source cells ({})", f.name, f.cell_methods));
            }
        }
        if let Some(plan) = v.analysis.plan() {
            let mut recorded = HashSet::new();
            for id in v.layers() {
                for operation in plan.history(id, fields) {
                    if recorded.insert(operation.clone()) {
                        ops.push(operation);
                    }
                }
            }
        } else if let Some(f) = v.analysis.formula() {
            ops.push(f.export_operation(fields, v.var));
        }
        if let Some(s) = v.resample {
            ops.push(format!("resample {} {}", s.interval, s.method));
        }
        if v.op != Operation::Raw {
            ops.push(format!(
                "{:?} over {}-{}, smooth={}",
                v.op, v.baseline[0], v.baseline[1], v.smooth
            ));
        }
        if v.filters.active() {
            ops.push(format!("filter {}", v.filters.label()));
        }
        match v.analysis {
            Analysis::Gradient(axis) => ops.push(format!("gradient {}", axis.name())),
            Analysis::GradMag => ops.push("gradient mag".to_owned()),
            Analysis::Convergence(_) | Analysis::Divergence(_) | Analysis::Curl(_) => {
                ops.push(grid.title.clone())
            }
            _ => (),
        }
        for axis in Axis::ALL {
            if v.varies(axis) {
                continue;
            }
            if let Analysis::Integral {
                axis: a,
                bounds: [lo, hi],
            } = v.analysis
                && a == axis
            {
                let unit = match axis {
                    Axis::Time => "s since 1970-01-01",
                    Axis::Z => m.z_unit.as_str(),
                    Axis::Lon => "degrees_east",
                    Axis::Lat => "degrees_north",
                };
                ops.push(format!("integral {} {lo}..{hi} {unit}", axis.name()));
            } else if let Pick::Mean(a, b) = v.pick(axis) {
                let label = |i: usize| match axis {
                    Axis::Lon => format!("{} degrees_east", m.lon[i]),
                    Axis::Lat => format!("{} degrees_north", m.lat[i]),
                    Axis::Z => format!("{} {}", m.levels[i], m.z_unit),
                    Axis::Time => m.times[i].to_string(),
                };
                ops.push(format!("mean {} {}..{}", axis.name(), label(a), label(b)));
            }
        }
        if v.transform.factor != 1. || v.transform.offset != 0. {
            ops.push(format!(
                "math {} {}",
                v.transform.factor, v.transform.offset
            ));
        }
        grid.history = ops.join(", ");
        grid.source = format!(
            "Viloka, {}",
            source_ids
                .iter()
                .map(|&i| fields[i].name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
        if r.arco {
            grid.source="Copernicus Climate Change Service (C3S), ECMWF. ERA5 hourly data on pressure levels, https://doi.org/10.24381/cds.bd0915c6. ARCO-ERA5 on Google Cloud, https://github.com/google-research/arco-era5".into();
            grid.attribution=Some("Contains modified Copernicus Climate Change Service information. Subset and processed using Viloka. ERA5 data licensed under CC BY 4.0, https://creativecommons.org/licenses/by/4.0/".into());
        }
        Ok(grid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        calc::{Formula, Names, Plan},
        time::Stamp,
        view::{Description, Frame},
    };
    use std::sync::Arc;

    fn description(fields: Vec<Meta>) -> Description {
        let sources = fields.iter().map(|m| format!("{}.nc", m.name)).collect();
        Description {
            inventory: Default::default(),
            initial_periods: vec![None; fields.len()],
            revision: 0,
            fields,
            sources,
            warnings: vec![],
            registered: vec![],
            remote: false,
            cwd: Default::default(),
            host: String::new(),
        }
    }

    #[test]
    fn computed_overlay_preserves_primary_metadata_and_records_inputs() -> Result<()> {
        let m = Meta {
            name: "t".into(),
            standard_name: "air_temperature".into(),
            units: "K".into(),
            cell_methods: "time: mean".into(),
            lon: vec![0., 1., 2.],
            lat: vec![0., 1., 2.],
            times: vec![Stamp::default()].into(),
            ..Default::default()
        };
        let mut info = description(vec![m.clone()]);
        let mut plan = Plan::new(1);
        let gradient = plan.analyze(
            0,
            &View {
                analysis: Analysis::Gradient(Axis::Lon),
                ..Default::default()
            },
            &m,
        )?;
        plan.project(&mut info)?;
        let view = View {
            overlay: Some(gradient),
            analysis: Analysis::Computed(Arc::new(plan)),
            ..Default::default()
        };
        let grid = Grid::new(&view, &info.fields, DataRange::default())?;
        assert_eq!(grid.fields[0].standard_name, "air_temperature");
        assert!(!grid.fields[0].derived);
        assert!(grid.fields[1].standard_name.is_empty());
        assert!(grid.fields[1].derived);
        assert_eq!(grid.fields[1].units, "K m-1");
        assert!(grid.history.contains("gradient lon"));
        assert!(grid.history.contains("t source cells (time: mean)"));
        assert_eq!(grid.source, "Viloka, t");
        assert!(!crate::color::diverging(&info.fields[0], &view, 0));
        assert!(crate::color::diverging(
            &info.fields[gradient],
            &view,
            gradient
        ));
        let frame = Frame {
            view,
            ..Default::default()
        };
        let title = crate::render::labels::title(&frame, &info.fields);
        assert!(title.contains("Air temperature (t)"));
        assert!(title.contains("Zonal gradient"));
        Ok(())
    }

    #[test]
    fn formula_division_keeps_its_label_and_both_sources() -> Result<()> {
        let fields = ["t", "s"].map(|name| Meta {
            name: name.into(),
            units: "K".into(),
            standard_name: "air_temperature".into(),
            cell_methods: "time: mean".into(),
            lon: vec![0., 1., 2.],
            lat: vec![0., 1., 2.],
            times: vec![Stamp::default()].into(),
            ..Default::default()
        });
        let mut info = description(fields.into());
        let names = Names::new(&info, 0);
        let parsed = names.parse("t / s")?;
        let formula = Formula::bind("t / s", &parsed, &names, &info.fields, None)?;
        let mut plan = Plan::new(2);
        let result = plan.formula(formula)?;
        plan.project(&mut info)?;
        let view = View {
            var: result,
            analysis: Analysis::Computed(Arc::new(plan)),
            ..Default::default()
        };
        let grid = Grid::new(&view, &info.fields, DataRange::default())?;
        assert_eq!(grid.fields[0].long_name, "t / s");
        assert!(grid.fields[0].standard_name.is_empty());
        assert!(grid.fields[0].cell_methods.is_empty());
        assert_eq!(grid.source, "Viloka, t, s");
        assert!(grid.history.contains("calc t / s"));
        let frame = Frame {
            view,
            ..Default::default()
        };
        assert_eq!(crate::render::labels::title(&frame, &info.fields), "t / s");
        Ok(())
    }

    #[test]
    fn pressure_integral_exports_without_a_pressure_axis() -> Result<()> {
        let m = Meta {
            name: "q".into(),
            standard_name: "specific_humidity".into(),
            units: "kg/kg".into(),
            lon: vec![0., 1., 2.],
            lat: vec![0., 1., 2.],
            levels: vec![1000., 850., 500.],
            z_unit: "hPa".into(),
            z_down: true,
            ..Default::default()
        };
        let mut info = description(vec![m.clone()]);
        let mut plan = Plan::new(1);
        let result = plan.analyze(
            0,
            &View {
                analysis: Analysis::Integral {
                    axis: Axis::Z,
                    bounds: [950., 600.],
                },
                ..Default::default()
            },
            &m,
        )?;
        plan.project(&mut info)?;
        let view = View {
            var: result,
            analysis: Analysis::Computed(Arc::new(plan)),
            ..Default::default()
        };
        let grid = Grid::new(&view, &info.fields, DataRange::default())?;
        assert!(grid.levels.is_empty());
        assert_eq!(grid.fields[0].units, "kg m-2");
        assert!(grid.fields[0].standard_name.is_empty());
        assert!(grid.history.contains("integral lev 950..600 hPa"));
        let frame = Frame {
            view,
            ..Default::default()
        };
        let title = crate::render::labels::title(&frame, &info.fields);
        assert!(
            title.contains("Vertical integral") && title.contains("950") && title.contains("600")
        );
        Ok(())
    }
}
