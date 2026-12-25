//! The list of keyboard shortcuts.

use crate::overlay::Dialog;
use crate::text::fuzzy;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::keybindings::Os;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};

type Section = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

/// Names for the sections and actions of the configuration.
const SECTIONS: &[Section] = &[
    (
        "general",
        "General",
        &[
            ("refresh", "Refresh"),
            ("addRow", "Add Row"),
            ("save", "Save"),
            ("openInSqlEditor", "Open in SQL Editor"),
            ("openQuickSearch", "Open Quick Search"),
            ("jsonViewerSidebar", "Open Json Viewer"),
            ("copySelection", "Copy Selection"),
            ("pasteSelection", "Paste Selection"),
            ("cloneSelection", "Clone Selection"),
            ("deleteSelection", "Delete Selection"),
            ("undo", "Undo"),
            ("redo", "Redo"),
        ],
    ),
    (
        "tab",
        "Tabs",
        &[
            ("closeTab", "Close Tab"),
            ("forceCloseTab", "Force Close Tab"),
            ("nextTab", "Next Tab"),
            ("previousTab", "Previous Tab"),
            ("reopenLastClosedTab", "Reopen Last Closed Tab"),
            ("switchTab1", "Switch to Tab 1"),
            ("switchTab2", "Switch to Tab 2"),
            ("switchTab3", "Switch to Tab 3"),
            ("switchTab4", "Switch to Tab 4"),
            ("switchTab5", "Switch to Tab 5"),
            ("switchTab6", "Switch to Tab 6"),
            ("switchTab7", "Switch to Tab 7"),
            ("switchTab8", "Switch to Tab 8"),
            ("switchTab9", "Switch to Tab 9"),
        ],
    ),
    (
        "quickSearch",
        "Quick Search",
        &[
            ("focusSearch", "Focus Search"),
            ("close", "Close"),
            ("selectUp", "Select Up"),
            ("selectDown", "Select Down"),
            ("open", "Open"),
            ("altOpen", "Open (Alternate)"),
            ("openInBackground", "Open in Background"),
            ("altOpenInBackground", "Open in Background (Alternate)"),
        ],
    ),
    (
        "queryEditor",
        "Query Editor",
        &[
            ("selectEditor", "Focus Editor"),
            (
                "primaryQueryAction",
                "Run Only the Selected Query (Formerly Run All Queries)",
            ),
            (
                "secondaryQueryAction",
                "Run All Queries (Formerly Run Select Queries)",
            ),
            ("primaryQueryToFileAction", "Run Current Query to File"),
            ("secondaryQueryToFileAction", "Run All Queries to File"),
            ("selectNextResult", "Select Next Result"),
            ("selectPreviousResult", "Select Previous Result"),
            ("copyResultSelection", "Copy Result Selection"),
            ("switchPaneFocus", "Switch Pane Focus"),
            ("openTableFilter", "Open Table Filter"),
            ("closeTableFilter", "Close Table Filter"),
            ("manualCommit", "Manual Commit"),
            ("manualRollback", "Manual Rollback"),
        ],
    ),
    (
        "tableTable",
        "Table View",
        &[
            ("nextPage", "Next Page"),
            ("previousPage", "Previous Page"),
            ("focusOnFilterInput", "Focus Filter Input"),
            ("openEditorModal", "Open Editor Modal"),
            ("firstPage", "First Page"),
            ("lastPage", "Last Page"),
            ("pasteAsNewRows", "Paste clipboard as new rows"),
            ("nullSelection", "Set selected cells to null"),
        ],
    ),
];

impl Workspace {
    pub(crate) fn open_shortcuts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts"));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        self.open_dialog(Dialog::Shortcuts(search), window, cx);
    }

    pub(crate) fn render_shortcuts(
        &self,
        search: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let query = search.read(cx).value().trim().to_string();
        let config = &State::get(cx).config;
        let line = Hsla::from(theme(cx).palette.gray.solid(6));
        let sections = SECTIONS.iter().filter_map(|(section, title, actions)| {
            let found = actions.iter().filter_map(|(action, label)| {
                let matched = match query.is_empty() {
                    true => (0, vec![]),
                    false => fuzzy(&query, label)?,
                };
                Some((matched, *action, *label))
            });
            let mut found: Vec<_> = found.collect();
            // The best first. Otherwise in the order above.
            found.sort_by_key(|((score, _), ..)| std::cmp::Reverse(*score));
            let rows = found.into_iter().map(|((_, letters), action, label)| {
                let shortcuts = config.shortcuts(&format!("{section}.{action}"), Os::CURRENT);
                let shortcuts = shortcuts.iter().map(|shortcut| {
                    let keys = shortcut.labels(Os::CURRENT);
                    div()
                        .flex()
                        .gap(r(0.2))
                        .children(keys.into_iter().map(|key| kbd(key, cx)))
                });
                let bold = HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                };
                let ranges = letters.into_iter().map(|at| {
                    let letter = label[at..].chars().next().map_or(0, char::len_utf8);
                    (at..at + letter, bold)
                });
                div()
                    .id(SharedString::from(format!("shortcut-{section}-{action}")))
                    .aria_label(label)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(r(1.))
                    .py(r(0.3))
                    .child(StyledText::new(label).with_highlights(ranges))
                    .child(div().flex().flex_none().gap(r(0.8)).children(shortcuts))
                    .seen()
            });
            let rows: Vec<_> = rows.collect();
            (!rows.is_empty()).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .pb(r(1.))
                    .child(
                        div()
                            .mb(r(0.3))
                            .pb(r(0.3))
                            .border_b_1()
                            .border_color(line)
                            .text_size(r(0.85))
                            .font_weight(FontWeight::BOLD)
                            .child(title.to_uppercase()),
                    )
                    .children(rows)
            })
        });
        let sections: Vec<_> = sections.collect();
        let clear = (!query.is_empty()).then(|| {
            icon_button("shortcuts-clear", icons::CLEAR, "Clear", 14., cx)
                .mr(z(6.))
                .on_click(cx.listener(|this, _, window, cx| {
                    if let Some(Dialog::Shortcuts(search)) = &this.dialog {
                        let search = search.clone();
                        search.update(cx, |search, cx| search.set_value("", window, cx));
                    }
                }))
                .seen()
        });
        let list = div()
            .id("shortcuts-list")
            .h(window.viewport_size().height * 0.6)
            .mt(r(0.6))
            .overflow_y_scroll();
        let list = match sections.is_empty() {
            true => list.child(div().text_center().py(r(2.)).child("No matching results")),
            false => list.children(sections),
        };
        vec![
            text_field("dialog-input", search, clear, window, cx),
            list.into_any_element(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use selisik_core::config::Config;

    #[test]
    fn names_every_action() {
        let config = Config::parse("", "");
        let sections = SECTIONS.iter().flat_map(|(section, _, actions)| {
            actions
                .iter()
                .map(move |(action, _)| format!("{section}.{action}"))
        });
        let mut named: Vec<_> = sections.collect();
        let mut actions: Vec<_> = config.actions().map(String::from).collect();
        named.sort();
        actions.sort();
        assert_eq!(named, actions);
    }
}
