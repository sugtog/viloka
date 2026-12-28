//! 移流は風とスカラー勾配の積。候補の提示だけでは格子値を開かない。
use super::{Control, Effect, Menu, Operation, formula::Calculation, panel::Panel, tr};
use crate::{
    calc::{Formula, HorizontalWind, Names, Symbol},
    catalog::{self, Inventory, VerticalComponent},
    channel::WindFile,
    color::{Kind, classify},
    model::Meta,
    units,
};
use anyhow::{Context, Result, bail, ensure};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Horizontal,
    Zonal,
    Meridional,
    Vertical,
    Three,
}
use Direction::*;
const USAGE: &str = "advection horizontal u v / advection zonal u / advection meridional v / advection vertical w / advection 3d u v w";
impl Direction {
    fn key(self) -> &'static str {
        match self {
            Horizontal => "horizontal",
            Zonal => "zonal",
            Meridional => "meridional",
            Vertical => "vertical",
            Three => "3d",
        }
    }
    fn title(self, en: bool) -> String {
        match self {
            Horizontal => tr(en, "水平移流", "Horizontal advection"),
            Zonal => tr(en, "東西移流", "Zonal advection"),
            Meridional => tr(en, "南北移流", "Meridional advection"),
            Vertical => tr(en, "鉛直移流", "Vertical advection"),
            Three => tr(en, "3次元移流", "3D advection"),
        }
    }
    fn kinds(self) -> &'static [Kind] {
        match self {
            Horizontal => &[Kind::U, Kind::V],
            Zonal => &[Kind::U],
            Meridional => &[Kind::V],
            Vertical => &[Kind::Vertical],
            Three => &[Kind::U, Kind::V, Kind::Vertical],
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    direction: Direction,
    change_direction: bool,
    names: Vec<String>,
    paths: Vec<String>,
    wind_height: Option<f64>,
}
impl Choice {
    pub(super) fn height_note(&self, m: &Meta, en: bool) -> Option<String> {
        let (a, b) = catalog::surface_height(m).zip(self.wind_height)?;
        (a != b).then(|| height_note(a, b, en))
    }
    pub(super) fn command(&self) -> String {
        format!(
            "advection {} {}",
            self.direction.key(),
            self.names.join(" ")
        )
    }
}

struct Candidate {
    name: String,
    height: Option<f64>,
    kind: Kind,
    files: Vec<String>,
    pending: bool,
}

fn vertical(m: &Meta) -> Option<VerticalComponent> {
    if m.nz() < 2 {
        return None;
    }
    match units::canonical(&m.z_unit) {
        Some("Pa" | "hPa") => Some(VerticalComponent::Omega),
        Some("m") => Some(VerticalComponent::W),
        _ if m.z_unit.eq_ignore_ascii_case("km") => Some(VerticalComponent::W),
        _ => None,
    }
}

fn height_note(scalar: f64, wind: f64, en: bool) -> String {
    if en {
        format!("{scalar} m field, {wind} m wind")
    } else {
        format!("対象 {scalar} m・風 {wind} m")
    }
}

fn validate(m: &Meta, wind: &Meta, kind: Kind) -> Result<()> {
    ensure!(
        classify(wind) == kind,
        "風の成分を確認してください。{}",
        wind.name
    );
    ensure!(
        catalog::same_grid(m, wind),
        "{} と {} の水平格子が異なります。",
        m.name,
        wind.name
    );
    ensure!(
        m.levels.is_empty() == wind.levels.is_empty() || catalog::surface_pair(m, wind),
        "地上と上空の風や変数を組み合わせることはできません"
    );
    if kind == Kind::Vertical {
        let need = vertical(m).context("鉛直移流には2層以上の気圧軸または高度軸が必要です")?;
        ensure!(
            catalog::vertical_component(wind) == Some(need),
            "気圧軸には気圧速度 ω（Pa/s）、高度軸には鉛直速度 w（m/s）が必要です"
        );
    } else {
        units::velocity_factor(wind)?;
    }
    Ok(())
}

