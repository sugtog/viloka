//! 計算用の LaTeX 部分集合を通常式へ変換する。TeX は実行しない。
use anyhow::{Context, Result, bail, ensure};

const MAX_DEPTH: usize = 48;
const MAX_PARTS: usize = 1024;

fn function(name: &str) -> bool {
    matches!(
        name,
        "sin"
            | "cos"
            | "tan"
            | "asin"
            | "acos"
            | "atan"
            | "exp"
            | "ln"
            | "log"
            | "log10"
            | "sqrt"
            | "abs"
            | "diff"
            | "integral"
    )
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '.'
}

// 引用識別子と where 節は通常式のパーサにそのまま渡す。
pub(crate) fn normalize(input: &str) -> Result<String> {
    ensure!(input.len() <= 8192, "数式が長すぎます");
    let chars: Vec<char> = input.chars().collect();
    let mut quoted = false;
    let mut latex = false;
    let mut end = chars.len();
    let mut expression_start = 0;
    for (i, &c) in chars.iter().enumerate() {
        if c == '`' {
            quoted = !quoted;
        } else if !quoted {
            if c.is_whitespace()
                && (i == 0 || !chars[i - 1].is_whitespace())
                && chars[i..]
                    .iter()
                    .copied()
                    .skip_while(|c| c.is_whitespace())
                    .take(5)
                    .eq("where".chars())
            {
                let after = chars[i..].iter().position(|c| !c.is_whitespace()).unwrap() + i + 5;
                if chars.get(after).is_some_and(|c| c.is_whitespace()) {
                    end = i;
                    break;
                }
            }
            if c == '=' && expression_start == 0 {
                expression_start = i + 1;
            }
            latex |= matches!(c, '\\' | '∂' | '{' | '}' | '$');
        }
    }
    if !latex {
        return Ok(input.to_owned());
    }
    check_delimiters(&chars[expression_start..end])?;
    let mut parts = 0;
    let prefix: String = chars[..expression_start].iter().collect();
    let expression = translate(&chars[expression_start..end], 0, &mut parts)?;
    Ok(format!(
        "{prefix}{expression}{}",
        chars[end..].iter().collect::<String>()
    ))
}

// \left と \right は対応する区切り記号とともに確認する。
fn check_delimiters(chars: &[char]) -> Result<()> {
    let mut stack = Vec::new();
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '`' {
            quoted = !quoted;
            i += 1;
        } else if !quoted && chars[i] == '\\' {
            let start = i;
            i += 1;
            let command = i;
            while chars.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
                i += 1;
            }
            let name: String = chars[command..i].iter().collect();
            if name == "left" || name == "right" {
                while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                    i += 1;
                }
                let c = chars.get(i).copied();
                if name == "left" {
                    let close = match c {
                        Some('(') => ')',
                        Some('[') => ']',
                        Some('|') => '|',
                        _ => bail!(
                            "位置 {}: \\left の後には (, [ または | が必要です",
                            start + 1
                        ),
                    };
                    stack.push(close);
                    ensure!(stack.len() <= MAX_DEPTH, "数式の入れ子が深すぎます");
                } else {
                    ensure!(
                        c.is_some() && stack.pop() == c,
                        "位置 {}: \\right に対応する \\left がありません",
                        start + 1
                    );
                }
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    ensure!(stack.is_empty(), "\\left に対応する \\right がありません");
    Ok(())
}

struct Reader<'a> {
    chars: Vec<char>,
    pos: usize,
    parts: &'a mut usize,
}

