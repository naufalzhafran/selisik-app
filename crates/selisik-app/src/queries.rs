//! The sidebar of the query page: the open queries, and the history.

use crate::overlay::Item;
use crate::tree::heading;
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::tab::{QueryItem, Tab, TabKind};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};

/// The first line that says something.
fn first_line(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim);
    let line = lines.find(|line| !line.is_empty())?;
    Some(line.chars().take(200).collect())
}

impl Workspace {
    fn open_history(&mut self, item: &QueryItem, window: &mut Window, cx: &mut Context<Self>) {
        let text = State::get(cx).database.history_text(item.id);
        let Some(text) = self.check(text, window, cx) else {
            return;
        };
        let title = self.tabs().map(|tabs| tabs.next_title("Query"));
        let tab = Tab {
            history_id: Some(item.id),
            unsaved_text: Some(text),
            ..Tab::new(TabKind::Query, title.unwrap_or_default())
        };
        self.open_tab(tab, window, cx);
    }

    fn history_menu(item: &QueryItem) -> Vec<Item> {
        let (open, id) = (item.clone(), item.id);
        vec![
            Item::new("Open", move |this, window, cx| {
                this.open_history(&open, window, cx);
            }),
            Item::new("Remove", move |this, window, cx| {
                let deleted = State::get(cx).database.delete_history(id);
                this.check(deleted, window, cx);
                this.load_queries(window, cx);
            }),
        ]
    }

