//! 入力時の名前の解釈と、計算結果への表示の切替を端末・画面で共用する。
use super::{Control, Effect, View, tr};
use crate::{
    analysis::Analysis,
    calc::{Formula, Names, Parsed},
    commands,
    view::{Axis, Mode, Pick},
};
use anyhow::{Result, ensure};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Calculation {
    Formula(String, Parsed, usize, bool),
    Advection(super::advection::Choice),
}

/// 重ね描きの編集を確定するまで、式を入力しただけでは ans を更新しない。
pub(super) struct DraftFormula {
    pub title: String,
    pub label: Option<String>,
    pub overlay: bool,
}

impl Control {
    pub(super) fn formula_text(&self) -> &str {
        // 移流の内部的な変数番号を入力式として見せない。
        self.view
            .analysis
            .formula()
            .filter(|f| !f.is_advection())
            .map_or("", |f| f.text.as_str())
    }
    pub(super) fn formula_preview(&self, input: &str, overlay: bool) -> Result<String> {
        let mut names = self.result_names();
        let mut p = names.parse(input)?;
        let mut description = None;
        if p.tree.fields().iter().any(|&i| i >= names.count) {
            let (_, resolved, info) = self.bind_results(p, &mut names, overlay)?;
            description = Some(info);
            p = resolved;
        }
        let fields = &description.as_ref().unwrap_or(&self.original).fields;
        let mut text = p.tree.display(fields);
        let missing = p.tree.pending();
        if missing.is_empty() {
            let unit = p.unit(fields)?;
            if !unit.is_empty() {
                text.push_str(&format!("  [{}]", crate::units::display(&unit)));
            }
        } else {
            text.push_str(&format!(
                "  ·  {}  {}",
                tr(self.english(), "追加", "Load"),
                missing.join(", ")
            ));
        }
        Ok(text)
    }
    pub(super) fn formula_command(&mut self, input: &str) -> Result<Effect> {
        self.formula_for(input, false)
    }
    pub(super) fn formula_for(&mut self, input: &str, overlay: bool) -> Result<Effect> {
        if overlay {
            ensure!(
                self.chosen && !self.view.series,
                "時系列では重ね描きできません"
            );
            ensure!(
                self.view.mode != Mode::Lines,
                "等値線を重ねるには主変数を塗り分けにしてください"
            );
        }
        if input == "off" && !overlay {
            return self.clear_formula();
        }
        let names = self.result_names();
        let parsed = names.parse(input)?;
        let pending = parsed.tree.pending();
        if !pending.is_empty() {
            return Ok(Effect::Calculate(
                pending,
                Box::new(Calculation::Formula(
                    input.into(),
                    parsed,
                    names.count,
                    overlay,
                )),
            ));
        }
        self.show_formula(input, parsed, names, overlay)
    }
    pub(super) fn resume_calculation(&mut self, task: Calculation) -> Result<Effect> {
        match task {
            Calculation::Advection(choice) => self.apply_advection(choice, false),
            Calculation::Formula(text, mut parsed, raw, overlay) => {
                let names = self.result_names();
                parsed.map_inputs(&|k| if k >= raw { names.count + (k - raw) } else { k });
                parsed.resolve(&names)?;
                ensure!(
                    names.parse(&text)? == parsed,
                    "読込後に変数名の解釈が変わりました。* で積を明示してください"
                );
                self.show_formula(&text, parsed, names, overlay)
            }
        }
    }
    pub(super) fn show_formula(
        &mut self,
        input: &str,
        parsed: Parsed,
        mut names: Names,
        overlay: bool,
    ) -> Result<Effect> {
        ensure!(
            !self.info.fields.is_empty(),
            "数式には少なくとも1つの変数が必要です"
        );
        let current = self
            .m()
            .times
            .get(self.view.t)
            .copied()
            .or_else(|| self.view.analysis.formula()?.when);
        let label = parsed.label.clone();
        if overlay || parsed.tree.fields().iter().any(|&i| i >= names.count) {
            let (mut build, parsed, info) = self.bind_results(parsed, &mut names, overlay)?;
            let mut f = Formula::bind(input, &parsed, &names, &info.fields, current)?;
            let spec = Arc::make_mut(&mut f);
            spec.inherit_sign(&parsed.tree, &build.plan);
            spec.period = self.selected_period();
            spec.level = self.m().levels.get(self.view.z).copied();
            let title = f.title.clone();
            let id = build.plan.formula(f)?;
            if overlay {
                build.view.overlay = Some(id)
            } else {
                build.view.var = id;
            }
            self.draft_formula = Some(DraftFormula {
                title,
                label,
                overlay,
            });
            if overlay && self.editing_formula_layer() {
                return self.edit_result(build, true);
            }
            let effect = self.commit_build(build, overlay);
            if effect.is_err() {
                self.draft_formula = None
            }
            return effect;
        }
        let mut spec = Formula::bind(input, &parsed, &names, &self.original.fields, current)?;
        let f = Arc::make_mut(&mut spec);
        f.level = self
            .m()
            .levels
            .get(self.view.z)
            .copied()
            .or_else(|| self.view.analysis.formula()?.level);
        f.period = if self.chosen {
            self.selected_period()
        } else {
            f.ids
                .iter()
                .find_map(|&id| self.original.initial_periods.get(id).copied().flatten())
        };
        let result = self.switch_calculation(Analysis::Formula(spec))?;
        self.record_calculation(label, false)?;
        Ok(result)
    }
    pub(super) fn clear_formula(&mut self) -> Result<Effect> {
        if self.view.analysis.plan().is_some() {
            let mut v = self.view.clone();
            v.var = v.analysis.plan().unwrap().origin;
            v.analysis = Analysis::None;
            v.overlay = None;
            v.wind = None;
            v.transform = Default::default();
            v.shared.clear();
            v.levels = None;
            v.palette = None;
            v.mode = if v.series { Mode::Lines } else { Mode::Fill };
            self.draft = v;
            return self.accept_result(true);
        }
        ensure!(
            self.view.analysis.formula().is_some(),
            "数式または移流の計算は実行されていません"
        );
        self.switch_calculation(Analysis::None)
    }

