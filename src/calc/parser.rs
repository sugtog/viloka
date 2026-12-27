//! 数式を既知の変数と定数に束縛する。名前の分割は一意に決まる場合だけ行う。
use super::{Binary, Coord, Expr, Names, Parsed, Symbol, Unary, constants, latex};
use anyhow::{Result, ensure};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

const MAX_INPUT: usize = 8192;
const MAX_DEPTH: usize = 64;
const MAX_NODES: usize = 512;

fn error(input: &str, pos: usize, message: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!("位置 {}: {message}", input[..pos].chars().count() + 1)
}

fn ident_start(c: char) -> bool {
    c == '_' || c.is_alphabetic()
}

fn ident_part(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

pub(super) fn identifier(s: &str) -> bool {
    s.chars().next().is_some_and(ident_start) && s.chars().all(ident_part)
}

// where と左辺の = は括弧と引用変数の外側だけで区切る。
struct Sections {
    label: Option<String>,
    start: usize,
    end: usize,
    coefficients: BTreeMap<String, f64>,
}
fn sections(input: &str, names: &Names) -> Result<Sections> {
    let mut quoted = false;
    let mut depth = 0usize;
    let mut equal = None;
    let mut where_at = None;
    for (i, c) in input.char_indices() {
        if c == '`' {
            quoted = !quoted;
        } else if !quoted {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                '=' if depth == 0 => {
                    if equal.replace(i).is_some() {
                        return Err(error(input, i, "= は左辺名の後に一度だけ指定してください"));
                    }
                }
                'w' if depth == 0
                    && i > 0
                    && input[..i].ends_with(char::is_whitespace)
                    && input[i..].starts_with("where")
                    && input[i + 5..].starts_with(char::is_whitespace) =>
                {
                    where_at = Some(i);
                    break;
                }
                _ => {}
            }
        }
    }
    let end = where_at.unwrap_or(input.len());
    let label = if let Some(i) = equal {
        let label = input[..i].trim();
        if label.is_empty() {
            return Err(error(input, i, "= の左に結果名を指定してください"));
        }
        Some(label.to_owned())
    } else {
        None
    };
    let start = equal.map_or(0, |i| i + 1);
    let mut coefficients = BTreeMap::new();
    if let Some(i) = where_at {
        let mut offset = i + 5;
        for item in input[offset..].split(',') {
            let pos = offset + item.len() - item.trim_start().len();
            let Some((name, value)) = item.split_once('=') else {
                return Err(error(
                    input,
                    pos,
                    "where の後は a=2, b=.5 のように指定してください",
                ));
            };
            let name = name.trim();
            if !identifier(name) {
                return Err(error(input, pos, "係数名が不正です"));
            }
            if names.entries.contains_key(name)
                || constants::get(name).is_some()
                || function(name).is_some()
                || derivative(name).is_some()
                || matches!(name, "diff" | "integral")
            {
                return Err(error(
                    input,
                    pos,
                    format!("係数 {name} は変数、定数または関数と重複しています"),
                ));
            }
            let value = value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| error(input, pos, "係数には有限の数値を指定してください"))?;
            if coefficients.insert(name.to_owned(), value).is_some() {
                return Err(error(input, pos, format!("係数 {name} が重複しています")));
            }
            offset += item.len() + 1;
        }
    }
    Ok(Sections {
        label,
        start,
        end,
        coefficients,
    })
}

fn function(name: &str) -> Option<Unary> {
    Some(match name {
        "abs" => Unary::Abs,
        "sqrt" => Unary::Sqrt,
        "sin" => Unary::Sin,
        "cos" => Unary::Cos,
        "tan" => Unary::Tan,
        "asin" => Unary::Asin,
        "acos" => Unary::Acos,
        "atan" => Unary::Atan,
        "exp" => Unary::Exp,
        "log" | "ln" => Unary::Ln,
        "log10" => Unary::Log10,
        _ => return None,
    })
}

