//! 端末でも式、候補の区分、プレビューを同時に確認できる。
use super::*;

fn wrapped(text: &str, width: usize, count: usize) -> Vec<String> {
    let text = clean(text);
    let mut rest = text.as_str();
    let mut lines = Vec::new();
    for i in 0..count {
        if rest.width() <= width || i + 1 == count {
            lines.push(clip(rest, width));
            break;
        }
        let mut cells = 0;
        let mut end = 0;
        for (at, c) in rest.char_indices() {
            let n = c.width().unwrap_or(0);
            if cells + n > width {
                break;
            }
            cells += n;
            end = at + c.len_utf8();
        }
        if end == 0 {
            lines.push(clip(rest, width));
            break;
        }
        if let Some(space) = rest[..end].rfind(' ')
            && rest[..space].width() >= width * 3 / 4
        {
            end = space;
        }
        lines.push(rest[..end].to_owned());
        rest = rest[end..].trim_start();
    }
    lines
}

pub(super) fn draw(buf: &mut Vec<u8>, p: &Prompt, width: usize, height: usize) -> io::Result<u16> {
    let mut lines = 0;
    let mut line = |s: &str| -> io::Result<()> {
        write!(buf, "{}\r\n", clip(&clean(s), width))?;
        lines += 1;
        Ok(())
    };
    if height >= 3 {
        line(&title(p, width))?;
    }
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
    if height >= 5 && !groups.is_empty() {
        let tabs = groups
            .iter()
            .enumerate()
            .map(|(i, (_, name))| {
                if i == group {
                    format!("[{name}]")
                } else {
                    (*name).to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        if tabs.width() <= width {
            line(&tabs)?;
        } else {
            line(&format!("[{}]", groups[group].1))?;
        }
    }
    drop(line);
    let (note, help) = p.note.rsplit_once('\n').unwrap_or((&p.note, ""));
    let notes = if !note.is_empty() && height >= 4 {
        let mark = if p.error { "! " } else { "" };
        wrapped(
            &format!("{mark}{note}"),
            width,
            if height >= 8 { 2 } else { 1 },
        )
    } else {
        vec![]
    };
    let hints = if !help.is_empty() && height >= 6 {
        wrapped(help, width, if height >= 9 { 2 } else { 1 })
    } else {
        vec![]
    };
    // 入力行と注記を先に確保し、現在の区分の候補だけを表示する。
    let room = height.saturating_sub(lines as usize + 1 + notes.len() + hints.len());
    if let Some(&(start, _)) = groups.get(group) {
        let end = groups.get(group + 1).map_or(p.menu.len(), |(i, _)| *i);
        let n = (end - start).min(room).min(8);
        let first = p.selected.saturating_sub(n / 2).max(start).min(end - n);
        let detail_col = (first..first + n)
            .map(|i| p.menu[i].width() + 5)
            .max()
            .unwrap_or(0)
            .min(width.min(76) / 2);
        // この行だけ選択色を使う。色を使えない端末では反転する。
        for i in first..first + n {
            let row = menu_row(p, i, width, detail_col);
            if i == p.selected {
                if env::var_os("NO_COLOR").is_none()
                    && let Some((ink, bg)) = selection(
                        p.dark,
                        &env::var("TERM").unwrap_or_default(),
                        &env::var("COLORTERM").unwrap_or_default(),
                    )
                {
                    queue!(buf, SetForegroundColor(ink), SetBackgroundColor(bg))?;
                } else {
                    write!(buf, "{}", Attribute::Reverse)?;
                }
                write!(buf, "{row}{}\r\n", Attribute::Reset)?;
            } else {
                write!(buf, "{row}\r\n")?;
            }
            lines += 1;
        }
    }
    for row in notes.iter().chain(&hints) {
        write!(buf, "{row}\r\n")?;
        lines += 1;
    }
    let prefix = if width >= 10 { "calc> " } else { "" };
    let (text, col) = visible_line(&p.line, p.cursor, width - prefix.len());
    write!(buf, "{}{prefix}{}{text}", Attribute::Bold, Attribute::Reset)?;
    queue!(buf, MoveToColumn((prefix.len() + col) as u16))?;
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formula_shows_current_group_and_caret_on_short_terminal() {
        let p = Prompt {
            formula: true,
            status: "Formula (calc)".into(),
            line: "sqrt(u^2 + v^2)".into(),
            cursor: 7,
            note: "Preview  sqrt(u^2 + v^2)\nTab Insert · Enter Run".into(),
            menu: vec!["u".into(), "g".into(), "pi".into()],
            rows: ["Loaded", "Constants", "Constants"]
                .map(|group| crate::tty::RowHint {
                    group: group.into(),
                    ..Default::default()
                })
                .into(),
            selected: 2,
            ..Default::default()
        };
        let mut buf = Vec::new();
        let above = draw(&mut buf, &p, 60, 9).unwrap();
        let screen = String::from_utf8(buf).unwrap();
        assert!(above < 9);
        assert!(screen.contains("[Constants]") && screen.contains("pi"));
        assert!(screen.contains("calc> ") && screen.contains("Preview"));
        assert!(!screen.contains("  u\r\n"));
    }
}
