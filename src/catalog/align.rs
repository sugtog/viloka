//! 利用者が重ね描きを選んだときだけ、共通する時刻・層に制限する。
use super::{Catalog, Meta};
use crate::model::{Plane, Reader, Source, TimeAxis};
use crate::time::Calendar;
use anyhow::{Context, Result, ensure};
use std::{ops::Range, path::PathBuf};

pub(crate) fn same_grid(a: &Meta, b: &Meta) -> bool {
    a.lon == b.lon
        && a.lat == b.lat
        && a.cyclic == b.cyclic
        && (a.bounds_lon.is_empty() || b.bounds_lon.is_empty() || a.bounds_lon == b.bounds_lon)
        && (a.bounds_lat.is_empty() || b.bounds_lat.is_empty() || a.bounds_lat == b.bounds_lat)
}

struct Common {
    times: TimeAxis,
    calendar: Calendar,
    bounds_time: Vec<[f64; 2]>,
    durations: Vec<f64>,
    // 単一面と多層を組み合わせる場合の鉛直軸は、多層の方に合わせる。
    z_down: bool,
    z_unit: String,
    levels: Vec<f64>,
}

fn common(selected: &[(&Meta, Range<usize>)], broadcast_time: bool) -> Result<Common> {
    let (first, _) = selected.first().context("重ねる変数を選んでください。")?;
    let z_axis = selected
        .iter()
        .map(|s| s.0)
        .find(|m| !m.levels.is_empty())
        .unwrap_or(first);
    let mut levels = z_axis.levels.clone();
    let time_axis = selected.iter().find(|(m, _)| !m.times.is_empty());
    let mut times = time_axis.map_or_else(TimeAxis::default, |(m, p)| {
        if p.start == 0 && p.end == m.times.len() {
            m.times.clone()
        } else {
            std::sync::Arc::new(m.times[p.clone()].to_vec())
        }
    });
    for (m, p) in selected {
        ensure!(
            same_grid(first, m),
            "{} と {} の水平格子が異なります。",
            first.name,
            m.name
        );
        if !broadcast_time {
            ensure!(
                m.calendar == first.calendar && m.times.is_empty() == first.times.is_empty(),
                "{} と {} は暦または時刻軸の有無が異なります。",
                first.name,
                m.name
            );
        }
        if !m.times.is_empty() {
            let (axis, _) = time_axis.unwrap();
            ensure!(
                m.calendar == axis.calendar,
                "{} と {} の暦が異なります。",
                axis.name,
                m.name
            );
            ensure!(
                (m.bounds_time.is_empty() || m.bounds_time.len() == m.times.len())
                    && (m.durations.is_empty() || m.durations.len() == m.times.len()),
                "{} の時刻と時間区間の長さが一致しません。",
                m.name
            );
            if times
                .iter()
                .any(|t| m.times[p.clone()].binary_search(t).is_err())
            {
                std::sync::Arc::make_mut(&mut times)
                    .retain(|t| m.times[p.clone()].binary_search(t).is_ok());
            }
            ensure!(!times.is_empty(), "共通する時刻がありません。");
        }
        if !m.levels.is_empty() {
            ensure!(
                m.z_unit == z_axis.z_unit && m.z_down == z_axis.z_down,
                "{} と {} の鉛直軸の種類が異なります。",
                z_axis.name,
                m.name
            );
            levels.retain(|z| m.levels.contains(z));
            ensure!(!levels.is_empty(), "共通する層がありません。");
        }
    }
    let (calendar, bounds_time, durations) = if let Some((axis, _)) = time_axis {
        if selected.iter().any(|(m, _)| m.times.is_empty()) {
            let indices: Vec<_> = times
                .iter()
                .map(|t| axis.times.binary_search(t).unwrap())
                .collect();
            let bounds = if axis.bounds_time.is_empty() {
                Vec::new()
            } else {
                indices.iter().map(|&i| axis.bounds_time[i]).collect()
            };
            let durations = if axis.durations.is_empty() {
                Vec::new()
            } else {
                indices.iter().map(|&i| axis.durations[i]).collect()
            };
            (axis.calendar, bounds, durations)
        } else {
            (axis.calendar, Vec::new(), Vec::new())
        }
    } else {
        (first.calendar, Vec::new(), Vec::new())
    };
    Ok(Common {
        times,
        calendar,
        bounds_time,
        durations,
        z_down: z_axis.z_down,
        z_unit: z_axis.z_unit.clone(),
        levels,
    })
}

