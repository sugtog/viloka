//! 数式の参照元を日時と層の値で照合する。入力の系列は変更しない。
use crate::{catalog::same_grid, model::Meta};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

pub(crate) struct Common {
    pub grid: Meta,
    indices: BTreeMap<usize, Indices>,
}

struct Indices {
    times: Vec<usize>,
    levels: Vec<usize>,
}

impl Common {
    pub(crate) fn source(&self, id: usize, t: usize, z: usize) -> Result<(usize, usize)> {
        let indices = self
            .indices
            .get(&id)
            .context("数式の参照元がありません。")?;
        Ok((
            *indices.times.get(t).context("時刻の範囲外です。")?,
            *indices.levels.get(z).context("層の範囲外です。")?,
        ))
    }
}

// GRIB の鉛直面種別は座標で照合する。NetCDF の member_u などは変数名を含む。
fn variant(m: &Meta) -> Vec<String> {
    let grib = m.variant.split(", ").any(|s| s.starts_with("GRIB"));
    let mut parts = m.variant.split(", ");
    if grib {
        parts.next();
    }
    let mut parts: Vec<_> = parts
        .filter(|s| !s.is_empty())
        .map(|s| {
            if let Some(n) = s.strip_prefix("member ") {
                format!("member={n}")
            } else if let Some(t) = s.strip_prefix("init ") {
                format!("init={t}")
            } else if let Some((key, value)) = s.split_once('=') {
                let key = if key.starts_with("member_")
                    || matches!(key, "member" | "number" | "realization")
                {
                    "member"
                } else if key == "forecast_reference_time" {
                    "init"
                } else {
                    key
                };
                format!("{key}={value}")
            } else {
                s.to_owned()
            }
        })
        .collect();
    parts.sort();
    parts
}

// 高度は地表面基準と海面基準を区別する。気圧面の表記差は座標で照合できる。
fn vertical_reference(m: &Meta) -> Option<&'static str> {
    if !m.variant.split(", ").any(|s| s.starts_with("GRIB")) {
        return None;
    }
    let kind = m.variant.split(", ").next()?;
    Some(match kind {
        "isobaricInhPa"
        | "isobaricInPa"
        | "isobaricLayer"
        | "isobaricLayerHighPrecision"
        | "isobaricLayerMixedPrecision" => "pressure",
        "heightAboveGround" | "heightAboveGroundHighPrecision" | "heightAboveGroundLayer" => {
            "height above ground"
        }
        "heightAboveSea" | "heightAboveSeaLayer" => "height above sea",
        "depthBelowLand" | "depthBelowLandLayer" => "depth below land",
        "depthBelowSea" | "depthBelowSeaLayer" => "depth below sea",
        "hybrid" | "hybridLayer" => "hybrid",
        "hybridHeight" => "hybrid height",
        "hybridPressure" => "hybrid pressure",
        "sigma" | "sigmaLayer" | "sigmaLayerHighPrecision" => "sigma",
        "theta" | "thetaLayer" | "potentialTemperature" => "theta",
        _ => return None,
    })
}

struct Axes {
    times: Vec<usize>,
    levels: Vec<usize>,
}

impl Axes {
    fn new(m: &Meta) -> Result<Self> {
        ensure!(
            (m.bounds_time.is_empty() || m.bounds_time.len() == m.times.len())
                && (m.durations.is_empty() || m.durations.len() == m.times.len())
                && (m.bounds_z.is_empty() || m.bounds_z.len() == m.levels.len())
                && m.levels.iter().all(|z| z.is_finite()),
            "{} の座標と境界の形状が不正です。",
            m.name
        );
        let mut times: Vec<_> = (0..m.times.len()).collect();
        let mut levels: Vec<_> = (0..m.levels.len()).collect();
        times.sort_unstable_by_key(|&i| m.times[i]);
        levels.sort_unstable_by(|&a, &b| m.levels[a].partial_cmp(&m.levels[b]).unwrap());
        ensure!(
            times.windows(2).all(|w| m.times[w[0]] != m.times[w[1]])
                && levels.windows(2).all(|w| m.levels[w[0]] != m.levels[w[1]]),
            "{} の時刻または層が重複しています。",
            m.name
        );
        Ok(Self { times, levels })
    }

