//! 表示中の結果と変数、定数、関数、演算子を数式に挿入する。
use super::{
    Control, Prompt,
    panel::{FormulaItem, Panel},
    tr,
};
use crate::calc::constants;
use std::collections::HashMap;

fn identifier(name: &str) -> String {
    let mut chars = name.chars();
    if chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
    {
        name.into()
    } else {
        format!("`{name}`")
    }
}

fn item(group: &str, label: &str, detail: String, insert: String, back: usize) -> FormulaItem {
    FormulaItem {
        group: group.into(),
        label: label.into(),
        detail,
        insert: Some(insert),
        back,
    }
}

fn number(value: f64) -> String {
    let magnitude = value.abs();
    if magnitude >= 1e6 || (magnitude > 0. && magnitude < 1e-3) {
        format!("{value:e}")
    } else {
        value.to_string()
    }
}

impl Control {
    pub(super) fn formula_menu(&self) -> Panel {
        self.formula_layer_menu(false)
    }

    pub(super) fn formula_layer_menu(&self, overlay: bool) -> Panel {
        let en = self.english();
        let loaded = tr(en, "読込済", "Loaded");
        let registered = tr(en, "登録変数", "Registered");
        let results = tr(en, "計算結果", "Results");
        let constants_group = tr(en, "定数", "Constants");
        let functions = tr(en, "関数", "Functions");
        let operators = tr(en, "演算子", "Operators");
        let mut items = Vec::new();
        let mut counts = HashMap::new();
        for m in &self.original.fields {
            *counts.entry(m.name.as_str()).or_insert(0) += 1;
        }
        for (i, m) in self.original.fields.iter().enumerate() {
            let n = i + self.config.index_base;
            let name = if counts[m.name.as_str()] > 1 {
                format!("@{n}")
            } else {
                identifier(&m.name)
            };
            let mut detail = format!("@{n}");
            if !m.units.is_empty() {
                detail.push_str(&format!("   [{}]", crate::units::display(&m.units)));
            }
            if counts[m.name.as_str()] > 1 {
                detail.push_str(&format!("   {}  {}", m.name, m.variant));
                if let Some(path) = self.original.sources.get(i) {
                    detail.push_str(path);
                }
            }
            items.push(item(&loaded, &name, detail, name.clone(), 0));
        }
        if let crate::catalog::Inventory::Dataset { vars, .. } = &self.original.inventory {
            for (key, name) in vars {
                if self.original.fields.iter().any(|m| m.name == *name) {
                    continue;
                }
                let insert = identifier(key);
                let label = if key == name {
                    key.clone()
                } else {
                    format!("{key}  ({name})")
                };
                items.push(item(&registered, &label, String::new(), insert, 0));
            }
        } else {
            items.push(FormulaItem {
                group: loaded.clone(),
                label: tr(en, "ファイルを追加…", "Add a file…"),
                detail: tr(en, "編集中の式を保持", "Keep this expression"),
                insert: None,
                back: 0,
            });
        }
        let mut entries = self.result_items();
        if overlay
            && self.editing_layer()
            && self.chosen
            && let Some((_, description)) = entries.first_mut()
        {
            let current = self.capture(&self.draft).and_then(|build| {
                let info = build.projected(&self.original)?;
                Ok(info.fields[build.view.var].name.clone())
            });
            if let Ok(name) = current {
                *description = format!("{}   {name}", tr(en, "主変数", "Main field"));
            }
        }
        let results: Vec<_> = entries
            .into_iter()
            .map(|(name, detail)| item(&results, &name, detail, identifier(&name), 0))
            .collect();
        let derived = self.view.analysis != crate::analysis::Analysis::None
            || self.view.op != crate::view::Operation::Raw
            || self.view.resample.is_some()
            || self.view.filters.active();
        if derived {
            items.splice(0..0, results);
        } else {
            items.extend(results);
        }
        let common = [
            "g", "c_p", "L_v", "R_d", "R_v", "c_v", "L_f", "L_s", "kappa", "pi",
        ];
        let constants = common.iter().filter_map(|name| constants::get(name)).chain(
            constants::ALL.iter().filter(|c| {
                !common
                    .iter()
                    .any(|name| constants::get(name).is_some_and(|x| x.name == c.name))
            }),
        );
        for c in constants {
            let name = c.aliases.first().copied().unwrap_or(c.name);
            let conflicts = counts.contains_key(name)
                || items
                    .iter()
                    .any(|i| i.group == registered && i.insert.as_deref() == Some(name));
            let insert = if conflicts {
                format!("const.{name}")
            } else {
                name.into()
            };
            let detail = format!(
                "{} {}  ·  {}",
                number(c.value),
                crate::units::display(c.unit),
                c.name
            );
            items.push(item(&constants_group, name, detail, insert, 0));
        }
        for name in [
            "sqrt", "abs", "sin", "cos", "tan", "asin", "acos", "atan", "exp", "ln", "log",
            "log10", "dx", "dy", "dp", "dz", "dt",
        ] {
            let insert = format!("{name}()");
            items.push(item(&functions, name, format!("{name}(f)"), insert, 1));
        }
        for (name, insert, back) in [
            ("diff", "diff(,x)", 3),
            ("integral", "integral(,lev,1000,500)", 14),
        ] {
            items.push(item(&functions, name, insert.into(), insert.into(), back));
        }
        for (label, insert) in [
            ("+", "+"),
            ("−", "-"),
            ("*", "*"),
            ("/", "/"),
            ("^", "^"),
            ("( )", "()"),
            ("=", " = "),
            (",", ","),
            ("where", " where "),
        ] {
            let back = usize::from(insert == "()");
            items.push(item(&operators, label, String::new(), insert.into(), back));
        }
        let (title, input, action) = if overlay {
            (
                tr(en, "等値線の数式", "Contour formula"),
                "",
                tr(en, "重ね描き", "Overlay"),
            )
        } else {
            (
                tr(en, "数式 (calc)", "Formula (calc)"),
                self.formula_text(),
                tr(en, "実行", "Run"),
            )
        };
        Panel::formula(&title, input, items, &action, overlay)
    }