fn translate(chars: &[char], depth: usize, parts: &mut usize) -> Result<String> {
    ensure!(depth <= MAX_DEPTH, "数式の入れ子が深すぎます");
    let mut reader = Reader {
        chars: chars.to_vec(),
        pos: 0,
        parts,
    };
    reader.sequence(depth).map_err(|err| {
        if err.to_string().starts_with("LaTeX 部分式") {
            return err;
        }
        let start = reader.pos.saturating_sub(30);
        let end = (reader.pos + 30).min(chars.len());
        let fragment: String = chars[start..end].iter().collect();
        anyhow::anyhow!(
            "LaTeX 部分式 {fragment:?} の位置 {}: {err}",
            reader.pos - start + 1
        )
    })
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn spaces(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.pos += 1;
        }
    }

    fn starts(&self, s: &str) -> bool {
        self.chars[self.pos..]
            .iter()
            .copied()
            .take(s.chars().count())
            .eq(s.chars())
    }

    fn command(&mut self) -> Result<String> {
        ensure!(self.peek() == Some('\\'), "LaTeX コマンドが必要です");
        self.pos += 1;
        let start = self.pos;
        while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
            self.pos += 1;
        }
        if start == self.pos {
            let c = self.peek().context("途中で終わった LaTeX コマンドです")?;
            self.pos += 1;
            return Ok(c.to_string());
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn group(&mut self, open: char, close: char) -> Result<Vec<char>> {
        self.spaces();
        ensure!(self.peek() == Some(open), "'{open}' が必要です");
        self.pos += 1;
        let start = self.pos;
        let mut level = 1;
        let mut quoted = false;
        while let Some(c) = self.peek() {
            if c == '`' {
                quoted = !quoted;
            } else if !quoted {
                if c == close {
                    level -= 1;
                    if level == 0 {
                        let result = self.chars[start..self.pos].to_vec();
                        self.pos += 1;
                        return Ok(result);
                    }
                } else if c == open && open != close {
                    level += 1;
                    ensure!(level <= MAX_DEPTH, "数式の入れ子が深すぎます");
                }
            }
            self.pos += 1;
        }
        bail!("'{close}' がありません")
    }

    fn word(&mut self) -> String {
        let start = self.pos;
        while self.peek().is_some_and(word_char) {
            if self.peek() == Some('_') && self.chars.get(self.pos + 1) == Some(&'{') {
                break;
            }
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    fn subscript(&mut self, mut name: String, depth: usize) -> Result<String> {
        if self.starts("_{") {
            self.pos += 1;
            let sub = self.group('{', '}')?;
            let sub = translate(&sub, depth + 1, self.parts)?;
            ensure!(
                !sub.is_empty() && sub.chars().all(word_char),
                "添字には識別子または数値を指定してください"
            );
            name.push('_');
            name.push_str(&sub);
        }
        Ok(name)
    }

    // 引数は括弧で囲んだ式か一つの識別子とする。
    fn argument(&mut self, depth: usize) -> Result<String> {
        self.spaces();
        if self.starts("\\left") {
            ensure!(self.command()? == "left", "未対応の LaTeX コマンドです");
            self.spaces();
        }
        match self.peek() {
            Some('{') | Some('(') => {
                let open = self.peek().unwrap();
                let close = if open == '{' { '}' } else { ')' };
                let raw = self.group(open, close)?;
                translate(&raw, depth + 1, self.parts)
            }
            Some('\\') => {
                let cmd = self.command()?;
                self.named(&cmd, depth + 1)
            }
            Some(c) if word_char(c) && c != '_' => {
                let name = self.word();
                self.subscript(name, depth)
            }
            _ => bail!("数式の引数が必要です"),
        }
    }

    fn exponent(&mut self, depth: usize) -> Result<String> {
        self.spaces();
        match self.peek() {
            Some('{') => {
                let raw = self.group('{', '}')?;
                translate(&raw, depth + 1, self.parts)
            }
            Some('\\') => {
                let cmd = self.command()?;
                self.named(&cmd, depth + 1)
            }
            Some(c) if c.is_alphanumeric() || c == '.' => {
                self.pos += 1;
                Ok(c.to_string())
            }
            _ => bail!("べきには数値、識別子または {{...}} を指定してください"),
        }
    }

    fn named(&mut self, cmd: &str, depth: usize) -> Result<String> {
        ensure!(depth <= MAX_DEPTH, "数式の入れ子が深すぎます");
        match cmd {
            "mathrm" | "mathit" | "operatorname" => {
                let raw = self.group('{', '}')?;
                let name = translate(&raw, depth + 1, self.parts)?;
                ensure!(
                    !name.is_empty() && name.chars().all(word_char),
                    "識別子を指定してください"
                );
                Ok(name)
            }
            "pi" => Ok("pi".into()),
            "alpha" | "beta" | "gamma" | "delta" | "epsilon" | "theta" | "lambda" | "mu"
            | "rho" | "sigma" | "tau" | "phi" | "omega" => Ok(cmd.into()),
            _ => bail!("未対応の LaTeX コマンド \\{cmd}"),
        }
    }

    fn axis(&mut self, depth: usize) -> Result<String> {
        let axis = self.argument(depth + 1)?;
        ensure!(
            matches!(
                axis.as_str(),
                "x" | "y" | "z" | "p" | "t" | "lev" | "lon" | "lat" | "time"
            ),
            "未対応の微分・積分座標 {axis}"
        );
        Ok(axis)
    }

    fn partial(&mut self, depth: usize) -> Result<String> {
        let arg = self.argument(depth + 1)?;
        self.spaces();
        ensure!(self.peek() == Some('/'), "偏微分には /∂x の形が必要です");
        self.pos += 1;
        self.spaces();
        if self.peek() == Some('∂') {
            self.pos += 1;
        } else {
            ensure!(
                self.command()? == "partial",
                "偏微分の分母には ∂x が必要です"
            );
        }
        let axis = self.axis(depth + 1)?;
        Ok(format!("diff({arg},{axis})"))
    }

    fn fraction(&mut self, depth: usize) -> Result<String> {
        let num = self.group('{', '}')?;
        let den = self.group('{', '}')?;
        let num_partial = partial_arg(&num);
        let den_partial = partial_arg(&den);
        match (num_partial, den_partial) {
            (Some(num), Some(den)) => {
                let arg = translate(num, depth + 1, self.parts)?;
                let axis = translate(den, depth + 1, self.parts)?;
                let mut axis = axis.trim();
                while let Some(inner) = axis.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
                    axis = inner.trim();
                }
                ensure!(
                    matches!(
                        axis,
                        "x" | "y" | "z" | "p" | "t" | "lev" | "lon" | "lat" | "time"
                    ),
                    "未対応の偏微分座標 {axis}"
                );
                ensure!(!arg.is_empty(), "偏微分の対象が必要です");
                Ok(format!("diff({arg},{axis})"))
            }
            (None, None) => {
                let num = translate(&num, depth + 1, self.parts)?;
                let den = translate(&den, depth + 1, self.parts)?;
                ensure!(
                    !num.is_empty() && !den.is_empty(),
                    "分数の分子と分母が必要です"
                );
                Ok(format!("(({num})/({den}))"))
            }
            _ => bail!("偏微分は \\frac{{\\partial q}}{{\\partial x}} の形で指定してください"),
        }
    }

    fn bound(&mut self) -> Result<String> {
        self.spaces();
        let raw = if self.peek() == Some('{') {
            self.group('{', '}')?.iter().collect::<String>()
        } else {
            let start = self.pos;
            while self
                .peek()
                .is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | 'e' | 'E'))
            {
                self.pos += 1;
            }
            self.chars[start..self.pos].iter().collect()
        };
        let raw = raw.trim();
        ensure!(
            raw.parse::<f64>().is_ok_and(f64::is_finite),
            "積分の端点には有限の数値が必要です"
        );
        Ok(raw.to_owned())
    }

    fn integral(&mut self, depth: usize) -> Result<String> {
        let mut lower = None;
        let mut upper = None;
        for _ in 0..2 {
            self.spaces();
            match self.peek() {
                Some('_') if lower.is_none() => {
                    self.pos += 1;
                    lower = Some(self.bound()?);
                }
                Some('^') if upper.is_none() => {
                    self.pos += 1;
                    upper = Some(self.bound()?);
                }
                _ => break,
            }
        }
        let lower = lower.context("積分の下端が必要です")?;
        let upper = upper.context("積分の上端が必要です")?;
        let start = self.pos;
        let mut level = 0usize;
        let mut quoted = false;
        while let Some(c) = self.peek() {
            if c == '`' {
                quoted = !quoted;
            } else if !quoted {
                if level == 0 {
                    ensure!(
                        !self.starts("\\int"),
                        "入れ子の積分には integral を使ってください"
                    );
                    let mut diff = None;
                    for (text, axis) in [
                        ("\\mathrm{d}x", "x"),
                        ("\\mathrm{d}y", "y"),
                        ("\\mathrm{d}z", "z"),
                        ("\\mathrm{d}p", "p"),
                        ("\\mathrm{d}t", "t"),
                        ("\\mathrm{dx}", "x"),
                        ("\\mathrm{dy}", "y"),
                        ("\\mathrm{dz}", "z"),
                        ("\\mathrm{dp}", "p"),
                        ("\\mathrm{dt}", "t"),
                        ("dx", "x"),
                        ("dy", "y"),
                        ("dz", "z"),
                        ("dp", "p"),
                        ("dt", "t"),
                    ] {
                        let after = self.pos + text.chars().count();
                        let boundary = text.starts_with('\\')
                            || self.pos == start
                            || !word_char(self.chars[self.pos - 1]);
                        if boundary
                            && self.starts(text)
                            && !self.chars.get(after).is_some_and(|&c| word_char(c))
                        {
                            diff = Some((axis, after));
                            break;
                        }
                    }
                    if let Some((axis, after)) = diff {
                        let arg = translate(&self.chars[start..self.pos], depth + 1, self.parts)?;
                        ensure!(!arg.is_empty(), "積分の対象が必要です");
                        self.pos = after;
                        return Ok(format!("integral({arg},{axis},{lower},{upper})"));
                    }
                }
                match c {
                    '(' | '{' | '[' => {
                        level += 1;
                        ensure!(level <= MAX_DEPTH, "数式の入れ子が深すぎます");
                    }
                    ')' | '}' | ']' => {
                        ensure!(level > 0, "積分の微分記号がありません");
                        level -= 1;
                    }
                    _ => {}
                }
            }
            self.pos += 1;
        }
        bail!("積分には \\,dp や \\,dz のような微分記号が必要です")
    }

    fn sequence(&mut self, depth: usize) -> Result<String> {
        ensure!(depth <= MAX_DEPTH, "数式の入れ子が深すぎます");
        let mut result = String::new();
        let mut previous_atom = false;
        let mut previous_function = false;
        loop {
            self.spaces();
            let Some(c) = self.peek() else { break };
            *self.parts += 1;
            ensure!(*self.parts <= MAX_PARTS, "数式の項が多すぎます");
            let mut callable = false;
            let mut group = false;
            let atom = match c {
                '\\' => {
                    let cmd = self.command()?;
                    let cmd = match cmd.as_str() {
                        "arcsin" => "asin".to_owned(),
                        "arccos" => "acos".to_owned(),
                        "arctan" => "atan".to_owned(),
                        _ => cmd,
                    };
                    match cmd.as_str() {
                        "left" | "right" | "," | ";" | "!" | " " | "quad" | "qquad" => continue,
                        "cdot" | "times" | "div" => {
                            result.push(if cmd == "div" { '/' } else { '*' });
                            previous_atom = false;
                            previous_function = false;
                            continue;
                        }
                        "frac" => self.fraction(depth + 1)?,
                        "partial" => self.partial(depth + 1)?,
                        "int" => self.integral(depth + 1)?,
                        s if function(s) && !matches!(s, "diff" | "integral") => {
                            let mut power = None;
                            let mut name = s;
                            self.spaces();
                            if s == "log" && self.starts("_{") {
                                self.pos += 1;
                                let base: String = self.group('{', '}')?.iter().collect();
                                name = match base.trim() {
                                    "10" => "log10",
                                    "e" => "ln",
                                    _ => bail!("対数の底には 10 または e を指定してください"),
                                };
                            }
                            if self.peek() == Some('^') {
                                self.pos += 1;
                                power = Some(self.exponent(depth + 1)?);
                            }
                            self.spaces();
                            let grouped = matches!(self.peek(), Some('{') | Some('('))
                                || self.starts("\\left");
                            let mut arg = self.argument(depth + 1)?;
                            self.spaces();
                            if !grouped && name != "sqrt" && self.peek() == Some('^') {
                                self.pos += 1;
                                let exponent = self.exponent(depth + 1)?;
                                arg = format!("({arg})^({exponent})");
                            }
                            if power.as_deref() == Some("-1") {
                                name = match name {
                                    "sin" => "asin",
                                    "cos" => "acos",
                                    "tan" => "atan",
                                    _ => name,
                                };
                                if matches!(s, "sin" | "cos" | "tan") {
                                    power = None;
                                }
                            }
                            let call = format!("{name}({arg})");
                            if let Some(power) = power {
                                format!("({call})^({power})")
                            } else {
                                call
                            }
                        }
                        _ => {
                            let name = self.named(&cmd, depth + 1)?;
                            let name = self.subscript(name, depth)?;
                            callable = function(&name);
                            name
                        }
                    }
                }
                '∂' => {
                    self.pos += 1;
                    self.partial(depth + 1)?
                }
                '(' | '{' | '[' => {
                    group = true;
                    let close = match c {
                        '(' => ')',
                        '{' => '}',
                        _ => ']',
                    };
                    let raw = self.group(c, close)?;
                    format!("({})", translate(&raw, depth + 1, self.parts)?)
                }
                '|' => {
                    let raw = self.group('|', '|')?;
                    format!("abs({})", translate(&raw, depth + 1, self.parts)?)
                }
                '`' => {
                    let start = self.pos;
                    self.pos += 1;
                    while self.peek().is_some_and(|x| x != '`') {
                        self.pos += 1;
                    }
                    ensure!(self.peek() == Some('`'), "引用識別子が閉じていません");
                    self.pos += 1;
                    self.chars[start..self.pos].iter().collect()
                }
                '$' => {
                    self.pos += 1;
                    continue;
                }
                '@' => {
                    let start = self.pos;
                    self.pos += 1;
                    while self.peek().is_some_and(|x| x.is_ascii_digit()) {
                        self.pos += 1;
                    }
                    self.chars[start..self.pos].iter().collect()
                }
                c if word_char(c) && c != '_' => {
                    let name = self.word();
                    let name = self.subscript(name, depth)?;
                    callable = function(&name);
                    name
                }
                _ => {
                    result.push(c);
                    self.pos += 1;
                    previous_atom = false;
                    previous_function = false;
                    continue;
                }
            };
            if previous_atom && !(previous_function && group) {
                result.push('*');
            }
            result.push_str(&atom);
            previous_atom = true;
            previous_function = callable;
        }
        Ok(result)
    }
}

