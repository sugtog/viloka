//! 元格子の必要な面だけを SI の f64 で評価する。積分・微分の結果も面として扱う。
use super::{Binary, Convert, Coord, Expr, Unary, constants, quantity};
use crate::{
    analysis::{self, GRAVITY, RADIUS, horizontal::Difference, integral},
    commands,
    model::{Meta, Plane},
    time::{Calendar, Stamp},
    view::Axis,
};
use anyhow::{Context, Result, bail, ensure};
use std::{cell::RefCell, collections::VecDeque, sync::Arc};

enum Node {
    Number(f64),
    Field(usize, Convert),
    Unary(Unary, usize),
    Binary(Binary, usize, usize),
    Diff(Coord, usize),
    Integral(Coord, Vec<(usize, f64)>, usize),
}

struct Grid {
    lon: Vec<f64>,
    lat: Vec<f64>,
    levels: Vec<f64>,
    times: Arc<Vec<Stamp>>,
    calendar: Calendar,
    cyclic: bool,
}

impl Grid {
    fn size(&self) -> usize {
        self.lon.len() * self.lat.len()
    }
}

// 鉛直軸の座標は差分で Pa または m に換算する。
fn vertical_metric(m: &Meta) -> Result<(bool, f64)> {
    match m.z_unit.to_ascii_lowercase().as_str() {
        "pa" => Ok((true, 1.)),
        "hpa" | "mb" | "mbar" => Ok((true, 100.)),
        "m" | "meter" | "meters" | "metre" | "metres" => Ok((false, 1.)),
        "km" | "kilometer" | "kilometers" | "kilometre" | "kilometres" => Ok((false, 1000.)),
        _ => bail!("鉛直軸には気圧または長さの単位が必要です"),
    }
}

// 明示された気圧・高度の端点を元軸の単位に直し、既存の範囲解釈へ渡す。
fn vertical_endpoint(s: &str, grid: &Meta) -> Result<String> {
    let s = s.trim();
    if let Ok(value) = s.parse::<f64>() {
        return Ok(value.to_string());
    }
    let number = s.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let Ok(value) = number.trim().parse::<f64>() else {
        return Ok(s.to_owned());
    };
    let (pressure, scale) = match s[number.len()..].to_ascii_lowercase().as_str() {
        "pa" => (true, 1.),
        "hpa" | "mb" | "mbar" => (true, 100.),
        "m" => (false, 1.),
        "km" => (false, 1000.),
        _ => return Ok(s.to_owned()),
    };
    let (axis_pressure, axis_scale) = vertical_metric(grid)?;
    ensure!(
        pressure == axis_pressure,
        "積分端点と鉛直軸の単位が異なります"
    );
    Ok((value * scale / axis_scale).to_string())
}

pub(crate) struct Evaluator {
    grid: Grid,
    nodes: Vec<Node>,
    root: usize,
    // 積分で消えた時刻・層をキーに含めず、時間・鉛直微分の隣接面も共有する。
    reusable: Vec<Option<[bool; 2]>>,
    shared: RefCell<VecDeque<(Key, Values)>>,
}

impl Evaluator {
    // 公開データの転送確認には、結果が1面でも元の時間・鉛直面を数える。
    // 同じ部分式に対する同じ座標の読み込みは1回にまとめる。
    pub(super) fn input_planes(&self) -> usize {
        let mut counts = vec![0usize; self.nodes.len()];
        counts[self.root] = 1;
        let mut total = 0usize;
        for (i, node) in self.nodes.iter().enumerate().rev() {
            let count = counts[i];
            let mut include =
                |index: usize, n: usize| counts[index] = counts[index].max(count.saturating_mul(n));
            match node {
                Node::Number(_) => {}
                Node::Field(..) => total = total.saturating_add(count),
                Node::Unary(_, x) => include(*x, 1),
                Node::Binary(_, x, y) => {
                    include(*x, 1);
                    include(*y, 1);
                }
                Node::Diff(a, x) => include(
                    *x,
                    match a {
                        Coord::X | Coord::Y => 1,
                        Coord::Time => self.grid.times.len().min(3),
                        _ => self.grid.levels.len().min(3),
                    },
                ),
                Node::Integral(a, w, x) => include(
                    *x,
                    if matches!(a, Coord::X | Coord::Y) {
                        1
                    } else {
                        w.len()
                    },
                ),
            }
        }
        total
    }

