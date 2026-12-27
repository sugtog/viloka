//! フォームの選択肢は表示とクリックに同じ矩形を使う。
use super::*;

impl Paint<'_> {
    fn placeholder_ink(&self) -> Color {
        let t = self.theme;
        std::array::from_fn(|i| ((u16::from(t.muted[i]) * 3 + u16::from(t.face[i])) / 4) as u8)
    }

    // 時刻の両端が1行に収まらないときは、同じ行内に2段で表示する。
    pub(super) fn field_placeholder(
        &self,
        [x, base, width]: [f64; 3],
        text: &str,
        p: &Prompt,
        active: bool,
    ) -> Result<()> {
        let measure = |s: &str, size| self.fonts.width(self.cr, s, size);
        let color = self.placeholder_ink();
        let (base, size) = if measure(text, 14.) > width
            && let Some((first, last)) = text.split_once(" – ")
        {
            let first = format!("{first} –");
            let longest = measure(&first, 12.).max(measure(last, 12.)).max(1.);
            let size = (12. * width / longest).clamp(9., 12.);
            self.label([x, base - 8., width], &first, size, color)?;
            self.label([x, base + 7., width], last, size, color)?;
            (base - 8., size)
        } else {
            let size = (14. * width / measure(text, 14.).max(1.)).clamp(10., 14.);
            self.label([x, base, width], text, size, color)?;
            (base, size)
        };
        if active {
            self.edit([x, base, width], p, size)?;
        }
        Ok(())
    }

    pub(super) fn field_choices(
        &self,
        [x, y, w, h]: Rect,
        p: &Prompt,
        row: usize,
        column: f64,
        hits: &mut Vec<Hit>,
    ) -> Result<()> {
        let t = self.theme;
        let hint = &p.rows[row];
        let (name, _) = p.menu[row].split_once('　').unwrap_or((&p.menu[row], ""));
        let active = row == p.selected;
        if active {
            rgb(self.cr, t.selected);
            self.rounded([x, y + 1., w, h - 2.], 8.);
            self.cr.fill()?;
        }
        let left = x + 12.;
        let right = x + w - 12.;
        // 長い選択肢を表示するため、ラベルに必要な幅だけを確保する。
        let start = (left + self.fonts.width(self.cr, name, 14.) + 12.).min(column);
        let width = (right - start).max(0.);
        self.label(
            [left, y + h / 2. + 5.5, start - left - 8.],
            name,
            14.,
            if active { t.accent_text } else { t.text },
        )?;
        rgb(self.cr, t.dock);
        self.rounded([start, y + 5., width, h - 10.], 8.);
        self.cr.fill()?;
        let cell = width / hint.choices.len() as f64;
        for (i, name) in hint.choices.iter().enumerate() {
            let left = start + cell * i as f64;
            let selected = hint.choice == Some(i);
            if selected {
                rgb(self.cr, if active { t.accent_text } else { t.selected });
                self.rounded([left + 2., y + 7., (cell - 4.).max(0.), h - 14.], 6.);
                self.cr.fill()?;
            }
            let size =
                (SMALL * cell / (self.fonts.width(self.cr, name, SMALL) + 9.)).clamp(8., SMALL);
            let label_width = self.fonts.width(self.cr, name, size);
            let pad = ((cell - label_width) / 2.).max(2.);
            self.label(
                [
                    left + pad,
                    y + h / 2. + size * 0.34,
                    (cell - 2. * pad).max(0.),
                ],
                name,
                size,
                if selected && active {
                    t.face
                } else if selected {
                    t.accent_text
                } else {
                    t.muted
                },
            )?;
            hits.push((
                FORM_CHOICE + row * CHOICE_STRIDE + i,
                [left, y + 4., cell, h - 8.],
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tty::RowHint;
    use cairo::{Context, Format, ImageSurface};

    #[test]
    fn long_placeholder_shows_both_endpoints_and_disappears_on_input() {
        let render = |last: &str, input: &str, dark| {
            let mut image = ImageSurface::create(Format::Rgb24, 470, 350).unwrap();
            let cr = Context::new(&image).unwrap();
            let p = Prompt {
                menu: vec![format!("時刻　{input}")],
                line: input.into(),
                cursor: input.len(),
                rows: vec![RowHint {
                    detail: format!("2000-01-01 06:00 – {last}"),
                    ..Default::default()
                }],
                ..Default::default()
            };
            draw(
                &cr,
                &Fonts::new().unwrap(),
                Size::screen(470, 350, 1.),
                &p,
                Style::Form,
                dark,
            )
            .unwrap();
            drop(cr);
            image.data().unwrap().to_vec()
        };
        for dark in [false, true] {
            let first = "2010-07-31 18:00 UTC";
            let second = "2010-07-31 19:00 UTC";
            assert!(render(first, "", dark) != render(second, "", dark));
            assert!(render(first, "2022", dark) == render(second, "2022", dark));
        }
    }

    #[test]
    fn options_have_separate_hits_in_both_themes_and_at_small_sizes() {
        let p = Prompt {
            menu: vec!["時刻　".into(), "分割　".into()],
            rows: vec![
                RowHint {
                    detail: "2018-01-01 – 2018-12-31".into(),
                    ..Default::default()
                },
                RowHint {
                    choices: ["分割しない", "年ごと", "月ごと", "日ごと"]
                        .map(str::to_owned)
                        .into(),
                    choice: Some(2),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        for (w, h, scale) in [(470, 320, 1.), (940, 640, 2.), (1100, 700, 1.)] {
            let size = Size::screen(w, h, scale);
            let image = ImageSurface::create(Format::Rgb24, w as i32, h as i32).unwrap();
            let cr = Context::new(&image).unwrap();
            for dark in [false, true] {
                let hits = draw(&cr, &Fonts::new().unwrap(), size, &p, Style::Form, dark).unwrap();
                let segments: Vec<_> = hits
                    .iter()
                    .filter(|(id, _)| (FORM_CHOICE..FORMULA_CURSOR).contains(id))
                    .collect();
                assert_eq!(segments.len(), 4);
                for (i, (id, [x, y, width, height])) in segments.into_iter().enumerate() {
                    assert_eq!(*id, FORM_CHOICE + CHOICE_STRIDE + i);
                    let pos = [x + width / 2., y + height / 2.];
                    let hit = hits
                        .iter()
                        .find(|(_, r)| crate::render::geometry::inside(*r, pos))
                        .unwrap();
                    assert_eq!(hit.0, *id);
                }
            }
        }
    }
}