    fn time(&self, m: &Meta, t: crate::time::Stamp) -> Option<usize> {
        self.times
            .binary_search_by_key(&t, |&i| m.times[i])
            .ok()
            .map(|i| self.times[i])
    }

    fn level(&self, m: &Meta, z: f64) -> Option<usize> {
        self.levels
            .binary_search_by(|&i| m.levels[i].partial_cmp(&z).unwrap())
            .ok()
            .map(|i| self.levels[i])
    }
}

pub(crate) fn common(fields: &[Meta], ids: &[usize]) -> Result<Common> {
    let selected = ids
        .iter()
        .map(|&id| {
            let m = fields.get(id).context("変数の番号が範囲外です。")?;
            Ok((id, m, Axes::new(m)?))
        })
        .collect::<Result<Vec<_>>>()?;
    let (_, first, _) = selected.first().context("数式の変数を指定してください。")?;
    // 2 m の地上量と 10 m 風は各々の観測高度のまま使い、鉛直補間しない。
    let heights = || {
        selected
            .iter()
            .filter_map(|(_, m, _)| crate::catalog::surface_height(m))
    };
    let surface = heights().any(|h| h == 2.)
        && heights().any(|h| h == 10.)
        && selected
            .iter()
            .all(|(_, m, _)| m.levels.is_empty() || crate::catalog::surface_height(m).is_some());
    let mut grid = (*first).clone();
    let mut variants = None;
    let mut times = Vec::new();
    let mut levels = Vec::new();
    let mut time_axis: Option<&Meta> = None;
    let mut level_axis: Option<&Meta> = None;

    for (_, m, axes) in &selected {
        ensure!(
            same_grid(&grid, m),
            "{} と {} の水平格子が異なります。",
            first.name,
            m.name
        );
        ensure!(
            grid.area.is_empty() || m.area.is_empty() || grid.area == m.area,
            "{} と {} のセル面積が異なります。",
            first.name,
            m.name
        );
        if grid.area.is_empty() {
            grid.area = m.area.clone();
        }
        if grid.bounds_lon.is_empty() {
            grid.bounds_lon = m.bounds_lon.clone();
        }
        if grid.bounds_lat.is_empty() {
            grid.bounds_lat = m.bounds_lat.clone();
        }
        let v = variant(m);
        // 軸も選択条件もない静的場は、予報の各時刻に共通して使える。
        if !v.is_empty() || !m.times.is_empty() {
            if let Some((name, expected)) = &variants {
                ensure!(
                    *expected == v,
                    "{name} と {} の系列・予報条件が異なります。",
                    m.name
                );
            } else {
                variants = Some((m.name.clone(), v));
            }
        }
        if !m.times.is_empty() {
            if let Some(axis) = time_axis {
                ensure!(
                    axis.calendar == m.calendar,
                    "{} と {} の暦が異なります。",
                    axis.name,
                    m.name
                );
                let method = |s: &Meta| s.time_method().unwrap_or("point").to_owned();
                ensure!(
                    method(axis).eq_ignore_ascii_case(&method(m)),
                    "{} と {} の時間集計方法が異なります。",
                    axis.name,
                    m.name
                );
                times.retain(|&t| axes.time(m, t).is_some());
                ensure!(!times.is_empty(), "共通する時刻がありません。");
            } else {
                time_axis = Some(m);
                times = axes.times.iter().map(|&i| m.times[i]).collect();
            }
        }
        if !surface && !m.levels.is_empty() {
            if let Some(axis) = level_axis {
                ensure!(
                    axis.z_unit.eq_ignore_ascii_case(&m.z_unit) && axis.z_down == m.z_down,
                    "{} と {} の鉛直軸の単位または方向が異なります。",
                    axis.name,
                    m.name
                );
                if let (Some(a), Some(b)) = (vertical_reference(axis), vertical_reference(m)) {
                    ensure!(
                        a == b,
                        "{} と {} の鉛直座標の基準が異なります。",
                        axis.name,
                        m.name
                    );
                }
                levels.retain(|&z| axes.level(m, z).is_some());
                ensure!(!levels.is_empty(), "共通する層がありません。");
            } else {
                level_axis = Some(m);
                levels = axes.levels.iter().map(|&i| m.levels[i]).collect();
                if m.z_down {
                    levels.reverse();
                }
            }
        }
    }

    grid.times = times.clone().into();
    grid.calendar = time_axis.map_or(first.calendar, |m| m.calendar);
    grid.cell_methods = time_axis.unwrap_or(first).cell_methods.clone();
    // 時刻と層を持つ系列の予報条件を結果にも残す。
    let series = level_axis
        .filter(|m| !m.times.is_empty())
        .or(time_axis)
        .or(level_axis)
        .unwrap_or(first);
    grid.variant = series.variant.clone();
    grid.bounds_time.clear();
    grid.durations.clear();
    grid.levels = levels.clone();
    grid.z_unit = level_axis.map_or_else(String::new, |m| m.z_unit.clone());
    grid.z_down = level_axis.is_some_and(|m| m.z_down);
    grid.bounds_z.clear();
    grid.provisional_after = selected
        .iter()
        .filter_map(|(_, m, _)| m.provisional_after)
        .min();

    let mut indices = BTreeMap::new();
    let mut time_intervals: Option<(Vec<[f64; 2]>, Vec<f64>)> = None;
    let mut level_bounds: Option<Vec<[f64; 2]>> = None;
    for (id, m, axes) in selected {
        let time_indices: Vec<_> = if m.times.is_empty() {
            vec![0; grid.nt()]
        } else {
            times.iter().map(|&t| axes.time(m, t).unwrap()).collect()
        };
        let level_indices: Vec<_> = if surface || m.levels.is_empty() {
            vec![0; grid.nz()]
        } else {
            levels.iter().map(|&z| axes.level(m, z).unwrap()).collect()
        };
        if !m.times.is_empty() {
            let bounds: Vec<_> = if m.bounds_time.is_empty() {
                Vec::new()
            } else {
                time_indices.iter().map(|&i| m.bounds_time[i]).collect()
            };
            let durations: Vec<_> = if m.durations.is_empty() {
                Vec::new()
            } else {
                time_indices.iter().map(|&i| m.durations[i]).collect()
            };
            if let Some((expected_bounds, expected_durations)) = &time_intervals {
                ensure!(
                    *expected_bounds == bounds && *expected_durations == durations,
                    "{} の時間区間が他の参照元と異なります。",
                    m.name
                );
            } else {
                time_intervals = Some((bounds, durations));
            }
        }
        if !surface && !m.levels.is_empty() && !m.bounds_z.is_empty() {
            let bounds: Vec<_> = level_indices.iter().map(|&i| m.bounds_z[i]).collect();
            if let Some(expected) = &level_bounds {
                ensure!(
                    *expected == bounds,
                    "{} の層境界が他の参照元と異なります。",
                    m.name
                );
            } else {
                level_bounds = Some(bounds);
            }
        }
        indices.insert(
            id,
            Indices {
                times: time_indices,
                levels: level_indices,
            },
        );
    }
    if let Some((bounds, durations)) = time_intervals {
        grid.bounds_time = bounds;
        grid.durations = durations;
    }
    if let Some(bounds) = level_bounds {
        grid.bounds_z = bounds;
    }
    Ok(Common { grid, indices })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::{Calendar, Stamp};

    fn field(name: &str, dates: &[&str], levels: &[f64]) -> Meta {
        Meta {
            name: name.into(),
            lon: vec![0., 90.],
            lat: vec![-30., 30.],
            times: dates
                .iter()
                .map(|d| Stamp::parse(d, Calendar::Gregorian).unwrap())
                .collect::<Vec<_>>()
                .into(),
            levels: levels.to_vec(),
            z_unit: if levels.is_empty() { "" } else { "hPa" }.into(),
            z_down: !levels.is_empty(),
            ..Meta::default()
        }
    }

    #[test]
    fn intersections_map_to_original_order_and_broadcast_only_absent_axes() -> Result<()> {
        let a = field(
            "a",
            &["2020-01-03", "2020-01-01", "2020-01-02"],
            &[500., 1000., 850.],
        );
        let b = Meta {
            area: vec![1., 2., 3., 4.],
            bounds_z: vec![[800., 900.], [450., 550.]],
            ..field("b", &["2020-01-02", "2020-01-03"], &[850., 500.])
        };
        let surface = field("surface", &["2020-01-03", "2020-01-02"], &[]);
        let static_field = field("static", &[], &[]);
        let fields = [a, b, surface, static_field];
        let before = fields.clone();
        let common = common(&fields, &[0, 1, 2, 3])?;
        assert_eq!(fields, before);
        assert_eq!(common.grid.times[0].day, 2);
        assert_eq!(common.grid.times[1].day, 3);
        assert_eq!(common.grid.levels, [850., 500.]);
        assert_eq!(common.grid.area, [1., 2., 3., 4.]);
        assert_eq!(common.grid.bounds_z, [[800., 900.], [450., 550.]]);
        assert_eq!(common.source(0, 0, 0)?, (2, 2));
        assert_eq!(common.source(0, 1, 1)?, (0, 0));
        assert_eq!(common.source(1, 0, 1)?, (0, 1));
        assert_eq!(common.source(2, 1, 0)?, (0, 0));
        assert_eq!(common.source(3, 1, 1)?, (0, 0));
        assert!(common.source(4, 0, 0).is_err());
        assert!(common.source(0, 2, 0).is_err());
        assert!(common.source(0, 0, 2).is_err());
        Ok(())
    }

    #[test]
    fn rejects_different_intervals_and_forecast_members() -> Result<()> {
        let a = Meta {
            variant: "member_u=ctrl".into(),
            cell_methods: "time: mean".into(),
            bounds_time: vec![[0., 86400.], [86400., 172800.]],
            durations: vec![86400.; 2],
            ..field("a", &["1970-01-01", "1970-01-02"], &[850.])
        };
        let b = Meta {
            name: "b".into(),
            variant: "member_v=ctrl".into(),
            ..a.clone()
        };
        assert!(common(&[a.clone(), b.clone()], &[0, 1]).is_ok());
        let static_field = field("static", &[], &[]);
        assert_eq!(
            common(&[static_field, a.clone()], &[0, 1])?.grid.variant,
            a.variant
        );
        for bad in [
            Meta {
                variant: "member_v=perturbed".into(),
                ..b.clone()
            },
            Meta {
                bounds_time: vec![[-86400., 0.], [0., 86400.]],
                ..b.clone()
            },
            Meta {
                durations: vec![3600.; 2],
                ..b.clone()
            },
            Meta {
                cell_methods: "time: sum".into(),
                ..b.clone()
            },
            Meta {
                calendar: Calendar::NoLeap,
                ..b.clone()
            },
            Meta {
                z_unit: "m".into(),
                ..b.clone()
            },
            Meta {
                lon: vec![90., 0.],
                ..b.clone()
            },
            Meta {
                levels: vec![500.],
                ..b.clone()
            },
        ] {
            assert!(common(&[a.clone(), bad], &[0, 1]).is_err());
        }
        Ok(())
    }

    #[test]
    fn checks_grib_vertical_reference_and_forecast_initialization() {
        let a = Meta {
            variant: "heightAboveGround, init 2020-01-01 00:00Z, GRIB2 1/0 table 1".into(),
            z_unit: "m".into(),
            z_down: false,
            ..field("a", &["2020-01-01"], &[10.])
        };
        let b = Meta {
            variant: "heightAboveSea, init 2020-01-01 00:00Z, GRIB2 1/0 table 1".into(),
            ..a.clone()
        };
        assert!(common(&[a.clone(), b], &[0, 1]).is_err());
        let b = Meta {
            variant: "heightAboveGround, init 2019-12-31 00:00Z, GRIB2 1/0 table 1".into(),
            ..a.clone()
        };
        assert!(common(&[a, b], &[0, 1]).is_err());
    }

    #[test]
    fn a_single_time_or_level_is_an_axis() {
        let a = field("a", &["2020-01-01"], &[850.]);
        let b = field("b", &["2020-01-02"], &[850.]);
        let c = field("c", &["2020-01-01"], &[500.]);
        assert!(common(&[a.clone(), b], &[0, 1]).is_err());
        assert!(common(&[a, c], &[0, 1]).is_err());
    }
}