    pub(crate) fn new(
        tree: &Expr,
        fields: &[Meta],
        grid: &Meta,
        base: usize,
        current: usize,
    ) -> Result<Self> {
        ensure!(grid.nx() > 0 && grid.ny() > 0, "水平格子がありません");
        let mut nodes = Vec::new();
        let root = compile(
            tree,
            fields,
            grid,
            base,
            current,
            &mut nodes,
            &mut Vec::new(),
        )?;
        let levels = if grid.levels.is_empty() {
            Vec::new()
        } else {
            vertical_metric(grid)
                .map(|(_, scale)| grid.levels.iter().map(|x| x * scale).collect())
                .unwrap_or_default()
        };
        let mut dependencies = Vec::<[bool; 2]>::with_capacity(nodes.len());
        let mut reusable = Vec::with_capacity(nodes.len());
        for node in &nodes {
            let mut axes = match node {
                Node::Number(_) => [false, false],
                Node::Field(id, _) => [
                    !fields[*id].times.is_empty(),
                    !fields[*id].levels.is_empty(),
                ],
                Node::Unary(_, x) | Node::Diff(_, x) => dependencies[*x],
                Node::Binary(_, x, y) => [
                    dependencies[*x][0] || dependencies[*y][0],
                    dependencies[*x][1] || dependencies[*y][1],
                ],
                Node::Integral(coord, _, x) => {
                    let mut axes = dependencies[*x];
                    match coord.axis() {
                        Axis::Time => axes[0] = false,
                        Axis::Z => axes[1] = false,
                        _ => (),
                    }
                    axes
                }
            };
            axes[0] &= grid.times.len() > 1;
            axes[1] &= grid.levels.len() > 1;
            reusable.push(
                (matches!(node, Node::Integral(..))
                    && ((!axes[0] && grid.times.len() > 1) || (!axes[1] && grid.levels.len() > 1)))
                    .then_some(axes),
            );
            dependencies.push(axes);
        }
        for node in &nodes {
            if let Node::Diff(coord, child) = node
                && matches!(coord.axis(), Axis::Time | Axis::Z)
            {
                reusable[*child] = Some(dependencies[*child]);
            }
        }
        Ok(Self {
            grid: Grid {
                lon: grid.lon.iter().map(|x| x.to_radians()).collect(),
                lat: grid.lat.iter().map(|x| x.to_radians()).collect(),
                levels,
                times: grid.times.clone(),
                calendar: grid.calendar,
                cyclic: grid.cyclic,
            },
            nodes,
            root,
            reusable,
            shared: RefCell::default(),
        })
    }

    pub(crate) fn clear_cache(&mut self) {
        self.shared.get_mut().clear();
    }

    pub(crate) fn pointwise(&self) -> bool {
        self.nodes
            .iter()
            .all(|n| !matches!(n, Node::Diff(..) | Node::Integral(..)))
    }

