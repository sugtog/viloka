//! 元格子上の解析を、通常の水平面を返す遅延 Reader に変換する。
use super::{Analysis, differentiate, integral, size, vertical_scale};
use crate::{
    calc, catalog, color,
    model::{Meta, Plane, Reader, Source},
    reduce, render, units,
    view::{Axis, Frame, Layer, Pick, View},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Stage {
    Mean(Axis, Pick),
    Integral(Axis, [f64; 2]),
    Gradient(Axis),
    GradMag,
    Convergence,
    Divergence,
    Curl,
}

pub(crate) fn same_components(east: &Meta, north: &Meta) -> bool {
    catalog::compatible(east, north)
        && east.variant == north.variant
        && east.bounds_time == north.bounds_time
        && east.durations == north.durations
        && east.bounds_z == north.bounds_z
        && east.time_method() == north.time_method()
        && east.units == north.units
        && calc::vector_gradient_unit(east).is_some()
}

impl Stage {
    fn analysis(&self) -> Analysis {
        match *self {
            Self::Mean(a, _) => Analysis::Mean(a),
            Self::Integral(axis, bounds) => Analysis::Integral { axis, bounds },
            Self::Gradient(a) => Analysis::Gradient(a),
            Self::GradMag => Analysis::GradMag,
            Self::Convergence => Analysis::Convergence(1),
            Self::Divergence => Analysis::Divergence(1),
            Self::Curl => Analysis::Curl(1),
        }
    }

    fn view(&self, t: usize, z: usize) -> View {
        let mut v = View {
            t,
            z,
            analysis: self.analysis(),
            ..Default::default()
        };
        v.transform.unit = Some("native".into());
        if let Self::Mean(a, pick) = *self {
            v.picks[a as usize] = Some(Pick::Mean(pick.first(), pick.last()));
        }
        if let Self::Mean(a, _) | Self::Integral(a, _) = *self {
            // 水平集約では残る水平軸だけを出力し、後で元格子へ複製する。
            match a {
                Axis::Lon => {
                    v.axes = [Axis::Lat; 2];
                    v.series = true;
                }
                Axis::Lat => {
                    v.axes = [Axis::Lon; 2];
                    v.series = true;
                }
                _ => {}
            }
        }
        v
    }

    pub(crate) fn project(&self, inputs: &[Meta]) -> Result<(Meta, usize)> {
        let pair = matches!(self, Self::Convergence | Self::Divergence | Self::Curl);
        ensure!(
            inputs.len() == if pair { 2 } else { 1 },
            "解析の入力数が不正です"
        );
        let m = &inputs[0];
        ensure!(m.nx() > 0 && m.ny() > 0, "水平格子がありません");
        if matches!(self, Self::Integral(..) | Self::Gradient(_) | Self::GradMag) {
            ensure!(
                color::classify(m) != color::Kind::Direction,
                "風向の積分・微分には風の成分を選んでください"
            );
        }
        for a in [Axis::Lon, Axis::Lat] {
            if inputs.iter().any(|m| m.reduced_xy[a as usize]) {
                let requires = match *self {
                    Self::Mean(x, _) | Self::Integral(x, _) | Self::Gradient(x) => x == a,
                    _ => true,
                };
                ensure!(!requires, "{} はすでに集計した軸です", a.name());
            }
        }
        let planes = match *self {
            Self::Mean(a, p) => {
                let n = size(m, a);
                let (first, last) = (p.first(), p.last());
                ensure!(
                    first < n && last < n && (first <= last || a == Axis::Lon && m.cyclic),
                    "{} の範囲を確認してください",
                    a.name()
                );
                reduce::validate_mean(&self.view(0, 0), m, a)?;
                if matches!(a, Axis::Time | Axis::Z) {
                    (last + 1).saturating_sub(first)
                } else {
                    1
                }
            }
            Self::Integral(a, bounds) => {
                let weights = integral::weights(m, a, bounds)?;
                if matches!(a, Axis::Time | Axis::Z) {
                    weights.len()
                } else {
                    1
                }
            }
            Self::Gradient(a) => {
                validate_derivative(m, a)?;
                if matches!(a, Axis::Time | Axis::Z) {
                    size(m, a).min(3)
                } else {
                    1
                }
            }
            Self::GradMag => {
                validate_derivative(m, Axis::Lon)?;
                validate_derivative(m, Axis::Lat)?;
                1
            }
            Self::Convergence | Self::Divergence | Self::Curl => {
                validate_derivative(m, Axis::Lon)?;
                validate_derivative(m, Axis::Lat)?;
                ensure!(catalog::compatible(m, &inputs[1]), "風の格子が一致しません");
                ensure!(
                    catalog::wind_pair(m, &inputs[1]) || same_components(m, &inputs[1]),
                    "風の成分の単位が一致しません"
                );
                1
            }
        };

        let mut result = m.clone();
        if let Self::Mean(a @ (Axis::Lon | Axis::Lat), _)
        | Self::Integral(a @ (Axis::Lon | Axis::Lat), _) = *self
        {
            result.reduced_xy[a as usize] = true;
        }
        let view = self.view(0, 0);
        let title = self.title(inputs);
        result.name = title.text;
        result.title_italic = title.italic;
        result.long_name = result.name.clone();
        if matches!(self, Self::Mean(..)) {
            // 平均後も比湿の気圧積分や風向の循環平均に元の識別が必要。
            if units::specific(m) {
                result.standard_name = "specific_humidity".into();
            } else {
                let standard_name = match color::classify(m) {
                    color::Kind::Direction => "wind_direction",
                    color::Kind::U => "eastward_wind",
                    color::Kind::V => "northward_wind",
                    _ => "",
                };
                if !standard_name.is_empty() {
                    result.standard_name = standard_name.into();
                }
            }
        } else {
            result.standard_name.clear();
            result.units = if pair {
                calc::vector_gradient_unit(m).unwrap_or_else(|| "s⁻¹".to_owned())
            } else {
                units::unit(m, &view, 0)
            };
            if matches!(self, Self::Gradient(Axis::Time)) {
                // 微分値は元の時間区間の平均・積算量ではない。
                result.bounds_time.clear();
                result.durations.clear();
                result.cell_methods.clear();
            }
            if matches!(self, Self::Integral(Axis::Z, _))
                && matches!(
                    m.z_unit.to_ascii_lowercase().as_str(),
                    "pa" | "hpa" | "mb" | "mbar"
                )
                && let Some(unit) = calc::pressure_integral_unit(m)
            {
                result.units = unit;
            }
        }
        result.moisture_difference = match self {
            Self::Mean(..) | Self::Integral(..) => color::moisture_difference(m),
            Self::Gradient(_) => color::moisture_difference(m).map(|_| true),
            _ => None,
        };
        result.water_column = match *self {
            Self::Mean(..) => m.water_column,
            Self::Integral(Axis::Z, _) => {
                units::specific(m) && matches!(units::canonical(&m.z_unit), Some("hPa" | "Pa"))
            }
            _ => false,
        };
        // 平均は温度差の意味を保つ。微分・積分で温度の次元が消えた場合は引き継がない。
        result.temperature_difference =
            matches!(units::canonical(&result.units), Some("K" | "°C")).then(|| color::anomaly(m));
        if matches!(self, Self::Mean(Axis::Z, _) | Self::Integral(Axis::Z, _)) {
            result.levels.clear();
            result.bounds_z.clear();
            result.z_unit.clear();
            result.z_down = false;
        }
        if matches!(
            self,
            Self::Mean(Axis::Time, _) | Self::Integral(Axis::Time, _)
        ) {
            result.times = Default::default();
            result.bounds_time.clear();
            result.durations.clear();
            result.cell_methods.clear();
            result.provisional_after = None;
        }
        Ok((result, planes))
    }

    /// 入力の記号の位置を引き継ぎ、演算名・範囲・単位は立体のまま加える。
    fn title(&self, inputs: &[Meta]) -> render::names::Label {
        let m = &inputs[0];
        let mut label = render::names::Label::default();
        let prefix = match *self {
            Self::Mean(..) => "Mean of ",
            Self::Integral(a, _) => match a {
                Axis::Lon => "Zonal integral of ",
                Axis::Lat => "Meridional integral of ",
                Axis::Z => "Vertical integral of ",
                Axis::Time => "Time integral of ",
            },
            Self::Gradient(a) => match a {
                Axis::Lon => "Zonal gradient of ",
                Axis::Lat => "Meridional gradient of ",
                Axis::Time => "Time derivative of ",
                Axis::Z if matches!(units::canonical(&m.z_unit), Some("Pa" | "hPa")) => {
                    "Pressure derivative of "
                }
                Axis::Z => "Vertical gradient of ",
            },
            Self::GradMag => "Horizontal gradient magnitude of ",
            Self::Convergence => "Horizontal convergence (",
            Self::Divergence => "Horizontal divergence (",
            Self::Curl => "Vertical vorticity (",
        };
        label.text.push_str(prefix);
        append_field(&mut label, m);
        let span = match *self {
            Self::Mean(a, p) => Some(interval(
                m,
                a,
                coordinate(m, a, p.first()),
                coordinate(m, a, p.last()),
            )),
            Self::Integral(a, [lo, hi]) => Some(interval(m, a, bound(m, a, lo), bound(m, a, hi))),
            Self::Convergence | Self::Divergence | Self::Curl => {
                label.text.push_str(", ");
                append_field(&mut label, &inputs[1]);
                label.text.push(')');
                None
            }
            _ => None,
        };
        if let Some(span) = span {
            label.text.push_str(&format!(" ({span})"));
        }
        label
    }

    pub(crate) fn source(
        &self,
        inputs: Vec<Source>,
        generation: Option<Arc<AtomicU64>>,
    ) -> Result<Source> {
        let mut fields = Vec::with_capacity(inputs.len());
        let mut paths = Vec::new();
        let mut readers = Vec::with_capacity(inputs.len());
        for input in inputs {
            fields.push(input.meta);
            paths.extend(input.paths);
            readers.push(input.reader);
        }
        let (meta, _) = self.project(&fields)?;
        let shape = [meta.nt(), meta.nz()];
        Ok(Source {
            meta,
            paths,
            reader: Box::new(Computed {
                stage: self.clone(),
                inputs: readers,
                meta: fields.remove(0),
                shape,
                generation,
            }),
        })
    }
}

fn validate_derivative(m: &Meta, axis: Axis) -> Result<()> {
    let coords = axis.coords(m);
    ensure!(coords.len() >= 2, "微分する軸には2点以上必要です");
    ensure!(
        axis != Axis::Lon || !m.cyclic || coords.len() >= 3,
        "周期経度の微分には3点以上必要です"
    );
    if axis == Axis::Z {
        vertical_scale(m)?;
    }
    let increasing = coords.windows(2).all(|p| p[0] < p[1]);
    let decreasing = axis == Axis::Z && coords.windows(2).all(|p| p[0] > p[1]);
    ensure!(
        coords.iter().all(|x| x.is_finite()) && (increasing || decreasing),
        "{} の座標が不正です",
        axis.name()
    );
    Ok(())
}

fn append_field(label: &mut render::names::Label, m: &Meta) {
    if m.name == m.long_name || (m.standard_name.is_empty() && m.long_name.is_empty()) {
        label.projected(m);
    } else {
        label.field(m, render::names::name);
    }
}

fn interval(m: &Meta, a: Axis, first: String, last: String) -> String {
    let first = if a == Axis::Z {
        first.strip_suffix(&m.z_unit).unwrap_or(&first).trim_end()
    } else {
        &first
    };
    format!("{first}–{last}")
}

fn coordinate(m: &Meta, a: Axis, i: usize) -> String {
    match a {
        Axis::Lon => render::labels::degree(m.lon[i], true),
        Axis::Lat => render::labels::degree(m.lat[i], false),
        Axis::Z => format!("{} {}", render::labels::number(m.levels[i]), m.z_unit)
            .trim()
            .into(),
        Axis::Time => m.times[i].to_string(),
    }
}

fn bound(m: &Meta, a: Axis, x: f64) -> String {
    match a {
        Axis::Lon => render::labels::degree(x, true),
        Axis::Lat => render::labels::degree(x, false),
        Axis::Z => format!("{} {}", render::labels::number(x), m.z_unit)
            .trim()
            .into(),
        Axis::Time if x.fract() == 0. => crate::time::Stamp::default()
            .add_seconds(x as i64, m.calendar)
            .map_or_else(|_| format!("{x} s"), |t| t.to_string()),
        Axis::Time => format!("{x} s"),
    }
}

struct Computed {
    stage: Stage,
    inputs: Vec<Box<dyn Reader>>,
    meta: Meta,
    shape: [usize; 2],
    generation: Option<Arc<AtomicU64>>,
}

impl Reader for Computed {
    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        ensure!(
            t < self.shape[0] && z < self.shape[1],
            "時刻または層が範囲外です"
        );
        let generation = self.generation.as_ref().map(|g| g.load(Ordering::Acquire));
        let check = || -> Result<()> {
            ensure!(
                self.generation.as_ref().map(|g| g.load(Ordering::Acquire)) == generation,
                "中止しました"
            );
            Ok(())
        };
        let v = self.stage.view(t, z);
        let m = &self.meta;
        let inputs = &mut self.inputs;
        let mut read = |t, z| -> Result<Vec<Layer>> {
            check()?;
            let n = m.nx() * m.ny();
            let mut layers = Vec::with_capacity(inputs.len());
            for (var, input) in inputs.iter_mut().enumerate() {
                let values = input.read(t, z)?;
                ensure!(values.len() == n, "水平面の格子が一致しません");
                layers.push(Layer {
                    var,
                    values,
                    ..Default::default()
                });
            }
            Ok(layers)
        };
        let mut field = match self.stage {
            Stage::Mean(a, _) | Stage::Integral(a, _) => {
                let mut fields =
                    reduce::slice(&v, std::slice::from_ref(m), &[], &mut |t, z| read(t, z))?;
                let mut field = fields.remove(0);
                if matches!(a, Axis::Lon | Axis::Lat) {
                    let values = match a {
                        Axis::Lon => field
                            .values
                            .iter()
                            .flat_map(|&x| std::iter::repeat_n(x, m.nx()))
                            .collect(),
                        Axis::Lat => field.values.repeat(m.ny()),
                        _ => unreachable!(),
                    };
                    field.values = Arc::new(values);
                }
                field
            }
            Stage::Divergence | Stage::Convergence | Stage::Curl
                if units::velocity_factor(m).is_err() =>
            {
                let components = read(t, z)?;
                Layer {
                    values: super::horizontal::horizontal(
                        self.stage.analysis(),
                        m,
                        &m.lat,
                        &components[0].values,
                        Some(&components[1].values),
                    )?,
                    ..Default::default()
                }
            }
            _ => differentiate(&v, m, &m.lat, t, z, &mut read)?.remove(0),
        };
        if matches!(self.stage, Stage::Integral(..)) {
            let mut frame = Frame {
                view: v,
                layers: vec![field],
                ..Default::default()
            };
            units::apply(std::slice::from_ref(m), &mut frame)?;
            field = frame.layers.remove(0);
        }
        check()?;
        Ok(field.values)
    }

    fn clear_cache(&mut self) {
        for input in &mut self.inputs {
            input.clear_cache();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temperature_difference_survives_mean_but_not_gradient() -> Result<()> {
        let input = Meta {
            name: "t_anomaly".into(),
            units: "degC".into(),
            lon: vec![0., 1.],
            lat: vec![-1., 1.],
            ..Default::default()
        };
        let (mean, _) =
            Stage::Mean(Axis::Lon, Pick::Mean(0, 1)).project(std::slice::from_ref(&input))?;
        assert_eq!(mean.units, "degC");
        assert_eq!(mean.temperature_difference, Some(true));
        assert!(
            Stage::Gradient(Axis::Lon)
                .project(std::slice::from_ref(&mean))
                .is_err()
        );
        let (gradient, _) = Stage::Gradient(Axis::Lat).project(&[mean])?;
        assert_eq!(gradient.temperature_difference, None);
        Ok(())
    }
    use crate::analysis::GRAVITY;
    use crate::time::Stamp;

    struct Memory {
        planes: Vec<Vec<Plane>>,
        generation: Option<Arc<AtomicU64>>,
    }

    impl Reader for Memory {
        fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
            if let Some(generation) = &self.generation {
                generation.fetch_add(1, Ordering::Release);
            }
            Ok(self.planes[t][z].clone())
        }
    }

    fn meta() -> Meta {
        Meta {
            name: "q".into(),
            units: "g/kg".into(),
            lon: vec![0., 90., 180., 270.],
            lat: vec![-60., 0., 60.],
            cyclic: true,
            levels: vec![1000., 800., 600.],
            z_unit: "hPa".into(),
            z_down: true,
            times: (0..3)
                .map(|i| {
                    Stamp::default()
                        .add_seconds(i * 3600, Default::default())
                        .unwrap()
                })
                .collect::<Vec<_>>()
                .into(),
            cell_methods: "time: mean".into(),
            durations: vec![1., 2., 3.],
            ..Default::default()
        }
    }

    fn source(m: Meta, value: impl Fn(usize, usize, usize) -> f32) -> Source {
        let planes = (0..m.nt())
            .map(|t| {
                (0..m.nz())
                    .map(|z| {
                        (0..m.nx() * m.ny())
                            .map(|i| value(t, z, i))
                            .collect::<Vec<_>>()
                            .into()
                    })
                    .collect()
            })
            .collect();
        Source {
            meta: m,
            paths: vec![],
            reader: Box::new(Memory {
                planes,
                generation: None,
            }),
        }
    }

    #[test]
    fn nested_titles_distinguish_a_variable_from_its_unit() -> Result<()> {
        let mut field = meta();
        field.name = "m".into();
        field.z_unit = "m".into();
        let (column, _) = Stage::Integral(Axis::Z, [1000., 600.]).project(&[field])?;
        let (slope, _) = Stage::Gradient(Axis::Lon).project(&[column])?;
        assert_eq!(
            slope.name,
            "Zonal gradient of Vertical integral of m (1000–600 m)"
        );
        let mut label = render::names::Label::default();
        label.text.push_str("ω  ·  ");
        label.projected(&slope);
        let i = label.text.find("m (").unwrap();
        assert_eq!(label.italic.len(), 1);
        assert_eq!(label.italic[0], i..i + 1);
        Ok(())
    }

    #[test]
    fn means_and_integrals_preserve_native_grid_and_remove_axes() -> Result<()> {
        let m = meta();
        let field = || source(m.clone(), |t, z, i| (100 * t + 10 * z + i) as f32);
        let mut zonal = Stage::Mean(Axis::Lon, Pick::Mean(3, 1)).source(vec![field()], None)?;
        let values = zonal.read(1, 2)?;
        for row in 0..m.ny() {
            // 経度3, 0, 1の平均は 4/3。
            let expected = (120 + row * m.nx()) as f32 + 4. / 3.;
            assert!(
                values[row * m.nx()..(row + 1) * m.nx()]
                    .iter()
                    .all(|x| (*x - expected).abs() < 1e-5)
            );
        }
        let mut temporal = Stage::Mean(Axis::Time, Pick::Mean(0, 2)).source(vec![field()], None)?;
        assert!(temporal.meta.times.is_empty());
        assert!(temporal.meta.bounds_time.is_empty() && temporal.meta.durations.is_empty());
        assert!(temporal.meta.cell_methods.is_empty());
        assert_eq!(temporal.read(0, 1)?[0], (100. * 2. + 200. * 3.) / 6. + 10.);

        // 平均後にも比湿としての識別と g/kg の尺度が残る。
        let mut water = Stage::Integral(Axis::Z, [1000., 600.]).source(vec![temporal], None)?;
        assert!(water.meta.levels.is_empty() && water.meta.bounds_z.is_empty());
        assert_eq!(water.meta.units, "kg m⁻²");
        let expected = (100. * 2. + 200. * 3.) / 6. + 10.;
        let expected = expected * 0.001 * 40_000. / GRAVITY;
        assert!((f64::from(water.read(0, 0)?[0]) - expected).abs() < 1e-4);
        assert!(water.read(0, 1).is_err());
        Ok(())
    }

    #[test]
    fn pressure_integrated_flux_has_mass_rate_units_and_missing_propagates() -> Result<()> {
        let m = Meta {
            name: "qu".into(),
            units: "m s⁻¹".into(),
            ..meta()
        };
        let field = source(m, |_, z, i| if i == 1 && z == 1 { f32::NAN } else { 1. });
        let mut integral = Stage::Integral(Axis::Z, [1000., 600.]).source(vec![field], None)?;
        assert_eq!(integral.meta.units, "kg m⁻¹ s⁻¹");
        let values = integral.read(0, 0)?;
        assert!((f64::from(values[0]) - 40_000. / GRAVITY).abs() < 0.001);
        assert!(values[1].is_nan());
        Ok(())
    }

    #[test]
    fn derivatives_and_cancel_use_the_original_neighbors() -> Result<()> {
        let m = meta();
        let field = source(m.clone(), |t, z, _| (t + z) as f32);
        let mut derivative = Stage::Gradient(Axis::Z).source(vec![field], None)?;
        assert_eq!(derivative.meta.units, "g kg⁻¹ Pa⁻¹");
        let slope = derivative.read(0, 1)?[0];
        assert!((slope + 0.00005).abs() < 1e-10);
        let field = source(m.clone(), |_, _, i| i as f32);
        let generation = Arc::new(AtomicU64::new(0));
        let mut field = field;
        // 読み取り中に世代が変わった場合は結果を返さない。
        field.reader = Box::new(Memory {
            planes: (0..m.nt())
                .map(|_| {
                    (0..m.nz())
                        .map(|_| vec![1.; m.nx() * m.ny()].into())
                        .collect()
                })
                .collect(),
            generation: Some(generation.clone()),
        });
        let mut result = Stage::Gradient(Axis::Lon).source(vec![field], Some(generation))?;
        assert!(result.read(0, 0).is_err());
        assert!(
            Stage::Gradient(Axis::Z)
                .project(&[Meta::default()])
                .is_err()
        );
        assert!(
            Stage::Mean(Axis::Lon, Pick::Mean(4, 0))
                .project(std::slice::from_ref(&m))
                .is_err()
        );
        assert!(Stage::Integral(Axis::Z, [0., 1000.]).project(&[m]).is_err());
        Ok(())
    }

    #[test]
    fn temporal_derivative_does_not_inherit_accumulation_metadata() -> Result<()> {
        let m = Meta {
            cell_methods: "time: sum".into(),
            bounds_time: vec![[0., 3600.], [3600., 7200.], [7200., 10800.]],
            ..meta()
        };
        let field = source(m, |t, _, _| (t * 3600) as f32);
        let mut derivative = Stage::Gradient(Axis::Time).source(vec![field], None)?;
        assert!(derivative.meta.cell_methods.is_empty());
        assert!(derivative.meta.bounds_time.is_empty() && derivative.meta.durations.is_empty());
        assert_eq!(derivative.read(1, 0)?[0], 1.);
        Ok(())
    }

    #[test]
    fn wind_pair_uses_spherical_derivatives_and_velocity_scale() -> Result<()> {
        let u = Meta {
            name: "u".into(),
            units: "km/h".into(),
            ..meta()
        };
        let v = Meta {
            name: "v".into(),
            ..u.clone()
        };
        let east = source(u.clone(), |_, _, _| 36.);
        let north = source(v.clone(), |_, _, _| 0.);
        let mut curl = Stage::Curl.source(vec![east, north], None)?;
        assert_eq!(curl.meta.units, "s⁻¹");
        let values = curl.read(0, 0)?;
        // 一様な東風の相対渦度は u tan(phi)/R。
        let expected = 10. * 60_f64.to_radians().tan() / super::super::RADIUS;
        assert!((f64::from(values[0]) + expected).abs() < 1e-11);
        assert_eq!(values[4], 0.);
        assert!((f64::from(values[8]) - expected).abs() < 1e-11);
        Ok(())
    }
}