impl Control {
    pub(super) fn open_advection(&mut self, target: Option<Direction>) -> Result<Effect> {
        self.open(Menu::Advection(target));
        let files = matches!(self.original.inventory, Inventory::Files);
        let have = |kind| {
            self.original
                .fields
                .iter()
                .any(|m| validate(self.m(), m, kind).is_ok())
        };
        let required = target.unwrap_or(Three).kinds();
        let missing =
            |&kind: &Kind| (kind != Kind::Vertical || vertical(self.m()).is_some()) && !have(kind);
        Ok(if files && required.iter().any(missing) {
            Effect::FindWind
        } else {
            Effect::Idle
        })
    }

    pub(super) fn present_wind_sources(&mut self, result: Result<Vec<WindFile>, String>) {
        if let Some(Menu::Advection(target)) = self.panels.last().map(|p| p.id) {
            let page = match result {
                Ok(files) => self.wind_page(files, target),
                Err(e) => {
                    let mut p = self.advection_menu(target);
                    p.fail(e);
                    p
                }
            };
            *self.panels.last_mut().unwrap() = page;
        }
    }

    pub(super) fn advection_menu(&self, target: Option<Direction>) -> Panel {
        self.wind_page(vec![], target)
    }

    fn winds(&self, files: Vec<WindFile>) -> Vec<Candidate> {
        let mut out = vec![];
        let m = self.m();
        for (i, field) in self.original.fields.iter().enumerate() {
            let kind = classify(field);
            if !matches!(kind, Kind::U | Kind::V | Kind::Vertical)
                || validate(m, field, kind).is_err()
            {
                continue;
            }
            let name = if self
                .original
                .fields
                .iter()
                .filter(|f| f.name == field.name)
                .count()
                == 1
            {
                field.name.clone()
            } else {
                format!("@{}", i + self.config.index_base)
            };
            out.push(Candidate {
                name,
                height: catalog::surface_height(field),
                kind,
                files: vec![],
                pending: false,
            });
        }
        for (key, name) in self.inventory() {
            if self.original.fields.iter().any(|f| f.name == *name) {
                continue;
            }
            let (kind, height) = self.wind_hint(key);
            if matches!(kind, Kind::U | Kind::V | Kind::Vertical)
                && (m.levels.is_empty() || catalog::surface_height(m).is_some() || height.is_none())
            {
                out.push(Candidate {
                    name: key.clone(),
                    height: height.map(f64::from),
                    kind,
                    files: vec![],
                    pending: true,
                });
            }
        }
        for (name, ch, paths) in files {
            let kind = match ch {
                'u' => Kind::U,
                'v' => Kind::V,
                'w' => Kind::Vertical,
                _ => continue,
            };
            let height = self.wind_hint(&name).1;
            if !out.iter().any(|w| w.name == name) {
                out.push(Candidate {
                    name,
                    height: height.map(f64::from),
                    kind,
                    files: paths,
                    pending: true,
                })
            }
        }
        out
    }

    fn choices(&self, files: Vec<WindFile>) -> Vec<(Choice, bool)> {
        let winds = self.winds(files);
        let mut choices = vec![];
        let mut add = |direction, items: &[&Candidate]| {
            let mut paths = vec![];
            for item in items {
                for p in &item.files {
                    if !paths.contains(p) {
                        paths.push(p.clone())
                    }
                }
            }
            choices.push((
                Choice {
                    direction,
                    change_direction: false,
                    names: items.iter().map(|w| w.name.clone()).collect(),
                    paths,
                    wind_height: items[0].height,
                },
                items.iter().any(|w| w.pending),
            ));
        };
        let z: Vec<_> = winds
            .iter()
            .filter(|w| w.kind == Kind::Vertical && vertical(self.m()).is_some())
            .collect();
        for v in winds.iter().filter(|w| w.kind == Kind::V) {
            add(Meridional, &[v]);
        }
        for u in winds.iter().filter(|w| w.kind == Kind::U) {
            add(Zonal, &[u]);
            for v in winds
                .iter()
                .filter(|w| w.kind == Kind::V && u.height == w.height)
            {
                add(Horizontal, &[u, v]);
                for w in &z {
                    add(Three, &[u, v, w])
                }
            }
        }
        for w in z {
            add(Vertical, &[w])
        }
        choices.sort_by_key(|(c, p)| (*p, c.direction as u8));
        choices
    }

