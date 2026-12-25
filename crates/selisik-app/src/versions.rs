//! The earlier versions of a saved query.

use crate::home::MONO;
use crate::overlay::Dialog;
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::query::QueryVersion;
use selisik_db::TabId;
use selisik_ui::controls::*;
use selisik_ui::theme;

/// Comparing longer texts line by line would take too long.
const MOST_LINES: usize = 2000;

pub(crate) struct Versions {
    key: TabId,
    query: i64,
    title: String,
    list: Vec<QueryVersion>,
    /// The text in the editor, if it is not saved.
    unsaved: Option<String>,
    /// From the top. The unsaved text is the first, if there is any.
    selected: usize,
    marks: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Same,
    Added,
    Removed,
}

/// The lines of both texts, with those that are only in one of them.
fn compare<'a>(old: &'a str, new: &'a str) -> Vec<(Change, &'a str)> {
    let (old, new): (Vec<_>, Vec<_>) = (old.lines().collect(), new.lines().collect());
    if old.len() > MOST_LINES || new.len() > MOST_LINES {
        return new.into_iter().map(|line| (Change::Same, line)).collect();
    }
    // How many lines are the same from each place on.
    let width = new.len() + 1;
    let mut same = vec![0u16; (old.len() + 1) * width];
    for a in (0..old.len()).rev() {
        for b in (0..new.len()).rev() {
            same[a * width + b] = match old[a] == new[b] {
                true => same[(a + 1) * width + b + 1] + 1,
                false => same[(a + 1) * width + b].max(same[a * width + b + 1]),
            };
        }
    }
    let (mut a, mut b) = (0, 0);
    let mut lines = Vec::new();
    while a < old.len() || b < new.len() {
        if a < old.len() && b < new.len() && old[a] == new[b] {
            lines.push((Change::Same, new[b]));
            (a, b) = (a + 1, b + 1);
        } else if b == new.len()
            || (a < old.len() && same[(a + 1) * width + b] >= same[a * width + b + 1])
        {
            lines.push((Change::Removed, old[a]));
            a += 1;
        } else {
            lines.push((Change::Added, new[b]));
            b += 1;
        }
    }
    lines
}

/// `2026-01-31 13:05:09` as `January 31, 1:05 PM`.
fn date(text: &str) -> String {
    const MONTHS: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let part = |range: std::ops::Range<usize>| text.get(range)?.parse::<usize>().ok();
    let parts = || Some((part(5..7)?, part(8..10)?, part(11..13)?, part(14..16)?));
    let Some((month, day, hour, minute)) = parts() else {
        return text.into();
    };
    let name = MONTHS.get(month.wrapping_sub(1)).unwrap_or(&"");
    let (hour, half) = (hour, if hour < 12 { "AM" } else { "PM" });
    let hour = if hour % 12 == 0 { 12 } else { hour % 12 };
    format!("{name} {day}, {hour}:{minute:02} {half}")
}

impl Versions {
    fn is_unsaved(&self) -> bool {
        self.unsaved.is_some() && self.selected == 0
    }

    /// The selected version of the saved ones.
    fn index(&self) -> usize {
        self.selected - usize::from(self.unsaved.is_some() && self.selected > 0)
    }

    /// The selected text and the one before it.
    fn texts(&self) -> (&str, &str) {
        let text = |index: usize| self.list.get(index).map_or("", |one| one.text.as_str());
        match (&self.unsaved, self.is_unsaved()) {
            (Some(unsaved), true) => (unsaved, text(0)),
            _ => (text(self.index()), text(self.index() + 1)),
        }
    }

    /// The latest version is what is saved, unless something else is typed.
    fn can_restore(&self) -> bool {
        !self.list.is_empty() && !self.is_unsaved() && (self.index() > 0 || self.unsaved.is_some())
    }
}