/// 画面側の選択候補。引数は開いた期間に絞ったメタデータ。
pub fn align(fields: &[Meta], ids: &[usize]) -> Result<Vec<Meta>> {
    display_fields(fields, ids, &[])
}

pub(crate) fn display_fields(
    fields: &[Meta],
    ids: &[usize],
    shared: &[usize],
) -> Result<Vec<Meta>> {
    display(fields, ids, shared, false)
}

/// 計算結果は時間軸を積分・平均で失うことがある。表示時に時刻付きの場へ重ねる。
pub(crate) fn display_results(
    fields: &[Meta],
    ids: &[usize],
    shared: &[usize],
) -> Result<Vec<Meta>> {
    display(fields, ids, shared, true)
}

fn display(
    fields: &[Meta],
    ids: &[usize],
    shared: &[usize],
    broadcast_time: bool,
) -> Result<Vec<Meta>> {
    let mut out = fields.to_vec();
    if shared.len() > 1 {
        super::regrid::metadata(&mut out, shared)?;
    }
    let selected = ids
        .iter()
        .map(|&i| {
            let m = out.get(i).context("変数の番号が範囲外です。")?;
            Ok((m, 0..m.nt()))
        })
        .collect::<Result<Vec<_>>>()?;
    let shared = common(&selected, broadcast_time)?;
    for &i in ids {
        mapping(&mut out[i], &shared, false);
    }
    Ok(out)
}

/// 読み込み側。通常表示の対象外にある過去・将来の標本は気候値の参照用に残す。
pub fn align_catalog(c: &mut Catalog, ids: &[usize]) -> Result<()> {
    align_sources(c, ids, false)
}

/// 計算後の静的場は、時刻付きの場に重ねるときだけ同じ値を各時刻に対応させる。
pub(crate) fn align_results(c: &mut Catalog, ids: &[usize]) -> Result<()> {
    align_sources(c, ids, true)
}

fn align_sources(c: &mut Catalog, ids: &[usize], broadcast_time: bool) -> Result<()> {
    let selected = ids
        .iter()
        .map(|&i| {
            let m = &c.fields.get(i).context("変数の番号が範囲外です。")?.meta;
            Ok((m, c.periods[i].clone()))
        })
        .collect::<Result<Vec<_>>>()?;
    let shared = common(&selected, broadcast_time)?;
    // 全変数を検証してから一括で切り替える。大きなセル面積配列は複製しない。
    for (i, mut src) in std::mem::take(&mut c.fields).into_iter().enumerate() {
        if ids.contains(&i) {
            let shape = (src.meta.nt(), src.meta.levels.len());
            let (indices, period) = mapping(&mut src.meta, &shared, true);
            // 層の順序だけが異なる場合も Reader の添字を対応させる。
            if shape != (src.meta.nt(), src.meta.levels.len())
                || indices.times.iter().enumerate().any(|(i, &j)| i != j)
                || indices.levels.iter().enumerate().any(|(i, &j)| i != j)
            {
                src.reader = Box::new(Subset {
                    reader: src.reader,
                    indices,
                });
            }
            c.periods[i] = period;
        }
        c.fields.push(src);
    }
    Ok(())
}

struct Indices {
    times: Vec<usize>,
    levels: Vec<usize>,
}

