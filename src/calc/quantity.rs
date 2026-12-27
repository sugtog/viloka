//! 入力を SI にそろえ、式の次元を追う。単位不明の量を含む式の単位は表示しない。
use super::{Binary, Convert, Coord, Expr, Unary, constants};
use crate::model::Meta;
use anyhow::{Result, bail, ensure};

pub(crate) const MESSAGES: &[(&str, &str)] = &[
    (
        "三角・指数・対数関数の引数は無次元量か角度にしてください",
        "Use a dimensionless argument or an angle for trigonometric, exponential and logarithmic functions",
    ),
    (
        "加減算する量の単位が一致しません（{} と {}）",
        "The units of the quantities being added or subtracted differ ({} and {})",
    ),
    (
        "ジオポテンシャル z は既に m² s⁻² です。MSE には g*z ではなく z を使ってください",
        "Geopotential z is already in m² s⁻². Use z, not g*z, in MSE",
    ),
    ("気圧座標が必要です", "A pressure coordinate is required"),
    ("高度座標が必要です", "A height coordinate is required"),
    (
        "鉛直座標の単位が不明です",
        "The vertical coordinate unit is unknown",
    ),
    (
        "式の変数が見つかりません",
        "A field in the expression was not found",
    ),
    (
        "式の定数が見つかりません",
        "A constant in the expression was not found",
    ),
];

// kg, m, s, K, A, mol, cd の指数。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dim([f64; 7]);

const ONE: Dim = Dim([0.; 7]);
const MASS: Dim = Dim([1., 0., 0., 0., 0., 0., 0.]);
const LENGTH: Dim = Dim([0., 1., 0., 0., 0., 0., 0.]);
const TIME: Dim = Dim([0., 0., 1., 0., 0., 0., 0.]);
const TEMP: Dim = Dim([0., 0., 0., 1., 0., 0., 0.]);
const AMPERE: Dim = Dim([0., 0., 0., 0., 1., 0., 0.]);
const MOLE: Dim = Dim([0., 0., 0., 0., 0., 1., 0.]);
const CANDELA: Dim = Dim([0., 0., 0., 0., 0., 0., 1.]);
const PRESSURE: Dim = Dim([1., -1., -2., 0., 0., 0., 0.]);
const ENERGY: Dim = Dim([1., 2., -2., 0., 0., 0., 0.]);
const FORCE: Dim = Dim([1., 1., -2., 0., 0., 0., 0.]);
const POWER: Dim = Dim([1., 2., -3., 0., 0., 0., 0.]);

impl Dim {
    fn product(self, other: Self, power: f64) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + power * other.0[i]))
    }

    fn power(self, power: f64) -> Self {
        Self(self.0.map(|x| x * power))
    }

    fn matches(self, other: Self) -> bool {
        self.0
            .iter()
            .zip(other.0)
            .all(|(a, b)| (a - b).abs() < 1e-10)
    }

    fn label(self) -> String {
        for (dim, label) in [
            (ONE, "1"),
            (PRESSURE, "Pa"),
            (PRESSURE.product(TIME, -1.), "Pa s⁻¹"),
            (FORCE, "N"),
            (ENERGY, "J"),
            (POWER, "W"),
            (LENGTH.product(TIME, -1.), "m s⁻¹"),
            (LENGTH.product(TIME, -2.), "m s⁻²"),
            (LENGTH.power(2.).product(TIME, -2.), "m² s⁻²"),
            (MASS.product(LENGTH, -2.), "kg m⁻²"),
            (MASS.product(LENGTH, -3.), "kg m⁻³"),
            (POWER.product(LENGTH, -2.), "W m⁻²"),
            (ENERGY.product(LENGTH, -2.), "J m⁻²"),
        ] {
            if self.matches(dim) {
                return label.into();
            }
        }
        let mut factors = Vec::new();
        for positive in [true, false] {
            for (base, power) in ["kg", "m", "s", "K", "A", "mol", "cd"]
                .into_iter()
                .zip(self.0)
            {
                if power.abs() < 1e-10 || (power > 0.) != positive {
                    continue;
                }
                let exponent = if (power - 1.).abs() < 1e-10 {
                    String::new()
                } else if (power - power.round()).abs() < 1e-10 {
                    superscript(power.round() as i32)
                } else {
                    format!("^({power})")
                };
                factors.push(format!("{base}{exponent}"));
            }
        }
        factors.join(" ")
    }
}

