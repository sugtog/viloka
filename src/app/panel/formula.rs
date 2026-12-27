//! 数式の編集行と挿入候補を分け、候補を選んでも入力を失わない。
use super::{Input, Key, Menu, Operation, Panel, Prompt, RowHint};
use crate::overlay::{FORMULA_CURSOR, FORMULA_GROUP};

pub(in crate::app) struct FormulaItem {
    pub group: String,
    pub label: String,
    pub detail: String,
    /// None は追加ファイルの選択。編集中の式を保持して一覧へ戻る。
    pub insert: Option<String>,
    /// 挿入した文字列の末尾からカーソルを戻すバイト数。
    pub back: usize,
}

pub(super) struct Formula {
    input: Input,
    items: Vec<FormulaItem>,
    run: String,
    overlay: bool,
}

impl Formula {
    pub(super) fn value(&self) -> String {
        self.input.text.clone()
    }

    pub(super) fn len(&self) -> usize {
        self.items.len()
    }

    fn group_start(&self, index: usize) -> usize {
        let group = &self.items[index].group;
        self.items[..=index]
            .iter()
            .rposition(|item| item.group != *group)
            .map_or(0, |i| i + 1)
    }

    fn groups(&self) -> Vec<usize> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| (i == 0 || self.items[i - 1].group != item.group).then_some(i))
            .collect()
    }

    fn insert(&mut self, index: usize) -> Option<Operation> {
        let item = self.items.get(index)?;
        let Some(text) = &item.insert else {
            return Some(Operation::Open(Menu::AddFile));
        };
        self.input.text.insert_str(self.input.pos, text);
        self.input.pos += text.len() - item.back;
        self.input.fresh = false;
        None
    }

    pub(super) fn present(&self, p: &mut Prompt) {
        p.formula = true;
        p.line.clone_from(&self.input.text);
        p.cursor = self.input.pos;
        p.footer = Some(self.run.clone());
        for item in &self.items {
            p.menu.push(item.label.clone());
            p.rows.push(RowHint {
                group: item.group.clone(),
                detail: item.detail.clone(),
                ..Default::default()
            });
        }
    }
}

impl Panel {
    pub(in crate::app) fn formula(
        title: &str,
        input: &str,
        items: Vec<FormulaItem>,
        run: &str,
        overlay: bool,
    ) -> Self {
        let mut panel = Self::list(Menu::Formula, title, vec![]);
        let mut input = Input::preset(input.to_owned());
        input.fresh = false;
        panel.formula = Some(Box::new(Formula {
            input,
            items,
            run: run.into(),
            overlay,
        }));
        panel
    }

    pub(in crate::app) fn formula_overlay(&self) -> bool {
        self.formula.as_ref().is_some_and(|formula| formula.overlay)
    }

    pub(in crate::app) fn restore_formula(&mut self, previous: Panel, selected: usize) {
        if let (Some(old), Some(new)) = (previous.formula, &mut self.formula) {
            self.title = previous.title;
            new.input = old.input;
            new.run = old.run;
            new.overlay = old.overlay;
            // 入力済みの結果グループが先頭にあっても、新しい元変数を選ぶ。
            let first = new
                .items
                .iter()
                .position(|item| item.detail.starts_with('@'))
                .unwrap_or(0);
            self.selected = (first + selected).min(new.len().saturating_sub(1));
        }
    }
    pub(super) fn formula_click(&mut self, index: usize) -> Option<Operation> {
        self.error.clear();
        let formula = self.formula.as_mut().unwrap();
        if (FORMULA_GROUP - 100..=FORMULA_GROUP).contains(&index) {
            if let Some(&i) = formula.groups().get(FORMULA_GROUP - index) {
                self.selected = i;
            }
        } else if index >= FORMULA_CURSOR {
            let pos = index - FORMULA_CURSOR;
            if pos <= formula.input.text.len() && formula.input.text.is_char_boundary(pos) {
                formula.input.pos = pos;
                formula.input.fresh = false;
            }
        } else if index < formula.len() {
            self.selected = index;
            return formula.insert(index);
        }
        None
    }

    pub(super) fn formula_key(&mut self, key: Key) -> Option<Operation> {
        use Key::*;
        let formula = self.formula.as_mut().unwrap();
        match key {
            Esc => return Some(Operation::Back),
            Enter => return Some(Operation::Apply(self.id)),
            Up | Down | Ctrl('p' | 'n') => {
                let n = formula.len();
                if n != 0 {
                    let step = if matches!(key, Up | Ctrl('p')) { -1 } else { 1 };
                    self.selected = (self.selected as isize + step).rem_euclid(n as isize) as usize;
                }
            }
            BackTab => {
                let groups = formula.groups();
                if let Some(&first) = groups.first() {
                    let start = formula.group_start(self.selected);
                    self.selected = groups
                        .iter()
                        .position(|&i| i == start)
                        .and_then(|i| groups.get(i + 1))
                        .copied()
                        .unwrap_or(first);
                }
            }
            Tab => return formula.insert(self.selected),
            Paste(s) => {
                let line: String = s
                    .chars()
                    .filter_map(|c| match c {
                        '\r' | '\n' | '\t' => Some(' '),
                        c if c.is_control() => None,
                        c => Some(c),
                    })
                    .collect();
                formula.input.edit(Paste(line.trim_end().to_owned()));
            }
            _ => formula.input.edit(key),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel() -> Panel {
        let items = [
            ("Loaded", "q", "q", 0),
            ("Constants", "g", "g", 0),
            ("Functions", "sqrt", "sqrt()", 1),
        ]
        .map(|(group, label, insert, back)| FormulaItem {
            group: group.into(),
            label: label.into(),
            detail: String::new(),
            insert: Some(insert.into()),
            back,
        })
        .into();
        Panel::formula("Formula", "温度 + ", items, "Run", false)
    }

    #[test]
    fn editing_and_candidate_insertion_preserve_the_cursor() {
        let mut p = panel();
        p.key(Key::BackTab);
        assert_eq!(p.prompt().selected, 1);
        p.key(Key::Tab);
        assert_eq!(p.values(), ["温度 + g"]);
        p.click(FORMULA_GROUP - 2);
        p.click(2);
        let prompt = p.prompt();
        assert_eq!(prompt.line, "温度 + gsqrt()");
        assert_eq!(&prompt.line[prompt.cursor..], ")");
        p.key(Key::Paste("q^2".into()));
        assert_eq!(p.values(), ["温度 + gsqrt(q^2)"]);
        assert!(matches!(
            p.key(Key::Enter),
            Some(Operation::Apply(Menu::Formula))
        ));
    }

    #[test]
    fn cursor_click_and_failed_apply_keep_the_expression() {
        let mut p = panel();
        p.fail("bad expression".into());
        assert!(p.prompt().error);
        assert_eq!(p.values(), ["温度 + "]);
        p.click(FORMULA_CURSOR + "温".len());
        assert!(!p.prompt().error);
        p.key(Key::Char('x'));
        assert_eq!(p.values(), ["温x度 + "]);
        p.key(Key::Backspace);
        assert_eq!(p.values(), ["温度 + "]);
        assert!(matches!(p.key(Key::Esc), Some(Operation::Back)));
    }
}
