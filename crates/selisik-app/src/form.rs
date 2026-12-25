//! The form of a connection, new or saved.

use crate::home::{Colors, kind_picture};
use crate::overlay::{Dialog, Item, kind_name};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::url::is_sqlite_path;
use selisik_ui::controls::*;
use selisik_ui::{icons, theme};
use serde_json::json;
use std::path::PathBuf;

/// The text fields, by what they change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Host,
    Port,
    User,
    Password,
    Database,
    Socket,
    CaFile,
    CertFile,
    KeyFile,
    Name,
}

pub(crate) struct Form {
    /// The connection without what is in the text fields.
    pub draft: SavedConnection,
    /// In the order of [`Field`].
    inputs: Vec<Entity<InputState>>,
    extensions_open: bool,
    show_password: bool,
    pub testing: bool,
    pub error: Option<String>,
    save_error: Option<&'static str>,
}

impl Form {
    fn new(draft: SavedConnection, window: &mut Window, cx: &mut Context<Workspace>) -> Self {
        let private = Workspace::privacy(cx);
        let port = draft.port.map(|port| port.to_string());
        let values = [
            draft.host.clone(),
            port,
            draft.username.clone(),
            draft.password.clone(),
            draft.database.clone(),
            draft.socket_path.clone(),
            draft.ssl_ca_file.clone(),
            draft.ssl_cert_file.clone(),
            draft.ssl_key_file.clone(),
            Some(draft.name.clone()),
        ];
        let inputs = values.into_iter().enumerate().map(|(index, value)| {
            let masked =
                index == Field::Password as usize || private && index <= Field::User as usize;
            let placeholder = match index {
                _ if index == Field::Name as usize => "Needed to save it",
                _ if (Field::CaFile as usize..=Field::KeyFile as usize).contains(&index) => {
                    "No file selected"
                }
                _ if index == Field::Database as usize && draft.kind == ConnectionKind::Sqlite => {
                    "No file selected"
                }
                _ if index == Field::User as usize
                    || index == Field::Password as usize
                    || index == Field::Database as usize =>
                {
                    "Optional"
                }
                _ => "",
            };
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value.unwrap_or_default())
                    .masked(masked)
            })
        });
        Self {
            inputs: inputs.collect(),
            extensions_open: false,
            show_password: false,
            testing: false,
            error: None,
            save_error: None,
            draft,
        }
    }

    fn input(&self, field: Field) -> &Entity<InputState> {
        &self.inputs[field as usize]
    }

    /// The connection as it is in the form now.
    pub fn read(&self, cx: &App) -> SavedConnection {
        let text = |field| {
            let value = self.input(field).read(cx).value();
            // A password can start or end with a space.
            let value = if field == Field::Password {
                &*value
            } else {
                value.trim()
            };
            Some(value.to_string()).filter(|text| !text.is_empty())
        };
        SavedConnection {
            host: text(Field::Host),
            port: text(Field::Port).and_then(|port| port.parse().ok()),
            username: text(Field::User),
            password: text(Field::Password),
            database: text(Field::Database),
            socket_path: text(Field::Socket),
            ssl_ca_file: text(Field::CaFile),
            ssl_cert_file: text(Field::CertFile),
            ssl_key_file: text(Field::KeyFile),
            name: text(Field::Name).unwrap_or_default(),
            ..self.draft.clone()
        }
    }

    fn option(&self, name: &str) -> bool {
        self.draft
            .options
            .get(name)
            .and_then(|value| value.as_bool())
            == Some(true)
    }

    fn set_option(&mut self, name: &str, on: bool) {
        if !self.draft.options.is_object() {
            self.draft.options = json!({});
        }
        if let Some(options) = self.draft.options.as_object_mut() {
            match on {
                true => options.insert(name.into(), json!(true)),
                false => options.remove(name),
            };
        }
    }
}

impl Workspace {
    /// Asks for the type first.
    pub(crate) fn new_connection(
        &mut self,
        folder: Option<i64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.new_in_folder = folder;
        self.form = None;
        self.pick_type(window, cx);
    }