fn superscript(n: i32) -> String {
    n.to_string()
        .chars()
        .map(|c| match c {
            '-' => '⁻',
            '0' => '⁰',
            '1' => '¹',
            '2' => '²',
            '3' => '³',
            '4' => '⁴',
            '5' => '⁵',
            '6' => '⁶',
            '7' => '⁷',
            '8' => '⁸',
            '9' => '⁹',
            _ => c,
        })
        .collect()
}

#[derive(Clone, Copy)]
struct Unit {
    dim: Dim,
    scale: f64,
}

impl Unit {
    fn product(self, other: Self, power: f64) -> Self {
        Self {
            dim: self.dim.product(other.dim, power),
            scale: self.scale * other.scale.powf(power),
        }
    }

    fn power(self, power: f64) -> Self {
        Self {
            dim: self.dim.power(power),
            scale: self.scale.powf(power),
        }
    }
}

// CF の空白・**・上付き文字を同じ単位式として読む。
fn normalized(s: &str) -> String {
    let mut out = String::new();
    let mut exponent = false;
    for c in s.replace("**", "^").chars() {
        let sup = match c {
            '⁰' => Some('0'),
            '¹' => Some('1'),
            '²' => Some('2'),
            '³' => Some('3'),
            '⁴' => Some('4'),
            '⁵' => Some('5'),
            '⁶' => Some('6'),
            '⁷' => Some('7'),
            '⁸' => Some('8'),
            '⁹' => Some('9'),
            '⁻' => Some('-'),
            '⁺' => Some('+'),
            _ => None,
        };
        if let Some(digit) = sup {
            if !exponent {
                out.push('^');
            }
            out.push(digit);
            exponent = true;
        } else {
            exponent = false;
            match c {
                '−' => out.push('-'),
                '·' => out.push('*'),
                _ => out.push(c),
            }
        }
    }
    out
}

fn atom(name: &str) -> Option<Unit> {
    let (dim, scale) = match name {
        "1" | "dimensionless" | "unitless" | "rad" | "radian" | "radians" => (ONE, 1.),
        "%" | "percent" => (ONE, 0.01),
        "degree" | "degrees" | "deg" | "degrees_east" | "degrees_north" => {
            (ONE, std::f64::consts::PI / 180.)
        }
        "kg" => (MASS, 1.),
        "g" => (MASS, 0.001),
        "mg" => (MASS, 1e-6),
        "m" | "meter" | "meters" | "metre" | "metres" | "gpm" => (LENGTH, 1.),
        "km" => (LENGTH, 1000.),
        "cm" => (LENGTH, 0.01),
        "mm" => (LENGTH, 0.001),
        "s" | "sec" | "second" | "seconds" => (TIME, 1.),
        "min" | "minute" | "minutes" => (TIME, 60.),
        "h" | "hr" | "hour" | "hours" => (TIME, 3600.),
        "d" | "day" | "days" => (TIME, 86400.),
        "K" | "kelvin" | "degC" | "°C" => (TEMP, 1.),
        "A" => (AMPERE, 1.),
        "mol" => (MOLE, 1.),
        "cd" => (CANDELA, 1.),
        "Pa" | "pascal" | "pascals" => (PRESSURE, 1.),
        "hPa" | "mb" | "mbar" => (PRESSURE, 100.),
        "kPa" => (PRESSURE, 1000.),
        "bar" => (PRESSURE, 100000.),
        "N" => (FORCE, 1.),
        "J" => (ENERGY, 1.),
        "W" => (POWER, 1.),
        "kJ" => (ENERGY, 1000.),
        "kW" => (POWER, 1000.),
        "Hz" => (TIME.power(-1.), 1.),
        "C" => (AMPERE.product(TIME, 1.), 1.),
        "V" => (POWER.product(AMPERE, -1.), 1.),
        "Ω" | "ohm" => (POWER.product(AMPERE, -2.), 1.),
        "F" => (AMPERE.power(2.).product(TIME, 1.).product(POWER, -1.), 1.),
        "T" => (MASS.product(TIME, -2.).product(AMPERE, -1.), 1.),
        "Wb" => (
            MASS.product(LENGTH, 2.)
                .product(TIME, -2.)
                .product(AMPERE, -1.),
            1.,
        ),
        "H" => (
            MASS.product(LENGTH, 2.)
                .product(TIME, -2.)
                .product(AMPERE, -2.),
            1.,
        ),
        "kt" | "kts" | "knot" | "knots" => (LENGTH.product(TIME, -1.), 1852. / 3600.),
        _ => return None,
    };
    Some(Unit { dim, scale })
}