fn derivative(name: &str) -> Option<Coord> {
    Some(match name {
        "dx" => Coord::X,
        "dy" => Coord::Y,
        "dt" => Coord::Time,
        "dp" => Coord::Pressure,
        "dz" => Coord::Height,
        _ => return None,
    })
}

pub(super) fn callable(name: &str) -> bool {
    function(name).is_some() || derivative(name).is_some() || matches!(name, "diff" | "integral")
}

fn coordinate(name: &str) -> Option<Coord> {
    Some(match name {
        "x" | "lon" => Coord::X,
        "y" | "lat" => Coord::Y,
        "t" | "time" => Coord::Time,
        "lev" | "plev" | "level" => Coord::Level,
        "p" | "pressure" => Coord::Pressure,
        "z" | "height" => Coord::Height,
        _ => return None,
    })
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind<'a> {
    Number(f64),
    Name(&'a str),
    Quoted(&'a str),
    Index(usize),
    Char(char),
    End,
}

#[derive(Clone, Copy)]
struct Token<'a> {
    kind: Kind<'a>,
    start: usize,
    end: usize,
}

struct Node {
    expr: Expr,
    depth: usize,
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    end: usize,
    names: &'a Names,
    coefficients: BTreeMap<String, f64>,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Result<Token<'a>> {
        let rest = &self.input[self.pos..self.end];
        let start = self.pos + rest.len() - rest.trim_start().len();
        let rest = &self.input[start..self.end];
        let Some(c) = rest.chars().next() else {
            return Ok(Token {
                kind: Kind::End,
                start,
                end: start,
            });
        };
        // GRIB の 2t, 10u など実在する名前は 2*t, 10*u より優先する。
        if c.is_ascii_digit() {
            let name = rest.split(|ch: char| !ident_part(ch)).next().unwrap();
            if name.chars().any(ident_start) && self.names.entries.contains_key(name) {
                return Ok(Token {
                    kind: Kind::Name(name),
                    start,
                    end: start + name.len(),
                });
            }
        }
        let (kind, len) = if c.is_ascii_digit()
            || c == '.' && rest.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        {
            let bytes = rest.as_bytes();
            let mut i = 0;
            while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if bytes.get(i) == Some(&b'.') {
                i += 1;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
            }
            if matches!(bytes.get(i), Some(b'e' | b'E')) {
                let mut j = i + 1;
                if matches!(bytes.get(j), Some(b'+' | b'-')) {
                    j += 1;
                }
                if bytes.get(j).is_some_and(u8::is_ascii_digit) {
                    i = j + 1;
                    while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                    }
                }
            }
            let n = rest[..i]
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
                .ok_or_else(|| error(self.input, start, "有限の数値を指定してください"))?;
            if bytes.get(i) == Some(&b'.') {
                return Err(error(self.input, start, "有限の数値を指定してください"));
            }
            (Kind::Number(n), i)
        } else if ident_start(c) {
            let mut i = rest
                .char_indices()
                .take_while(|(_, c)| ident_part(*c))
                .map(|(i, c)| i + c.len_utf8())
                .last()
                .unwrap();
            if &rest[..i] == "const" && rest[i..].starts_with('.') {
                i += 1;
                let n = rest[i..]
                    .char_indices()
                    .take_while(|(_, c)| ident_part(*c))
                    .map(|(j, c)| j + c.len_utf8())
                    .last()
                    .unwrap_or(0);
                i += n;
            }
            (Kind::Name(&rest[..i]), i)
        } else if c == '`' {
            let len = rest[1..]
                .find('`')
                .ok_or_else(|| error(self.input, start, "引用変数を ` で閉じてください"))?;
            (Kind::Quoted(&rest[1..1 + len]), len + 2)
        } else if c == '@' {
            let n = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
            let i = rest[1..1 + n]
                .parse::<usize>()
                .map_err(|_| error(self.input, start, "変数番号は @1 のように指定してください"))?;
            (Kind::Index(i), n + 1)
        } else if "+-*/^(),".contains(c) {
            (Kind::Char(c), c.len_utf8())
        } else {
            return Err(error(self.input, start, format!("未対応の文字 {c}")));
        };
        Ok(Token {
            kind,
            start,
            end: start + len,
        })
    }

    fn take(&mut self) -> Result<Token<'a>> {
        let token = self.peek()?;
        self.pos = token.end;
        Ok(token)
    }

    fn expect(&mut self, c: char) -> Result<()> {
        let token = self.take()?;
        if token.kind != Kind::Char(c) {
            return Err(error(self.input, token.start, format!("{c} が必要です")));
        }
        Ok(())
    }

    fn node(&mut self, expr: Expr, depth: usize, pos: usize) -> Result<Node> {
        self.nodes += 1;
        if self.nodes > MAX_NODES || depth > MAX_DEPTH {
            return Err(error(
                self.input,
                pos,
                "式の項数または深さが上限を超えています",
            ));
        }
        Ok(Node { expr, depth })
    }

    fn binary(&mut self, op: Binary, left: Node, right: Node, pos: usize) -> Result<Node> {
        let depth = 1 + left.depth.max(right.depth);
        self.node(
            Expr::Binary(op, Box::new(left.expr), Box::new(right.expr)),
            depth,
            pos,
        )
    }

    fn known(&self, name: &str) -> bool {
        self.names.entries.contains_key(name)
            || self.coefficients.contains_key(name)
            || constants::get(name).is_some()
    }

    fn symbol(&mut self, name: &str, pos: usize, quoted: bool) -> Result<Node> {
        let expr = if let Some(symbol) = self.names.entries.get(name) {
            match symbol {
                Symbol::Field(i) => Expr::Field(*i),
                Symbol::Pending(s) => Expr::Pending(s.clone()),
                Symbol::Ambiguous => {
                    return Err(error(
                        self.input,
                        pos,
                        format!("{name} は同名の変数が複数あります。@番号で指定してください"),
                    ));
                }
            }
        } else if quoted {
            return Err(error(
                self.input,
                pos,
                format!("変数 {name} が見つかりません"),
            ));
        } else if let Some(value) = self.coefficients.get(name) {
            Expr::Number(*value)
        } else if let Some(c) = constants::get(name) {
            Expr::Constant(c.name)
        } else {
            return Err(error(self.input, pos, format!("{name} が見つかりません")));
        };
        self.node(expr, 1, pos)
    }

    fn name(&mut self, name: &str, pos: usize) -> Result<Node> {
        if let Some(key) = name.strip_prefix("const.") {
            let c = constants::get(key)
                .ok_or_else(|| error(self.input, pos, format!("定数 {key} が見つかりません")))?;
            return self.node(Expr::Constant(c.name), 1, pos);
        }
        if self.known(name) {
            return self.symbol(name, pos, false);
        }
        // 分割数を2で打ち切り、複数の解があれば * を求める。
        if name.len() > 128 {
            return Err(error(
                self.input,
                pos,
                "未知の名前です。積は * で区切ってください",
            ));
        }
        let call_suffix = self.peek()?.kind == Kind::Char('(');
        let mut boundaries: Vec<usize> = name.char_indices().map(|(i, _)| i).collect();
        boundaries.push(name.len());
        let n = boundaries.len() - 1;
        let mut ways = vec![0u8; n + 1];
        let mut next = vec![0usize; n];
        ways[n] = 1;
        for i in (0..n).rev() {
            for j in i + 1..=n {
                let part = &name[boundaries[i]..boundaries[j]];
                if ways[j] != 0 && (self.known(part) || j == n && call_suffix && callable(part)) {
                    next[i] = j;
                    ways[i] = (ways[i] + ways[j]).min(2);
                    if ways[i] == 2 {
                        break;
                    }
                }
            }
        }
        if ways[0] == 0 {
            return Err(error(self.input, pos, format!("{name} が見つかりません")));
        }
        if ways[0] > 1 {
            return Err(error(
                self.input,
                pos,
                format!("{name} の積の解釈が複数あります。* で区切ってください"),
            ));
        }
        // 残りを次のトークンとして読むと XY^2 が X * Y^2 になる。
        let end = boundaries[next[0]];
        self.pos = pos + end;
        self.symbol(&name[..end], pos, false)
    }

    fn axis(&mut self) -> Result<Coord> {
        let token = self.take()?;
        if let Kind::Name(name) = token.kind
            && let Some(axis) = coordinate(name)
        {
            return Ok(axis);
        }
        Err(error(
            self.input,
            token.start,
            "軸は x, y, t, lev, p, z から指定してください",
        ))
    }

    fn bound(&mut self) -> Result<String> {
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"^([+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)(?:\s*[\p{L}°][\p{L}\p{N}°/_-]*)?$"
        ).unwrap()
        });
        static DATE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"(?i)^(?:[0-9]{4}(?:[-/][0-9]{1,2}(?:[-/][0-9]{1,2})?|[0-9]{4})?(?:(?:T|\s+)[0-9]{1,2}(?::?[0-9]{2}(?::?[0-9]{2})?)?)?|[0-9]{1,2}:[0-9]{2}(?::[0-9]{2})?)(?:\s*(?:Z|UTC|GMT|[+-][0-9]{1,2}(?::?[0-9]{2})?))?$"
        ).unwrap()
        });
        let rest = &self.input[self.pos..self.end];
        let len = rest.find([',', ')']).unwrap_or(rest.len());
        let raw = rest[..len].trim();
        let pos = self.pos + rest[..len].len() - rest[..len].trim_start().len();
        let raw = raw
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
            .or_else(|| raw.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
            .unwrap_or(raw);
        let numeric = NUMBER
            .captures(raw)
            .is_some_and(|c| c[1].parse::<f64>().is_ok_and(f64::is_finite));
        let index = raw.strip_prefix('#').is_some_and(|s| {
            let s = s.strip_prefix('-').unwrap_or(s);
            !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
        });
        if !(numeric || DATE.is_match(raw) || index || identifier(raw)) {
            return Err(error(
                self.input,
                pos,
                "積分の端点は数値、日時、軸の端点名で指定してください",
            ));
        }
        self.pos += len;
        Ok(raw.to_owned())
    }

    fn call(&mut self, name: &str, pos: usize, depth: usize) -> Result<Node> {
        self.expect('(')?;
        let arg = self.expr(0, depth + 1)?;
        let result = if name == "diff" || name == "integral" {
            self.expect(',')?;
            let axis = self.axis()?;
            let d = arg.depth + 1;
            if name == "diff" {
                self.node(Expr::Diff(axis, Box::new(arg.expr)), d, pos)?
            } else {
                self.expect(',')?;
                let a = self.bound()?;
                self.expect(',')?;
                let b = self.bound()?;
                self.node(Expr::Integral(axis, a, b, Box::new(arg.expr)), d, pos)?
            }
        } else if let Some(axis) = derivative(name) {
            let d = arg.depth + 1;
            self.node(Expr::Diff(axis, Box::new(arg.expr)), d, pos)?
        } else {
            let d = arg.depth + 1;
            self.node(
                Expr::Unary(function(name).unwrap(), Box::new(arg.expr)),
                d,
                pos,
            )?
        };
        self.expect(')')?;
        Ok(result)
    }

    // べきは右結合。単項符号より強く、暗黙の積は * と同じ優先順位。
    fn expr(&mut self, min: u8, depth: usize) -> Result<Node> {
        if depth > MAX_DEPTH {
            return Err(error(self.input, self.pos, "式の深さが上限を超えています"));
        }
        let token = self.take()?;
        let mut left = match token.kind {
            Kind::Number(n) => self.node(Expr::Number(n), 1, token.start)?,
            Kind::Quoted(s) => self.symbol(s, token.start, true)?,
            Kind::Index(i) => {
                let id = i
                    .checked_sub(self.names.base)
                    .filter(|&i| i < self.names.count)
                    .ok_or_else(|| error(self.input, token.start, "変数番号が範囲外です"))?;
                self.node(Expr::Field(id), 1, token.start)?
            }
            Kind::Name(name) => {
                if callable(name) && self.peek()?.kind == Kind::Char('(') {
                    self.call(name, token.start, depth)?
                } else {
                    self.name(name, token.start)?
                }
            }
            Kind::Char('(') => {
                let value = self.expr(0, depth + 1)?;
                self.expect(')')?;
                value
            }
            Kind::Char('+' | '-') => {
                let value = self.expr(25, depth + 1)?;
                if token.kind == Kind::Char('-') {
                    let d = value.depth + 1;
                    self.node(
                        Expr::Unary(Unary::Neg, Box::new(value.expr)),
                        d,
                        token.start,
                    )?
                } else {
                    value
                }
            }
            _ => {
                return Err(error(
                    self.input,
                    token.start,
                    "数値、変数または ( が必要です",
                ));
            }
        };
        loop {
            let token = self.peek()?;
            let (op, lb, rb, implicit) = match token.kind {
                Kind::Char('+') => (Binary::Add, 10, 11, false),
                Kind::Char('-') => (Binary::Sub, 10, 11, false),
                Kind::Char('*') => (Binary::Mul, 20, 21, false),
                Kind::Char('/') => (Binary::Div, 20, 21, false),
                Kind::Char('^') => (Binary::Pow, 30, 30, false),
                Kind::Number(_)
                | Kind::Name(_)
                | Kind::Quoted(_)
                | Kind::Index(_)
                | Kind::Char('(') => (Binary::Mul, 20, 21, true),
                _ => break,
            };
            if lb < min {
                break;
            }
            if !implicit {
                self.take()?;
            }
            let right = self.expr(rb, depth + 1)?;
            left = self.binary(op, left, right, token.start)?;
        }
        Ok(left)
    }
}