    /// The sidebar of the query page.
    pub(crate) fn render_queries(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(session) = &self.session else {
            return vec![];
        };
        let redis = session.driver.dialect().is_none();
        let add = icon_button("add-query", icons::ADD, "New Query", 16., cx);
        let add = match redis {
            false => add
                .on_click(cx.listener(|this, _, window, cx| this.new_tab(window, cx)))
                .seen()
                .into_any_element(),
            true => {
                let choices = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                    let item = |label, kind| {
                        Item::new(
                            label,
                            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                                this.new_tab_of(kind, window, cx);
                            },
                        )
                    };
                    vec![
                        item("New Shell", TabKind::Shell),
                        item("New Query", TabKind::Query),
                    ]
                };
                self.with_menu("add-query", add, choices, cx)
                    .into_any_element()
            }
        };
        let title = heading("Queries", cx)
            .h(z(38.))
            .py(px(0.))
            .child(div().flex_1())
            .child(add);
        let rows: Vec<_> = session
            .tabs
            .queries()
            .into_iter()
            .enumerate()
            .map(|(index, id)| self.render_query_row(index, id, cx))
            .collect();
        let list = div()
            .id("queries")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(r(0.5))
            .children(rows);
        let mut parts = vec![title.into_any_element(), list.into_any_element()];
        if !State::get(cx).settings().minimal_mode {
            parts.push(self.render_history(cx));
        }
        parts
    }

    fn render_query_row(&self, index: usize, id: i64, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let muted = Hsla::from(gray.solid(10));
        let hover = Hsla::from(gray.alpha(4));
        let session = self.session.as_ref().expect("connected");
        let tab = session.tabs.list.iter().find(|tab| tab.id == id);
        let tab = tab.expect("listed");
        let query = session.query_tabs.get(&id);
        let active = session.tabs.current().is_some_and(|tab| tab.id == id);
        let shell = tab.kind == TabKind::Shell;
        // It may go on while another one is shown.
        let details = match query {
            Some(query) if query.running.is_some() => Some("Running...".into()),
            Some(query) if query.transaction.is_some() => Some("Open transaction".into()),
            Some(query) => first_line(&query.text),
            None => first_line(tab.unsaved_text.as_deref().unwrap_or_default()),
        };
        let edited = query.is_some_and(|query| query.pending(cx) > 0);
        let group = SharedString::from(format!("query-{index}"));
        let glyph = if shell { icons::TERMINAL } else { icons::CODE };
        let close = div()
            .id(("close-query", index))
            .aria_label("Close Query")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(z(20.))
            .rounded(z(4.))
            .hover(move |style| style.bg(hover))
            .child(match edited {
                true => icon(icons::FIBER_MANUAL_RECORD).text_size(z(10.)),
                false => icon(icons::CLOSE)
                    .text_size(z(12.))
                    .invisible()
                    .group_hover(group.clone(), |style| style.visible()),
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.close_tabs(vec![id], false, window, cx);
            }))
            .seen();
        div()
            .id(("query", index))
            .aria_label(tab.title.clone())
            .aria_selected(active)
            .group(group)
            .flex()
            .items_center()
            .gap(z(8.))
            .min_h(z(44.))
            .pl(z(8.))
            .pr(z(6.))
            .rounded(z(6.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .when(active, |this| {
                this.bg(Hsla::from(theme.palette.primary.alpha(5)))
            })
            .child(
                icon(glyph)
                    .text_size(z(15.))
                    .text_color(Hsla::from(theme.icon_query_fg)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(div().truncate().text_size(r(0.95)).child(tab.title.clone()))
                    .children(details.map(|details| {
                        div()
                            .truncate()
                            .text_size(r(0.8))
                            .text_color(muted)
                            .child(details)
                    })),
            )
            .child(close)
            .on_click(cx.listener(move |this, _, window, cx| this.go_to_tab(id, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let items = this.tab_menu(id);
                    this.open_context_menu(event.position, items, cx);
                }),
            )
            .seen()
            .into_any_element()
    }

    fn render_history(&self, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.as_ref().expect("connected");
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let muted = Hsla::from(gray.solid(10));
        let hover = Hsla::from(gray.alpha(4));
        let open = session.history_open;
        let body = open.then(|| {
            let items = session.history.iter().enumerate();
            let rows = items.map(|(index, item)| {
                let (query, for_menu) = (item.clone(), item.clone());
                let count = item.record_count.unwrap_or(0);
                let ago = crate::text::time_ago(item.age_seconds);
                div()
                    .id(("history", index))
                    .aria_label(item.title.clone())
                    .min_h(r(1.8))
                    .px(z(8.))
                    .py(z(3.))
                    .rounded(z(6.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .child(div().truncate().child(item.title.replace('\n', " ")))
                    .child(
                        div()
                            .text_size(r(0.8))
                            .text_color(muted)
                            .child(format!("{count} Results, {ago}")),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_history(&query, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let items = Self::history_menu(&for_menu);
                            this.open_context_menu(event.position, items, cx);
                        }),
                    )
                    .seen()
            });
            let rows: Vec<_> = rows.collect();
            div()
                .id("section-body")
                .flex_1()
                .overflow_y_scroll()
                .px(r(0.5))
                .text_size(r(0.9))
                .when(rows.is_empty(), |this| {
                    let none = "No recent queries";
                    this.child(div().p(r(0.5)).text_color(muted).child(none))
                })
                .children(rows)
        });
        let chevron = match open {
            true => icons::EXPAND_MORE,
            false => icons::CHEVRON_RIGHT,
        };
        let title = div()
            .id("history-heading")
            .role(Role::Button)
            .aria_label("History")
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .gap(z(5.))
            .h(z(30.))
            .px(r(0.6))
            .text_size(r(0.85))
            .text_color(Hsla::from(gray.solid(12)))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(icon(chevron).text_size(z(16.)).text_color(muted))
            .child(icon(icons::HISTORY).text_size(z(15.)).text_color(muted))
            .child("History")
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(session) = &mut this.session {
                    session.history_open = !open;
                }
                this.load_queries(window, cx);
            }))
            .seen();
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .when(open, |this| this.h(relative(0.45)))
            .child(title)
            .children(body)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn finds_the_first_line() {
        assert_eq!(first_line("\n  select 1\nfrom a").unwrap(), "select 1");
        assert_eq!(first_line(" \n"), None);
    }
}