impl Workspace {
    pub(crate) fn open_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(query) = self.active_query() else {
            return;
        };
        let Some(saved) = query.saved.clone() else {
            return;
        };
        let (key, text) = (query.key, query.text.clone());
        let versions = State::get(cx).database.query_versions(saved.id);
        let list = self.check(versions, window, cx).unwrap_or_default();
        let form = Versions {
            key,
            query: saved.id,
            title: saved.title,
            list,
            unsaved: (text.trim() != saved.text.trim()).then_some(text),
            selected: 0,
            marks: true,
        };
        self.open_dialog(Dialog::Versions(form), window, cx);
    }

    fn versions(&mut self) -> Option<&mut Versions> {
        match &mut self.dialog {
            Some(Dialog::Versions(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn ask_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.versions().filter(|form| form.can_restore()) else {
            return;
        };
        let (key, query, title) = (form.key, form.query, form.title.clone());
        let text = form.texts().0.to_string();
        let latest = form.index() == 0;
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if !latest {
                let folder = this.query(key).and_then(|q| q.saved.as_ref()?.folder_id);
                let database = &State::get(cx).database;
                let saved = database.save_query(Some(query), &title, &text, folder);
                if this.check(saved, window, cx).is_none() {
                    return;
                }
            }
            if let Some(query) = this.query(key) {
                let editor = query.editor.clone();
                let text = text.clone();
                editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
            }
            this.refresh_saved(window, cx);
            State::library_changed(cx);
        };
        let message = match latest {
            true => "The unsaved changes will be discarded.",
            false => {
                "The current query text will be replaced with this version. This will create a \
                 new entry in the edit history."
            }
        };
        self.confirm("Restore this version?", message, "Restore", run, window, cx);
    }

    pub(crate) fn version_buttons(
        &self,
        form: &Versions,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let marks = checkbox("version-marks", "Highlight changes", form.marks, cx)
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = this.versions() {
                    form.marks = !form.marks;
                }
                cx.notify();
            }))
            .seen();
        let close = button("dialog-cancel", "Close", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
            .seen();
        let restore = button(
            "version-restore",
            "Restore this version",
            ButtonKind::Primary,
            cx,
        )
        .when(!form.can_restore(), |this| {
            this.opacity(0.4).cursor_default()
        })
        .on_click(cx.listener(|this, _, window, cx| this.ask_restore(window, cx)))
        .seen();
        vec![marks, div().flex_1().into_any_element(), close, restore]
    }

    pub(crate) fn render_versions(&self, form: &Versions, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let muted = Hsla::from(gray.solid(10));
        if form.list.is_empty() && form.unsaved.is_none() {
            return div()
                .h(r(12.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(muted)
                .child("No history yet.")
                .into_any_element();
        }
        let (text, before) = form.texts();
        let lines = match form.marks {
            true => compare(before, text),
            false => text.lines().map(|line| (Change::Same, line)).collect(),
        };
        let lines = lines.into_iter().map(|(change, line)| {
            let (mark, color) = match change {
                Change::Same => (" ", None),
                Change::Added => ("+", Some(theme.palette.green.alpha(3))),
                Change::Removed => ("-", Some(theme.palette.red.alpha(3))),
            };
            div()
                .flex()
                .gap(r(0.6))
                .px(r(0.6))
                .when_some(color, |this, color| this.bg(Hsla::from(color)))
                .child(div().flex_none().text_color(muted).child(mark))
                // Not empty, so that it has a height.
                .child(div().child(if line.is_empty() { " " } else { line }.to_string()))
        });
        let hover = Hsla::from(gray.alpha(4));
        let chosen = Hsla::from(gray.solid(5));
        let row = |index: usize, label: String, cx: &mut Context<Self>| {
            div()
                .id(("version", index))
                .aria_label(label)
                .aria_selected(index == form.selected)
                .px(r(0.6))
                .py(r(0.4))
                .rounded(z(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .when(index == form.selected, |this| this.bg(chosen))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.versions() {
                        form.selected = index;
                    }
                    cx.notify();
                }))
        };
        let mut rows = Vec::new();
        if form.unsaved.is_some() {
            let label = "Currently unsaved changes";
            rows.push(row(0, label.into(), cx).italic().child(label).seen());
        }
        let mut group = String::new();
        for (index, version) in form.list.iter().enumerate() {
            let ago = crate::text::time_ago(version.age_seconds);
            if ago != group {
                rows.push(
                    div()
                        .px(r(0.6))
                        .pt(r(0.6))
                        .text_size(r(0.8))
                        .text_color(muted)
                        .child(ago.clone())
                        .into_any_element(),
                );
                group = ago;
            }
            let label = date(&version.created_at);
            let title = version.new_title.as_ref().map(|title| {
                div()
                    .text_size(r(0.8))
                    .text_color(muted)
                    .child(format!("Changed the title to \"{title}\""))
            });
            let place = index + usize::from(form.unsaved.is_some());
            rows.push(
                row(place, label.clone(), cx)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(r(0.4))
                            .child(label)
                            .when(index == 0, |this| this.child(badge("Current version", cx))),
                    )
                    .children(title)
                    .seen(),
            );
        }
        div()
            .flex()
            .gap(r(0.8))
            .h(r(30.))
            .child(
                div()
                    .id("version-preview")
                    .aria_label(text.to_string())
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_y_scroll()
                    .py(r(0.4))
                    .rounded(z(6.))
                    .border_1()
                    .border_color(Hsla::from(gray.alpha(5)))
                    .bg(Hsla::from(theme.editor_bg))
                    .font_family(MONO)
                    .text_size(z(13.))
                    .children(lines)
                    .seen(),
            )
            .child(
                div()
                    .id("version-list")
                    .flex_none()
                    .w(relative(0.3))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn compares_lines() {
        use Change::{Added, Removed, Same};
        assert_eq!(
            compare(
                "select 1\nfrom a\nlimit 5",
                "select 1\nfrom b\nlimit 5\noffset 2"
            ),
            [
                (Same, "select 1"),
                (Removed, "from a"),
                (Added, "from b"),
                (Same, "limit 5"),
                (Added, "offset 2"),
            ]
        );
        assert_eq!(compare("", "a"), [(Added, "a")]);
        assert_eq!(compare("a", ""), [(Removed, "a")]);
    }

    #[test]
    fn writes_dates() {
        assert_eq!(date("2026-01-31 13:05:09"), "January 31, 1:05 PM");
        assert_eq!(date("2026-12-01 00:30:00"), "December 1, 12:30 AM");
        assert_eq!(date("?"), "?");
    }
}