    pub(crate) fn choose_kind(
        &mut self,
        kind: ConnectionKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = SavedConnection::new(kind);
        let connection = match &self.form {
            // Keeps what is still useful with another type.
            Some(form) => {
                let old = form.read(cx);
                let same = old.kind == kind;
                let file = ConnectionKind::Sqlite;
                let port = match old.port == old.kind.default_port() {
                    true => new.port,
                    false => old.port,
                };
                let moved = SavedConnection {
                    kind,
                    port,
                    ..old.clone()
                };
                match (same, old.kind == file || kind == file) {
                    (true, _) => old,
                    (_, true) => SavedConnection {
                        id: old.id,
                        name: old.name,
                        folder_id: old.folder_id,
                        position: old.position,
                        label_color: old.label_color,
                        read_only: old.read_only,
                        ..new
                    },
                    _ => moved,
                }
            }
            None => SavedConnection {
                folder_id: self.new_in_folder.take(),
                ..new
            },
        };
        self.edit(connection, window, cx);
    }

    pub(crate) fn edit(
        &mut self,
        connection: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form = Some(Form::new(connection, window, cx));
        self.focus_form(window, cx);
        cx.notify();
    }

    /// Opens a SQLite file that was dropped on the window.
    pub(crate) fn drop_file(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = paths.paths().first() else {
            return;
        };
        let text = path.to_string_lossy().into_owned();
        if !is_sqlite_path(&text) {
            let message = format!("Unable to open '{text}'. It is not a valid SQLite file.");
            self.toast(Tone::Danger, message, window, cx);
            return;
        }
        let connection = SavedConnection {
            database: Some(text),
            ..SavedConnection::new(ConnectionKind::Sqlite)
        };
        self.connect(connection, window, cx);
    }

