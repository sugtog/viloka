//! 数式欄を常に表示し、候補区分と入力位置を直接クリックできるようにする。
use super::*;
use crate::overlay::{FORMULA_CURSOR, FORMULA_GROUP};

impl Paint<'_> {
    fn formula_item(&self, [x, y, w, h]: Rect, p: &Prompt, i: usize) -> Result<()> {
        let t = self.theme;
        let active = i == p.selected;
        if active {
            rgb(self.cr, t.selected);
            self.rounded([x, y + 1., w, h - 2.], 8.);
            self.cr.fill()?;
        }
        let detail = &p.rows[i].detail;
        let base = if detail.is_empty() {
            y + h / 2. + 5.
        } else if h < 48. {
            y + 16.
        } else {
            y + 21.
        };
        self.label(
            [x + 12., base, w - 24.],
            &p.menu[i],
            BODY,
            if active { t.accent_text } else { t.text },
        )?;
        if !detail.is_empty() {
            let bottom = if h < 48. { 6. } else { 10. };
            self.label([x + 12., y + h - bottom, w - 24.], detail, SMALL, t.muted)?;
        }
        Ok(())
    }

    fn formula_line(&self, [x, y, w, h]: Rect, p: &Prompt, hits: &mut Vec<Hit>) -> Result<()> {
        let t = self.theme;
        rgb(self.cr, t.dock);
        self.rounded([x, y, w, h], 9.);
        self.cr.fill()?;
        let label = if matches!(p.footer.as_deref(), Some("Run" | "Overlay")) {
            "Expression"
        } else {
            "式"
        };
        let label_width = self.fonts.width(self.cr, label, SMALL);
        self.label([x + 12., y + 25., label_width + 1.], label, SMALL, t.muted)?;
        let left = x + 24. + label_width;
        let width = x + w - 12. - left;
        let pos = p.line.floor_char_boundary(p.cursor.min(p.line.len()));
        let (before, after) = p.line.split_at(pos);
        let measure = |s: &str| self.fonts.width(self.cr, s, BODY);
        let reserve =
            measure(&after[..after.floor_char_boundary(after.len().min(120))]).min(width * 0.24);
        let mut start = before.len();
        while let Some((i, _)) = before[..start].char_indices().next_back() {
            if measure(&before[i..]) + reserve + 18. > width {
                break;
            }
            start = i;
        }
        let prefix = if start > 0 { "…" } else { "" };
        let mut end = pos;
        for (i, c) in after.char_indices() {
            let next = pos + i + c.len_utf8();
            if measure(&format!("{prefix}{}", &p.line[start..next])) + 18. > width {
                break;
            }
            end = next;
        }
        let suffix = if end < p.line.len() { "…" } else { "" };
        let visible = format!("{prefix}{}{suffix}", &p.line[start..end]);
        self.label([left, y + 25., width], &visible, BODY, t.text)?;
        let caret = left + measure(&format!("{prefix}{}", &p.line[start..pos]));
        rgb(self.cr, t.accent);
        self.cr.rectangle(caret - 0.7, y + 10., 1.4, 20.);
        self.cr.fill()?;
        let mut prev = left + measure(prefix);
        if start > 0 {
            hits.push((FORMULA_CURSOR + start, [left, y, prev - left, h]));
        }
        for (i, c) in p.line[start..end].char_indices() {
            let at = start + i;
            let next = at + c.len_utf8();
            let right = left + measure(&format!("{prefix}{}", &p.line[start..next]));
            let half = (right - prev).max(0.) / 2.;
            hits.push((FORMULA_CURSOR + at, [prev, y, half, h]));
            hits.push((FORMULA_CURSOR + next, [prev + half, y, half, h]));
            prev = right;
        }
        hits.push((
            FORMULA_CURSOR + end,
            [prev, y, (left + width - prev).max(0.), h],
        ));
        Ok(())
    }

    pub(super) fn formula(
        &self,
        p: &Prompt,
        [x, y, w]: [f64; 3],
    ) -> Result<(Vec<Hit>, Option<Rect>)> {
        let t = self.theme;
        let left = x + INSET;
        let width = w - 2. * INSET;
        let groups: Vec<_> = p
            .rows
            .iter()
            .enumerate()
            .filter_map(|(i, row)| {
                (i == 0 || row.group != p.rows[i - 1].group).then_some((i, row.group.as_str()))
            })
            .collect();
        let group = groups
            .partition_point(|(i, _)| *i <= p.selected)
            .saturating_sub(1);
        let start = groups.get(group).map_or(0, |(i, _)| *i);
        let end = groups.get(group + 1).map_or(p.menu.len(), |(i, _)| *i);
        let (note, help) = p.note.rsplit_once('\n').unwrap_or((&p.note, ""));
        let split = self.fit(note, BODY, width);
        let compact = self.height < 350.;
        let note_lines = if !compact && split < note.len() { 2 } else { 1 };
        let notes_h = if note.is_empty() {
            0.
        } else {
            if compact {
                31.
            } else {
                note_lines as f64 * 20. + 18.
            }
        };
        let help_h = if help.is_empty() {
            0.
        } else if compact {
            20.
        } else {
            27.
        };
        let top = y + HEAD + 83.;
        let row_height = if compact { 38. } else { 52. };
        let footer_h = if compact { 42. } else { 52. };
        let budget = (self.height - 16. - top - notes_h - help_h - footer_h).max(row_height);
        let n = (budget / row_height) as usize;
        let count = (end - start).min(n.min(8));
        let first = p
            .selected
            .saturating_sub(count / 2)
            .max(start)
            .min(end - count);
        let bottom = top + count as f64 * row_height;
        let h = bottom - y + notes_h + help_h + footer_h;
        let rect = [x, y, w, h];
        let mut hits = vec![];
        self.surface(rect)?;
        self.title(rect, p, true, &mut hits)?;
        self.formula_line([x + PAD, y + HEAD - 2., w - 2. * PAD, 40.], p, &mut hits)?;
        let tab_y = y + HEAD + 46.;
        let weights: Vec<_> = groups
            .iter()
            .map(|(_, name)| self.fonts.width(self.cr, name, SMALL) + 10.)
            .collect();
        let total: f64 = weights.iter().sum();
        let mut tx = left;
        for (i, (_, name)) in groups.iter().enumerate() {
            let tab_w = width * weights[i] / total;
            if i == group {
                rgb(self.cr, t.selected);
                self.rounded([tx + 1., tab_y, tab_w - 2., 29.], 7.);
                self.cr.fill()?;
            }
            let tw = self.fonts.width(self.cr, name, SMALL);
            self.label(
                [tx + ((tab_w - tw) / 2.).max(3.), tab_y + 19., tab_w - 6.],
                name,
                SMALL,
                if i == group { t.accent_text } else { t.muted },
            )?;
            hits.push((FORMULA_GROUP - i, [tx, tab_y, tab_w, 29.]));
            tx += tab_w;
        }
        for (row, i) in (first..first + count).enumerate() {
            let r = [
                x + PAD,
                top + row as f64 * row_height,
                w - 2. * PAD,
                row_height,
            ];
            hits.push((i, r));
            self.formula_item(r, p, i)?;
        }
        if end - start > count && count > 0 {
            let track = count as f64 * row_height;
            let thumb = (track * count as f64 / (end - start) as f64).max(12.);
            let from = (track - thumb) * (first - start) as f64 / (end - start - count) as f64;
            rgb(self.cr, t.border);
            self.rounded([x + w - 7., top + from, 3., thumb], 1.5);
            self.cr.fill()?;
        }
        if !note.is_empty() {
            let [r, g, b] = t.border.map(|v| f64::from(v) / 255.);
            self.cr.set_source_rgba(r, g, b, 0.35);
            self.cr.set_line_width(1.);
            self.cr.move_to(left, bottom + 5.);
            self.cr.line_to(left + width, bottom + 5.);
            self.cr.stroke()?;
            let mut s = if compact { note.len() } else { split };
            if s < note.len()
                && s > 0
                && let Some(space) = note[..s].rfind(' ')
                && space > s * 3 / 4
            {
                s = space;
            }
            let ink = if p.error { t.error } else { t.text };
            let base = if compact { 22. } else { 27. };
            self.label([left, bottom + base, width], &note[..s], BODY, ink)?;
            if !compact && s < note.len() {
                self.label(
                    [left, bottom + 47., width],
                    note[s..].trim_start(),
                    BODY,
                    ink,
                )?;
            }
        }
        if !help.is_empty() {
            self.label([left, bottom + notes_h + 16., width], help, SMALL, t.muted)?;
        }
        if let Some(run) = &p.footer {
            let bx = x + w - PAD - 82.;
            let by = y + h - 43.;
            rgb(self.cr, t.accent_text);
            self.rounded([bx, by, 82., 34.], 9.);
            self.cr.fill()?;
            rgb(self.cr, t.face);
            self.fonts
                .draw(self.cr, bx + 41., by + 23., run, 14., 0.5)?;
            hits.push((usize::MAX, [bx, by, 82., 34.]));
        }
        hits.push((usize::MAX - 2, rect));
        Ok((hits, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cairo::{Context, Format, ImageSurface};

    #[test]
    fn formula_hits_select_groups_candidates_and_visible_cursor_positions() {
        let line = format!("{}q", "u + ".repeat(80));
        let p = Prompt {
            formula: true,
            status: "Formula".into(),
            cursor: line.len(),
            line: line.clone(),
            menu: vec!["u".into(), "g".into(), "pi".into()],
            rows: ["Loaded", "Constants", "Constants"]
                .map(|group| RowHint {
                    group: group.into(),
                    ..Default::default()
                })
                .into(),
            selected: 2,
            note: "Preview\nTab Insert".into(),
            footer: Some("Run".into()),
            ..Default::default()
        };
        let image = ImageSurface::create(Format::Rgb24, 900, 600).unwrap();
        let cr = Context::new(&image).unwrap();
        let hits = crate::overlay::draw(
            &cr,
            &Fonts::new().unwrap(),
            Size::screen(900, 600, 1.),
            &p,
            Style::Menu,
            false,
        )
        .unwrap();
        assert!(hits.iter().any(|(i, _)| *i == FORMULA_GROUP));
        assert!(hits.iter().any(|(i, _)| *i == FORMULA_GROUP - 1));
        assert!(hits.iter().any(|(i, _)| *i == 1));
        assert!(hits.iter().any(|(i, _)| *i == 2));
        assert!(hits.iter().any(|(i, _)| *i == FORMULA_CURSOR + line.len()));
        assert!(hits.iter().any(|(i, _)| *i == usize::MAX));
        assert!(!hits.iter().any(|(i, _)| *i == 0));
    }
}
