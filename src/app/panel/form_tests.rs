use super::*;
use crate::view::Format;

fn form() -> Panel {
    let mut p = Panel::form(
        Menu::SaveAs(Format::NetCdf),
        "NetCDF",
        "",
        vec![
            ("File", "q.nc".into()),
            ("Time", String::new()),
            ("Split", String::new()),
        ],
    );
    p.set_placeholder(1, "2018-01-01 – 2018-12-31".into());
    p.set_options(
        2,
        [
            ("", "None"),
            ("year", "Yearly"),
            ("month", "Monthly"),
            ("day", "Daily"),
        ]
        .map(|(value, label)| (value.into(), label.into()))
        .to_vec(),
    );
    p
}

#[test]
fn placeholders_are_display_only_and_choices_are_selected() {
    let mut p = form();
    let prompt = p.prompt();
    assert_eq!(prompt.rows[1].detail, "2018-01-01 – 2018-12-31");
    assert_eq!(prompt.rows[2].choice, Some(0));
    assert_eq!(p.values(), ["q.nc", "", ""]);
    p.key(Key::Tab);
    assert!(p.prompt().line.is_empty());
    p.key(Key::Char('2'));
    assert_eq!(p.values()[1], "2");
    p.key(Key::Ctrl('u'));
    assert_eq!(p.values()[1], "");
    p.key(Key::Tab);
    p.key(Key::Right);
    p.key(Key::Char(' '));
    assert_eq!(p.values()[2], "month");
    let wire = bincode::serialize(&p.prompt()).unwrap();
    let tty: Prompt = bincode::deserialize(&wire).unwrap();
    assert!(tty.menu[2].contains("None Yearly [Monthly] Daily"));
    assert_eq!(tty.rows[1].detail, "2018-01-01 – 2018-12-31");
    assert!(tty.rows[2].choices.is_empty());
    p.key(Key::Left);
    p.key(Key::Paste("day".into()));
    assert_eq!(p.values()[2], "year");
    assert!(p.prompt().line.is_empty());
    assert!(matches!(p.key(Key::Enter), Some(Operation::Apply(_))));
}

#[test]
fn clicking_choices_selects_the_row_and_wraps() {
    let mut p = form();
    let id = crate::overlay::FORM_CHOICE + 2 * crate::overlay::CHOICE_STRIDE + 3;
    assert!(p.click(id).is_none());
    assert_eq!(p.prompt().selected, 2);
    assert_eq!(p.values()[2], "day");
    p.key(Key::Right);
    assert_eq!(p.values()[2], "");
    p.key(Key::Left);
    assert_eq!(p.values()[2], "day");
    p.click(crate::overlay::FORM_CHOICE + 2 * crate::overlay::CHOICE_STRIDE + 1);
    assert_eq!(p.values()[2], "year");
}
