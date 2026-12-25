//! The first screen: pinned and recent connections as cards.

use crate::text::{short_folder, time_ago};
use crate::{State, Workspace};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};

const LIMIT: usize = 8;

struct Card {
    connection: SavedConnection,
    /// Set if it was opened before.
    recent_id: Option<i64>,
    age: Option<i64>,
}

impl Workspace {
    fn cards(&self) -> Vec<(&'static str, Vec<Card>)> {
        let library = &self.library;
        let age = |id: i64| {
            let mut recent = library.recent.iter();
            let used = recent.find(|recent| recent.connection.id == Some(id));
            used.map(|recent| recent.age_seconds)
        };
        let pinned = library.pinned.iter().filter_map(|id| {
            Some(Card {
                connection: library.connection(*id)?.clone(),
                recent_id: None,
                age: age(*id),
            })
        });
        let recent = library.recent.iter().filter_map(|recent| {
            // As it is saved now, if it still is.
            let connection = match recent.connection.id {
                Some(id) if library.pinned.contains(&id) => return None,
                Some(id) => library.connection(id)?.clone(),
                None => recent.connection.clone(),
            };
            Some(Card {
                connection,
                recent_id: Some(recent.id),
                age: Some(recent.age_seconds),
            })
        });
        let mut sections = vec![
            ("Pinned", pinned.collect::<Vec<_>>()),
            ("Recent", recent.take(LIMIT).collect()),
        ];
        sections.retain(|(_, cards)| !cards.is_empty());
        if sections.is_empty() && !library.connections.is_empty() {
            let saved = library.connections.iter().take(LIMIT).map(|saved| Card {
                connection: saved.clone(),
                recent_id: None,
                age: None,
            });
            sections.push(("Saved", saved.collect()));
        }
        sections
    }