    fn save_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let connection = form.read(cx);
        form.save_error = connection.name.is_empty().then_some("Name is required");
        if form.save_error.is_some() {
            let text = "Could not save connection information";
            self.toast(Tone::Danger, text, window, cx);
            cx.notify();
            return;
        }
        let result = State::get(cx).database.save_connection(&connection);
        if let Some(id) = self.check(result, window, cx) {
            if let Some(form) = &mut self.form {
                form.draft = SavedConnection {
                    id: Some(id),
                    ..connection
                };
            }
            State::library_changed(cx);
            self.toast(Tone::Success, "Connection Saved", window, cx);
        }
    }

    pub(crate) fn connect_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &self.form {
            let connection = form.read(cx);
            self.connect(connection, window, cx);
        }
    }

    fn change_form(&mut self, change: impl FnOnce(&mut Form), cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            change(form);
            cx.notify();
        }
    }

    /// Lets the user choose a file, and puts its path in a field.
    fn choose_file(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| {
                    this.set_file(field, path, false, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn create_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let home = std::env::home_dir().unwrap_or_default();
        let path = cx.prompt_for_new_path(&home, Some("database.sqlite"));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = path.await {
                this.update_in(cx, |this, window, cx| {
                    this.set_file(Field::Database, path, true, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn set_file(
        &mut self,
        field: Field,
        path: PathBuf,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(form) = &mut self.form {
            let path = path.to_string_lossy().into_owned();
            let input = form.input(field).clone();
            input.update(cx, |input, cx| input.set_value(path, window, cx));
            if field == Field::Database {
                form.set_option("createDatabaseFile", create);
            }
        }
        cx.notify();
    }

    fn add_extension(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                cx.update(|_, cx| {
                    State::update_settings(cx, |settings| {
                        let files = &mut settings.sqlite_extension_files;
                        for path in paths {
                            let path = path.to_string_lossy().into_owned();
                            if !files.contains(&path) {
                                files.push(path);
                            }
                        }
                    });
                })
                .ok();
            }
        })
        .detach();
    }

    /// The form, over the first screen.
    pub(crate) fn render_form(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.form else {
            return div().into_any_element();
        };
        let theme = theme(cx);
        let gray = &theme.palette.gray;
        let colors = Colors::new(theme);
        let kind = form.draft.kind;
        let title = match (form.draft.id, form.draft.name.is_empty()) {
            (None, _) => "New Connection".to_string(),
            (_, true) => form.draft.display_name(),
            _ => form.draft.name.clone(),
        };

        // What it is, and what can be changed about all of it.
        let hover = Hsla::from(gray.alpha(4));
        let choose_type = div()
            .id("connection-type")
            .role(Role::Button)
            .aria_label("Connection Type")
            .flex()
            .items_center()
            .ml(z(-6.))
            .pl(z(6.))
            .pr(z(2.))
            .rounded(z(5.))
            .cursor_pointer()
            .text_size(r(0.9))
            .text_color(Hsla::from(gray.solid(10)))
            .hover(move |style| style.bg(hover))
            .child(kind_name(kind))
            .child(icon(icons::EXPAND_MORE).text_size(z(16.)))
            .on_click(cx.listener(|this, _, window, cx| this.pick_type(window, cx)))
            .seen();
        let import = icon_button("import-url", icons::LINK, "Import from URL", 18., cx)
            .on_click(cx.listener(|this, _, window, cx| this.ask_import_url(window, cx)))
            .seen();
        let close = icon_button("close-form", icons::CLEAR, "Close", 20., cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_form(window, cx)))
            .seen();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(z(12.))
            .px(z(20.))
            .py(z(14.))
            .rounded_t(z(12.))
            .bg(colors.top)
            .border_b_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .child(kind_picture(kind, 42.))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .truncate()
                            .text_size(r(1.15))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Hsla::from(gray.solid(12)))
                            .child(title),
                    )
                    .child(div().flex().child(choose_type)),
            )
            .child(import)
            .child(close);

        let mut body = Vec::new();
        if kind == ConnectionKind::Redis {
            let text = "Redis support is still in beta. Please report any problems on our issue \
                        tracker.";
            let warning = alert(Tone::Warning, Some(icons::WARNING), text, cx)
                .id("redis-beta")
                .cursor_pointer()
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::ContactSupport), cx);
                });
            body.push(warning.into_any_element());
        }
        body.push(self.render_identity(form, window, cx));
        body.push(match kind {
            ConnectionKind::Sqlite => self.file_group(form, window, cx),
            _ => self.server_group(form, window, cx),
        });
        body.push(self.render_options(form, window, cx));
        if kind == ConnectionKind::Sqlite {
            body.push(self.render_extensions(form, cx));
        }

        let error = form.error.clone().map(|error| {
            problem("There was a problem", &error, cx).child(
                div().absolute().top(z(6.)).right(z(6.)).child(
                    icon_button("close-error", icons::CLOSE, "Close", 14., cx)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.change_form(|form| form.error = None, cx);
                        }))
                        .seen(),
                ),
            )
        });
        let save_error = form
            .save_error
            .map(|error| problem("Please fix the following errors", error, cx));
        let has_problem = error.is_some() || save_error.is_some();
        // Always in sight, also when the rest is scrolled.
        let problems = has_problem.then(|| {
            div()
                .id("form-problems")
                .flex_none()
                .max_h(z(150.))
                .overflow_y_scroll()
                .px(z(20.))
                .pb(z(4.))
                .children(save_error)
                .children(error)
        });

        let busy = form.testing || self.connecting;
        let label = if form.testing { "Testing" } else { "Test" };
        let test = button("test", label, ButtonKind::Flat, cx)
            .when(busy, |this| this.opacity(0.5))
            .when(!busy, |this| {
                this.on_click(cx.listener(|this, _, window, cx| {
                    this.test_connection(window, cx);
                }))
            })
            .seen();
        let save = button("save", "Save", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| this.save_form(window, cx)))
            .seen();
        let label = match self.connecting {
            true => "Connecting",
            false => "Connect",
        };
        let connect = button("connect", label, ButtonKind::Primary, cx)
            .when(busy, |this| this.opacity(0.5))
            .when(!busy, |this| {
                this.on_click(cx.listener(|this, _, window, cx| this.connect_form(window, cx)))
            })
            .seen();
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(z(8.))
            .px(z(20.))
            .py(z(12.))
            .rounded_b(z(12.))
            .bg(colors.top)
            .border_t_1()
            .border_color(Hsla::from(gray.alpha(4)))
            .child(test)
            .child(div().flex_1())
            .child(save)
            .child(connect);

        let card = div()
            .id("connection-form")
            .role(Role::Dialog)
            .aria_label("Connection")
            .occlude()
            .flex()
            .flex_col()
            .w(z(520.))
            .max_w(relative(0.95))
            .max_h(relative(0.92))
            .rounded(z(12.))
            .overflow_hidden()
            .bg(colors.back)
            .text_color(Hsla::from(theme.panel_fg))
            .shadow_lg()
            .child(header)
            .child(
                div()
                    .id("form-main")
                    .flex()
                    .flex_col()
                    .min_h(px(0.))
                    .gap(z(12.))
                    .px(z(20.))
                    .py(z(16.))
                    .overflow_y_scroll()
                    .children(body.into_iter().map(|part| div().flex_none().child(part)))
                    .seen(),
            )
            .children(problems)
            .child(footer)
            .seen();
        div()
            .id("form-layer")
            .key_context("SelisikDialog")
            .track_focus(&self.form_focus)
            .on_action(cx.listener(|this, _: &crate::Accept, window, cx| {
                this.connect_form(window, cx);
            }))
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .bg(Hsla::from(theme.overlay_bg))
            .child(card)
            .into_any_element()
    }

    pub(crate) fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Puts the cursor in the first field that matters.
    pub(crate) fn focus_form(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(form) = &self.form {
            let field = match form.draft.kind {
                ConnectionKind::Sqlite => Field::Database,
                _ if form.draft.use_socket => Field::Socket,
                _ => Field::Host,
            };
            let input = form.input(field).clone();
            input.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        }
    }

    /// The name and the folder.
    fn render_identity(
        &self,
        form: &Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut lines =
            vec![self.input_line("name", "Name", form, Field::Name, vec![], window, cx)];
        let folder = form.draft.folder_id;
        if let Some((name, choices)) = self.folder_choices(folder) {
            let value = div()
                .id("folder")
                .role(Role::ComboBox)
                .aria_label(name.clone())
                .flex()
                .items_center()
                .pl(r(0.75))
                .text_size(r(0.9))
                .cursor_pointer()
                .child(name)
                .child(icon(icons::EXPAND_MORE).text_size(z(16.)));
            lines.push(
                line("Folder", false, cx)
                    .child(self.with_menu("folder", value, choices, cx))
                    .into_any_element(),
            );
        }
        group(lines, cx).into_any_element()
    }

    /// The folder that is chosen, and the menu of all. None without folders.
    #[allow(clippy::type_complexity)]
    fn folder_choices(
        &self,
        folder: Option<i64>,
    ) -> Option<(
        SharedString,
        impl Fn(&Self, &mut Window, &mut Context<Self>) -> Vec<Item> + 'static,
    )> {
        let options = self.folder_options(None);
        if options.len() < 2 {
            return None;
        }
        let chosen = options.iter().find(|(id, ..)| *id == folder);
        let name = chosen.map_or("No folder".into(), |(_, name, _)| name.clone());
        let choices = move |this: &Self, _: &mut Window, _: &mut Context<Self>| {
            let options = this.folder_options(None);
            let options = options.into_iter().map(|(id, name, depth)| {
                let name = format!("{}{name}", "  ".repeat(depth.saturating_sub(1)));
                Item::new(
                    name,
                    move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        change_saving(this, cx, |folder, _| *folder = id);
                    },
                )
                .checked(id == folder)
            });
            options.collect()
        };
        Some((name, choices))
    }

    /// The folder, and whether to keep the password, for the dialog that saves
    /// the open connection.
    pub(crate) fn save_options(
        &self,
        folder: Option<i64>,
        remember: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folders = self
            .folder_choices(folder)
            .map(|(name, choices)| labeled("Folder", self.select("folder", name, choices, cx)));
        let remember_box = checkbox("remember", "Save Passwords", remember, cx)
            .tooltip(tooltip("Passwords are encrypted when saved"))
            .on_click(cx.listener(|this, _, _, cx| {
                change_saving(this, cx, |_, remember| *remember = !*remember);
            }))
            .seen();
        div()
            .flex()
            .flex_col()
            .gap(r(0.4))
            .children(folders)
            .child(div().flex().py(r(0.4)).child(remember_box))
            .into_any_element()
    }

    /// A line of a group with text that can be changed.
    #[allow(clippy::too_many_arguments)]
    fn input_line(
        &self,
        id: &'static str,
        label: &'static str,
        form: &Form,
        field: Field,
        end: Vec<AnyElement>,
        window: &Window,
        cx: &App,
    ) -> AnyElement {
        let input = form.input(field);
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        line(label, focused, cx)
            .child(
                div()
                    .id(id)
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .child(bare_input(input))
                    .seen(),
            )
            .children(end)
            .into_any_element()
    }

    fn server_group(&self, form: &Form, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let kind = form.draft.kind;
        let gray = &theme(cx).palette.gray;
        let light = Hsla::from(gray.solid(10));
        let can_choose = kind != ConnectionKind::Redis;
        let socket = form.draft.use_socket && can_choose;
        let port = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .child(div().text_size(r(0.9)).text_color(light).child("Port"))
                .child(
                    div()
                        .id("port")
                        .flex()
                        .w(z(76.))
                        .child(bare_input(form.input(Field::Port)))
                        .seen(),
                )
                .into_any_element()
        };
        let mut lines = Vec::new();
        if can_choose {
            let (chosen, over) = (Hsla::from(gray.alpha(5)), Hsla::from(gray.alpha(3)));
            let part = |id: &'static str, name: &'static str, to: bool, cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .role(Role::Button)
                    .aria_label(name)
                    .px(z(10.))
                    .py(z(3.))
                    .rounded(z(6.))
                    .cursor_pointer()
                    .text_size(r(0.9))
                    .when(socket == to, |this| {
                        this.bg(chosen).font_weight(FontWeight::MEDIUM)
                    })
                    .when(socket != to, |this| {
                        this.text_color(light).hover(move |style| style.bg(over))
                    })
                    .child(name)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_form(|form| form.draft.use_socket = to, cx);
                        this.focus_form(window, cx);
                    }))
                    .seen()
            };
            let parts = div()
                .flex()
                .gap(z(2.))
                .child(part("mode-host", "Host and Port", false, cx))
                .child(part("mode-socket", "Socket", true, cx));
            let mode = line("Connect by", false, cx);
            lines.push(mode.child(parts).into_any_element());
        }
        lines.push(if socket {
            // PostgreSQL names its socket after the port.
            let port = (kind == ConnectionKind::Postgres).then(&port);
            let end = port.into_iter().collect();
            self.input_line("socket", "Socket", form, Field::Socket, end, window, cx)
        } else {
            let end = vec![port()];
            self.input_line("host", "Host", form, Field::Host, end, window, cx)
        });
        lines.push(self.input_line("user", "User", form, Field::User, vec![], window, cx));

        let (eye, title) = match form.show_password {
            true => (icons::VISIBILITY_OFF, "Hide password"),
            false => (icons::VISIBILITY, "Show password"),
        };
        let eye = icon_button("show-password", eye, title, 14., cx)
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = &mut this.form {
                    form.show_password = !form.show_password;
                    let masked = !form.show_password;
                    let input = form.input(Field::Password).clone();
                    input.update(cx, |input, cx| input.set_masked(masked, window, cx));
                }
                cx.notify();
            }))
            .seen();
        let end = vec![eye];
        lines.push(self.input_line(
            "password",
            "Password",
            form,
            Field::Password,
            end,
            window,
            cx,
        ));
        let field = Field::Database;
        lines.push(self.input_line("database", "Database", form, field, vec![], window, cx));
        group(lines, cx).into_any_element()
    }

    /// What is turned on or off.
    fn render_options(
        &self,
        form: &Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let kind = form.draft.kind;
        let mut lines = Vec::new();
        if kind != ConnectionKind::Sqlite {
            let on = form.draft.ssl;
            let ssl = switch("ssl", "Enable SSL", on, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(form) = &mut this.form {
                        form.draft.ssl = !on;
                        if on {
                            for field in [Field::CaFile, Field::CertFile, Field::KeyFile] {
                                let input = form.input(field).clone();
                                input.update(cx, |input, cx| input.set_value("", window, cx));
                            }
                        }
                    }
                    cx.notify();
                }))
                .seen();
            let hint = on.then_some(
                "Certificate files are optional. Without them, the server certificate is trusted.",
            );
            lines.push(option_line("SSL", hint, ssl, cx));
            if on {
                for (label, id, field) in [
                    ("CA certificate", "ca-file", Field::CaFile),
                    ("Certificate", "cert-file", Field::CertFile),
                    ("Key file", "key-file", Field::KeyFile),
                ] {
                    lines.push(self.file_line(id, label, form, field, false, window, cx));
                }
                let reject = form.draft.ssl_reject_unauthorized;
                let reject = switch("reject", "Reject Unauthorized", reject, cx)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.change_form(
                            |form| {
                                let reject = &mut form.draft.ssl_reject_unauthorized;
                                *reject = !*reject;
                            },
                            cx,
                        );
                    }))
                    .seen();
                let hint = Some("Only takes effect with certificate files.");
                lines.push(option_line("Reject unauthorized", hint, reject, cx));
            }
        }
        if matches!(kind, ConnectionKind::Mysql | ConnectionKind::Mariadb) {
            let on = form.option("enableClearText");
            let clear_text = switch("clear-text", "Enable Cleartext Plugin", on, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_form(|form| form.set_option("enableClearText", !on), cx);
                }))
                .seen();
            lines.push(option_line("Cleartext plugin", None, clear_text, cx));
        }
        let read_only = switch("read-only", "Read Only Mode", form.draft.read_only, cx)
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_form(|form| form.draft.read_only = !form.draft.read_only, cx);
            }))
            .seen();
        lines.push(option_line("Read only", None, read_only, cx));
        if kind != ConnectionKind::Sqlite {
            let on = form.draft.remember_password;
            let remember = switch("remember", "Save Passwords", on, cx)
                .tooltip(tooltip("Passwords are encrypted when saved"))
                .on_click(cx.listener(|this, _, _, cx| {
                    change_saving(this, cx, |_, remember| *remember = !*remember);
                }))
                .seen();
            lines.push(option_line("Save password", None, remember, cx));
        }
        group(lines, cx).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn file_line(
        &self,
        id: &'static str,
        label: &'static str,
        form: &Form,
        field: Field,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choose = small(button((id, 1_usize), "Choose File", ButtonKind::Flat, cx))
            .on_click(cx.listener(move |this, _, window, cx| this.choose_file(field, window, cx)))
            .seen();
        let create = create.then(|| {
            small(button((id, 2_usize), "Create", ButtonKind::Flat, cx))
                .on_click(cx.listener(|this, _, window, cx| this.create_file(window, cx)))
                .seen()
        });
        let end = std::iter::once(choose).chain(create);
        let end = div().flex().flex_none().gap(z(6.)).children(end);
        let end = vec![end.into_any_element()];
        self.input_line(id, label, form, field, end, window, cx)
    }

    fn file_group(&self, form: &Form, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let (id, field) = ("database-file", Field::Database);
        let file = self.file_line(id, "File", form, field, true, window, cx);
        group(vec![file], cx).into_any_element()
    }

    /// SQLite extensions, which are the same for all connections.
    fn render_extensions(&self, form: &Form, cx: &mut Context<Self>) -> AnyElement {
        let state = State::get(cx);
        let allowed = state.config.bool("security.allowRuntimeExtensions");
        let files = state.settings().sqlite_extension_files.clone();
        let light = Hsla::from(theme(cx).palette.gray.solid(10));
        let open = form.extensions_open;
        let count = match files.len() {
            0 => "None".to_string(),
            count => count.to_string(),
        };
        let chevron = match open {
            true => icons::EXPAND_MORE,
            false => icons::CHEVRON_RIGHT,
        };
        let title = line("Extensions", false, cx)
            .id("extensions-section")
            .role(Role::Button)
            .aria_label("Runtime Extensions")
            .aria_expanded(open)
            .cursor_pointer()
            .child(div().flex_1())
            .child(div().text_size(r(0.9)).text_color(light).child(count))
            .child(icon(chevron).text_size(z(20.)).text_color(light))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change_form(|form| form.extensions_open = !open, cx);
            }))
            .seen();
        let body = open.then(|| {
            let global = "This is a global setting that affects all SQLite connections.";
            let disabled = "Runtime extensions are disabled. Configured extensions will be \
                            ignored until you set allowRuntimeExtensions = true under [security] \
                            in your user config file.";
            let files: Vec<_> = files
                .into_iter()
                .enumerate()
                .map(|(index, file)| {
                    let name = file.clone();
                    let remove = icon_button(
                        ("remove-extension", index),
                        icons::DELETE,
                        "Remove",
                        16.,
                        cx,
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        State::update_settings(cx, |settings| {
                            settings
                                .sqlite_extension_files
                                .retain(|other| *other != file);
                        });
                    }))
                    .seen();
                    let line = div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().min_w(px(0.)).truncate().child(name));
                    alert(Tone::Plain, Some(icons::CHECK), line.child(remove), cx)
                })
                .collect();
            let add = icon_text_button(
                "add-extension",
                icons::ADD,
                "Add Extension",
                ButtonKind::Flat,
                cx,
            );
            let add = small(add)
                .on_click(cx.listener(|this, _, window, cx| this.add_extension(window, cx)))
                .seen();
            div()
                .px(z(14.))
                .py(z(8.))
                .child(alert(Tone::Info, Some(icons::INFO), global, cx))
                .when(!allowed, |this| {
                    let glyph = Some(icons::ERROR_OUTLINE);
                    this.child(alert(Tone::Warning, glyph, disabled, cx))
                })
                .children(files)
                .child(div().flex().justify_end().pt(z(6.)).child(add))
                .into_any_element()
        });
        let lines = std::iter::once(title.into_any_element()).chain(body);
        group(lines.collect(), cx).into_any_element()
    }
}

