//! 元変数の番号は変えず、参照する計算結果だけを後ろに並べる。
//! 式・解析ごとに入力軸を確定し、その出力に対して次の処理の共通座標を取る。
use super::{Binary, Expr, Formula, HorizontalWind, Parsed, Unary};
use crate::{
    analysis::stage::Stage,
    engine::processed::Processing,
    model::Meta,
    time::Stamp,
    view::{Axis, Description, Pick, View, opened},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, ops::Range, sync::Arc};

// 保存図とSSHには再帰型を使わない。参照先は必ず既出の変数であることを確認する。
const MAX_STEPS: usize = 64;
const INVALID: &str = "計算結果の参照元を確認してください";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum Step {
    Formula(Arc<Formula>),
    Analysis {
        op: Stage,
        inputs: Vec<usize>,
        window: Option<[Stamp; 2]>,
    },
    Process(usize, Processing),
    /// 数式に通し直さず、座標・格子値・単位を保ったまま名前だけを付ける。
    Named(usize, String),
}

pub(super) fn named_meta(mut m: Meta, name: &str) -> Meta {
    m.moisture_difference = crate::color::moisture_difference(&m);
    m.name = name.to_owned();
    m.long_name.clear();
    m.title_italic.clear();
    m
}

impl Step {
    pub(super) fn inputs(&self) -> &[usize] {
        match self {
            Self::Formula(f) => &f.ids,
            Self::Analysis { inputs, .. } => inputs,
            Self::Process(i, _) | Self::Named(i, _) => std::slice::from_ref(i),
        }
    }
    fn move_ids(&mut self, map: impl Fn(usize) -> usize) {
        match self {
            Self::Formula(f) => Arc::make_mut(f).move_ids(map),
            Self::Analysis { inputs, .. } => {
                for n in inputs {
                    *n = map(*n);
                }
            }
            Self::Process(i, _) | Self::Named(i, _) => *i = map(*i),
        }
    }
    fn project(&self, fields: &[Meta]) -> Result<(Meta, usize)> {
        match self {
            Self::Formula(f) => {
                let (_, eval, result) = f.plan(fields)?;
                Ok((result, eval.input_planes()))
            }
            Self::Analysis { op, inputs, window } => {
                let meta = inputs
                    .iter()
                    .map(|&id| scoped(&fields[id], *window).map(|p| p.0))
                    .collect::<Result<Vec<_>>>()?;
                op.project(&meta)
            }
            Self::Process(id, op) => op.project(&fields[*id]),
            Self::Named(id, name) => Ok((named_meta(fields[*id].clone(), name), 1)),
        }
    }
}

pub(super) fn scoped(m: &Meta, period: Option<[Stamp; 2]>) -> Result<(Meta, Range<usize>)> {
    let Some([a, b]) = period else {
        return Ok((m.clone(), 0..m.nt()));
    };
    let span = m.times.partition_point(|t| *t < a)..m.times.partition_point(|t| *t <= b);
    ensure!(
        !span.is_empty() && m.times[span.start] == a && m.times[span.end - 1] == b,
        "指定期間に共通する時刻がありません"
    );
    let mut out = opened(m, span.clone());
    out.area.clone_from(&m.area);
    Ok((out, span))
}

impl Formula {
    pub(crate) fn is_advection(&self) -> bool {
        self.horizontal.is_some() || self.vertical.is_some()
    }
    /// 水平移流と鉛直移流の和も、直接求めた3次元移流と同じ発散色で示す。
    pub(crate) fn inherit_sign(&mut self, expr: &Expr, plan: &Plan) {
        fn signed(x: &Expr, plan: &Plan) -> bool {
            match x {
                Expr::Field(id) => plan.signed(*id),
                Expr::Unary(Unary::Neg, a) | Expr::Integral(_, _, _, a) => signed(a, plan),
                Expr::Binary(Binary::Add | Binary::Sub, a, b) => signed(a, plan) && signed(b, plan),
                _ => false,
            }
        }
        self.signed |= signed(expr, plan);
    }
    fn move_ids(&mut self, map: impl Fn(usize) -> usize) {
        if let Some(wind) = &mut self.horizontal {
            match wind {
                HorizontalWind::Both(pair) => *pair = pair.map(&map),
                HorizontalWind::Zonal(i) | HorizontalWind::Meridional(i) => *i = map(*i),
            }
        }
        for id in self
            .ids
            .iter_mut()
            .chain(self.bindings.values_mut())
            .chain(self.vertical.iter_mut())
        {
            *id = map(*id);
        }
    }
}