pub(crate) fn parse(input: &str, names: &Names) -> Result<Parsed> {
    ensure!(
        input.len() <= MAX_INPUT,
        "式は {MAX_INPUT} byte 以内で指定してください"
    );
    // TeX の正規化も深い括弧を再帰処理するため先に制限する。
    let mut depth = 0usize;
    let mut quoted = false;
    for (i, c) in input.char_indices() {
        if c == '`' {
            quoted = !quoted;
        }
        if !quoted {
            if matches!(c, '(' | '{' | '[') {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(error(input, i, "括弧の深さが上限を超えています"));
                }
            } else if matches!(c, ')' | '}' | ']') {
                depth = depth.saturating_sub(1);
            }
        }
    }
    let normalized = latex::normalize(input)?;
    ensure!(normalized.len() <= MAX_INPUT, "正規化した式が長すぎます");
    let result = parse_normalized(&normalized, names);
    if normalized == input {
        result
    } else {
        result.map_err(|e| anyhow::anyhow!("正規化後の式 {normalized}: {e}"))
    }
}

fn parse_normalized(input: &str, names: &Names) -> Result<Parsed> {
    let Sections {
        label,
        start,
        end,
        coefficients,
    } = sections(input, names)?;
    let mut parser = Parser {
        input,
        pos: start,
        end,
        names,
        coefficients,
        nodes: 0,
    };
    let tree = parser.expr(0, 0)?.expr;
    let rest = parser.peek()?;
    if rest.kind != Kind::End {
        return Err(error(input, rest.start, "式の後に余分な入力があります"));
    }
    Ok(Parsed { label, tree })
}

#[cfg(test)]
mod tests;
