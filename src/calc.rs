//! 数式は入力時に変数へ束縛し、描画時に必要な面だけを計算する。
use crate::{model::Meta, view::Axis};
use anyhow::Result;
use std::collections::BTreeMap;

pub(crate) mod constants;
mod coords;
mod eval;
mod latex;
mod parser;
mod plan;
pub use plan::Plan;
mod quantity;
pub(crate) use quantity::MESSAGES as QUANTITY_MESSAGES;
pub(crate) use quantity::{pressure_integral_unit, vector_gradient_unit};

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Expr {
    Number(f64),
    Constant(&'static str),
    Field(usize),
    Pending(String),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Diff(Coord, Box<Expr>),
    Integral(Coord, String, String, Box<Expr>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unary {
    Neg,
    Abs,
    Sqrt,
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Exp,
    Ln,
    Log10,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coord {
    X,
    Y,
    Time,
    Level,
    Pressure,
    Height,
}
impl Coord {
    pub(crate) fn axis(self) -> Axis {
        match self {
            Self::X => Axis::Lon,
            Self::Y => Axis::Lat,
            Self::Time => Axis::Time,
            Self::Level | Self::Pressure | Self::Height => Axis::Z,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Symbol {
    Field(usize),
    Pending(String),
    Ambiguous,
}

#[derive(Default, Debug)]
pub(crate) struct Names {
    pub entries: BTreeMap<String, Symbol>,
    pub count: usize,
    pub base: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Parsed {
    pub label: Option<String>,
    pub tree: Expr,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Constant {
    pub name: &'static str,
    pub value: f64,
    pub unit: &'static str,
    pub aliases: &'static [&'static str],
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Convert {
    pub scale: f64,
    pub offset: f64,
}

mod source;
pub(crate) use source::Operands;

use crate::{catalog::Inventory, time::Stamp, view::Description};
use anyhow::{Context, ensure};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

impl Names {
    pub(crate) fn new(info: &Description, base: usize) -> Self {
        let mut names = Self {
            count: info.fields.len(),
            base,
            ..Default::default()
        };
        for (id, m) in info.fields.iter().enumerate() {
            names.add(&m.name, Symbol::Field(id));
        }
        if let Inventory::Dataset { vars, .. } = &info.inventory {
            for (key, name) in vars {
                let value = match names.entries.get(name) {
                    Some(s @ (Symbol::Field(_) | Symbol::Ambiguous)) => s.clone(),
                    _ => Symbol::Pending(key.clone()),
                };
                names.add(key, value.clone());
                names.add(name, value);
            }
        }
        // 気温記号 T は実変数 T がないときだけ、登録名または変数名 t と対応させる。
        if !names.entries.contains_key("T")
            && let Some(t) = names.entries.get("t").cloned()
        {
            names.add("T", t);
        }
        names
    }

    fn add(&mut self, name: &str, value: Symbol) {
        self.entries
            .entry(name.to_string())
            .and_modify(|s| {
                if *s != value {
                    *s = Symbol::Ambiguous;
                }
            })
            .or_insert(value);
    }

    pub(crate) fn current_key(&self) -> String {
        let mut key = "ans".to_owned();
        while self.entries.contains_key(&key) {
            key.push('_');
        }
        key
    }

    pub(crate) fn available(&self, name: &str) -> bool {
        parser::identifier(name)
            && !matches!(name, "ans" | "off" | "calc" | "where")
            && !(name.starts_with("ans_") && name == self.current_key())
            && !self.entries.contains_key(name)
            && constants::get(name).is_none()
            && !parser::callable(name)
    }

    pub(crate) fn parse(&self, input: &str) -> Result<Parsed> {
        ensure!(
            !input.chars().any(char::is_control),
            "数式は1行で入力してください"
        );
        parser::parse(input, self)
    }
}

impl Coord {
    fn name(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Time => "t",
            Self::Level => "lev",
            Self::Pressure => "p",
            Self::Height => "z",
        }
    }
}

impl Expr {
    /// 式の名前に依存せず、比湿の移流やその和を識別する。
    /// 水蒸気を一項に含むだけの量（湿潤静的エネルギーなど）には引き継がない。
    fn moisture_difference(&self, fields: &[Meta]) -> Option<bool> {
        use crate::color::{self, Kind};
        match self {
            Self::Field(i) => color::moisture_difference(&fields[*i]),
            Self::Integral(_, _, _, x) | Self::Unary(Unary::Neg, x) => {
                x.moisture_difference(fields)
            }
            Self::Diff(_, x) => x.moisture_difference(fields).map(|_| true),
            Self::Binary(op, a, b) => match (op, &**a, &**b) {
                (Binary::Mul | Binary::Div, x, Self::Number(_))
                | (Binary::Mul, Self::Number(_), x) => x.moisture_difference(fields),
                (Binary::Add | Binary::Sub, x, Self::Number(_))
                | (Binary::Add | Binary::Sub, Self::Number(_), x) => x
                    .moisture_difference(fields)
                    .map(|difference| difference || *op == Binary::Sub),
                (Binary::Add | Binary::Sub, x, y) => {
                    let left = x.moisture_difference(fields)?;
                    let right = y.moisture_difference(fields)?;
                    Some(*op == Binary::Sub || left || right)
                }
                (Binary::Mul, Self::Diff(_, x), Self::Field(i))
                | (Binary::Mul, Self::Field(i), Self::Diff(_, x))
                    if matches!(
                        color::classify(&fields[*i]),
                        Kind::U | Kind::V | Kind::Vertical
                    ) =>
                {
                    x.moisture_difference(fields).map(|_| true)
                }
                _ => None,
            },
            _ => None,
        }
    }

    fn visit(&self, f: &mut impl FnMut(&Expr)) {
        f(self);
        match self {
            Self::Unary(_, x) | Self::Diff(_, x) | Self::Integral(_, _, _, x) => x.visit(f),
            Self::Binary(_, x, y) => {
                x.visit(f);
                y.visit(f);
            }
            _ => {}
        }
    }

    pub(crate) fn fields(&self) -> Vec<usize> {
        let mut ids = vec![];
        self.visit(&mut |node| {
            if let Self::Field(i) = node
                && !ids.contains(i)
            {
                ids.push(*i)
            }
        });
        ids
    }

    pub(crate) fn pending(&self) -> Vec<String> {
        let mut names = vec![];
        self.visit(&mut |node| {
            if let Self::Pending(s) = node
                && !names.contains(s)
            {
                names.push(s.clone())
            }
        });
        names
    }

    /// 分解した隣接積を明示して、入力欄でも図でもどの変数を使うか分かるようにする。
    pub(crate) fn display(&self, fields: &[Meta]) -> String {
        self.format(fields, 0)
    }
    fn format(&self, fields: &[Meta], min: u8) -> String {
        let (prec, text) = match self {
            Self::Number(x) => (if *x < 0. { 3 } else { 5 }, x.to_string()),
            Self::Constant(name) => (
                5,
                constants::get(name)
                    .and_then(|c| c.aliases.first())
                    .copied()
                    .unwrap_or(name)
                    .to_string(),
            ),
            Self::Field(i) => {
                let name = &fields[*i].name;
                // 先行する数式の自動名も、積などの中では一つの量として表示する。
                let expression = name.contains(['+', '-', '*', '/', '^']);
                (if expression { 0 } else { 5 }, name.clone())
            }
            Self::Pending(s) => (5, s.clone()),
            Self::Unary(Unary::Neg, x) => (3, format!("-{}", x.format(fields, 3))),
            Self::Unary(op, x) => (
                5,
                format!(
                    "{}({})",
                    format!("{op:?}").to_ascii_lowercase(),
                    x.format(fields, 0)
                ),
            ),
            Self::Binary(op, x, y) => {
                let (prec, s) = match op {
                    Binary::Add => (1, " + "),
                    Binary::Sub => (1, " - "),
                    Binary::Mul => (2, " * "),
                    Binary::Div => (2, " / "),
                    Binary::Pow => (4, "^"),
                };
                let right = *op == Binary::Pow;
                (
                    prec,
                    format!(
                        "{}{s}{}",
                        x.format(fields, prec + u8::from(right)),
                        y.format(fields, prec + u8::from(!right))
                    ),
                )
            }
            Self::Diff(Coord::Level, x) => (5, format!("diff({}, lev)", x.format(fields, 0))),
            Self::Diff(a, x) => (5, format!("d{}({})", a.name(), x.format(fields, 0))),
            Self::Integral(axis, lo, hi, x) => (
                5,
                format!(
                    "integral({}, {}, {lo}, {hi})",
                    x.format(fields, 0),
                    axis.name()
                ),
            ),
        };
        if prec < min {
            format!("({text})")
        } else {
            text
        }
    }

    // 積分が式の一部なら、残った軸へ結果を展開する。
    fn depends(&self, a: Axis, fields: &[Meta]) -> bool {
        match self {
            Self::Field(i) => match a {
                Axis::Time => !fields[*i].times.is_empty(),
                Axis::Z => !fields[*i].levels.is_empty(),
                Axis::Lon | Axis::Lat => !fields[*i].reduced_xy[a as usize],
            },
            Self::Unary(_, e) | Self::Diff(_, e) => e.depends(a, fields),
            Self::Integral(c, _, _, e) => c.axis() != a && e.depends(a, fields),
            Self::Binary(_, l, r) => l.depends(a, fields) || r.depends(a, fields),
            _ => false,
        }
    }

    /// 時間積分の #番号・先頭・末尾は、式を入力した時点の表示期間を基準にする。
    fn bind_times(&mut self, grid: &Meta, window: [Stamp; 2], base: usize) -> Result<()> {
        match self {
            Self::Integral(Coord::Time, a, b, inner) => {
                let lo = grid.times.partition_point(|&t| t < window[0]);
                let hi = grid.times.partition_point(|&t| t <= window[1]);
                ensure!(lo < hi, "指定期間に共通する時刻がありません");
                let m = crate::view::opened(grid, lo..hi);
                for bound in [a, b] {
                    if bound.starts_with('#')
                        || crate::commands::named_index(&m, Axis::Time, bound).is_some()
                    {
                        let i = crate::commands::locate(&m, Axis::Time, bound, base)?;
                        *bound = format!("#{}", base + lo + i);
                    }
                }
                inner.bind_times(grid, window, base)?;
            }
            Self::Unary(_, x) | Self::Diff(_, x) | Self::Integral(_, _, _, x) => {
                x.bind_times(grid, window, base)?
            }
            Self::Binary(_, x, y) => {
                x.bind_times(grid, window, base)?;
                y.bind_times(grid, window, base)?;
            }
            _ => {}
        }
        Ok(())
    }
}

/// 片方の風だけで求める移流では、もう一方の風を読み込まず微分もしない。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "[usize; 2]", into = "[usize; 2]")]
pub(crate) enum HorizontalWind {
    Both([usize; 2]),
    Zonal(usize),
    Meridional(usize),
}

// 保存図と通信では東西・南北の2枠を使う。未使用の枠は変数番号と区別する。
impl From<HorizontalWind> for [usize; 2] {
    fn from(wind: HorizontalWind) -> Self {
        match wind {
            HorizontalWind::Both(pair) => pair,
            HorizontalWind::Zonal(u) => [u, usize::MAX],
            HorizontalWind::Meridional(v) => [usize::MAX, v],
        }
    }
}
impl TryFrom<[usize; 2]> for HorizontalWind {
    type Error = &'static str;
    fn try_from(pair: [usize; 2]) -> Result<Self, Self::Error> {
        match pair {
            [usize::MAX, usize::MAX] => Err("風の成分を確認してください"),
            [u, usize::MAX] => Ok(Self::Zonal(u)),
            [usize::MAX, v] => Ok(Self::Meridional(v)),
            _ => Ok(Self::Both(pair)),
        }
    }
}
impl HorizontalWind {
    fn ids(&self) -> &[usize] {
        match self {
            Self::Both(pair) => pair,
            Self::Zonal(i) | Self::Meridional(i) => std::slice::from_ref(i),
        }
    }
}

/// テキストと参照した登録名・元の変数番号を保存する。新しい変数を追加しても
/// 暗黙の積や同名の候補を再解釈しない。外部から再帰的な構文木は受け取らない。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Formula {
    pub(crate) text: String,
    pub(crate) title: String,
    pub(crate) ids: Vec<usize>,
    bindings: BTreeMap<String, usize>,
    base: usize,
    pub(crate) when: Option<Stamp>,
    pub(crate) level: Option<f64>,
    pub(crate) period: Option<[Stamp; 2]>,
    horizontal: Option<HorizontalWind>,
    vertical: Option<usize>,
    signed: bool,
    pub(crate) input_planes: usize,
}

impl Formula {
    pub(crate) fn index_base(&self) -> usize {
        self.base
    }
    pub(crate) fn bind(
        text: &str,
        parsed: &Parsed,
        names: &Names,
        fields: &[Meta],
        when: Option<Stamp>,
    ) -> Result<Arc<Self>> {
        let ids = parsed.tree.fields();
        ensure!(!ids.is_empty(), "数式には少なくとも1つの変数が必要です");
        ensure!(parsed.tree.pending().is_empty(), "未取得の変数があります");
        let bindings = names
            .entries
            .iter()
            .filter_map(|(name, s)| match s {
                Symbol::Field(i) if ids.contains(i) => Some((name.clone(), *i)),
                _ => None,
            })
            .collect();
        let title = parsed.label.clone().unwrap_or_else(|| {
            let expanded = parsed.tree.display(fields);
            // 結果を繰り返し参照したとき、過去の式をタイトルに展開し続けない。
            if expanded.len() > 256 {
                text.trim().to_owned()
            } else {
                expanded
            }
        });
        let mut gradient = false;
        parsed
            .tree
            .visit(&mut |node| gradient |= matches!(node, Expr::Diff(..)));
        Ok(Arc::new(Self {
            text: text.into(),
            title,
            ids,
            bindings,
            base: names.base,
            when,
            level: None,
            period: None,
            horizontal: None,
            vertical: None,
            signed: gradient,
            input_planes: 0,
        }))
    }

    pub(crate) fn surface_heights(&self, fields: &[Meta]) -> Option<[f64; 2]> {
        let wind = self.horizontal?;
        let a = crate::catalog::surface_height(fields.get(*self.ids.first()?)?)?;
        let b = crate::catalog::surface_height(fields.get(wind.ids()[0])?)?;
        (a != b).then_some([a, b])
    }

    pub(crate) fn signed(&self) -> bool {
        self.signed || self.horizontal.is_some() || self.vertical.is_some()
    }
    /// 単一変数を移流するときの内部参照（@1 など）は、式や成分名に戻して記録する。
    pub(crate) fn export_operation(&self, fields: &[Meta], slot: usize) -> String {
        let kind = match (self.horizontal, self.vertical) {
            (None, None) => return format!("calc {}", self.text),
            (Some(_), Some(_)) => "3d",
            (Some(HorizontalWind::Both(_)), None) => "horizontal",
            (Some(HorizontalWind::Zonal(_)), None) => "zonal",
            (Some(HorizontalWind::Meridional(_)), None) => "meridional",
            (None, Some(_)) => "vertical",
        };
        let scalar = if self
            .text
            .strip_prefix('@')
            .is_some_and(|s| s.parse::<usize>().is_ok())
        {
            &self.title
        } else {
            &self.text
        };
        let names = self
            .horizontal
            .iter()
            .flat_map(HorizontalWind::ids)
            .copied()
            .chain(self.vertical)
            .map(|i| {
                if i == slot {
                    self.title.as_str()
                } else {
                    &fields[i].name
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        format!("advection {kind} {names} of {scalar}")
    }
    pub(crate) fn advected(
        &self,
        fields: &[Meta],
        horizontal: Option<HorizontalWind>,
        vertical: Option<usize>,
    ) -> Result<Arc<Self>> {
        let mut next = self.clone();
        next.horizontal = horizontal;
        next.vertical = vertical;
        next.ids = next.parse(fields)?.fields();
        Ok(Arc::new(next))
    }

    fn parse(&self, fields: &[Meta]) -> Result<Expr> {
        let names = Names {
            count: fields.len(),
            base: self.base,
            entries: self
                .bindings
                .iter()
                .map(|(k, &id)| (k.clone(), Symbol::Field(id)))
                .collect(),
        };
        ensure!(
            self.base <= 1 && self.bindings.values().all(|&i| i < fields.len()),
            "数式の変数番号が範囲外です"
        );
        let scalar = names.parse(&self.text)?.tree;
        // 数式で求めた場にも同じ差分演算を施す。3方向とも元の場を共有する。
        let term = |wind, axis| {
            Expr::Binary(
                Binary::Mul,
                Box::new(Expr::Diff(axis, Box::new(scalar.clone()))),
                Box::new(Expr::Field(wind)),
            )
        };
        let add = |x, y| Expr::Binary(Binary::Add, Box::new(x), Box::new(y));
        let mut flow = self.horizontal.map(|wind| match wind {
            HorizontalWind::Both([u, v]) => add(term(u, Coord::X), term(v, Coord::Y)),
            HorizontalWind::Zonal(u) => term(u, Coord::X),
            HorizontalWind::Meridional(v) => term(v, Coord::Y),
        });
        if let Some(i) = self.vertical {
            let wind = fields.get(i).context("風の成分を確認してください")?;
            let vertical = match crate::catalog::vertical_component(wind)
                .context("風の成分を確認してください")?
            {
                crate::catalog::VerticalComponent::Omega => Coord::Pressure,
                crate::catalog::VerticalComponent::W => Coord::Height,
            };
            let value = term(i, vertical);
            flow = Some(if let Some(h) = flow {
                add(h, value)
            } else {
                value
            });
        }
        Ok(if let Some(f) = flow {
            Expr::Unary(Unary::Neg, Box::new(f))
        } else {
            scalar
        })
    }

    fn plan(&self, fields: &[Meta]) -> Result<(coords::Common, eval::Evaluator, Meta)> {
        let mut tree = self.parse(fields)?;
        ensure!(
            tree.fields() == self.ids && !self.ids.is_empty(),
            "数式の参照元が一致しません"
        );
        let common = coords::common(fields, &self.ids)?;
        let m = &common.grid;
        if let Some(period) = self.period {
            tree.bind_times(m, period, self.base)?;
        }
        let (unit, temperature_difference) = quantity::infer_with_difference(&tree, fields, m)?;
        let current = self
            .when
            .and_then(|t| m.times.binary_search(&t).ok())
            .unwrap_or(0);
        let program = eval::Evaluator::new(&tree, fields, m, self.base, current)?;
        let mut result = m.clone();
        use crate::render::names;
        let mut label = names::Label::default();
        label.text.push_str(match (self.horizontal, self.vertical) {
            (Some(_), Some(_)) => "3D advection of ",
            (Some(HorizontalWind::Both(_)), None) => "Horizontal advection of ",
            (Some(HorizontalWind::Zonal(_)), None) => "Zonal advection of ",
            (Some(HorizontalWind::Meridional(_)), None) => "Meridional advection of ",
            (None, Some(_)) => "Vertical advection of ",
            _ => "",
        });
        if names::variable_symbol(&self.title).is_none() {
            let ids = names::symbols(self.ids.iter().map(|&id| &fields[id]));
            label.marked(&self.title, &names::spans(&self.title, &ids));
        } else {
            label.variable(&self.title);
        }
        result.name = label.text;
        result.title_italic = label.italic;
        if let Some([a, b]) = self.surface_heights(fields) {
            result.name.push_str(&format!(" ({a} m field, {b} m wind)"));
        }
        result.long_name.clear();
        result.standard_name.clear();
        result.moisture_difference = tree.moisture_difference(fields);
        result.water_column = match &tree {
            Expr::Field(id) => fields[*id].water_column,
            Expr::Integral(Coord::Level, _, _, x)
                if matches!(crate::units::canonical(&m.z_unit), Some("Pa" | "hPa")) =>
            {
                matches!(**x,Expr::Field(id) if crate::units::specific(&fields[id]))
            }
            _ => false,
        };
        result.temperature_difference = (unit == "K").then_some(temperature_difference);
        result.units = unit;
        result.reduced_xy = [Axis::Lon, Axis::Lat].map(|a| !tree.depends(a, fields));
        if !tree.depends(Axis::Z, fields) {
            result.levels.clear();
            result.bounds_z.clear();
            result.z_unit.clear();
            result.z_down = false;
        }
        if !tree.depends(Axis::Time, fields) {
            result.times = Default::default();
            result.bounds_time.clear();
            result.durations.clear();
            result.cell_methods.clear();
            result.provisional_after = None;
        }
        Ok((common, program, result))
    }

    pub(crate) fn project(&self, info: &mut Description, slot: usize) -> Result<usize> {
        let (_, program, result) = self.plan(&info.fields)?;
        *info
            .fields
            .get_mut(slot)
            .context("数式の表示対象がありません")? = result;
        Ok(program.input_planes())
    }
}

impl Parsed {
    pub(crate) fn unit(&self, fields: &[Meta]) -> Result<String> {
        // 入力のたびに全期間の交差や積分係数を作らない。確定時に厳密に照合する。
        let ids = self.tree.fields();
        let m = ids
            .iter()
            .find(|&&i| !fields[i].levels.is_empty())
            .or(ids.first())
            .context("数式には少なくとも1つの変数が必要です")?;
        quantity::infer(&self.tree, fields, &fields[*m])
    }
    pub(crate) fn resolve(&mut self, names: &Names) -> Result<()> {
        fn visit(e: &mut Expr, names: &Names) -> Result<()> {
            match e {
                Expr::Pending(key) => {
                    let Some(Symbol::Field(i)) = names.entries.get(key) else {
                        anyhow::bail!("変数 {key} を一意に特定できません")
                    };
                    *e = Expr::Field(*i);
                }
                Expr::Binary(_, l, r) => {
                    visit(l, names)?;
                    visit(r, names)?;
                }
                Expr::Unary(_, e) | Expr::Diff(_, e) | Expr::Integral(_, _, _, e) => {
                    visit(e, names)?
                }
                _ => {}
            }
            Ok(())
        }
        visit(&mut self.tree, names)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{Frame, Layer};

    fn formula(text: &str, fields: &[Meta]) -> Result<Arc<Formula>> {
        let names = Names {
            entries: fields
                .iter()
                .enumerate()
                .map(|(i, m)| (m.name.clone(), Symbol::Field(i)))
                .chain([("ans".into(), Symbol::Field(fields.len() - 1))])
                .collect(),
            count: fields.len(),
            base: 1,
        };
        Formula::bind(text, &names.parse(text)?, &names, fields, None)
    }

    #[test]
    fn humidity_offsets_keep_the_moisture_palette_but_energy_does_not() -> Result<()> {
        let fields = [("q", "kg/kg"), ("t", "K"), ("z", "m**2 s**-2")].map(|(name, unit)| Meta {
            name: name.into(),
            units: unit.into(),
            lon: vec![0., 1.],
            lat: vec![0., 1.],
            ..Default::default()
        });
        let palette = |text, anomaly| -> Result<String> {
            let (_, _, m) = formula(text, &fields)?.plan(&fields)?;
            Ok(crate::color::scale(&m, anomaly, 0.1, 1., None, None)?.palette)
        };
        assert_eq!(palette("delta = 1000 * (q - 0.01)", false)?, "mpl.BrBG");
        assert_eq!(palette("MSE = L_v*q + c_p*t + z", true)?, "cmocean.balance");
        Ok(())
    }

    #[test]
    fn chained_temperature_difference_and_titles() -> Result<()> {
        let temperature = |name: &str| Meta {
            name: name.into(),
            units: "degC".into(),
            lon: vec![0., 1.],
            lat: vec![0., 1.],
            ..Default::default()
        };
        let mut fields = vec![temperature("t"), temperature("r")];
        let (_, difference, meta) = formula("t - r", &fields)?.plan(&fields)?;
        let values = difference.read(
            0,
            0,
            &mut |i, _, _| Ok(vec![if i == 0 { 13. } else { 11. }; 4].into()),
            &mut || Ok(()),
        )?;
        assert!(crate::color::anomaly(&meta));
        fields.push(meta);
        let scaled = formula("2*ans", &fields)?;
        assert_eq!(scaled.title, "2 * (t - r)");
        let (_, scaled, meta) = scaled.plan(&fields)?;
        let values = scaled.read(0, 0, &mut |_, _, _| Ok(values.clone()), &mut || Ok(()))?;
        assert_eq!(values.as_ref(), &[4.; 4]);

        let mut frame = Frame::default();
        frame.view.transform.unit = Some("C".into());
        frame.layers.push(Layer {
            values,
            ..Default::default()
        });
        crate::units::apply(std::slice::from_ref(&meta), &mut frame)?;
        assert_eq!(frame.layers[0].values.as_ref(), &[4.; 4]);

        // 偏差変数を含む式でも、絶対温度に足した結果は絶対温度。
        fields[2].name = "t_anomaly".into();
        let (_, _, meta) = formula("t + ans", &fields)?.plan(&fields)?;
        assert!(!crate::color::anomaly(&meta));
        frame.layers[0].values = vec![300.; 4].into();
        crate::units::apply(std::slice::from_ref(&meta), &mut frame)?;
        assert!((frame.layers[0].values[0] - 26.85).abs() < 1e-5);
        Ok(())
    }

    #[test]
    fn repeated_results_keep_titles_bounded() -> Result<()> {
        let mut fields = vec![Meta {
            name: "t".into(),
            ..Default::default()
        }];
        for _ in 0..30 {
            let title = formula("ans+ans", &fields)?.title.clone();
            assert!(title.len() <= 256);
            fields[0].name = title;
        }
        Ok(())
    }
}