fn trim_start(chars: &[char]) -> &[char] {
    let n = chars.iter().take_while(|c| c.is_whitespace()).count();
    &chars[n..]
}

fn partial_arg(chars: &[char]) -> Option<&[char]> {
    let chars = trim_start(chars);
    if chars.first() == Some(&'∂') {
        Some(trim_start(&chars[1..]))
    } else if chars.starts_with(&['\\', 'p', 'a', 'r', 't', 'i', 'a', 'l'])
        && !chars.get(8).is_some_and(|c| c.is_ascii_alphabetic())
    {
        Some(trim_start(&chars[8..]))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn ordinary_and_quoted_names_are_preserved() {
        for input in ["speed = sqrt(u^2+v^2) where a=2,b=.5", "`a;|\\b` + c_p*t2m"] {
            assert_eq!(normalize(input).unwrap(), input);
        }
        assert_eq!(
            normalize(r"mse = c_{p}t2m + \mathrm{t2m} where a=2,b=.5").unwrap(),
            "mse =c_p*t2m+t2m where a=2,b=.5"
        );
        assert_eq!(normalize(r"\mathrm{q} * `a;|\b`").unwrap(), "q*`a;|\\b`");
    }

    #[test]
    fn derivatives_and_integrals_keep_their_coordinates() {
        for (input, expected) in [
            ("u∂q/∂x", "u*diff(q,x)"),
            (r"u\frac{\partial q}{\partial x}", "u*diff(q,x)"),
            (r"\frac{\partial (u q)}{\partial x}", "diff((u*q),x)"),
            (r"\frac{\partial q}{\partial p}", "diff(q,p)"),
            (r"\int_{500}^{1000} q\,dp/g", "integral(q,p,500,1000)/g"),
            (r"\int_{100}^{0} q\,\mathrm{d}z", "integral(q,z,100,0)"),
        ] {
            assert_eq!(normalize(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn functions_fractions_and_nested_powers() {
        for (input, expected) in [
            (r"\left(\frac{a}{b}\right)^2", "(((a)/(b)))^2"),
            (r"\frac{1}{\sqrt{x^2+y^2}}", "((1)/(sqrt(x^2+y^2)))"),
            (r"x^{a^{b}}", "x^(a^(b))"),
            (
                r"\sin^2(\theta)+\exp{\ln{x}}",
                "(sin(theta))^(2)+exp(ln(x))",
            ),
            (r"\left|\frac{q}{g}\right|", "abs(((q)/(g)))"),
        ] {
            assert_eq!(normalize(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn rejects_unsupported_and_excessive_input() {
        for input in [
            r"\input{/etc/passwd}",
            r"\write18{anything}",
            r"\frac{\partial q}{x}",
            r"\frac{q}{",
            r"\int_{500}^{1000} q",
            r"\int_{a}^{1000} q\,dp",
            r"\frac{\partial q}{\partial unknown}",
            r"\frac{\partial q}{\partial x)}",
            r"\mathrm{q+v}",
            r"\left(x)",
            r"\right)x",
        ] {
            assert!(normalize(input).is_err(), "{input}");
        }
        assert!(normalize(&format!("\\sqrt{{{}x{}}}", "{".repeat(60), "}".repeat(60))).is_err());
        assert!(normalize(&format!("\\alpha{}", "+x".repeat(600))).is_err());
        assert!(normalize(&"x".repeat(8193)).is_err());
    }
}
