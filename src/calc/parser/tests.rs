use super::*;

fn names() -> Names {
    Names {
        entries: [
            ("X", Symbol::Field(0)),
            ("Y", Symbol::Field(1)),
            ("Z", Symbol::Field(2)),
            ("u10", Symbol::Field(3)),
            ("t2m", Symbol::Field(4)),
            ("q", Symbol::Field(5)),
            ("g", Symbol::Field(6)),
            ("a field", Symbol::Field(7)),
            ("dup", Symbol::Ambiguous),
            ("remote", Symbol::Pending("era5/remote".into())),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v))
        .collect(),
        count: 8,
        base: 1,
    }
}

fn bin(op: Binary, a: Expr, b: Expr) -> Expr {
    Expr::Binary(op, Box::new(a), Box::new(b))
}

#[test]
fn binding_and_precedence() {
    let names = names();
    let parsed = parse("speed = aXY + bY/Z where a=2, b=.5", &names).unwrap();
    assert_eq!(parsed.label.as_deref(), Some("speed"));
    assert_eq!(
        parsed.tree,
        bin(
            Binary::Add,
            bin(
                Binary::Mul,
                bin(Binary::Mul, Expr::Number(2.), Expr::Field(0)),
                Expr::Field(1)
            ),
            bin(
                Binary::Div,
                bin(Binary::Mul, Expr::Number(0.5), Expr::Field(1)),
                Expr::Field(2)
            ),
        )
    );
    assert_eq!(
        parse("-2^2", &names).unwrap().tree,
        Expr::Unary(
            Unary::Neg,
            Box::new(bin(Binary::Pow, Expr::Number(2.), Expr::Number(2.)))
        )
    );
    assert_eq!(
        parse("2^3^2", &names).unwrap().tree,
        bin(
            Binary::Pow,
            Expr::Number(2.),
            bin(Binary::Pow, Expr::Number(3.), Expr::Number(2.))
        )
    );
    assert_eq!(
        parse("2^-2", &names).unwrap().tree,
        bin(
            Binary::Pow,
            Expr::Number(2.),
            Expr::Unary(Unary::Neg, Box::new(Expr::Number(2.)))
        )
    );
    assert_eq!(
        parse("1.2e-3 u10", &names).unwrap().tree,
        bin(Binary::Mul, Expr::Number(1.2e-3), Expr::Field(3))
    );
    assert_eq!(
        parse("XY^2", &names).unwrap().tree,
        bin(
            Binary::Mul,
            Expr::Field(0),
            bin(Binary::Pow, Expr::Field(1), Expr::Number(2.))
        )
    );
}

#[test]
fn names_are_exact_and_case_sensitive() {
    let names = names();
    assert_eq!(
        parse("c_pt2m", &names).unwrap().tree,
        bin(Binary::Mul, Expr::Constant("CP_DRY_AIR"), Expr::Field(4))
    );
    assert_eq!(
        parse("g + const.g + `a field` + @1", &names).unwrap().tree,
        bin(
            Binary::Add,
            bin(
                Binary::Add,
                bin(
                    Binary::Add,
                    Expr::Field(6),
                    Expr::Constant("STANDARD_GRAVITY")
                ),
                Expr::Field(7)
            ),
            Expr::Field(0)
        )
    );
    assert_eq!(
        parse("const.CP_DRY_AIR", &names).unwrap().tree,
        Expr::Constant("CP_DRY_AIR")
    );
    assert!(matches!(
        parse("remote", &names).unwrap().tree,
        Expr::Pending(_)
    ));
    for input in [
        "x",
        "dup",
        "@0",
        "@9",
        "`missing`",
        "q where q=2",
        "q where g=2",
        "q where a=2,a=3",
    ] {
        assert!(parse(input, &names).is_err(), "{input}");
    }
    let mut ambiguous = names;
    ambiguous.entries.insert("XY".into(), Symbol::Field(0));
    assert_eq!(parse("XY", &ambiguous).unwrap().tree, Expr::Field(0));
    assert!(parse("aXY", &ambiguous).is_err());
    ambiguous.entries.insert("sqrt".into(), Symbol::Field(0));
    assert_eq!(
        parse("sqrt(Y)", &ambiguous).unwrap().tree,
        Expr::Unary(Unary::Sqrt, Box::new(Expr::Field(1)))
    );
    assert_eq!(
        parse("`sqrt`(Y)", &ambiguous).unwrap().tree,
        bin(Binary::Mul, Expr::Field(0), Expr::Field(1))
    );
}