fn factor(s: &str) -> Option<Unit> {
    if let Some(unit) = atom(s) {
        return Some(unit);
    }
    let index = s.find(|c: char| c.is_ascii_digit() || matches!(c, '^' | '+' | '-'))?;
    let (base, exponent) = s.split_at(index);
    let power = exponent
        .strip_prefix('^')
        .unwrap_or(exponent)
        .parse::<f64>()
        .ok()?;
    Some(atom(base)?.power(power))
}

fn unit(raw: &str) -> Option<Unit> {
    let raw = normalized(raw.trim());
    let mut tokens = Vec::new();
    let mut start = 0;
    for (i, c) in raw.char_indices() {
        if c.is_whitespace() || matches!(c, '*' | '/' | '(' | ')') {
            if start < i {
                tokens.push(&raw[start..i]);
            }
            if !c.is_whitespace() {
                tokens.push(&raw[i..i + c.len_utf8()]);
            }
            start = i + c.len_utf8();
        }
    }
    if start < raw.len() {
        tokens.push(&raw[start..]);
    }
    fn group(tokens: &[&str], index: &mut usize, depth: usize) -> Option<Unit> {
        if depth > 16 {
            return None;
        }
        let mut result = Unit {
            dim: ONE,
            scale: 1.,
        };
        let mut sign = 1.;
        let mut count = 0;
        while let Some(&token) = tokens.get(*index) {
            *index += 1;
            match token {
                ")" => return (depth > 0 && count > 0).then_some(result),
                "/" => sign = -1.,
                "*" => {}
                _ => {
                    let value = if token == "(" {
                        group(tokens, index, depth + 1)?
                    } else {
                        factor(token)?
                    };
                    result = result.product(value, sign);
                    sign = 1.;
                    count += 1;
                }
            }
        }
        (depth == 0 && count > 0).then_some(result)
    }
    let mut index = 0;
    let result = group(&tokens, &mut index, 0)?;
    (index == tokens.len()).then_some(result)
}

fn field_unit(m: &Meta) -> Option<Unit> {
    // N/A はニュートン毎アンペアではなく、入力単位の欠落を表す。
    if matches!(
        m.units.trim().to_ascii_lowercase().as_str(),
        "" | "n/a" | "na" | "unknown" | "undefined" | "none" | "-"
    ) {
        return None;
    }
    // 既存の表示処理と同じ CF/GRIB の別表記を利用する。
    let raw = match crate::units::canonical(&m.units) {
        Some("°C") => "K",
        Some("gpm") => "m",
        Some(canonical) => canonical,
        None => &m.units,
    };
    unit(raw)
}

/// 気圧積分の係数には dp/g を使う。入力が SI 尺度なら数値を変えずに単位を整理できる。
pub(crate) fn pressure_integral_unit(m: &Meta) -> Option<String> {
    let input = field_unit(m)?;
    if input.scale != 1. || crate::units::canonical(&m.units) == Some("°C") {
        return None;
    }
    Some(input.dim.product(MASS.product(LENGTH, -2.), 1.).label())
}

/// 名前で指定した東西・南北成分の発散、収束、回転は単位を長さで割る。
pub(crate) fn vector_gradient_unit(m: &Meta) -> Option<String> {
    let unit = field_unit(m)?;
    if unit.scale != 1.
        || m.units.is_empty()
        || matches!(crate::units::canonical(&m.units), Some("°C"))
    {
        return None;
    }
    Some(unit.dim.product(LENGTH, -1.).label())
}