    /// 表示中の番号は元の変数内の位置とは限らない。引き継ぐときは必ず座標で探す。
    pub(super) fn selected_period(&self) -> Option<[crate::time::Stamp; 2]> {
        let times = &self.m().times;
        if times.is_empty() {
            return self
                .view
                .analysis
                .formula()
                .and_then(|f| f.period)
                .or_else(|| self.view.analysis.plan()?.period);
        }
        self.view.time_limits?;
        Some([*times.first()?, *times.last()?])
    }
    pub(super) fn switch_calculation(&mut self, analysis: Analysis) -> Result<Effect> {
        let old = &self.view;
        let before = self.m();
        let mut view = View {
            analysis,
            var: old.original_var(),
            shared: vec![],
            wind: None,
            overlay: None,
            transform: Default::default(),
            palette: None,
            levels: None,
            exact_range: false,
            all_levels: false,
            restored_scale: None,
            time_limits: None,
            ref_axis: None,
            ..old.clone()
        };
        if !self.chosen
            && let Some(f) = view.analysis.formula()
        {
            view.var = f.ids[0];
            view.baseline = self.config.baseline;
            view.smooth = self.config.smooth;
            view.grid = self.config.grid;
        }
        if view.mode == Mode::Wind {
            view.mode = Mode::Fill
        }
        if let Some(a) = old.analysis.axis() {
            view.picks[a as usize] = None;
        }
        let mut info = (*self.original).clone();
        if let Analysis::Formula(f) = &mut view.analysis {
            Arc::make_mut(f).input_planes = f.project(&mut info, view.var)?;
        }
        let result = &info.fields[view.var];
        if result.times.is_empty() {
            view.resample = None;
            view.resample_input = None;
            view.op = Default::default();
            view.filters.time = None;
        }
        if view.resample.is_some() {
            info.resample(&view)?;
        }
        let m = &info.fields[view.var];
        let window = if self.chosen {
            self.selected_period()
        } else {
            view.analysis.formula().and_then(|f| f.period)
        };
        if let Some([start, end]) = window
            && !m.times.is_empty()
        {
            let lo = m.times.partition_point(|t| *t < start);
            let hi = m.times.partition_point(|t| *t <= end);
            ensure!(lo < hi, "指定期間に共通する時刻がありません");
            if lo > 0 || hi < m.nt() {
                view.time_limits = Some([lo, hi - 1]);
                info.limit(&view)?;
            }
        }
        let m = &info.fields[view.var];
        let same_grid = crate::catalog::same_grid(before, m);
        let time = |i| {
            before
                .times
                .get(i)
                .and_then(|t| m.times.binary_search(t).ok())
        };
        let level = |i| {
            before
                .levels
                .get(i)
                .and_then(|z| m.levels.iter().position(|x| x == z))
        };
        view.t = time(old.t)
            .or_else(|| m.times.binary_search(&old.analysis.formula()?.when?).ok())
            .unwrap_or(0);
        view.z = level(old.z)
            .or_else(|| {
                let target = old.analysis.formula()?.level?;
                m.levels.iter().position(|&z| z == target)
            })
            .unwrap_or(0);
        for a in Axis::ALL {
            let i = a as usize;
            let find = |n| match a {
                Axis::Time => time(n),
                Axis::Z => level(n),
                _ => same_grid.then_some(n),
            };
            if let Some(pick) = view.picks[i] {
                view.picks[i] = match pick {
                    Pick::Point(n) => find(n).map(Pick::Point),
                    Pick::Mean(x, y) => find(x).zip(find(y)).map(|(a, b)| Pick::Mean(a, b)),
                };
            }
            if match a {
                Axis::Time => before.times != m.times,
                Axis::Z => before.levels != m.levels,
                _ => !same_grid,
            } {
                view.zoom[i] = None;
            }
        }
        let lost_axis = view.varies(Axis::Time) && m.times.is_empty()
            || view.varies(Axis::Z) && m.levels.is_empty()
            || !same_grid && !view.map();
        if lost_axis {
            view.axes = [Axis::Lon, Axis::Lat];
            view.series = false;
            view.mode = Mode::Fill;
            view.picks = [None; 4];
            view.zoom = [None; 4];
        }
        view.range_at = Some(view.t);
        self.normalize_range_link(old, &mut view);
        crate::units::validate(m, &view)?;
        let count = commands::positions(&view, m, Axis::Time);
        self.info = Arc::new(info);
        self.chosen = true;
        self.reset_playback(count);
        self.view = view;
        self.draft = self.view.clone();
        self.colors = Default::default();
        self.inspect = None;
        self.anchor = None;
        self.map = None;
        self.panels.clear();
        Ok(Effect::Draw)
    }
}