    pub(crate) fn read(
        &self,
        t: usize,
        z: usize,
        read: &mut dyn FnMut(usize, usize, usize) -> Result<Plane>,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Plane> {
        self.read_size(t, z, self.grid.size(), true, read, check)
    }

    pub(crate) fn read_rows(
        &self,
        t: usize,
        z: usize,
        rows: std::ops::Range<usize>,
        read: &mut dyn FnMut(usize, usize, usize) -> Result<Plane>,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Option<Plane>> {
        if !self.pointwise() {
            return Ok(None);
        }
        ensure!(
            !rows.is_empty() && rows.end <= self.grid.lat.len(),
            "緯度行が範囲外です"
        );
        self.read_size(t, z, rows.len() * self.grid.lon.len(), false, read, check)
            .map(Some)
    }

    // 点ごとの演算だけなら、元の水平面と同じ f64 の計算を部分行にも適用できる。
    fn read_size(
        &self,
        t: usize,
        z: usize,
        size: usize,
        use_shared: bool,
        read: &mut dyn FnMut(usize, usize, usize) -> Result<Plane>,
        check: &mut dyn FnMut() -> Result<()>,
    ) -> Result<Plane> {
        let mut shared = self.shared.borrow_mut();
        let mut state = State {
            evaluator: self,
            read,
            check,
            cache: VecDeque::new(),
            cache_size: (64 * 1024 * 1024 / (8 * size)).clamp(1, 32),
            shared: &mut shared,
            size,
            use_shared,
        };
        let values = state.eval(self.root, t, z)?;
        (state.check)()?;
        let out = (0..size)
            .map(|i| {
                let x = values.at(i) as f32;
                if x.is_finite() { x } else { f32::NAN }
            })
            .collect();
        Ok(Arc::new(out))
    }
}

fn compile(
    expr: &Expr,
    fields: &[Meta],
    grid: &Meta,
    base: usize,
    current: usize,
    nodes: &mut Vec<Node>,
    seen: &mut Vec<(Expr, usize)>,
) -> Result<usize> {
    // 同じ部分式を一つのノードに束縛し、面の再評価を共有する。
    if let Some((_, id)) = seen.iter().find(|(e, _)| e == expr) {
        return Ok(*id);
    }
    let mut child = |e: &Expr| compile(e, fields, grid, base, current, nodes, seen);
    let node = match expr {
        Expr::Number(x) => Node::Number(*x),
        Expr::Constant(name) => {
            Node::Number(constants::get(name).context("定数がありません")?.value)
        }
        Expr::Field(id) => Node::Field(
            *id,
            quantity::conversion(fields.get(*id).context("変数がありません")?),
        ),
        Expr::Pending(_) => bail!("未取得の変数があります"),
        Expr::Unary(op, f) => Node::Unary(*op, child(f)?),
        Expr::Binary(op, f, g) => Node::Binary(*op, child(f)?, child(g)?),
        Expr::Diff(coord, f) => {
            ensure!(
                f.depends(coord.axis(), fields),
                "微分する式に対象の軸がありません"
            );
            let n = match coord {
                Coord::X => grid.nx(),
                Coord::Y => grid.ny(),
                Coord::Time => grid.times.len(),
                Coord::Level | Coord::Pressure | Coord::Height => {
                    let (pressure, _) = vertical_metric(grid)?;
                    ensure!(
                        !matches!(coord, Coord::Pressure) || pressure,
                        "dp には気圧軸が必要です"
                    );
                    ensure!(
                        !matches!(coord, Coord::Height) || !pressure,
                        "dz には高度軸が必要です"
                    );
                    grid.levels.len()
                }
            };
            ensure!(n >= 2, "微分する軸には2点以上必要です");
            ensure!(
                *coord != Coord::X || !grid.cyclic || n >= 3,
                "周期経度の微分には3点以上必要です"
            );
            Node::Diff(*coord, child(f)?)
        }
        Expr::Integral(coord, a, b, f) => {
            let axis = coord.axis();
            ensure!(f.depends(axis, fields), "積分する式に対象の軸がありません");
            let pressure = if matches!(coord, Coord::Level | Coord::Pressure | Coord::Height) {
                let (pressure, _) = vertical_metric(grid)?;
                ensure!(
                    *coord != Coord::Pressure || pressure,
                    "dp には気圧軸が必要です"
                );
                ensure!(
                    *coord != Coord::Height || !pressure,
                    "dz には高度軸が必要です"
                );
                pressure
            } else {
                false
            };
            let (a, b) = if axis == Axis::Z {
                (vertical_endpoint(a, grid)?, vertical_endpoint(b, grid)?)
            } else {
                (a.clone(), b.clone())
            };
            let bounds = analysis::limits(grid, axis, &format!("{a}..{b}"), base, current)?;
            let mut weights = integral::weights(grid, axis, bounds)?;
            // 通常の dp は符号付き Pa。lev の気圧積分だけが正の |dp|/g。
            if matches!(coord, Coord::Pressure | Coord::Height) {
                // 格子番号の指定では limits がセル境界を昇順に返すことがある。
                let sign = match (
                    commands::numeric(grid, axis, &a, base),
                    commands::numeric(grid, axis, &b, base),
                ) {
                    (Ok(a), Ok(b)) if a != b => (b - a).signum(),
                    _ => (bounds[1] - bounds[0]).signum(),
                };
                let scale = if pressure { GRAVITY } else { 1. };
                for (_, w) in &mut weights {
                    *w *= sign * scale;
                }
            }
            Node::Integral(*coord, weights, child(f)?)
        }
    };
    let id = nodes.len();
    nodes.push(node);
    seen.push((expr.clone(), id));
    Ok(id)
}

#[derive(Clone)]
enum Values {
    Scalar(f64),
    Plane(Arc<Vec<f64>>),
}

impl Values {
    fn at(&self, i: usize) -> f64 {
        match self {
            Self::Scalar(x) => *x,
            Self::Plane(p) => p[i],
        }
    }

    fn map(self, f: impl Fn(f64) -> f64) -> Self {
        match self {
            Self::Scalar(x) => Self::Scalar(finite(f(x))),
            Self::Plane(p) => Self::Plane(Arc::new(p.iter().map(|&x| finite(f(x))).collect())),
        }
    }

    fn binary(self, other: Self, n: usize, f: impl Fn(f64, f64) -> f64) -> Self {
        if let (Self::Scalar(a), Self::Scalar(b)) = (&self, &other) {
            return Self::Scalar(finite(f(*a, *b)));
        }
        Self::Plane(Arc::new(
            (0..n).map(|i| finite(f(self.at(i), other.at(i)))).collect(),
        ))
    }
}

fn finite(x: f64) -> f64 {
    if x.is_finite() { x } else { f64::NAN }
}

fn unary(op: Unary, x: f64) -> f64 {
    match op {
        Unary::Neg => -x,
        Unary::Abs => x.abs(),
        Unary::Sqrt => x.sqrt(),
        Unary::Sin => x.sin(),
        Unary::Cos => x.cos(),
        Unary::Tan => x.tan(),
        Unary::Asin => x.asin(),
        Unary::Acos => x.acos(),
        Unary::Atan => x.atan(),
        Unary::Exp => x.exp(),
        Unary::Ln => x.ln(),
        Unary::Log10 => x.log10(),
    }
}

fn binary(op: Binary, a: f64, b: f64) -> f64 {
    if !a.is_finite() || !b.is_finite() {
        return f64::NAN;
    }
    match op {
        Binary::Add => a + b,
        Binary::Sub => a - b,
        Binary::Mul => a * b,
        Binary::Div => a / b,
        Binary::Pow => a.powf(b),
    }
}

type Key = (usize, usize, usize);

struct State<'a> {
    evaluator: &'a Evaluator,
    read: &'a mut dyn FnMut(usize, usize, usize) -> Result<Plane>,
    check: &'a mut dyn FnMut() -> Result<()>,
    cache: VecDeque<(Key, Values)>,
    cache_size: usize,
    shared: &'a mut VecDeque<(Key, Values)>,
    size: usize,
    use_shared: bool,
}

impl State<'_> {
    fn eval(&mut self, id: usize, t: usize, z: usize) -> Result<Values> {
        (self.check)()?;
        let key = (id, t, z);
        if let Some(i) = self.cache.iter().position(|(k, _)| *k == key) {
            let entry = self.cache.remove(i).unwrap();
            let value = entry.1.clone();
            self.cache.push_back(entry);
            return Ok(value);
        }
        let shared_key = self.evaluator.reusable[id]
            .filter(|_| self.use_shared)
            .map(|[time, level]| (id, if time { t } else { 0 }, if level { z } else { 0 }));
        if let Some(key) = shared_key
            && let Some(i) = self.shared.iter().position(|(k, _)| *k == key)
        {
            let entry = self.shared.remove(i).unwrap();
            let value = entry.1.clone();
            self.shared.push_back(entry);
            return Ok(value);
        }
        let evaluator = self.evaluator;
        let n = self.size;
        let value = match &evaluator.nodes[id] {
            Node::Number(x) => Values::Scalar(*x),
            Node::Field(field, convert) => {
                let p = (self.read)(*field, t, z)?;
                ensure!(p.len() == n, "水平面の格子が一致しません");
                Values::Plane(Arc::new(
                    p.iter()
                        .map(|&x| finite(f64::from(x) * convert.scale + convert.offset))
                        .collect(),
                ))
            }
            Node::Unary(op, f) => self.eval(*f, t, z)?.map(|x| unary(*op, x)),
            Node::Binary(op, f, g) => {
                let a = self.eval(*f, t, z)?;
                let b = self.eval(*g, t, z)?;
                a.binary(b, n, |x, y| binary(*op, x, y))
            }
            Node::Diff(coord, f) => self.differentiate(*coord, *f, t, z)?,
            Node::Integral(coord, weights, f) => self.integrate(*coord, weights, *f, t, z)?,
        };
        if matches!(value, Values::Plane(_)) {
            self.cache.push_back((key, value.clone()));
            if self.cache.len() > self.cache_size {
                self.cache.pop_front();
            }
            if let Some(key) = shared_key {
                // 大きな格子でも追加保持を64 MiB以内に抑える。
                let limit = (64 * 1024 * 1024 / (8 * self.size)).min(32);
                if limit > 0 {
                    (self.check)()?;
                    self.shared.push_back((key, value.clone()));
                    while self.shared.len() > limit {
                        self.shared.pop_front();
                    }
                }
            }
        }
        Ok(value)
    }