fn mapping(m: &mut Meta, s: &Common, archive: bool) -> (Indices, Range<usize>) {
    let mut period = 0..1;
    let times = if s.times.is_empty() {
        vec![0]
    } else if m.times.is_empty() {
        // 静的場の実値は1時刻だけ。表示軸は時刻付きの場から借りる。
        m.times = s.times.clone();
        m.calendar = s.calendar;
        m.bounds_time = s.bounds_time.clone();
        m.durations = s.durations.clone();
        if !m.variant.is_empty() {
            m.variant.push_str(", ");
        }
        m.variant.push_str("single time");
        period = 0..s.times.len();
        vec![0; s.times.len()]
    } else {
        let mut ids: Vec<_> = s
            .times
            .iter()
            .map(|t| m.times.binary_search(t).unwrap())
            .collect();
        if archive {
            let (start, last) = (ids[0], ids[ids.len() - 1]);
            period = start..start + ids.len();
            ids = (0..start)
                .chain(ids)
                .chain(last + 1..m.times.len())
                .collect();
        }
        if !archive {
            m.times = s.times.clone();
        } else if ids.iter().enumerate().any(|(j, &i)| i != j) {
            m.times = std::sync::Arc::new(ids.iter().map(|&i| m.times[i]).collect());
        }
        if !m.durations.is_empty() {
            m.durations = ids.iter().map(|&i| m.durations[i]).collect();
        }
        if !m.bounds_time.is_empty() {
            m.bounds_time = ids.iter().map(|&i| m.bounds_time[i]).collect();
        }
        ids
    };
    let levels = if s.levels.is_empty() {
        vec![0]
    } else {
        let flat = m.levels.is_empty();
        let indices = if flat {
            m.z_unit = s.z_unit.clone();
            m.z_down = s.z_down;
            if !m.variant.is_empty() {
                m.variant.push_str(", ");
            }
            m.variant.push_str("single level");
            vec![0; s.levels.len()]
        } else {
            s.levels
                .iter()
                .map(|z| m.levels.iter().position(|v| z == v).unwrap())
                .collect()
        };
        if !m.bounds_z.is_empty() {
            m.bounds_z = indices.iter().map(|&i| m.bounds_z[i]).collect();
        }
        m.levels = s.levels.clone();
        indices
    };
    (Indices { times, levels }, period)
}

impl Catalog {
    /// 参照用の時刻は全て保持する。各時刻に対応する層番号のみ画面とそろえる。
    pub(crate) fn climate_fields(self, shown: &[Meta]) -> Result<Vec<Source>> {
        ensure!(self.fields.len() == shown.len(), "変数が見つかりません");
        self.fields
            .into_iter()
            .zip(shown)
            .map(|(mut src, m)| {
                // 水平平均に用いるのは表示側のセル面積。参照配列の複製は不要。
                src.meta.area = Vec::new();
                let full = &src.meta;
                ensure!(
                    !full.times.is_empty() || m.times.is_empty(),
                    "{} は静的な場です。気候値または偏差を計算するには元の時刻別データが必要です。",
                    m.name
                );
                ensure!(
                    full.name == m.name
                        && full.calendar == m.calendar
                        && full.units == m.units
                        && same_grid(full, m),
                    "重ねる変数の格子・軸が一致しません"
                );
                if full.levels.is_empty() {
                    // 単一面はどの表示層でも同じ水平面を参照する。
                    return Ok(src);
                }
                ensure!(
                    full.z_unit == m.z_unit && m.levels.iter().all(|z| full.levels.contains(z)),
                    "共通する層がありません。"
                );
                Ok(reference_levels(src, &m.levels))
            })
            .collect()
    }
}

pub(super) fn reference_levels(mut src: Source, levels: &[f64]) -> Source {
    if src.meta.levels == levels {
        return src;
    }
    let m = &mut src.meta;
    let indices = Indices {
        times: (0..m.nt()).collect(),
        levels: levels
            .iter()
            .map(|z| m.levels.iter().position(|v| z == v).unwrap())
            .collect(),
    };
    if !m.bounds_z.is_empty() {
        m.bounds_z = indices.levels.iter().map(|&i| m.bounds_z[i]).collect();
    }
    m.levels = levels.to_vec();
    src.reader = Box::new(Subset {
        reader: src.reader,
        indices,
    });
    src
}