    pub(super) fn formula_prompt(&self, panel: &Panel, out: &mut Prompt) {
        let text = &out.line;
        let en = self.english();
        let overlay = panel.formula_overlay();
        if !out.error {
            if text.trim().is_empty() {
                let example = if overlay && self.chosen {
                    let m = self.m();
                    if m.nx() >= 2 && (!m.cyclic || m.nx() >= 3) {
                        "dx(ans)".to_owned()
                    } else {
                        "2 * ans".to_owned()
                    }
                } else {
                    self.original.fields.first().map_or_else(
                        || "speed = sqrt(u^2 + v^2)".to_owned(),
                        |m| {
                            let name = if self
                                .original
                                .fields
                                .iter()
                                .filter(|f| f.name == m.name)
                                .count()
                                > 1
                            {
                                format!("@{}", self.config.index_base)
                            } else {
                                identifier(&m.name)
                            };
                            format!("result = {name} * 2")
                        },
                    )
                };
                out.note = tr(en, "例", "Example");
                out.note.push_str(&format!("  {example}"));
            } else {
                match self.formula_preview(text, overlay) {
                    Ok(preview) => {
                        out.note = format!("{}  {preview}", tr(en, "プレビュー", "Preview"));
                    }
                    Err(error) => {
                        out.error = true;
                        out.note = crate::app::control::diagnostic(en, &error.to_string());
                    }
                }
            }
        }
        out.note.push('\n');
        out.note.push_str(&if overlay {
            tr(
                en,
                "Tab 挿入　↑↓ 選択　Shift+Tab 区分　Enter 決定　Esc 取消",
                "Tab Insert · ↑↓ Select · Shift+Tab Group · Enter Apply · Esc Cancel",
            )
        } else {
            tr(
                en,
                "クリック/Tab 挿入　↑↓ 選択　Shift+Tab 区分　Enter 実行　Esc 取消",
                "Click/Tab Insert · ↑↓ Select · Shift+Tab Group · Enter Run · Esc Cancel",
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::{Config, History},
        engine::Engine,
    };
    use anyhow::Result;
    use std::sync::Arc;

    #[test]
    fn constants_use_readable_numbers() {
        assert_eq!(number(9.80665), "9.80665");
        assert_eq!(number(1004.), "1004");
        assert_eq!(number(2.5008e6), "2.5008e6");
        assert_eq!(number(1.38e-23), "1.38e-23");
    }

    #[test]
    fn contour_formula_starts_blank_and_results_follow_the_current_field() -> Result<()> {
        let engine = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
        let loaded = identifier(&engine.info.fields[0].name);
        let mut control = Control::new(
            Arc::new(engine.info.clone()),
            Config::default(),
            History::default(),
        );
        assert!(control.chosen);
        let plain = control.formula_menu().prompt();
        assert_eq!(plain.menu[0], loaded);
        assert!(plain.menu.iter().any(|name| name == "ans"));
        assert!(!control.formula_menu().formula_overlay());
        assert!(!Panel::list(crate::app::Menu::Root, "Root", vec![]).formula_overlay());

        control.view.op = crate::view::Operation::Anomaly;
        let mut contour = control.formula_layer_menu(true);
        assert!(contour.formula_overlay());
        let prompt = contour.prompt();
        assert!(prompt.line.is_empty());
        assert_eq!(prompt.menu[0], "ans");
        assert_eq!(
            prompt.footer.as_deref(),
            Some(tr(control.english(), "重ね描き", "Overlay").as_str())
        );
        contour.key(crate::app::Key::Paste("ans * 2".into()));
        let mut restored = control.formula_menu();
        restored.restore_formula(contour, 0);
        assert!(restored.formula_overlay());
        let prompt = restored.prompt();
        assert_eq!(prompt.line, "ans * 2");
        assert_eq!(
            prompt.footer.as_deref(),
            Some(tr(control.english(), "重ね描き", "Overlay").as_str())
        );
        assert_eq!(
            prompt.status,
            tr(control.english(), "等値線の数式", "Contour formula")
        );
        Ok(())
    }

    #[test]
    fn registered_variables_are_inserted_without_loading() -> Result<()> {
        let mut engine = Engine::open(&["tests/data/temp_6h.nc".into()], false, None)?;
        let loaded = engine.info.fields[0].name.clone();
        engine.info.inventory = crate::catalog::Inventory::Dataset {
            name: "test".into(),
            vars: vec![(loaded.clone(), loaded), ("humidity".into(), "q".into())],
        };
        let control = Control::new(
            Arc::new(engine.info.clone()),
            Config::default(),
            History::default(),
        );
        let mut panel = control.formula_menu();
        let p = panel.prompt();
        let i = p
            .menu
            .iter()
            .position(|name| name == "humidity  (q)")
            .unwrap();
        panel.click(i);
        let p = control.menu_prompt(&panel);
        assert_eq!(p.line, "humidity");
        assert!(!p.error && p.note.contains("humidity"), "{}", p.note);
        Ok(())
    }
}