    pub(crate) fn render_home(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = theme(cx);
        // As many cards in a line as fit, at least 220 pixels wide.
        let sidebar = State::get(cx).settings().connections_sidebar_size as f32;
        let width = f32::from(window.viewport_size().width) / f32::from(window.rem_size());
        let width = (width * (1. - sidebar) - 1.6).min(1080. / 14.) - 3.;
        let in_line = ((width + 0.75) / (220. / 14. + 0.75)).max(1.) as u16;
        let gray = &theme.palette.gray;
        let light = Hsla::from(gray.solid(10));
        let import = |id: &'static str, cx: &mut Context<Self>| {
            button(id, "Import from URL", ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| this.ask_import_url(window, cx)))
                .seen()
        };
        let new = |id: &'static str, cx: &mut Context<Self>| {
            icon_text_button(id, icons::ADD, "New Connection", ButtonKind::Primary, cx)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.new_connection(None, window, cx);
                }))
                .seen()
        };
        let sections = self.cards();
        let empty = sections.is_empty().then(|| {
            let hint = "Add a connection, import one from a URL, or drop a SQLite file here.";
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(r(0.8))
                .px(r(1.))
                .py(r(4.))
                .rounded(z(14.))
                .border_1()
                .border_dashed()
                .border_color(Hsla::from(gray.alpha(6)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(z(52.))
                        .rounded(z(14.))
                        .bg(Hsla::from(theme.palette.primary.alpha(3)))
                        .child(
                            icon(icons::STORAGE)
                                .text_size(z(28.))
                                .text_color(Hsla::from(theme.palette.primary.solid(11))),
                        ),
                )
                .child(
                    div()
                        .text_size(r(1.05))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No connections yet"),
                )
                .child(div().text_size(r(0.85)).text_color(light).child(hint))
                .child(
                    div()
                        .flex()
                        .gap(r(0.5))
                        .child(import("import-url-empty", cx))
                        .child(new("new-connection-empty", cx)),
                )
        });
        let sections: Vec<_> = sections
            .into_iter()
            .map(|(title, cards)| {
                let count = cards.len().to_string();
                let cards: Vec<_> = cards
                    .into_iter()
                    .enumerate()
                    .map(|(index, card)| self.render_card(title, index, card, cx))
                    .collect();
                div()
                    .mb(r(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(r(0.5))
                            .mb(r(0.75))
                            .text_size(r(0.72))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(light)
                            .child(title.to_uppercase())
                            .child(
                                div()
                                    .px(r(0.45))
                                    .rounded_full()
                                    .text_size(r(0.68))
                                    .bg(Hsla::from(gray.alpha(3)))
                                    .child(count),
                            ),
                    )
                    .child(div().grid().grid_cols(in_line).gap(r(0.75)).children(cards))
            })
            .collect();
        div()
            .w_full()
            .max_w(z(1080.))
            .mx_auto()
            .pt(r(2.25))
            .px(r(1.5))
            .pb(r(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap(r(1.))
                    .mb(r(2.))
                    .child(
                        div()
                            .child(
                                div()
                                    .text_size(r(1.5))
                                    .font_weight(FontWeight(650.))
                                    .text_color(Hsla::from(gray.solid(12)))
                                    .child("Connections"),
                            )
                            .child(
                                div()
                                    .mt(r(0.25))
                                    .text_size(r(0.85))
                                    .text_color(light)
                                    .child("Pick up where you left off, or open a new database."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(r(0.5))
                            .child(import("import-url", cx))
                            .child(new("new-connection", cx)),
                    ),
            )
            .children(sections)
            .children(empty)
            .into_any_element()
    }

    fn render_card(
        &self,
        section: &'static str,
        index: usize,
        card: Card,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let light = Hsla::from(gray.solid(10));
        let connection = card.connection;
        let name = connection.display_name();
        let subtitle = match connection.kind {
            _ if Self::privacy(cx) => "******".into(),
            ConnectionKind::Sqlite => {
                short_folder(connection.database.as_deref().unwrap_or_default())
            }
            _ => connection.connection_string(),
        };
        let group = SharedString::from(format!("{section}-{index}"));
        let ring = Hsla::from(theme.palette.primary.alpha(7));
        let edit = {
            let connection = connection.clone();
            icon_button(
                (section, index * 3 + 1),
                icons::EDIT,
                "Edit connection",
                16.,
                cx,
            )
            .size(z(26.))
            .rounded(z(6.))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.edit(connection.clone(), window, cx);
            }))
            .seen()
        };
        let remove = card.recent_id.map(|id| {
            icon_button(
                (section, index * 3 + 2),
                icons::CLOSE,
                "Remove from recent",
                16.,
                cx,
            )
            .size(z(26.))
            .rounded(z(6.))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let result = State::get(cx).database.delete_recent(id);
                this.check(result, window, cx);
                State::library_changed(cx);
            }))
            .seen()
        });
        let strip = label_color(&connection.label_color, theme).map(|color| {
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .right(px(0.))
                .h(z(3.))
                .rounded_t(z(12.))
                .bg(Hsla::from(color))
        });
        let kind = connection.kind;
        let read_only = connection.read_only;
        div()
            .id((section, index * 3))
            .role(Role::Button)
            .aria_label(name.clone())
            .group(group.clone())
            .relative()
            .flex()
            .flex_col()
            .min_w(px(0.))
            .pt(r(0.9))
            .px(r(1.))
            .pb(r(0.8))
            .rounded(z(12.))
            .border_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .bg(Hsla::from(theme.connection_form_card_bg))
            .cursor_pointer()
            .hover(move |style| style.border_color(ring).shadow_md())
            .children(strip)
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .mb(r(0.7))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(z(34.))
                            .rounded(z(9.))
                            .bg(Hsla::from(gray.alpha(3)))
                            .child(database_icon(kind.id(), 18., cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .child(edit)
                            .children(remove),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.35))
                    .text_size(r(0.9))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(Hsla::from(gray.solid(12)))
                    .child(div().min_w(px(0.)).truncate().child(name))
                    .when(read_only, |this| {
                        this.child(icon(icons::LOCK).text_size(r(0.85)).opacity(0.6))
                    }),
            )
            .child(
                div()
                    .truncate()
                    .font_family(MONO)
                    .text_size(r(0.78))
                    .text_color(light)
                    .child(subtitle),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(r(0.5))
                    .mt(r(0.55))
                    .text_size(r(0.72))
                    .text_color(light)
                    .child(
                        div()
                            .px(r(0.4))
                            .rounded(z(4.))
                            .bg(Hsla::from(gray.alpha(3)))
                            .child(kind.id()),
                    )
                    .children(card.age.map(time_ago)),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.connect(connection.clone(), window, cx);
            }))
            .seen()
    }
}

/// The font for code.
pub(crate) const MONO: &str = if cfg!(target_os = "macos") {
    "Menlo"
} else if cfg!(windows) {
    "Consolas"
} else {
    "DejaVu Sans Mono"
};
