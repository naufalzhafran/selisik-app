//! Saved queries and the history, below the tree in the sidebar.

use crate::connections::MoveTarget;
use crate::overlay::{Dialog, Item, Prompt};
use crate::session::Section;
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::library::{Folder, FolderKind};
use selisik_core::tab::{QueryItem, Tab, TabKind};
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use std::path::PathBuf;
use std::rc::Rc;

const FOLDERS: FolderKind = FolderKind::Queries;

impl Workspace {
    pub(crate) fn query_folder_options(
        &self,
        except: Option<i64>,
    ) -> Vec<(Option<i64>, SharedString, usize)> {
        self.folder_options(FOLDERS, except)
    }

    /// Shows what went wrong, or lets every window read the list again.
    fn queries_result<T>(
        &mut self,
        result: selisik_core::Result<T>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<T> {
        let value = self.check(result, window, cx);
        State::library_changed(cx);
        value
    }

    fn ask_folder(
        &mut self,
        parent: Option<i64>,
        old: Option<&Folder>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = old.map(|folder| folder.id);
        let name = old.map(|folder| folder.name.clone()).unwrap_or_default();
        let prompt = Prompt {
            title: if id.is_some() {
                "Rename folder"
            } else {
                "New folder"
            }
            .into(),
            warning: None,
            label: "Name",
            input: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            yes: "Save",
            submit: Rc::new(move |this, name, window, cx| {
                if name.is_empty() {
                    return Err("Name is required".into());
                }
                let database = &State::get(cx).database;
                let result = match id {
                    Some(id) => database.rename_folder(FOLDERS, id, &name),
                    None => database.add_folder(FOLDERS, &name, parent).map(drop),
                };
                this.queries_result(result, window, cx);
                Ok(())
            }),
            other: None,
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    fn ask_rename_query(&mut self, item: &QueryItem, window: &mut Window, cx: &mut Context<Self>) {
        let id = item.id;
        let old = item.title.clone();
        let prompt = Prompt {
            title: "Rename query".into(),
            warning: None,
            label: "Title",
            input: cx.new(|cx| InputState::new(window, cx).default_value(old)),
            yes: "Save",
            submit: Rc::new(move |this, title, window, cx| {
                if title.is_empty() {
                    return Err("Title is required".into());
                }
                let database = &State::get(cx).database;
                let result = database.saved_query(id).and_then(|saved| match saved {
                    Some(saved) => database
                        .save_query(Some(id), &title, &saved.text, saved.folder_id)
                        .map(drop),
                    None => Ok(()),
                });
                this.queries_result(result, window, cx);
                Ok(())
            }),
            other: None,
            error: None,
        };
        self.open_dialog(Dialog::Prompt(prompt), window, cx);
    }

    fn ask_delete_query(&mut self, item: &QueryItem, window: &mut Window, cx: &mut Context<Self>) {
        let id = item.id;
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let deleted = State::get(cx).database.delete_query(id);
            this.queries_result(deleted, window, cx);
        };
        let title = format!("Really delete {}?", item.title);
        self.confirm(
            title,
            "This change cannot be undone",
            "Delete",
            run,
            window,
            cx,
        );
    }

    fn query_menu(&self, section: Section, item: &QueryItem) -> Vec<Item> {
        let act =
            |label: &'static str,
             run: fn(&mut Self, &QueryItem, &mut Window, &mut Context<Self>)| {
                let item = item.clone();
                Item::new(label, move |this, window, cx| run(this, &item, window, cx))
            };
        if section == Section::History {
            return vec![
                act("Open", |this, item, window, cx| {
                    this.open_saved(Section::History, item, window, cx);
                }),
                act("Remove", |this, item, window, cx| {
                    let deleted = State::get(cx).database.delete_history(item.id);
                    this.check(deleted, window, cx);
                    this.load_queries(window, cx);
                }),
            ];
        }
        let target = MoveTarget::Query {
            id: item.id,
            name: item.title.clone(),
        };
        vec![
            act("Open", |this, item, window, cx| {
                this.open_saved(Section::Queries, item, window, cx);
            }),
            act("View Edit History", |this, item, window, cx| {
                this.open_saved(Section::Queries, item, window, cx);
                // The tab may be new.
                this.prepare_query(window, cx);
                this.open_versions(window, cx);
            }),
            Item::separator(),
            act("Duplicate", |this, item, window, cx| {
                let text = State::get(cx).database.saved_query_text(item.id);
                if let Some(text) = this.check(text, window, cx) {
                    this.open_query(format!("{} copy", item.title), text, window, cx);
                }
            }),
            act("Export", |this, item, window, cx| {
                this.export_saved_query(item.id, &item.title, window, cx);
            }),
            Item::separator(),
            act("Rename", |this, item, window, cx| {
                this.ask_rename_query(item, window, cx);
            }),
            Item::new("Move", move |this, window, cx| {
                this.open_dialog(Dialog::Move(target.clone(), None), window, cx);
            }),
            act("Delete", |this, item, window, cx| {
                this.ask_delete_query(item, window, cx);
            })
            .danger(),
        ]
    }

    fn query_folder_menu(&self, folder: &Folder) -> Vec<Item> {
        let id = folder.id;
        let renamed = folder.clone();
        let target = MoveTarget::QueryFolder {
            id,
            name: folder.name.clone(),
        };
        vec![
            Item::new("New subfolder", move |this, window, cx| {
                this.ask_folder(Some(id), None, window, cx);
            }),
            Item::new("Rename", move |this, window, cx| {
                this.ask_folder(None, Some(&renamed), window, cx);
            }),
            Item::new("Move", move |this, window, cx| {
                this.open_dialog(Dialog::Move(target.clone(), None), window, cx);
            }),
            Item::new("Delete", move |this, window, cx| {
                let deleted = State::get(cx).database.delete_folder(FOLDERS, id);
                this.queries_result(deleted, window, cx);
            })
            .danger(),
        ]
    }

    /// Lets the user choose `.sql` files.
    pub(crate) fn ask_import_queries(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                this.update_in(cx, |this, window, cx| {
                    this.import_queries(&paths, window, cx)
                })
                .ok();
            }
        })
        .detach();
    }

    /// Adds a saved query for each file.
    pub fn import_queries(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut count = 0;
        for path in paths {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let text = match std::fs::read_to_string(path) {
                Ok(text) => text,
                Err(error) => {
                    let text = format!("{name} could not be read: {error}");
                    self.toast(Tone::Danger, text, window, cx);
                    continue;
                }
            };
            let saved = State::get(cx).database.save_query(None, &name, &text, None);
            count += usize::from(self.check(saved, window, cx).is_some());
        }
        if count > 0 {
            let text = match count {
                1 => "1 query imported".into(),
                _ => format!("{count} queries imported"),
            };
            self.toast(Tone::Success, text, window, cx);
            State::library_changed(cx);
        }
    }

    pub(crate) fn open_saved(
        &mut self,
        section: Section,
        query: &QueryItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = match section {
            // Its text is read when the tab is shown.
            Section::Queries => Tab {
                saved_query_id: Some(query.id),
                ..Tab::new(TabKind::Query, query.title.clone())
            },
            Section::History => {
                let text = State::get(cx).database.history_text(query.id);
                let Some(text) = self.check(text, window, cx) else {
                    return;
                };
                Tab {
                    history_id: Some(query.id),
                    unsaved_text: Some(text),
                    unsaved_changes: true,
                    ..Tab::new(TabKind::Query, "History")
                }
            }
        };
        self.open_tab(tab, false, window, cx);
    }

    fn render_query_item(
        &self,
        section: Section,
        index: usize,
        item: &QueryItem,
        depth: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = theme(cx);
        let muted = Hsla::from(theme.palette.gray.solid(10));
        let hover = Hsla::from(theme.btn_bg_hover);
        let name = match section {
            Section::Queries => "Saved queries",
            Section::History => "History",
        };
        let details = (section == Section::History).then(|| {
            let count = item.record_count.unwrap_or(0);
            let ago = crate::text::time_ago(item.age_seconds);
            div()
                .text_size(r(0.8))
                .text_color(muted)
                .child(format!("{count} Results, {ago}"))
        });
        let (query, for_menu) = (item.clone(), item.clone());
        let target = MoveTarget::Query {
            id: item.id,
            name: item.title.clone(),
        };
        div()
            .id((name, index))
            .aria_label(item.title.clone())
            .flex()
            .items_center()
            .gap(r(0.4))
            .min_h(r(1.8))
            .pl(r(0.6 + depth as f32))
            .pr(r(0.6))
            .rounded(z(4.))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(icon(icons::CODE).text_color(Hsla::from(theme.icon_query_fg)))
            .child(
                div()
                    .min_w(px(0.))
                    .child(div().truncate().child(item.title.replace('\n', " ")))
                    .children(details),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() > 1 {
                    this.open_saved(section, &query, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let items = this.query_menu(section, &for_menu);
                    this.open_context_menu(event.position, items, cx);
                }),
            )
            .when(section == Section::Queries, |this| {
                this.on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
            })
            .seen()
    }

    fn render_query_folder(
        &self,
        parent: Option<i64>,
        depth: usize,
        rows: &mut Vec<AnyElement>,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = &self.session else {
            return;
        };
        let theme = theme(cx);
        let hover = Hsla::from(theme.btn_bg_hover);
        let over = Hsla::from(theme.palette.primary.alpha(6));
        for folder in session
            .query_folders
            .iter()
            .filter(|f| f.parent_id == parent)
        {
            let (id, expanded) = (folder.id, folder.expanded);
            let for_menu = folder.clone();
            let target = MoveTarget::QueryFolder {
                id,
                name: folder.name.clone(),
            };
            let chevron = match expanded {
                true => icons::EXPAND_MORE,
                false => icons::KEYBOARD_ARROW_RIGHT,
            };
            rows.push(
                div()
                    .id(("query-folder", id as u64))
                    .aria_label(folder.name.clone())
                    .aria_expanded(expanded)
                    .flex()
                    .items_center()
                    .gap(r(0.25))
                    .min_h(r(1.8))
                    .pl(r(0.2 + depth as f32))
                    .rounded(z(4.))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover))
                    .drag_over::<MoveTarget>(move |style, _, _, _| style.bg(over))
                    .child(icon(chevron))
                    .child(icon(icons::FOLDER))
                    .child(div().min_w(px(0.)).truncate().child(folder.name.clone()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let database = &State::get(cx).database;
                        let result = database.expand_folder(FOLDERS, id, !expanded);
                        this.queries_result(result, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            let items = this.query_folder_menu(&for_menu);
                            this.open_context_menu(event.position, items, cx);
                        }),
                    )
                    .on_drag(target, |target, _, _, cx| cx.new(|_| target.clone()))
                    .on_drop(cx.listener(move |this, target: &MoveTarget, window, cx| {
                        cx.stop_propagation();
                        this.drop_query(target, Some(id), window, cx);
                    }))
                    .seen(),
            );
            if expanded {
                self.render_query_folder(Some(id), depth + 1, rows, cx);
            }
        }
        for (index, item) in session.queries.iter().enumerate() {
            // Queries of a folder that is gone are not lost.
            let known = session.query_folders.iter();
            let known = known.map(|folder| folder.id);
            let folder = item
                .folder_id
                .filter(|id| known.clone().any(|known| known == *id));
            if folder == parent {
                rows.push(self.render_query_item(Section::Queries, index, item, depth, cx));
            }
        }
    }

    fn drop_query(
        &mut self,
        target: &MoveTarget,
        folder: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if target.kind() == FOLDERS {
            self.move_to_folder(target.clone(), folder, window, cx);
        }
    }

    /// The saved queries and the history, below the tree.
    pub(crate) fn render_sections(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sections = [
            (Section::Queries, "Saved queries", icons::CODE),
            (Section::History, "History", icons::HISTORY),
        ];
        let sections = sections.into_iter();
        sections
            .filter_map(|(section, name, glyph)| self.render_section(section, name, glyph, cx))
            .collect()
    }

    fn render_section(
        &self,
        section: Section,
        name: &'static str,
        glyph: char,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let session = self.session.as_ref()?;
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let hover = Hsla::from(theme.btn_bg_hover);
        let open = session.section == Some(section);
        let chevron = match open {
            true => icons::EXPAND_MORE,
            false => icons::CHEVRON_RIGHT,
        };
        let body = open.then(|| {
            let mut rows = Vec::new();
            let none =
                match section {
                    Section::Queries => {
                        self.render_query_folder(None, 0, &mut rows, cx);
                        "No Saved Queries"
                    }
                    Section::History => {
                        let items = session.history.iter().enumerate();
                        rows.extend(items.map(|(index, item)| {
                            self.render_query_item(section, index, item, 0, cx)
                        }));
                        "No recent queries"
                    }
                };
            div()
                .id("section-body")
                .flex_1()
                .overflow_y_scroll()
                .px(r(0.4))
                .text_size(r(0.95))
                .when(rows.is_empty(), |this| {
                    this.child(div().p(r(0.8)).text_size(r(0.85)).child(none))
                })
                .children(rows)
                .when(section == Section::Queries, |this| {
                    this.on_drop(cx.listener(|this, target: &MoveTarget, window, cx| {
                        this.drop_query(target, None, window, cx);
                    }))
                })
        });
        let actions = (open && section == Section::Queries).then(|| {
            let add = icon_button("queries-add", icons::ADD, "New query or folder", 16., cx);
            let choices = |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                vec![
                    Item::new("New query", |this, window, cx| {
                        this.new_tab_of(TabKind::Query, window, cx);
                    }),
                    Item::new("New folder", |this, window, cx| {
                        this.ask_folder(None, None, window, cx);
                    }),
                    Item::separator(),
                    Item::new(
                        "Import .sql files into Saved Queries",
                        |this, window, cx| {
                            this.ask_import_queries(window, cx);
                        },
                    ),
                ]
            };
            // Not a click on the heading.
            div()
                .id("queries-actions")
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(self.with_menu("queries-add", add, choices, cx))
        });
        let heading = div()
            .id(SharedString::from(name))
            .role(Role::Button)
            .aria_label(name)
            .aria_expanded(open)
            .flex()
            .flex_none()
            .items_center()
            .gap(z(4.9))
            .h(z(28.))
            .px(r(0.6))
            .text_size(r(0.8))
            .text_color(Hsla::from(gray.solid(12)))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(
                icon(chevron)
                    .text_size(z(16.))
                    .text_color(Hsla::from(gray.solid(10))),
            )
            .child(
                icon(glyph)
                    .text_size(z(15.))
                    .text_color(Hsla::from(gray.solid(10))),
            )
            .child(div().flex_1().child(name))
            .children(actions)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(session) = &mut this.session {
                    session.section = (!open).then_some(section);
                }
                this.load_queries(window, cx);
            }))
            .seen();
        let section = div()
            .flex()
            .flex_col()
            .flex_none()
            .border_t_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .when(open, |this| this.h(relative(0.45)))
            .child(heading)
            .children(body);
        Some(section.into_any_element())
    }
}