fn mass_fraction(m: &Meta) -> bool {
    if matches!(crate::units::canonical(&m.units), Some("kg/kg" | "g/kg")) {
        return true;
    }
    if m.units.trim() != "1" {
        // 比湿の勾配や移流を式の入力に戻す場合も、質量比の表記を保つ。
        let unit = normalized(&m.units);
        let mut words = unit.split_whitespace();
        return matches!(
            (words.next(), words.next()),
            (Some("kg" | "g"), Some("kg^-1" | "kg-1")) | (Some("kg/kg" | "g/kg"), _)
        );
    }
    let standard = m.standard_name.trim();
    if !matches!(standard, "" | "unknown" | "undefined") {
        return standard.eq_ignore_ascii_case("specific_humidity")
            || standard.eq_ignore_ascii_case("specific_humidity_anomaly");
    }
    m.long_name.eq_ignore_ascii_case("specific humidity")
        || matches!(
            m.name.rsplit('/').next(),
            Some("q" | "q2m" | "hus" | "huss" | "sphum" | "spfh")
        )
}

pub(crate) fn conversion(m: &Meta) -> Convert {
    let Some(value) = field_unit(m) else {
        return Convert {
            scale: 1.,
            offset: 0.,
        };
    };
    let celsius = crate::units::canonical(&m.units) == Some("°C");
    Convert {
        scale: value.scale,
        offset: if celsius && !crate::color::anomaly(m) {
            273.15
        } else {
            0.
        },
    }
}

fn coordinate(coord: Coord, grid: &Meta, integral: bool) -> Result<Dim> {
    let pressure = || unit(&grid.z_unit).is_some_and(|u| u.dim.matches(PRESSURE));
    let height = || unit(&grid.z_unit).is_some_and(|u| u.dim.matches(LENGTH));
    Ok(match coord {
        Coord::X | Coord::Y => LENGTH,
        Coord::Time => TIME,
        Coord::Pressure => {
            ensure!(pressure(), "気圧座標が必要です");
            PRESSURE
        }
        Coord::Height => {
            ensure!(height(), "高度座標が必要です");
            LENGTH
        }
        Coord::Level if pressure() && integral => MASS.product(LENGTH, -2.),
        Coord::Level if pressure() => PRESSURE,
        Coord::Level if height() => LENGTH,
        Coord::Level => bail!("鉛直座標の単位が不明です"),
    })
}

#[derive(Clone, Copy)]
enum Temperature {
    Absolute,
    Difference,
}

#[derive(Clone, Copy)]
struct Measure {
    dim: Option<Dim>,
    number: Option<f64>,
    fraction: bool,
    temperature: Option<Temperature>,
}

impl Measure {
    fn unknown() -> Self {
        Self {
            dim: None,
            number: None,
            fraction: false,
            temperature: None,
        }
    }

    fn label(self) -> String {
        match self.dim {
            Some(d) if d.matches(ONE) && self.fraction => "kg kg⁻¹".into(),
            Some(d) if d.matches(TIME.power(-1.)) && self.fraction => "kg kg⁻¹ s⁻¹".into(),
            Some(d) if d.matches(LENGTH.power(-1.)) && self.fraction => "kg kg⁻¹ m⁻¹".into(),
            Some(d) if d.matches(PRESSURE.power(-1.)) && self.fraction => "kg kg⁻¹ Pa⁻¹".into(),
            Some(d) => d.label(),
            None => String::new(),
        }
    }
}

fn is_double_gravity(tree: &Expr, fields: &[Meta]) -> bool {
    let Expr::Binary(Binary::Mul, a, b) = tree else {
        return false;
    };
    let gravity = |e: &Expr| match e {
        Expr::Constant(name) => constants::get(name)
            .is_some_and(|c| constants::get("g").is_some_and(|g| c.name == g.name)),
        _ => false,
    };
    let geopotential = |e: &Expr| match e {
        Expr::Field(id) => fields.get(*id).is_some_and(|m| {
            crate::units::geopotential_kind(m) == Some(crate::units::GeopotentialKind::Potential)
        }),
        _ => false,
    };
    (gravity(a) && geopotential(b)) || (gravity(b) && geopotential(a))
}