    fn wind_page(&self, files: Vec<WindFile>, target: Option<Direction>) -> Panel {
        let en = self.english();
        let scalar = self.m();
        let dataset = match &self.original.inventory {
            Inventory::Dataset { name, .. } => format!("{name}  ·  "),
            _ => String::new(),
        };
        let mut p = Panel::list(
            Menu::Advection(target),
            &format!(
                "{}  ·  {dataset}{}",
                tr(en, "移流", "Advection"),
                scalar.name
            ),
            vec![],
        );
        let mut choices = self.choices(files);
        // 方向のみ指定したときは、風の追加読み込み後も同じ対象の成分を選ぶ。
        if let Some(direction) = target {
            choices.retain(|(c, _)| c.direction == direction);
        }
        let missing = choices.is_empty();
        let need = choices.iter().any(|(_, pending)| *pending);
        for (mut choice, pending) in choices {
            choice.change_direction = target.is_some();
            let group = if pending {
                tr(en, "風を読み込んで計算", "Load winds and calculate")
            } else {
                tr(en, "読込済み", "Loaded")
            };
            let names = choice
                .names
                .iter()
                .zip(choice.direction.kinds())
                .map(|(name, kind)| {
                    let actual = self.actual(name);
                    if *kind == Kind::Vertical
                        && vertical(scalar) == Some(VerticalComponent::Omega)
                        && actual != "ω"
                    {
                        format!("ω ({actual})")
                    } else {
                        actual.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let label = format!("{}    {names}", choice.direction.title(en));
            p.add(&group, label, "", Operation::Advect(choice));
        }
        if missing || need {
            p.hint = tr(
                en,
                "対象の風を選んで読み込んでください",
                "Choose the wind components to load.",
            );
        } else {
            p.hint = tr(
                en,
                "風と勾配の内積に負号を付けた値",
                "Negative dot product of wind and gradient",
            );
        }
        self.offer_file(&mut p);
        if missing && matches!(self.original.inventory, Inventory::Dataset { .. }) {
            p.add(
                "",
                tr(en, "登録変数を確認", "Browse registered variables"),
                "",
                Operation::Open(Menu::Variables),
            );
        }
        p
    }

    pub(super) fn advection_command(&mut self, args: &str) -> Result<Effect> {
        if args == "off" {
            return self.clear_formula();
        }
        let parts = args
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>();
        let (direction, names) = match parts.as_slice() {
            ["horizontal", list @ ..] => (Horizontal, list),
            ["zonal", list @ ..] => (Zonal, list),
            ["meridional", list @ ..] => (Meridional, list),
            ["vertical", list @ ..] => (Vertical, list),
            ["3d", list @ ..] => (Three, list),
            [_, _, _] => (Three, &parts[..]),
            [_, _] => (Horizontal, &parts[..]),
            [_] => (Vertical, &parts[..]),
            _ => bail!(USAGE),
        };
        if names.is_empty() {
            let mut choices = self
                .choices(vec![])
                .into_iter()
                .filter(|(c, _)| c.direction == direction);
            if let Some((mut choice, false)) = choices.next()
                && choices.next().is_none()
            {
                choice.change_direction = true;
                return self.apply_advection(choice, true);
            }
            return self.open_advection(Some(direction));
        }
        ensure!(names.len() == direction.kinds().len(), USAGE);
        self.apply_advection(
            Choice {
                direction,
                change_direction: false,
                names: names.iter().map(|s| s.to_string()).collect(),
                paths: vec![],
                wind_height: None,
            },
            true,
        )
    }

    pub(super) fn apply_advection(
        &mut self,
        mut choice: Choice,
        allow_open: bool,
    ) -> Result<Effect> {
        let base = self.config.index_base;
        let names = Names::new(&self.original, base);
        let mut additions = std::mem::take(&mut choice.paths);
        let mut ids = vec![];
        for name in &choice.names {
            if let Some(s) = name.strip_prefix('@') {
                let i = s
                    .parse::<usize>()?
                    .checked_sub(base)
                    .filter(|&i| i < names.count)
                    .context("変数番号が範囲外です")?;
                ids.push(i);
            } else {
                match names.entries.get(name) {
                    Some(Symbol::Field(i)) => ids.push(*i),
                    Some(Symbol::Pending(key)) => additions.push(key.clone()),
                    Some(Symbol::Ambiguous) => {
                        bail!("同名の風が複数あります。@番号で選んでください")
                    }
                    None if !additions.is_empty() => {}
                    None if allow_open && matches!(self.original.inventory, Inventory::Files) => {
                        return self.open_advection(None);
                    }
                    None => bail!("変数 {name} が見つかりません。"),
                }
            }
        }
        if !additions.is_empty() {
            ensure!(allow_open, "風の成分を読み込めませんでした");
            return Ok(Effect::Calculate(
                additions,
                Box::new(Calculation::Advection(choice)),
            ));
        }
        let m = self.m();
        let direction = choice.direction;
        ensure!(
            ids.len() == direction.kinds().len(),
            "風の成分を確認してください"
        );
        for (&i, &kind) in ids.iter().zip(direction.kinds()) {
            validate(m, &self.original.fields[i], kind)?;
        }
        let horizontal = match direction {
            Zonal => Some(HorizontalWind::Zonal(ids[0])),
            Meridional => Some(HorizontalWind::Meridional(ids[0])),
            Vertical => None,
            Horizontal | Three => {
                let u = &self.original.fields[ids[0]];
                let v = &self.original.fields[ids[1]];
                ensure!(
                    catalog::surface_height(u) == catalog::surface_height(v),
                    "東西風と南北風の高度が一致しません"
                );
                Some(HorizontalWind::Both([ids[0], ids[1]]))
            }
        };
        let w = matches!(direction, Vertical | Three).then(|| *ids.last().unwrap());
        // 風を指定したら現在の場に適用する。直前の移流で方向だけを
        // 指定し直したときは、同じスカラー量の移流成分を切り替える。
        if self.has_result()
            && (self
                .view
                .analysis
                .formula()
                .is_none_or(|f| f.is_advection() && !choice.change_direction)
                || self.view.op != crate::view::Operation::Raw
                || self.view.resample.is_some()
                || self.view.filters.active())
            || self.view.overlay.is_some()
        {
            let mut build = self.capture(&self.view)?;
            let info = build.projected(&self.original)?;
            let scalar = &info.fields[build.view.var];
            for (&i, &kind) in ids.iter().zip(direction.kinds()) {
                validate(scalar, &self.original.fields[i], kind)?;
            }
            let mut names = Names {
                count: info.fields.len(),
                base,
                ..Default::default()
            };
            names
                .entries
                .insert("ans".into(), Symbol::Field(build.view.var));
            let mut f = Formula::bind(
                "ans",
                &names.parse("ans")?,
                &names,
                &info.fields,
                build.plan.when,
            )?;
            Arc::make_mut(&mut f).period = build.plan.period;
            let result = f.advected(&info.fields, horizontal, w)?;
            let heights = result.surface_heights(&info.fields);
            build.view.var = build.plan.formula(result)?;
            let effect = self.commit_build(build, false)?;
            if let Some([a, b]) = heights {
                self.notice = height_note(a, b, self.english())
            }
            return self.calculated(effect);
        }
        let fields = &self.original.fields;
        let source = if let Some(f) = self.view.analysis.formula() {
            f.clone()
        } else {
            let text = format!("@{}", self.view.var + base);
            let mut f = Formula::bind(
                &text,
                &names.parse(&text)?,
                &names,
                fields,
                m.times.get(self.view.t).copied(),
            )?;
            Arc::make_mut(&mut f).period = self.selected_period();
            f
        };
        let result = source.advected(fields, horizontal, w)?;
        let heights = result.surface_heights(fields);
        let effect = self.switch_calculation(crate::analysis::Analysis::Formula(result))?;
        if let Some([a, b]) = heights {
            self.notice = height_note(a, b, self.english())
        }
        self.calculated(effect)
    }
}