    fn differentiate(&mut self, coord: Coord, f: usize, t: usize, z: usize) -> Result<Values> {
        let grid = &self.evaluator.grid;
        let nx = grid.lon.len();
        let n = grid.size();
        if matches!(coord, Coord::X | Coord::Y) {
            let x = coord == Coord::X;
            let axis = if x { &grid.lon } else { &grid.lat };
            let d: Vec<_> = (0..axis.len())
                .map(|i| Difference::along(axis.len(), i, x && grid.cyclic, |j| axis[j]))
                .collect();
            let center = self.eval(f, t, z)?;
            let mut out = vec![f64::NAN; n];
            for (j, row) in out.chunks_exact_mut(nx).enumerate() {
                (self.check)()?;
                if grid.lat[j].abs() >= std::f64::consts::FRAC_PI_2 {
                    continue;
                }
                let metric = if x {
                    1. / (RADIUS * grid.lat[j].cos())
                } else {
                    1. / RADIUS
                };
                for (i, dst) in row.iter_mut().enumerate() {
                    let diff = &d[if x { i } else { j }];
                    let k = j * nx + i;
                    let a = if x { j * nx + diff.a } else { diff.a * nx + i };
                    let b = if x { j * nx + diff.b } else { diff.b * nx + i };
                    let c = center.at(k);
                    *dst = finite(
                        metric * (diff.wa * (center.at(a) - c) + diff.wb * (center.at(b) - c)),
                    );
                }
            }
            return Ok(Values::Plane(Arc::new(out)));
        }
        let time = coord == Coord::Time;
        let i = if time { t } else { z };
        let axis_size = if time {
            grid.times.len()
        } else {
            grid.levels.len()
        };
        let d = Difference::along(axis_size, i, false, |j| {
            if time {
                grid.times[j].seconds(grid.calendar) as f64
            } else {
                grid.levels[j]
            }
        });
        let center = self.eval(f, t, z)?;
        let mut neighbor = |j| {
            if j == i {
                Ok(center.clone())
            } else if time {
                self.eval(f, j, z)
            } else {
                self.eval(f, t, j)
            }
        };
        let a = neighbor(d.a)?;
        let b = neighbor(d.b)?;
        if let (Values::Scalar(c), Values::Scalar(a), Values::Scalar(b)) = (&center, &a, &b) {
            return Ok(Values::Scalar(finite(d.wa * (a - c) + d.wb * (b - c))));
        }
        Ok(Values::Plane(Arc::new(
            (0..n)
                .map(|i| finite(d.wa * (a.at(i) - center.at(i)) + d.wb * (b.at(i) - center.at(i))))
                .collect(),
        )))
    }