fn measure(tree: &Expr, fields: &[Meta], grid: &Meta) -> Result<Measure> {
    use Binary::*;
    Ok(match tree {
        Expr::Number(n) => Measure {
            dim: Some(ONE),
            number: Some(*n),
            fraction: false,
            temperature: None,
        },
        Expr::Constant(name) => {
            let c =
                constants::get(name).ok_or_else(|| anyhow::anyhow!("式の定数が見つかりません"))?;
            match unit(c.unit) {
                Some(u) => Measure {
                    dim: Some(u.dim),
                    number: u.dim.matches(ONE).then_some(c.value),
                    fraction: false,
                    temperature: u
                        .dim
                        .matches(TEMP)
                        .then_some(if c.name == "CELSIUS_OFFSET" {
                            Temperature::Difference
                        } else {
                            Temperature::Absolute
                        }),
                },
                None => Measure::unknown(),
            }
        }
        Expr::Field(id) => {
            let m = fields
                .get(*id)
                .ok_or_else(|| anyhow::anyhow!("式の変数が見つかりません"))?;
            match field_unit(m) {
                Some(u) => Measure {
                    dim: Some(u.dim),
                    number: None,
                    fraction: mass_fraction(m),
                    temperature: u.dim.matches(TEMP).then_some(if crate::color::anomaly(m) {
                        Temperature::Difference
                    } else {
                        Temperature::Absolute
                    }),
                },
                None => Measure::unknown(),
            }
        }
        Expr::Pending(_) => Measure::unknown(),
        Expr::Unary(op, value) => {
            let value = measure(value, fields, grid)?;
            let number = value
                .number
                .map(|x| match op {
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
                })
                .filter(|x| x.is_finite());
            let dim = match op {
                Unary::Neg | Unary::Abs => value.dim,
                Unary::Sqrt => value.dim.map(|d| d.power(0.5)),
                // 角度の入力は conversion でラジアンに換算済み。
                _ => {
                    ensure!(
                        value.dim.is_none_or(|d| d.matches(ONE)),
                        "三角・指数・対数関数の引数は無次元量か角度にしてください"
                    );
                    value.dim.map(|_| ONE)
                }
            };
            Measure {
                dim,
                number,
                fraction: value.fraction && matches!(op, Unary::Neg | Unary::Abs),
                temperature: match (op, value.temperature) {
                    (Unary::Neg | Unary::Abs, Some(Temperature::Difference)) => {
                        Some(Temperature::Difference)
                    }
                    (Unary::Abs, Some(Temperature::Absolute)) => Some(Temperature::Absolute),
                    _ => None,
                },
            }
        }
        Expr::Binary(op, a, b) => {
            let left = measure(a, fields, grid)?;
            let right = measure(b, fields, grid)?;
            let number = left
                .number
                .zip(right.number)
                .map(|(x, y)| match op {
                    Add => x + y,
                    Sub => x - y,
                    Mul => x * y,
                    Div => x / y,
                    Pow => x.powf(y),
                })
                .filter(|x| x.is_finite());
            match op {
                Add | Sub => {
                    // 数値オフセットは相手の SI 単位で指定したものとして扱う。
                    let dim = match (left.dim, right.dim) {
                        (Some(l), Some(r)) if l.matches(r) => Some(l),
                        (Some(l), Some(_)) if right.number.is_some() => Some(l),
                        (Some(_), Some(r)) if left.number.is_some() => Some(r),
                        (Some(_), Some(_))
                            if is_double_gravity(a, fields) || is_double_gravity(b, fields) =>
                        {
                            bail!(
                                "ジオポテンシャル z は既に m² s⁻² です。MSE には g*z ではなく z を使ってください"
                            )
                        }
                        (Some(_), Some(_)) => bail!(
                            "加減算する量の単位が一致しません（{} と {}）",
                            left.label(),
                            right.label()
                        ),
                        _ => None,
                    };
                    Measure {
                        dim,
                        number,
                        fraction: left.fraction && (right.fraction || right.number.is_some())
                            || right.fraction && left.number.is_some(),
                        temperature: match (*op, left.temperature, right.temperature) {
                            (Sub, Some(Temperature::Absolute), Some(Temperature::Absolute))
                            | (_, Some(Temperature::Difference), Some(Temperature::Difference)) => {
                                Some(Temperature::Difference)
                            }
                            (Add, Some(Temperature::Absolute), Some(_))
                            | (Add, Some(_), Some(Temperature::Absolute))
                            | (Sub, Some(Temperature::Absolute), Some(Temperature::Difference)) => {
                                Some(Temperature::Absolute)
                            }
                            (_, Some(t), None) if right.number.is_some() => Some(t),
                            (Add, None, Some(t)) if left.number.is_some() => Some(t),
                            (Sub, None, Some(Temperature::Difference)) if left.number.is_some() => {
                                Some(Temperature::Difference)
                            }
                            _ => None,
                        },
                    }
                }
                Mul | Div => {
                    let dim = left
                        .dim
                        .zip(right.dim)
                        .map(|(l, r)| l.product(r, if *op == Mul { 1. } else { -1. }));
                    Measure {
                        dim,
                        number,
                        fraction: left.fraction && !right.fraction
                            || *op == Mul && right.fraction && !left.fraction,
                        temperature: if right.dim.is_some_and(|d| d.matches(ONE)) {
                            left.temperature
                        } else if *op == Mul && left.dim.is_some_and(|d| d.matches(ONE)) {
                            right.temperature
                        } else {
                            None
                        },
                    }
                }
                Pow => {
                    let dim = match (left.dim, right.dim, right.number) {
                        (Some(l), Some(r), Some(n)) if r.matches(ONE) => Some(l.power(n)),
                        (Some(l), Some(r), _) if l.matches(ONE) && r.matches(ONE) => Some(ONE),
                        _ => None,
                    };
                    Measure {
                        dim,
                        number,
                        fraction: left.fraction && right.number == Some(1.),
                        temperature: if right.number == Some(1.) {
                            left.temperature
                        } else {
                            None
                        },
                    }
                }
            }
        }
        Expr::Diff(coord, value) | Expr::Integral(coord, _, _, value) => {
            let integral = matches!(tree, Expr::Integral(..));
            let value = measure(value, fields, grid)?;
            let axis = coordinate(*coord, grid, integral)?;
            let accumulated = integral
                && *coord == Coord::Time
                && grid
                    .time_method()
                    .is_some_and(|s| s.eq_ignore_ascii_case("sum"));
            let dim = value.dim.map(|d| {
                d.product(
                    axis,
                    if accumulated {
                        0.
                    } else if integral {
                        1.
                    } else {
                        -1.
                    },
                )
            });
            Measure {
                dim,
                number: None,
                fraction: value.fraction
                    && (!integral
                        || accumulated
                        || !matches!(coord, Coord::Level | Coord::Pressure | Coord::Height)),
                temperature: None,
            }
        }
    })
}