/// Changes the folder, or whether the password is kept: in the dialog that
/// saves the open connection, or else in the form.
fn change_saving(
    this: &mut Workspace,
    cx: &mut Context<Workspace>,
    change: impl FnOnce(&mut Option<i64>, &mut bool),
) {
    if let Some(Dialog::Save(form)) = &mut this.dialog {
        change(&mut form.folder, &mut form.remember_password);
    } else if let Some(form) = &mut this.form {
        let draft = &mut form.draft;
        change(&mut draft.folder_id, &mut draft.remember_password);
    }
    cx.notify();
}

/// Lines that belong together, on a card.
fn group(lines: Vec<AnyElement>, cx: &App) -> Div {
    let theme = theme(cx);
    let border = Hsla::from(theme.palette.gray.alpha(4));
    let lines = lines.into_iter().enumerate().map(|(index, line)| {
        div()
            .when(index > 0, |this| this.border_t_1().border_color(border))
            .child(line)
    });
    div()
        .flex()
        .flex_col()
        .rounded(z(10.))
        .border_1()
        .border_color(border)
        .bg(Colors::new(theme).card)
        .children(lines)
}

/// One line of a group, with its name at the left.
fn line(label: &'static str, focused: bool, cx: &App) -> Div {
    let palette = &theme(cx).palette;
    let color = match focused {
        true => palette.primary.solid(11),
        false => palette.gray.solid(11),
    };
    div()
        .flex()
        .items_center()
        .min_h(z(38.))
        .pl(z(14.))
        .pr(z(8.))
        .child(
            div()
                .flex_none()
                .w(z(104.))
                .text_size(r(0.9))
                .text_color(Hsla::from(color))
                .child(label),
        )
}

/// A line of a group with a switch at the right.
fn option_line(
    label: &'static str,
    hint: Option<&'static str>,
    switch: AnyElement,
    cx: &App,
) -> AnyElement {
    let gray = &theme(cx).palette.gray;
    let hint = hint.map(|hint| {
        div()
            .text_size(r(0.8))
            .text_color(Hsla::from(gray.solid(10)))
            .child(hint)
    });
    div()
        .flex()
        .items_center()
        .gap(z(12.))
        .min_h(z(38.))
        .px(z(14.))
        .py(z(6.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(r(0.9))
                .text_color(Hsla::from(gray.solid(11)))
                .child(label)
                .children(hint),
        )
        .child(switch)
        .into_any_element()
}

/// A box with an error. Clicking the text copies it.
fn problem(title: &'static str, error: &str, cx: &App) -> Div {
    let copied = error.to_string();
    let body = div()
        .child(div().font_weight(FontWeight::BOLD).child(title))
        .child(
            div()
                .id("problem-text")
                .aria_label(error.to_string())
                .cursor_pointer()
                .child(error.to_string())
                .tooltip(tooltip("Click to copy"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                })
                .seen(),
        );
    alert(Tone::Danger, Some(icons::ERROR_OUTLINE), body, cx).relative()
}