    fn integrate(
        &mut self,
        coord: Coord,
        weights: &[(usize, f64)],
        f: usize,
        t: usize,
        z: usize,
    ) -> Result<Values> {
        let grid = &self.evaluator.grid;
        let nx = grid.lon.len();
        let ny = grid.lat.len();
        let mut out = vec![0.; grid.size()];
        match coord {
            Coord::X => {
                let values = self.eval(f, t, z)?;
                for (j, row) in out.chunks_exact_mut(nx).enumerate() {
                    (self.check)()?;
                    let sum: f64 = weights
                        .iter()
                        .map(|&(i, w)| values.at(j * nx + i) * w)
                        .sum();
                    row.fill(finite(sum * grid.lat[j].cos()));
                }
            }
            Coord::Y => {
                let values = self.eval(f, t, z)?;
                for i in 0..nx {
                    let sum: f64 = weights
                        .iter()
                        .map(|&(j, w)| values.at(j * nx + i) * w)
                        .sum();
                    for j in 0..ny {
                        out[j * nx + i] = finite(sum);
                    }
                }
            }
            _ => {
                for &(i, w) in weights {
                    (self.check)()?;
                    let values = if coord == Coord::Time {
                        self.eval(f, i, z)?
                    } else {
                        self.eval(f, t, i)?
                    };
                    for (k, dst) in out.iter_mut().enumerate() {
                        *dst += values.at(k) * w;
                    }
                }
                out.iter_mut().for_each(|x| *x = finite(*x));
            }
        }
        Ok(Values::Plane(Arc::new(out)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Meta {
        let start = Stamp::default();
        Meta {
            lon: vec![0., 2., 5.],
            lat: vec![-30., 0., 40.],
            levels: vec![1000., 850., 500.],
            z_unit: "hPa".into(),
            z_down: true,
            times: [0, 3600, 10800]
                .map(|s| start.add_seconds(s, Calendar::default()).unwrap())
                .to_vec()
                .into(),
            units: "K".into(),
            ..Meta::default()
        }
    }

    fn diff(coord: Coord, f: Expr) -> Expr {
        Expr::Diff(coord, Box::new(f))
    }

    fn integral(coord: Coord, a: &str, b: &str, f: Expr) -> Expr {
        Expr::Integral(coord, a.into(), b.into(), Box::new(f))
    }

    fn close(a: f32, b: f64) {
        assert!(
            (f64::from(a) - b).abs() <= b.abs().max(1e-12) * 2e-6,
            "{a} != {b}"
        );
    }

    fn run(
        tree: &Expr,
        grid: &Meta,
        t: usize,
        z: usize,
        mut read: impl FnMut(usize, usize, usize) -> Result<Plane>,
    ) -> Result<Plane> {
        Evaluator::new(tree, std::slice::from_ref(grid), grid, 1, t)?.read(
            t,
            z,
            &mut read,
            &mut || Ok(()),
        )
    }

    #[test]
    fn horizontal_gradient_uses_spherical_metric_and_nonuniform_coordinates() -> Result<()> {
        let m = grid();
        let f: Vec<f32> = m
            .lat
            .iter()
            .flat_map(|y| m.lon.iter().map(move |x| (x * x + 3. * y * y) as f32))
            .collect();
        let x = run(&diff(Coord::X, Expr::Field(0)), &m, 0, 0, |_, _, _| {
            Ok(f.clone().into())
        })?;
        let y = run(&diff(Coord::Y, Expr::Field(0)), &m, 0, 0, |_, _, _| {
            Ok(f.clone().into())
        })?;
        // f=λ²+3φ²（角度は度）。不等間隔でも二次式を微分できる。
        close(x[4], 4_f64.to_degrees() / RADIUS);
        close(y[1], (-180_f64).to_degrees() / RADIUS);
        close(y[7], 240_f64.to_degrees() / RADIUS);
        Ok(())
    }

    #[test]
    fn periodic_gradient_and_missing_values_match_original_grid() -> Result<()> {
        let m = Meta {
            lon: vec![0., 90., 180., 270.],
            lat: vec![-90., 0., 90.],
            cyclic: true,
            ..grid()
        };
        let f = [0., 1., 0., -1.].repeat(3);
        let x = run(&diff(Coord::X, Expr::Field(0)), &m, 0, 0, |_, _, _| {
            Ok(f.clone().into())
        })?;
        let slope = 1. / (RADIUS * 90_f64.to_radians());
        close(x[4], slope);
        close(x[6], -slope);
        assert!(x[..4].iter().chain(&x[8..]).all(|x| x.is_nan()));
        let mut missing = f;
        missing[7] = f32::NAN;
        let x = run(&diff(Coord::X, Expr::Field(0)), &m, 0, 0, |_, _, _| {
            Ok(missing.clone().into())
        })?;
        assert!(x[4].is_nan() && x[6].is_nan() && x[7].is_nan());
        assert_eq!(x[5], 0.);
        Ok(())
    }

    #[test]
    fn pressure_and_height_have_distinct_signs_and_si_scales() -> Result<()> {
        let m = grid();
        let pressure = |_, _, z: usize| Ok(vec![(m.levels[z] / 100.).powi(2) as f32; 9].into());
        let dp = run(&diff(Coord::Pressure, Expr::Field(0)), &m, 0, 1, pressure)?;
        close(dp[0], 850. / 500000.);
        assert!(run(&diff(Coord::Height, Expr::Field(0)), &m, 0, 1, pressure).is_err());

        let constant = |_, _, _| Ok(vec![2.; 9].into());
        let mass = run(
            &integral(Coord::Level, "1000", "500", Expr::Field(0)),
            &m,
            0,
            0,
            constant,
        )?;
        let dp = run(
            &integral(Coord::Pressure, "1000", "500", Expr::Field(0)),
            &m,
            0,
            0,
            constant,
        )?;
        let reverse = run(
            &integral(Coord::Pressure, "500", "1000", Expr::Field(0)),
            &m,
            0,
            0,
            constant,
        )?;
        close(mass[0], 100000. / GRAVITY);
        close(dp[0], -100000.);
        close(reverse[0], 100000.);

        let pa = Meta {
            levels: vec![100000., 85000., 50000.],
            z_unit: "Pa".into(),
            ..m.clone()
        };
        let dp = run(
            &integral(Coord::Pressure, "1000 hPa", "500 hPa", Expr::Field(0)),
            &pa,
            0,
            0,
            constant,
        )?;
        close(dp[0], -100000.);

        let cells = Meta {
            bounds_z: vec![[1050., 925.], [925., 700.], [700., 400.]],
            ..m.clone()
        };
        let dp = run(
            &integral(Coord::Pressure, "#1", "#3", Expr::Field(0)),
            &cells,
            0,
            0,
            constant,
        )?;
        close(dp[0], -130000.);

        let height = Meta {
            levels: vec![0., 0.8, 2.],
            z_unit: "km".into(),
            z_down: false,
            ..m
        };
        let dz = run(
            &integral(Coord::Height, "2", "0", Expr::Field(0)),
            &height,
            0,
            0,
            constant,
        )?;
        close(dz[0], -4000.);
        assert!(
            run(
                &diff(Coord::Pressure, Expr::Field(0)),
                &height,
                0,
                0,
                constant
            )
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn time_and_nested_integrals_read_only_the_required_planes() -> Result<()> {
        let m = grid();
        // 時刻は0,1,3時間。二次式を実時間で微分する。
        let f = |_, t: usize, _: usize| {
            let hour = [0_f32, 1., 3.][t];
            Ok(vec![hour * hour; 9].into())
        };
        let dt = run(&diff(Coord::Time, Expr::Field(0)), &m, 1, 0, f)?;
        close(dt[0], 2. / 3600.);
        let sum = run(
            &integral(Coord::Time, "#1", "#3", Expr::Field(0)),
            &m,
            0,
            0,
            f,
        )?;
        close(sum[0], 37800.);

        let nested = integral(
            Coord::Level,
            "1000",
            "500",
            integral(Coord::Time, "#1", "#3", Expr::Field(0)),
        );
        let sum = run(&nested, &m, 0, 0, f)?;
        close(sum[0], 37800. * 50000. / GRAVITY);
        Ok(())
    }

    #[test]
    fn horizontal_integrals_broadcast_on_the_reduced_axis() -> Result<()> {
        let m = Meta {
            lon: vec![0., 90., 180., 270.],
            lat: vec![0., 60.],
            cyclic: true,
            ..grid()
        };
        let f = |_, _, _| Ok(vec![1.; 8].into());
        let x = run(&integral(Coord::X, "0", "180", Expr::Field(0)), &m, 0, 0, f)?;
        for i in 0..4 {
            close(x[i], std::f64::consts::PI * RADIUS);
            close(x[4 + i], std::f64::consts::PI * RADIUS / 2.);
        }
        let y = run(&integral(Coord::Y, "0", "60", Expr::Field(0)), &m, 0, 0, f)?;
        for &value in y.iter() {
            close(value, std::f64::consts::PI * RADIUS / 3.);
        }
        Ok(())
    }

    #[test]
    fn common_subexpressions_missing_values_and_cancellation() -> Result<()> {
        let m = grid();
        let field = Expr::Field(0);
        let tree = Expr::Binary(
            Binary::Add,
            Box::new(field.clone()),
            Box::new(field.clone()),
        );
        let mut reads = 0;
        let values = run(&tree, &m, 0, 0, |id, t, z| {
            assert_eq!((id, t, z), (0, 0, 0));
            reads += 1;
            Ok(vec![2.; 9].into())
        })?;
        assert_eq!(reads, 1);
        assert_eq!(values[0], 4.);

        let power = Expr::Binary(Binary::Pow, Box::new(field), Box::new(Expr::Number(0.)));
        let values = run(&power, &m, 0, 0, |_, _, _| {
            Ok(vec![f32::NAN, 1., f32::INFINITY, 2., 3., 4., 5., 6., 7.].into())
        })?;
        assert!(values[0].is_nan() && values[2].is_nan());
        assert_eq!(values[1], 1.);

        let eval = Evaluator::new(&tree, std::slice::from_ref(&m), &m, 1, 0)?;
        let result = eval.read(
            0,
            0,
            &mut |_, _, _| panic!("cancelled before read"),
            &mut || anyhow::bail!("cancelled"),
        );
        assert!(result.is_err());
        Ok(())
    }

    #[test]
    fn repeated_integrals_reuse_only_the_remaining_axes() -> Result<()> {
        let m = grid();
        let field = Expr::Field(0);
        let source = |_, t: usize, z: usize| {
            Ok((0..9)
                .map(|i| {
                    if i == 3 && t == 1 {
                        f32::NAN
                    } else {
                        (i + 9 * t + 27 * z) as f32 / 7.
                    }
                })
                .collect::<Vec<_>>()
                .into())
        };
        for (coord, lo, hi) in [(Coord::Time, "#1", "#3"), (Coord::Level, "1000", "500")] {
            let tree = Expr::Binary(
                Binary::Sub,
                Box::new(field.clone()),
                Box::new(integral(coord, lo, hi, field.clone())),
            );
            let mut eval = Evaluator::new(&tree, std::slice::from_ref(&m), &m, 1, 0)?;
            let mut reads = 0;
            for outer in 0..3 {
                for inner in 0..3 {
                    let (t, z) = if coord == Coord::Time {
                        (inner, outer)
                    } else {
                        (outer, inner)
                    };
                    let expected = eval.read_size(
                        t,
                        z,
                        9,
                        false,
                        &mut |id, t, z| source(id, t, z),
                        &mut || Ok(()),
                    )?;
                    let actual = eval.read(
                        t,
                        z,
                        &mut |id, t, z| {
                            reads += 1;
                            source(id, t, z)
                        },
                        &mut || Ok(()),
                    )?;
                    assert!(
                        actual
                            .iter()
                            .zip(expected.iter())
                            .all(|(a, b)| a.to_bits() == b.to_bits())
                    );
                }
            }
            // 各出力の元の場9枚と、3つの残存軸に対する積分を各1回。
            assert!(reads <= 18, "{coord:?}: {reads}");
            eval.clear_cache();
            let mut reread = 0;
            eval.read(
                0,
                0,
                &mut |id, t, z| {
                    reread += 1;
                    source(id, t, z)
                },
                &mut || Ok(()),
            )?;
            assert!(reread >= 3);
            assert!(
                eval.read(
                    0,
                    0,
                    &mut |_, _, _| panic!("cancelled"),
                    &mut || anyhow::bail!("cancelled")
                )
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn adjacent_differences_share_their_operand_planes() -> Result<()> {
        let m = grid();
        for coord in [Coord::Time, Coord::Level] {
            let tree = diff(coord, Expr::Unary(Unary::Sqrt, Box::new(Expr::Field(0))));
            let eval = Evaluator::new(&tree, std::slice::from_ref(&m), &m, 1, 0)?;
            let source = |_, t: usize, z: usize| {
                Ok((0..9)
                    .map(|i| (i + 9 * t + 27 * z + 1) as f32)
                    .collect::<Vec<_>>()
                    .into())
            };
            let mut reads = 0;
            for i in 0..3 {
                let (t, z) = if coord == Coord::Time { (i, 0) } else { (0, i) };
                let expected = eval.read_size(
                    t,
                    z,
                    9,
                    false,
                    &mut |id, t, z| source(id, t, z),
                    &mut || Ok(()),
                )?;
                let actual = eval.read(
                    t,
                    z,
                    &mut |id, t, z| {
                        reads += 1;
                        source(id, t, z)
                    },
                    &mut || Ok(()),
                )?;
                assert!(
                    actual
                        .iter()
                        .zip(expected.iter())
                        .all(|(a, b)| a.to_bits() == b.to_bits())
                );
            }
            assert_eq!(reads, 3);
        }
        Ok(())
    }

    #[test]
    fn pointwise_rows_match_full_grid_without_changing_missing_values() -> Result<()> {
        let m = grid();
        let tree = Expr::Unary(
            Unary::Sqrt,
            Box::new(Expr::Binary(
                Binary::Add,
                Box::new(Expr::Field(0)),
                Box::new(Expr::Number(2.)),
            )),
        );
        let eval = Evaluator::new(&tree, std::slice::from_ref(&m), &m, 1, 0)?;
        let values = [0., 1., 2., -4., f32::NAN, 4., 5., 6., 7.];
        let full = eval.read(0, 0, &mut |_, _, _| Ok(values.to_vec().into()), &mut || {
            Ok(())
        })?;
        let part = eval
            .read_rows(
                0,
                0,
                1..3,
                &mut |_, _, _| Ok(values[3..].to_vec().into()),
                &mut || Ok(()),
            )?
            .unwrap();
        assert!(
            part.iter()
                .zip(&full[3..])
                .all(|(a, b)| a.to_bits() == b.to_bits())
        );
        let derivative = Evaluator::new(
            &diff(Coord::X, Expr::Field(0)),
            std::slice::from_ref(&m),
            &m,
            1,
            0,
        )?;
        assert!(
            derivative
                .read_rows(
                    0,
                    0,
                    1..3,
                    &mut |_, _, _| panic!("nonlocal expression"),
                    &mut || Ok(())
                )?
                .is_none()
        );
        Ok(())
    }

    #[test]
    fn temperature_is_converted_before_arithmetic() -> Result<()> {
        let m = Meta {
            units: "degC".into(),
            ..grid()
        };
        let values = run(&Expr::Field(0), &m, 0, 0, |_, _, _| Ok(vec![0.; 9].into()))?;
        close(values[0], 273.15);
        Ok(())
    }
}