pub(crate) fn infer_with_difference(
    tree: &Expr,
    fields: &[Meta],
    grid: &Meta,
) -> Result<(String, bool)> {
    let result = measure(tree, fields, grid)?;
    let difference = result.dim.is_some_and(|d| d.matches(TEMP))
        && matches!(result.temperature, Some(Temperature::Difference));
    // 比熱や潜熱を使った単位質量あたりのエネルギーは熱力学の表記にする。
    let specific_energy = ENERGY.product(MASS, -1.);
    if let Some(dim) = result.dim
        && (dim.matches(specific_energy) || dim.matches(specific_energy.product(TIME, -1.)))
    {
        let mut heat = false;
        tree.visit(&mut |node| {
            if let Expr::Constant(name) = node
                && constants::get(name).is_some_and(|c| c.unit.starts_with("J kg^-1"))
            {
                heat = true;
            }
        });
        if heat {
            let unit = if dim.matches(specific_energy) {
                "J kg⁻¹"
            } else {
                "J kg⁻¹ s⁻¹"
            }
            .into();
            return Ok((unit, difference));
        }
    }
    Ok((result.label(), difference))
}

pub(crate) fn infer(tree: &Expr, fields: &[Meta], grid: &Meta) -> Result<String> {
    Ok(infer_with_difference(tree, fields, grid)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &str, units: &str) -> Meta {
        Meta {
            name: name.into(),
            units: units.into(),
            ..Default::default()
        }
    }

    fn f(id: usize) -> Expr {
        Expr::Field(id)
    }
    fn c(name: &'static str) -> Expr {
        Expr::Constant(name)
    }
    fn bin(op: Binary, a: Expr, b: Expr) -> Expr {
        Expr::Binary(op, Box::new(a), Box::new(b))
    }
    fn diff(axis: Coord, value: Expr) -> Expr {
        Expr::Diff(axis, Box::new(value))
    }
    fn integral(axis: Coord, value: Expr) -> Expr {
        Expr::Integral(axis, "1000".into(), "500".into(), Box::new(value))
    }

    #[test]
    fn converts_weather_units_to_si() {
        for (raw, scale, offset) in [
            ("g kg**-1", 0.001, 0.),
            ("kg/kg", 1., 0.),
            ("degC", 1., 273.15),
            ("K", 1., 0.),
            ("m s**-1", 1., 0.),
            ("kt", 1852. / 3600., 0.),
            ("km/h", 1. / 3.6, 0.),
            ("Pa/s", 1., 0.),
            ("hPa s^-1", 100., 0.),
            ("mb/s", 100., 0.),
            ("m² s⁻²", 1., 0.),
            ("mbar/hour", 100. / 3600., 0.),
        ] {
            let cv = conversion(&field("x", raw));
            assert!((cv.scale - scale).abs() < 1e-12, "{raw}: {}", cv.scale);
            assert!((cv.offset - offset).abs() < 1e-12, "{raw}: {}", cv.offset);
        }
        let anomaly = Meta {
            standard_name: "air_temperature_anomaly".into(),
            ..field("t", "degC")
        };
        assert_eq!(conversion(&anomaly).offset, 0.);
    }

    #[test]
    fn temperature_differences_follow_linear_arithmetic() -> Result<()> {
        use Binary::*;
        let fields = [
            field("t", "K"),
            field("r", "degC"),
            Meta {
                standard_name: "air_temperature_anomaly".into(),
                ..field("a", "degC")
            },
        ];
        let grid = Meta::default();
        let n = |x| Expr::Number(x);
        let cases = [
            (f(2), true),
            (bin(Sub, f(0), f(1)), true),
            (bin(Sub, f(0), c("STANDARD_SEA_LEVEL_TEMPERATURE")), true),
            (bin(Add, f(0), c("CELSIUS_OFFSET")), false),
            (bin(Mul, n(2.), f(2)), true),
            (bin(Div, f(2), n(2.)), true),
            (bin(Add, f(2), f(2)), true),
            (bin(Sub, f(2), f(2)), true),
            (Expr::Unary(Unary::Neg, Box::new(f(2))), true),
            (bin(Add, f(0), f(2)), false),
            (bin(Sub, f(0), f(2)), false),
            (Expr::Unary(Unary::Neg, Box::new(f(0))), false),
            (
                Expr::Unary(Unary::Sqrt, Box::new(bin(Pow, f(2), n(2.)))),
                false,
            ),
            (bin(Div, bin(Mul, f(2), f(0)), f(0)), false),
        ];
        for (tree, difference) in cases {
            assert_eq!(
                infer_with_difference(&tree, &fields, &grid)?,
                ("K".into(), difference)
            );
        }
        Ok(())
    }

    #[test]
    fn all_constant_units_are_recognized() {
        for c in constants::ALL {
            assert!(unit(c.unit).is_some(), "{}: {}", c.name, c.unit);
        }
    }

    #[test]
    fn mse_and_geopotential_diagnostics() -> Result<()> {
        use Binary::*;
        let grid = Meta::default();
        let fields = [
            field("t", "K"),
            field("z", "m**2 s**-2"),
            field("q", "g/kg"),
        ];
        let mse = bin(
            Add,
            bin(Add, bin(Mul, c("c_p"), f(0)), f(1)),
            bin(Mul, c("L_v"), f(2)),
        );
        assert_eq!(infer(&mse, &fields, &grid)?, "J kg⁻¹");
        let wrong = bin(Add, bin(Mul, c("c_p"), f(0)), bin(Mul, c("g"), f(1)));
        assert!(
            infer(&wrong, &fields, &grid)
                .unwrap_err()
                .to_string()
                .contains("既に")
        );
        let fields = [field("t", "K"), field("z", "m"), field("q", "kg/kg")];
        assert!(infer(&mse, &fields, &grid).is_err());
        let mse = bin(
            Add,
            bin(Add, bin(Mul, c("c_p"), f(0)), bin(Mul, c("g"), f(1))),
            bin(Mul, c("L_v"), f(2)),
        );
        assert_eq!(infer(&mse, &fields, &grid)?, "J kg⁻¹");
        Ok(())
    }

    #[test]
    fn derivatives_advection_and_integrals() -> Result<()> {
        use Binary::*;
        let grid = Meta {
            z_unit: "hPa".into(),
            ..Default::default()
        };
        let fields = [
            field("q", "g/kg"),
            field("u", "m s-1"),
            field("omega", "hPa/s"),
            field("t", "K"),
        ];
        assert_eq!(infer(&f(0), &fields, &grid)?, "kg kg⁻¹");
        let q = field("q", "1");
        assert_eq!(infer(&f(0), std::slice::from_ref(&q), &grid)?, "kg kg⁻¹");
        let humidity = Meta {
            standard_name: "relative_humidity".into(),
            ..q
        };
        assert_eq!(infer(&f(0), &[humidity], &grid)?, "1");
        assert_eq!(
            infer(&bin(Mul, f(1), diff(Coord::X, f(0))), &fields, &grid)?,
            "kg kg⁻¹ s⁻¹"
        );
        assert_eq!(
            infer(&bin(Mul, f(2), diff(Coord::Pressure, f(0))), &fields, &grid)?,
            "kg kg⁻¹ s⁻¹"
        );
        assert_eq!(infer(&diff(Coord::Time, f(3)), &fields, &grid)?, "K s⁻¹");
        assert_eq!(
            infer(&integral(Coord::Level, f(0)), &fields, &grid)?,
            "kg m⁻²"
        );
        assert_eq!(
            infer(&integral(Coord::Pressure, f(0)), &fields, &grid)?,
            "Pa"
        );
        assert!(infer(&diff(Coord::Height, f(0)), &fields, &grid).is_err());
        let height = Meta {
            z_unit: "m".into(),
            ..Default::default()
        };
        assert_eq!(infer(&integral(Coord::Level, f(0)), &fields, &height)?, "m");
        assert!(infer(&diff(Coord::Pressure, f(0)), &fields, &height).is_err());
        let sum = Meta {
            cell_methods: "time: sum".into(),
            ..Default::default()
        };
        assert_eq!(infer(&integral(Coord::Time, f(3)), &fields, &sum)?, "K");
        Ok(())
    }

    #[test]
    fn unknown_units_and_flexible_functions() -> Result<()> {
        use Binary::*;
        let fields = [
            field("t", "K"),
            field("mystery", "mystery_units"),
            field("z", "m"),
        ];
        let grid = Meta::default();
        assert_eq!(
            infer(&bin(Add, f(0), Expr::Number(2.)), &fields, &grid)?,
            "K"
        );
        assert!(infer(&bin(Add, f(0), f(2)), &fields, &grid).is_err());
        assert_eq!(infer(&bin(Add, f(0), f(1)), &fields, &grid)?, "");
        assert_eq!(infer(&f(0), &[field("x", "N/A")], &grid)?, "");
        let sin = Expr::Unary(Unary::Sin, Box::new(f(0)));
        let exp = Expr::Unary(Unary::Exp, Box::new(f(2)));
        assert!(infer(&sin, &fields, &grid).is_err());
        assert!(infer(&exp, &fields, &grid).is_err());
        let normalized = bin(Div, f(0), c("STANDARD_SEA_LEVEL_TEMPERATURE"));
        assert_eq!(
            infer(
                &Expr::Unary(Unary::Ln, Box::new(normalized)),
                &fields,
                &grid
            )?,
            "1"
        );
        assert_eq!(infer(&sin, &[field("angle", "degrees")], &grid)?, "1");
        assert_eq!(
            infer(&Expr::Unary(Unary::Exp, Box::new(f(1))), &fields, &grid)?,
            ""
        );
        let root = Expr::Unary(Unary::Sqrt, Box::new(bin(Pow, f(2), Expr::Number(2.))));
        assert_eq!(infer(&root, &fields, &grid)?, "m");
        Ok(())
    }
}