#[test]
fn functions_and_integral_bounds() {
    let names = names();
    assert_eq!(
        parse("Xsqrt(Y)", &names).unwrap().tree,
        bin(
            Binary::Mul,
            Expr::Field(0),
            Expr::Unary(Unary::Sqrt, Box::new(Expr::Field(1)))
        )
    );
    assert_eq!(
        parse("sqrt(X^2 + Y^2)", &names).unwrap().tree,
        Expr::Unary(
            Unary::Sqrt,
            Box::new(bin(
                Binary::Add,
                bin(Binary::Pow, Expr::Field(0), Expr::Number(2.)),
                bin(Binary::Pow, Expr::Field(1), Expr::Number(2.))
            ))
        )
    );
    assert_eq!(
        parse("dx(q)", &names).unwrap().tree,
        Expr::Diff(Coord::X, Box::new(Expr::Field(5)))
    );
    assert_eq!(
        parse("diff(q,p)", &names).unwrap().tree,
        Expr::Diff(Coord::Pressure, Box::new(Expr::Field(5)))
    );
    for (input, axis, a, b) in [
        ("integral(q,lev,1000,500)", Coord::Level, "1000", "500"),
        (
            "integral(q,p,500 hPa,100000 Pa)",
            Coord::Pressure,
            "500 hPa",
            "100000 Pa",
        ),
        ("integral(q,z,-1 km,2 km)", Coord::Height, "-1 km", "2 km"),
        (
            "integral(q,time,2000-01-01 00:00Z,2001-01-01T12:30Z)",
            Coord::Time,
            "2000-01-01 00:00Z",
            "2001-01-01T12:30Z",
        ),
        ("integral(q,lon,#0,first)", Coord::X, "#0", "first"),
    ] {
        assert_eq!(
            parse(input, &names).unwrap().tree,
            Expr::Integral(axis, a.into(), b.into(), Box::new(Expr::Field(5))),
            "{input}"
        );
    }
    for input in [
        "integral(q,p,1+2,3)",
        "integral(q,bad,0,1)",
        "sqrt(X,Y)",
        "diff(q)",
    ] {
        assert!(parse(input, &names).is_err(), "{input}");
    }
}

#[test]
fn latex_binds_to_the_same_tree() {
    let names = names();
    let expected = bin(
        Binary::Mul,
        Expr::Field(0),
        Expr::Diff(Coord::X, Box::new(Expr::Field(5))),
    );
    for input in ["X∂q/∂x", r"X\frac{\partial q}{\partial x}"] {
        assert_eq!(parse(input, &names).unwrap().tree, expected, "{input}");
    }
    assert_eq!(
        parse(r"\int_{500}^{1000} q\,dp", &names).unwrap().tree,
        Expr::Integral(
            Coord::Pressure,
            "500".into(),
            "1000".into(),
            Box::new(Expr::Field(5))
        )
    );
}

#[test]
fn errors_and_limits() {
    let names = names();
    let message = parse("test = q + ?", &names).unwrap_err().to_string();
    assert!(message.contains("位置 12"), "{message}");
    assert!(parse(&"q".repeat(MAX_INPUT + 1), &names).is_err());
    assert!(
        parse(
            &format!(
                "{}q{}",
                "(".repeat(MAX_DEPTH + 1),
                ")".repeat(MAX_DEPTH + 1)
            ),
            &names
        )
        .is_err()
    );
    assert!(parse(&vec!["q"; MAX_DEPTH + 1].join("+"), &names).is_err());
    assert!(parse("q + 1e999", &names).is_err());
    assert!(parse("`a field", &names).is_err());
}
