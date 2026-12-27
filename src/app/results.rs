//! セッションでは計算手順だけを共有し、格子は元データと同じく必要な面だけを読む。
use super::{Control, Effect, View, tr};
use crate::{
    analysis::Analysis,
    calc::{Names, Parsed, Plan, Symbol},
    commands,
    engine::processed::Processing,
    view::{Axis, Description, Mode, Pick},
};
use anyhow::{Context, Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

/// 名前は操作中のデータセットに属する。各結果の入力は計算時に確定するので、
/// 後から ans や同じ名前を使っても先に作った式の意味は変わらない。
#[derive(Default)]
pub(super) struct Results {
    pub named: BTreeMap<String, Arc<Field>>,
    latest: Option<Arc<Field>>,
    // 対話中は表示完了時に確定する。計算中に失敗・中止しても前の答えを残す。
    pub wait_for_frame: bool,
    pending: Option<(View, Option<String>, Arc<Field>)>,
}

impl Results {
    fn publish(&mut self, label: Option<String>, field: Arc<Field>) {
        if let Some(name) = label {
            self.named.insert(name, field.clone());
        }
        self.latest = Some(field);
    }

    pub(super) fn display(&mut self, view: &View) {
        if let Some((request, name, value)) = self.pending.take()
            && crate::engine::same_values(&request, view)
        {
            self.publish(name, value);
        }
    }

    pub(super) fn cancel(&mut self) {
        self.pending = None;
    }
}

pub(super) struct Field {
    plan: Arc<Plan>,
    result: usize,
    title: String,
    unit: String,
}

impl Control {
    pub(super) fn answer_key(&self) -> String {
        Names::new(&self.original, self.config.index_base).current_key()
    }

    pub(super) fn name_hint(&self, name: &str) -> String {
        let Some(f) = &self.results.latest else {
            return String::new();
        };
        let warning = if self.results.named.contains_key(name.trim()) {
            tr(
                self.english(),
                "同名の結果を更新　",
                "Replace existing name   ",
            )
        } else {
            String::new()
        };
        format!("{warning}{}   {}   {}", self.answer_key(), f.title, f.unit)
    }

    pub(super) fn can_name_result(&self) -> bool {
        self.results.latest.is_some()
    }

    pub(super) fn result_items(&self) -> Vec<(String, String)> {
        let mut items = Vec::new();
        if let Some(f) = &self.results.latest {
            let label = tr(self.english(), "直近の計算", "Last calculation");
            items.push((
                self.answer_key(),
                format!("{label}   {}   {}", f.title, f.unit),
            ));
        }
        for (name, saved) in &self.results.named {
            items.push((name.clone(), saved.unit.clone()));
        }
        items
    }

    pub(super) fn named_result(&self, name: &str) -> bool {
        self.results.named.contains_key(name)
            || self.can_name_result() && name.starts_with("ans") && self.answer_key() == name
    }

    fn import_result(&self, plan: &mut Plan, key: &str) -> Result<usize> {
        let explicit = self.results.named.get(key);
        let field = explicit
            .or_else(|| {
                self.results
                    .latest
                    .as_ref()
                    .filter(|_| key == self.answer_key())
            })
            .context("計算結果の参照元を確認してください")?;
        let id = plan.import(&field.plan, field.result)?;
        if explicit.is_some() && field.title != key {
            plan.named(id, key)
        } else {
            Ok(id)
        }
    }

    /// 追加したファイルの同名変数は本来の名前で、以前の計算結果は空いている名前で参照する。
    pub(super) fn resolve_result_names(&mut self) {
        if self.results.named.is_empty() {
            return;
        }
        let names = Names::new(&self.original, self.config.index_base);
        let conflicts = self
            .results
            .named
            .keys()
            .filter(|n| !names.available(n))
            .cloned()
            .collect::<Vec<_>>();
        if conflicts.is_empty() {
            return;
        }
        let mut changes = Vec::new();
        let saved = &mut self.results.named;
        for old in conflicts {
            let mut new = format!("{old}_");
            while saved.contains_key(&new) || !names.available(&new) {
                new.push('_');
            }
            changes.push(format!("{old} → {new}"));
            let value = saved.remove(&old).unwrap();
            saved.insert(new, value);
        }
        self.notice = format!(
            "{}   {}",
            tr(
                self.english(),
                "入力変数と重なった名前を変更しました",
                "Renamed results matching input variables"
            ),
            changes.join(", ")
        );
    }
}

/// 表示の座標・配色と、各格子で行う計算を別々に組み立てる。
pub(super) struct Build {
    pub view: View,
    pub plan: Plan,
}

impl Build {
    pub(super) fn projected(&self, original: &Description) -> Result<Description> {
        let mut info = original.clone();
        self.plan.project(&mut info)?;
        Ok(info)
    }
    pub(super) fn reduce(&mut self, axis: Axis) {
        let pick = &mut self.view.picks[axis as usize];
        *pick = match axis {
            Axis::Time | Axis::Z => None,
            Axis::Lon | Axis::Lat => pick.map(|p| Pick::Point(p.first())),
        };
        self.view.zoom[axis as usize] = None;
    }
    /// 主変数と等値線で共有する計算は1回だけ残す。古い式に依存しない
    /// 新しい式を何回入力しても、計算の段数や送信量が増え続けることはない。
    pub(super) fn finish(mut self) -> Result<View> {
        let mut plan = Plan::new(self.plan.raw);
        plan.origin = if self.view.var < self.plan.raw {
            self.view.var
        } else {
            self.plan.origin
        };
        plan.when = self.plan.when;
        plan.level = self.plan.level;
        plan.period = self.plan.period;
        let v = &mut self.view;
        v.var = plan.import(&self.plan, v.var)?;
        if let Some(contour) = v.overlay {
            let layer = plan.import(&self.plan, contour)?;
            ensure!(
                v.var != layer,
                "塗り分けとは別の変数を等値線に選んでください"
            );
            v.overlay = Some(layer);
        }
        if let Some([u, w]) = v.wind {
            v.wind = Some([plan.import(&self.plan, u)?, plan.import(&self.plan, w)?]);
        }
        v.shared.clear();
        v.analysis = if plan.len() == plan.raw {
            Analysis::None
        } else {
            Analysis::Computed(Arc::new(plan))
        };
        Ok(self.view)
    }
}

impl Control {
    /// 単独の解析は描画時に評価する。後から加える処理の入力にするときだけ、
    /// 先に解析を終えた場として扱う（例：勾配の大きさを求めてから平滑化）。
    pub(super) fn has_unstaged_analysis(&self) -> bool {
        self.view.analysis != Analysis::None && !self.view.analysis.projected()
    }

    pub(super) fn has_result(&self) -> bool {
        let v = &self.view;
        v.analysis != Analysis::None
            || v.filters.active()
            || v.op != crate::view::Operation::Raw
            || v.resample.is_some()
    }

    /// 単独表示時の実行順は数式 → リサンプリング → 気候値 → フィルター
    /// → 微積分。新たな演算を参照元の後ろに置き、前段の入力範囲を固定する。
    pub(super) fn capture(&self, src: &View) -> Result<Build> {
        let mut v = src.clone();
        let mut plan = src
            .analysis
            .plan()
            .map_or_else(|| Plan::new(self.original.fields.len()), |p| (**p).clone());
        let m = self.m();
        if src.var < plan.raw {
            plan.origin = src.var;
        }
        plan.when = m
            .times
            .get(self.view.t)
            .copied()
            .or(plan.when)
            .or_else(|| src.analysis.formula()?.when);
        plan.level = m
            .levels
            .get(self.view.z)
            .copied()
            .or(plan.level)
            .or_else(|| src.analysis.formula()?.level);
        plan.period = self.selected_period().or(plan.period);
        if let Some(f) = src.analysis.formula() {
            v.var = plan.formula(f.clone())?;
        }
        if let Some(process) = Processing::from_view(src, m) {
            // 表示済みの各層だけを処理に含める。後から重ねた場は独立に評価する。
            v.var = plan.process(v.var, process.clone())?;
            if let Some(i) = v.overlay
                && self.view.overlay == Some(i)
            {
                v.overlay = Some(plan.process(i, process.clone())?);
            }
            if let Some([u, w]) = v.wind
                && self.view.wind == v.wind
            {
                v.wind = Some([
                    plan.process(u, process.clone())?,
                    plan.process(w, process.clone())?,
                ]);
            }
            let partner = match &mut v.analysis {
                Analysis::Convergence(n) | Analysis::Divergence(n) | Analysis::Curl(n) => Some(n),
                _ => None,
            };
            if let Some(n) = partner {
                *n = plan.process(*n, process)?;
            }

            v.resample = None;
            v.resample_input = None;
            v.filters = Default::default();
            v.op = Default::default();
        }
        if !src.analysis.projected() {
            v.var = plan.analyze(v.var, &v, m)?;
        }
        v.analysis = Analysis::None;
        let mut build = Build { view: v, plan };
        if let Some(a) = src.analysis.axis() {
            build.reduce(a);
        }
        Ok(build)
    }

    /// 名前の追加ではデータを読まず、表示中の図も変更しない。
    pub(super) fn name_result(&mut self, name: &str) -> Result<Effect> {
        let name = name.trim();
        let last = self
            .results
            .latest
            .clone()
            .context("先に解析または数式で計算してください")?;
        let names = Names::new(&self.original, self.config.index_base);
        ensure!(
            names.available(name),
            "入力変数・定数・関数・予約名と重ならない変数名を指定してください（例 hadv）"
        );
        let updated = self.results.named.insert(name.to_owned(), last).is_some();
        self.panels.clear();
        let status = if updated {
            tr(self.english(), "計算結果を更新しました", "Updated result")
        } else {
            tr(self.english(), "計算結果に名前を付けました", "Named result")
        };
        self.notice = format!("{status}   {name}");
        Ok(Effect::Idle)
    }

    /// 計算で生成した場だけを登録する。主変数の切替、描画、履歴移動は対象外。
    pub(super) fn record_calculation(
        &mut self,
        label: Option<String>,
        overlay: bool,
    ) -> Result<()> {
        let target = |v: &View| {
            if overlay {
                v.overlay.context("計算結果の参照元を確認してください")
            } else {
                Ok(v.var)
            }
        };
        let view = &self.view;
        let processed = view.filters.active()
            || view.op != crate::view::Operation::Raw
            || view.resample.is_some();
        // 複数段の計算はすでに入力が確定している。名前を付けるためだけに
        // 式を組み立て直したり、格子データを複製したりしない。
        let (plan, result) = if let Some(plan) = view.analysis.plan().filter(|_| !processed) {
            (plan.clone(), target(view)?)
        } else {
            let build = self.capture(view)?;
            (Arc::new(build.plan), target(&build.view)?)
        };
        if !plan.derived(result) {
            return Ok(());
        }
        let mut projected;
        let output = if view.analysis.projected() && !processed {
            &self.info.fields[target(view)?]
        } else {
            projected = (*self.original).clone();
            plan.project(&mut projected)?;
            &projected.fields[result]
        };
        let unit = crate::units::display(&output.units);
        let field = Arc::new(Field {
            plan,
            result,
            title: output.name.clone(),
            unit: if unit.is_empty() {
                unit
            } else {
                format!("[{unit}]")
            },
        });
        let label =
            label.filter(|name| Names::new(&self.original, self.config.index_base).available(name));
        if self.results.wait_for_frame {
            self.results.pending = Some((self.view.clone(), label, field));
        } else {
            self.results.publish(label, field);
        }
        Ok(())
    }

    pub(super) fn calculated(&mut self, effect: Effect) -> Result<Effect> {
        if matches!(effect, Effect::Draw) {
            self.record_calculation(None, false)?;
        }
        Ok(effect)
    }

    pub(super) fn result_names(&self) -> Names {
        let mut names = Names::new(&self.original, self.config.index_base);
        for (i, (key, _)) in self.result_items().into_iter().enumerate() {
            names.entries.insert(key, Symbol::Field(names.count + i));
        }
        names
    }
    /// 仮の結果番号は入力中だけ有効。必要な演算を取り込んだ後、式の参照を実際の番号に固定する。
    pub(super) fn bind_results(
        &self,
        mut parsed: Parsed,
        names: &mut Names,
        overlay: bool,
    ) -> Result<(Build, Parsed, Description)> {
        let mut build = if overlay && self.editing_formula_layer() {
            self.capture(&self.draft)?
        } else {
            self.capture(&self.view)?
        };
        let mut map = std::collections::BTreeMap::new();
        let items = self.result_items();
        for id in parsed
            .tree
            .fields()
            .into_iter()
            .filter(|&id| id >= names.count)
        {
            let index = id - names.count;
            let key = &items
                .get(index)
                .context("計算結果の参照元を確認してください")?
                .0;
            let actual = self.import_result(&mut build.plan, key)?;
            map.insert(id, actual);
        }
        parsed.map_inputs(&|id| map.get(&id).copied().unwrap_or(id));
        names.entries.retain(|_, symbol| {
            if let Symbol::Field(n) = symbol
                && *n >= names.count
            {
                let Some(actual) = map.get(n) else {
                    return false;
                };
                *n = *actual;
            }
            true
        });
        let meta = build.projected(&self.original)?;
        Ok((build, parsed, meta))
    }

    pub(super) fn editing_formula_layer(&self) -> bool {
        self.panels.iter().any(|p| p.id == super::Menu::ContourVar)
            && self.panels.last().is_some_and(|p| p.formula_overlay())
    }
    pub(super) fn commit_build(&mut self, build: Build, keep_style: bool) -> Result<Effect> {
        let mut v = build.finish()?;
        if !keep_style {
            v.transform = Default::default();
            v.palette = None;
            v.levels = None;
            v.exact_range = false;
            v.all_levels = false;
            if v.mode == Mode::Wind {
                v.mode = Mode::Fill
            }
        }
        self.draft = v;
        self.accept_result(false)
    }
    pub(super) fn result_fields(&self, v: &mut View) -> Result<Description> {
        let mut info = (*self.original).clone();
        let ids = v.layers();
        if let Analysis::Computed(p) = &mut v.analysis {
            let costs = p.project(&mut info)?;
            Arc::make_mut(p).input_planes =
                ids.iter().fold(0usize, |n, &i| n.saturating_add(costs[i]));
        }
        Ok(info)
    }
    pub(super) fn accept_result(&mut self, confirmed: bool) -> Result<Effect> {
        let mut v = self.draft.clone();
        let mut info = self.result_fields(&mut v)?;
        let ids = v.layers();
        if v.wind.is_some() && v.mode != Mode::Wind {
            ensure!(
                v.wind_kinds().is_some(),
                "風のベクトルは地図または鉛直断面で表示できます"
            );
        }
        let main = &info.fields[v.var];
        let interpolate = ids
            .iter()
            .any(|&k| !crate::catalog::same_grid(main, &info.fields[k]));
        if interpolate && !confirmed {
            self.request_interpolation(&info.fields, &ids);
            return Ok(Effect::Idle);
        }
        if ids.len() > 1
            && ids
                .iter()
                .any(|&i| !crate::catalog::compatible(main, &info.fields[i]))
        {
            info.fields = crate::catalog::display_results(&info.fields, &ids, &ids)?;
            v.shared = ids;
        }
        if let Some([u, w]) = v.wind {
            ensure!(
                v.vectors_match(&info.fields[u], &info.fields[w]),
                self.wind_pair_hint()
            );
        }
        let effect = self.place_result(v, info)?;
        if let Some(formula) = self.draft_formula.take() {
            let id = if formula.overlay {
                self.view.overlay
            } else {
                Some(self.view.var)
            };
            if id.is_some_and(|id| self.info.fields[id].name == formula.title) {
                self.record_calculation(formula.label, formula.overlay)?;
            }
        }
        Ok(effect)
    }
    // 同じ年月日・気圧面を引き継ぐ。積分で消えた軸の範囲を重ねた変数に適用しない。
    fn place_result(&mut self, mut v: View, mut info: Description) -> Result<Effect> {
        let old = &self.view;
        let before = self.m();
        let next = &info.fields[v.var];
        let plan = old.analysis.plan().or_else(|| v.analysis.plan());
        let prev = old.analysis.formula();
        let window = self
            .selected_period()
            .or_else(|| before.times.is_empty().then(|| plan?.period).flatten());
        v.time_limits = None;
        if let Some([a, b]) = window
            && !next.times.is_empty()
        {
            let lo = next.times.partition_point(|t| *t < a);
            let hi = next.times.partition_point(|t| *t <= b);
            ensure!(lo < hi, "指定期間に共通する時刻がありません");
            if lo > 0 || hi < next.nt() {
                v.time_limits = Some([lo, hi - 1]);
                info.limit(&v)?;
            }
        }
        let m = &info.fields[v.var];
        let same = crate::catalog::same_grid(before, m);
        let find = |axis, n| match axis {
            Axis::Time => before
                .times
                .get(n)
                .and_then(|t| m.times.binary_search(t).ok()),
            Axis::Z => before
                .levels
                .get(n)
                .and_then(|z| m.levels.iter().position(|x| x == z)),
            _ => same.then_some(n),
        };
        v.t = find(Axis::Time, old.t)
            .or_else(|| {
                m.times
                    .binary_search(&plan.and_then(|p| p.when).or_else(|| prev?.when)?)
                    .ok()
            })
            .unwrap_or(0);
        v.z = find(Axis::Z, old.z)
            .or_else(|| {
                let z = plan.and_then(|p| p.level).or_else(|| prev?.level)?;
                m.levels.iter().position(|&n| n == z)
            })
            .unwrap_or(0);
        for a in Axis::ALL {
            let i = a as usize;
            if let Some(p) = v.picks[i] {
                v.picks[i] = match p {
                    Pick::Point(j) => find(a, j).map(Pick::Point),
                    Pick::Mean(x, y) => find(a, x).zip(find(a, y)).map(|(a, b)| Pick::Mean(a, b)),
                };
            }
            if match a {
                Axis::Time => before.times != m.times,
                Axis::Z => before.levels != m.levels,
                _ => !same,
            } {
                v.zoom[i] = None;
            }
        }
        if v.varies(Axis::Z) && m.levels.is_empty()
            || v.varies(Axis::Time) && m.times.is_empty()
            || !same && !v.map()
        {
            v.axes = [Axis::Lon, Axis::Lat];
            v.series = false;
            v.picks = [None; 4];
            v.zoom = [None; 4];
        }
        v.ref_axis = None;
        v.restored_scale = None;
        v.range_at = Some(v.t);
        self.normalize_range_link(old, &mut v);
        crate::units::validate(m, &v)?;
        let n = commands::positions(&v, m, Axis::Time);
        let changed = before.times != m.times;
        if changed {
            self.reset_playback(n)
        }
        self.colors = Default::default();
        self.info = Arc::new(info);
        self.view = v;
        self.draft = self.view.clone();
        self.chosen = true;
        self.inspect = None;
        self.anchor = None;
        self.panels.clear();
        self.map = None;
        Ok(Effect::Draw)
    }

    fn request_interpolation(&mut self, fields: &[crate::model::Meta], ids: &[usize]) {
        use super::{Menu, Operation, panel::Panel};
        let en = self.english();
        let mut page = Panel::list(
            Menu::Common,
            &tr(en, "水平格子を合わせますか？", "Match horizontal grids?"),
            vec![
                (
                    tr(
                        en,
                        "主変数の格子に双線形補間",
                        "Interpolate to the main grid (bilinear)",
                    ),
                    Operation::Accept(true),
                ),
                (
                    tr(en, "補間せずに戻る", "Back without interpolating"),
                    Operation::Back,
                ),
            ],
        );
        let m = &fields[ids[0]];
        page.hint = format!(
            "{} → {}  {} × {}",
            ids[1..]
                .iter()
                .map(|&i| fields[i].name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            m.name,
            m.nx(),
            m.ny()
        );
        self.panels.push(page);
    }
}

impl Control {
    pub(super) fn use_result(&mut self, name: &str, overlay: bool) -> Result<Effect> {
        if overlay {
            ensure!(!self.view.series, "時系列では重ね描きできません");
        }
        let editing = self.editing_layer();
        let mut build = self.capture(if editing { &self.draft } else { &self.view })?;
        let id = self.import_result(&mut build.plan, name)?;
        if overlay {
            ensure!(
                build.view.mode != Mode::Lines,
                "等値線を重ねるには主変数を塗り分けにしてください"
            );
            build.view.overlay = Some(id);
        } else {
            build.view.var = id;
            if build.view.overlay == Some(id) {
                build.view.overlay = None
            }
            if build.view.mode == Mode::Wind {
                build.view.mode = Mode::Fill
            }
            build.view.transform = Default::default();
            build.view.palette = None;
            build.view.levels = None;
        }
        if editing {
            self.edit_result(build, false)
        } else {
            self.commit_build(build, overlay)
        }
    }

    pub(super) fn edit_result(&mut self, build: Build, formula: bool) -> Result<Effect> {
        self.draft = build.finish()?;
        if formula {
            self.panels.pop();
        }
        self.panels.pop();
        self.panels.pop();
        let mut page = self.menu(super::Menu::Build);
        page.select_footer();
        self.panels.push(page);
        Ok(Effect::Idle)
    }
}

impl Control {
    pub(super) fn component_form(&self, verb: &'static str) -> super::panel::Panel {
        let en = self.english();
        let title = match verb {
            "curl" => tr(en, "回転", "Curl"),
            "divergence" => tr(en, "発散", "Divergence"),
            "convergence" => tr(en, "収束", "Convergence"),
            _ => tr(en, "水平ベクトル", "Horizontal vectors"),
        };
        let names = self
            .result_items()
            .into_iter()
            .map(|x| x.0)
            .collect::<Vec<_>>()
            .join(", ");
        super::panel::Panel::form(
            super::Menu::Components(verb),
            &title,
            &format!("{}  {names}", tr(en, "計算結果", "Results")),
            vec![
                (&tr(en, "東向き成分", "Eastward"), String::new()),
                (&tr(en, "北向き成分", "Northward"), String::new()),
            ],
        )
    }

    /// ベクトルの向きは変数名から推測せず、明示された東向き・北向きの順に使う。
    pub(super) fn component_command(&mut self, verb: &str, values: &[String]) -> Result<Effect> {
        let [x, y] = values else {
            anyhow::bail!("東西風と南北風の変数名を指定してください")
        };
        let drawing = verb == "wind";
        let editing = drawing && self.panels.iter().any(|p| p.id == super::Menu::WindVar);
        let mut build = self.capture(if editing { &self.draft } else { &self.view })?;
        let names = self.result_names();
        let mut component = |name: &str| -> Result<usize> {
            let name = name.trim();
            let Some(Symbol::Field(i)) = names.entries.get(name) else {
                anyhow::bail!("変数 {name} を一意に特定できません");
            };
            if *i < names.count {
                return Ok(*i);
            }
            self.import_result(&mut build.plan, name)
        };
        let (u, v) = (component(x)?, component(y)?);
        let info = build.projected(&self.original)?;
        let (a, b) = (&info.fields[u], &info.fields[v]);
        ensure!(u != v, "同じ変数を重複して指定できません");
        ensure!(
            crate::catalog::wind_pair(a, b)
                || ((build.plan.derived(u) && build.plan.derived(v))
                    && crate::analysis::stage::same_components(a, b)),
            "2 成分の格子・時刻・層・単位をそろえてください"
        );
        if drawing {
            ensure!(
                build.view.map(),
                "計算した水平ベクトルは地図でのみ重ねられます"
            );
            build.view.wind = Some([u, v]);
            if build.view.mode == Mode::Wind {
                build.view.var = u;
            }
            if editing {
                return self.edit_result(build, true);
            }
        } else {
            let analysis = match verb {
                "convergence" => Analysis::Convergence(v),
                "divergence" => Analysis::Divergence(v),
                "curl" => Analysis::Curl(v),
                _ => anyhow::bail!("風の演算を選んでください"),
            };
            let op = View {
                var: u,
                analysis,
                ..Default::default()
            };
            build.view.var = build.plan.analyze(u, &op, a)?;
            build.view.wind = None;
        }
        let effect = self.commit_build(build, drawing)?;
        if drawing {
            Ok(effect)
        } else {
            self.calculated(effect)
        }
    }
}