impl Parsed {
    pub(crate) fn map_inputs(&mut self, map: &impl Fn(usize) -> usize) {
        fn visit(x: &mut Expr, map: &impl Fn(usize) -> usize) {
            match x {
                Expr::Field(i) => *i = map(*i),
                Expr::Unary(_, x) | Expr::Diff(_, x) | Expr::Integral(_, _, _, x) => visit(x, map),
                Expr::Binary(_, x, y) => {
                    visit(x, map);
                    visit(y, map);
                }
                _ => {}
            }
        }
        visit(&mut self.tree, map)
    }
}

/// 表示した時点での一連の計算。元の値やファイルハンドルはここに含めない。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub(crate) raw: usize,
    pub(crate) origin: usize,
    pub(super) steps: Vec<Step>,
    pub(crate) when: Option<Stamp>,
    pub(crate) level: Option<f64>,
    pub(crate) period: Option<[Stamp; 2]>,
    pub(crate) input_planes: usize,
}

impl Plan {
    pub(crate) fn new(raw: usize) -> Self {
        Self {
            raw,
            origin: 0,
            steps: vec![],
            when: None,
            level: None,
            period: None,
            input_planes: 0,
        }
    }
    pub(crate) fn common_steps(&self, other: &Self) -> usize {
        if self.raw != other.raw {
            return 0;
        }
        self.steps
            .iter()
            .zip(&other.steps)
            .take_while(|(a, b)| a == b)
            .count()
    }
    pub(crate) fn starts_with(&self, formula: &Formula) -> bool {
        matches!(self.steps.first(),Some(Step::Formula(f)) if **f==*formula)
    }
    pub(crate) fn len(&self) -> usize {
        self.raw + self.steps.len()
    }
    pub(crate) fn derived(&self, id: usize) -> bool {
        id >= self.raw && id < self.len()
    }
    fn node(&self, id: usize) -> Option<&Step> {
        self.steps.get(id.checked_sub(self.raw)?)
    }
    fn push(&mut self, step: Step) -> Result<usize> {
        if let Some(i) = self.steps.iter().position(|s| *s == step) {
            return Ok(self.raw + i);
        }
        ensure!(
            self.steps.len() < MAX_STEPS,
            "計算の段数が多すぎます。途中の結果を保存して開き直してください"
        );
        ensure!(
            !step.inputs().is_empty() && step.inputs().iter().all(|&n| n < self.len()),
            "{INVALID}"
        );
        let i = self.len();
        self.steps.push(step);
        Ok(i)
    }
    pub(crate) fn formula(&mut self, f: Arc<Formula>) -> Result<usize> {
        self.push(Step::Formula(f))
    }
    pub(crate) fn process(&mut self, id: usize, op: Processing) -> Result<usize> {
        self.push(Step::Process(id, op))
    }
    pub(crate) fn named(&mut self, id: usize, name: &str) -> Result<usize> {
        let source = match self.node(id) {
            Some(Step::Named(i, _)) => *i,
            _ => id,
        };
        self.push(Step::Named(source, name.to_owned()))
    }
    pub(crate) fn analyze(&mut self, id: usize, v: &View, m: &Meta) -> Result<usize> {
        use crate::analysis::Analysis as A;
        let op = match v.analysis {
            A::None => return Ok(id),
            A::Mean(a) => Stage::Mean(a, v.pick(a)),
            A::Integral { axis, bounds } => Stage::Integral(axis, bounds),
            A::Gradient(a) => Stage::Gradient(a),
            A::GradMag => Stage::GradMag,
            A::Convergence(_) => Stage::Convergence,
            A::Divergence(_) => Stage::Divergence,
            A::Curl(_) => Stage::Curl,
            _ => anyhow::bail!(INVALID),
        };
        let mut inputs = vec![id];
        inputs.extend(v.analysis.partner());
        let window = if matches!(
            op,
            Stage::Mean(Axis::Time, _)
                | Stage::Gradient(Axis::Time)
                | Stage::Integral(Axis::Time, _)
        ) && v.time_limits.is_some()
        {
            m.times.first().zip(m.times.last()).map(|(&a, &b)| [a, b])
        } else {
            None
        };
        self.push(Step::Analysis { op, inputs, window })
    }
    /// 入力・保存図の検査でも、参照順を先に確かめてから各段階の座標を評価する。
    pub(crate) fn validate(&self, raw: usize) -> Result<()> {
        ensure!(
            self.raw == raw && self.origin < raw && self.steps.len() <= MAX_STEPS,
            "{INVALID}"
        );
        for (n, s) in self.steps.iter().enumerate() {
            ensure!(
                !s.inputs().is_empty() && s.inputs().iter().all(|&id| id < raw + n),
                "{INVALID}"
            );
        }
        Ok(())
    }
    /// 別名で保存した計算や前の表示から、必要な先行演算だけを取り込む。
    pub(crate) fn import(&mut self, other: &Self, id: usize) -> Result<usize> {
        ensure!(other.raw <= self.raw && id < other.len(), "{INVALID}");
        if id < other.raw {
            return Ok(id);
        }
        let needed = other.dependencies(id);
        let mut moved = vec![0; other.steps.len()];
        for (i, s) in other.steps.iter().enumerate() {
            if !needed.contains(&(other.raw + i)) {
                continue;
            }
            let mut step = s.clone();
            step.move_ids(|k| {
                if k < other.raw {
                    k
                } else {
                    moved[k - other.raw]
                }
            });
            moved[i] = self.push(step)?;
        }
        Ok(moved[id - other.raw])
    }
    fn dependencies(&self, id: usize) -> BTreeSet<usize> {
        let mut deps = BTreeSet::from([id]);
        for (i, s) in self.steps.iter().enumerate().rev() {
            if deps.contains(&(self.raw + i)) {
                deps.extend(s.inputs());
            }
        }
        deps
    }
    pub(crate) fn sources(&self, id: usize) -> Vec<usize> {
        self.dependencies(id)
            .into_iter()
            .filter(|&i| i < self.raw)
            .collect()
    }
    pub(crate) fn primary(&self, mut id: usize) -> usize {
        for _ in 0..self.steps.len() {
            match self.node(id).and_then(|s| s.inputs().first()) {
                Some(&n) => id = n,
                None => break,
            }
        }
        id
    }
    pub(crate) fn formula_at(&self, id: usize) -> Option<&Formula> {
        let mut i = id;
        while let Some(s) = self.node(i) {
            match s {
                Step::Formula(f) => return Some(f),
                Step::Analysis {
                    op: Stage::Integral(Axis::Time, _) | Stage::Mean(Axis::Time, _),
                    ..
                }
                | Step::Process(..) => return None,
                _ => i = *s.inputs().first().filter(|&&j| j < i)?,
            }
        }
        None
    }
    pub(crate) fn signed(&self, id: usize) -> bool {
        let mut current = id;
        while let Some(node) = self.node(current) {
            match node {
                Step::Formula(f) => return f.signed(),
                Step::Analysis {
                    op: Stage::GradMag, ..
                } => return false,
                Step::Analysis {
                    op: Stage::Integral(..) | Stage::Mean(..),
                    ..
                } => {}
                Step::Analysis { .. } => return true,
                Step::Process(_, p) if p.signed() => return true,
                Step::Process(..) | Step::Named(..) => {}
            }
            let Some(&prev) = node.inputs().first().filter(|&&k| k < current) else {
                return false;
            };
            current = prev;
        }
        false
    }
    pub(crate) fn includes_climate(&self) -> bool {
        self.steps
            .iter()
            .any(|s| matches!(s,Step::Process(_,op) if op.needs_reference()))
    }
    pub(crate) fn history(&self, id: usize, fields: &[Meta]) -> Vec<String> {
        self.dependencies(id)
            .into_iter()
            .filter_map(|j| {
                let m = fields.get(j)?;
                let s = self.node(j)?;
                let inputs = s
                    .inputs()
                    .iter()
                    .filter_map(|&n| fields.get(n))
                    .map(|m| m.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let label = match s {
                    Step::Formula(f) => f.export_operation(fields, usize::MAX),
                    Step::Analysis { op, window, .. } => match *op {
                        Stage::Mean(a, Pick::Mean(lo, hi)) => {
                            let (source, _) = scoped(fields.get(s.inputs()[0])?, *window).ok()?;
                            let values = a.coords(&source);
                            let unit = match a {
                                Axis::Time => "s since 1970-01-01",
                                Axis::Z => &source.z_unit,
                                Axis::Lon => "degrees_east",
                                Axis::Lat => "degrees_north",
                            };
                            format!(
                                "mean {} {}..{} {unit}",
                                a.name(),
                                values.get(lo)?,
                                values.get(hi)?
                            )
                        }
                        Stage::Integral(a, [lo, hi]) => {
                            let unit = match a {
                                Axis::Time => "s since 1970-01-01",
                                Axis::Z => &fields.get(s.inputs()[0])?.z_unit,
                                Axis::Lon => "degrees_east",
                                Axis::Lat => "degrees_north",
                            };
                            format!("integral {} {lo}..{hi} {unit}", a.name())
                        }
                        Stage::Gradient(a) => format!("gradient {}", a.name()),
                        Stage::GradMag => "gradient mag".into(),
                        _ => format!("{op:?}").to_ascii_lowercase(),
                    },
                    Step::Process(_, p) => p.history(),
                    Step::Named(..) => return Some(format!("{} = {inputs}", m.name)),
                };
                Some(format!("{} = {label} (inputs: {inputs})", m.name))
            })
            .collect()
    }

    pub(crate) fn project(&self, info: &mut Description) -> Result<Vec<usize>> {
        self.validate(info.fields.len())?;
        let mut costs = vec![1usize; self.raw];
        for step in &self.steps {
            let (result, n) = step.project(&info.fields)?;
            let mut source = String::new();
            let mut cost = 0usize;
            for &k in step.inputs() {
                if source.is_empty() {
                    source = info.sources.get(k).cloned().unwrap_or_default()
                }
                cost = cost.saturating_add(costs[k]);
            }
            let cost = if let Step::Formula(f) = step {
                if f.ids.iter().all(|&i| i < self.raw) {
                    n
                } else {
                    n.saturating_mul(step.inputs().iter().map(|&i| costs[i]).max().unwrap_or(1))
                }
            } else {
                n.saturating_mul(cost)
            };
            costs.push(cost);
            info.fields.push(result);
            info.sources.push(source);
        }
        Ok(costs)
    }
}

impl View {
    pub(crate) fn original_var(&self) -> usize {
        self.analysis
            .plan()
            .map_or(self.var, |p| p.primary(self.var))
    }
    // 追加で開いた元変数を計算結果より前に挿入。過去の式の名前を再解釈しない。
    pub(crate) fn rebase_results(&mut self, raw: usize) {
        let crate::analysis::Analysis::Computed(plan) = &mut self.analysis else {
            return;
        };
        let old = plan.raw;
        if raw <= old {
            return;
        }
        let map = |id| if id < old { id } else { raw + (id - old) };
        let p = Arc::make_mut(plan);
        for node in &mut p.steps {
            node.move_ids(map);
        }
        p.raw = raw;
        self.var = map(self.var);
        self.overlay = self.overlay.map(map);
        self.wind = self.wind.map(|pair| pair.map(map));
        for id in &mut self.shared {
            *id = map(*id)
        }
    }
}