struct Subset {
    reader: Box<dyn Reader>,
    indices: Indices,
}

impl Reader for Subset {
    fn clear_cache(&mut self) {
        self.reader.clear_cache();
    }

    fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
        self.reader.read_rows(
            *self.indices.times.get(t).context("時刻の範囲外です。")?,
            *self.indices.levels.get(z).context("層の範囲外です。")?,
            rows,
        )
    }

    fn point_block(
        &mut self,
        times: Range<usize>,
        z: usize,
        x: usize,
        y: usize,
    ) -> Result<Option<crate::nc::PointBlock>> {
        self.reader.point_block(
            crate::model::contiguous_times(&self.indices.times, times)?,
            *self.indices.levels.get(z).context("層の範囲外です。")?,
            x,
            y,
        )
    }

    fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
        self.reader.read(
            *self.indices.times.get(t).context("時刻の範囲外です。")?,
            *self.indices.levels.get(z).context("層の範囲外です。")?,
        )
    }

    fn source_part(&self, t: usize, z: usize) -> Option<&[PathBuf]> {
        self.reader
            .source_part(*self.indices.times.get(t)?, *self.indices.levels.get(z)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Stamp;

    struct Values {
        nt: usize,
        nz: usize,
        offset: f32,
        paths: Vec<PathBuf>,
    }

    impl Reader for Values {
        fn read(&mut self, t: usize, z: usize) -> Result<Plane> {
            ensure!(t < self.nt && z < self.nz, "入力の添字が範囲外です");
            Ok(vec![self.offset + (10 * t + z) as f32; 4].into())
        }

        fn read_rows(&mut self, t: usize, z: usize, rows: Range<usize>) -> Result<Option<Plane>> {
            let value = self.read(t, z)?[0];
            Ok(Some(vec![value; 2 * rows.len()].into()))
        }

        fn source_part(&self, t: usize, z: usize) -> Option<&[PathBuf]> {
            (t < self.nt && z < self.nz).then_some(&self.paths)
        }
    }

    fn field(name: &str, days: &[u8], levels: &[f64], offset: f32) -> Source {
        let calendar = if days.is_empty() {
            Calendar::Gregorian
        } else {
            Calendar::Day360
        };
        let times: Vec<_> = days
            .iter()
            .map(|&day| Stamp::new(2000, 2, day, 0, 0, 0, calendar).unwrap())
            .collect();
        let durations: Vec<_> = (1..=times.len()).map(|i| 3600. * i as f64).collect();
        let bounds_time = times
            .iter()
            .zip(&durations)
            .map(|(&t, &d)| {
                let end = t.seconds(calendar) as f64;
                [end - d, end]
            })
            .collect();
        let path = PathBuf::from(format!("{name}.nc"));
        Source {
            meta: Meta {
                name: name.into(),
                lon: vec![0., 1.],
                lat: vec![0., 1.],
                times: times.into(),
                calendar,
                durations,
                bounds_time,
                levels: levels.into(),
                bounds_z: levels.iter().map(|&z| [z - 5., z + 5.]).collect(),
                z_unit: if levels.is_empty() { "" } else { "hPa" }.into(),
                z_down: !levels.is_empty(),
                ..Meta::default()
            },
            reader: Box::new(Values {
                nt: days.len().max(1),
                nz: levels.len().max(1),
                offset,
                paths: vec![path.clone()],
            }),
            paths: vec![path],
        }
    }

    fn catalog() -> Catalog {
        Catalog {
            fields: vec![
                field("static", &[], &[], 0.),
                field("a", &[1, 2, 3, 4, 5], &[1000., 850., 700.], 100.),
                field("b", &[1, 2, 4, 5], &[700., 850., 1000.], 200.),
            ],
            periods: vec![0..1, 1..4, 0..4],
            warnings: vec![],
        }
    }

    fn shown(c: &Catalog) -> Vec<Meta> {
        c.fields
            .iter()
            .zip(&c.periods)
            .map(|(s, p)| crate::view::opened(&s.meta, p.clone()))
            .collect()
    }

    #[test]
    fn static_overlay_broadcasts_with_original_time_and_level_indices() -> Result<()> {
        for ids in [[0, 1, 2], [1, 2, 0], [2, 0, 1]] {
            let mut c = catalog();
            let before = shown(&c);
            assert!(display_fields(&before, &ids, &[]).is_err());
            assert!(align_catalog(&mut c, &ids).is_err());
            assert_eq!(shown(&c), before);
            let expected = display_results(&before, &ids, &[])?;
            let axis = ids.into_iter().find(|&id| id != 0).unwrap();
            let levels = before[axis].levels.clone();
            assert_eq!(expected[0].times, expected[axis].times);
            assert_eq!(expected[0].calendar, Calendar::Day360);
            assert_eq!(expected[0].bounds_time, expected[axis].bounds_time);
            assert_eq!(expected[0].durations, expected[axis].durations);
            assert_eq!(expected[0].levels, levels);
            assert!(expected[0].variant.contains("single time"));
            assert!(expected[0].variant.contains("single level"));
            assert_eq!(
                expected[1].times.iter().map(|t| t.day).collect::<Vec<_>>(),
                [2, 4]
            );
            align_results(&mut c, &ids)?;
            assert_eq!(shown(&c), expected);
            for (id, time_ids, source_levels, offset) in [
                (0, [0, 0], &[][..], 0.),
                (1, [1, 3], &[1000., 850., 700.][..], 100.),
                (2, [1, 2], &[700., 850., 1000.][..], 200.),
            ] {
                for (t, &source_t) in time_ids.iter().enumerate() {
                    for (z, &level) in levels.iter().enumerate() {
                        let source_z = if source_levels.is_empty() {
                            0
                        } else {
                            source_levels.iter().position(|&v| v == level).unwrap()
                        };
                        let source_t = if id == 0 { 0 } else { source_t };
                        let value = offset + (10 * source_t + source_z) as f32;
                        let at = c.periods[id].start + t;
                        assert_eq!(c.fields[id].read(at, z)?[0], value);
                        assert_eq!(
                            c.fields[id].reader.read_rows(at, z, 1..2)?.unwrap()[0],
                            value
                        );
                        assert_eq!(
                            c.fields[id].reader.source_part(at, z).unwrap(),
                            c.fields[id].paths.as_slice()
                        );
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn timed_calendars_and_singleton_levels_remain_distinct() -> Result<()> {
        let c = catalog();
        let mut fields = shown(&c);
        fields[2].calendar = Calendar::Gregorian;
        assert!(display_results(&fields, &[0, 1, 2], &[]).is_err());
        fields[2].calendar = Calendar::Day360;
        fields[0].levels = vec![925.];
        fields[0].z_unit = "hPa".into();
        fields[0].z_down = true;
        assert!(display_results(&fields, &[0, 1], &[]).is_err());
        fields[0].levels = vec![850.];
        let aligned = display_results(&fields, &[0, 1], &[])?;
        assert_eq!(aligned[0].levels, [850.]);
        assert_eq!(aligned[1].levels, [850.]);
        Ok(())
    }

    #[test]
    fn static_reference_cannot_be_used_as_a_climatology() -> Result<()> {
        let mut c = catalog();
        let display = display_results(&shown(&c), &[0, 1], &[])?;
        let error = std::mem::take(&mut c)
            .climate_fields(&display)
            .err()
            .unwrap();
        assert!(error.to_string().contains("静的な場"));
        Ok(())
    }
}
