//! The form of a connection, new or saved.

use crate::overlay::{Dialog, Item, kind_name};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::{ConnectionKind, SavedConnection};
use selisik_core::library::FolderKind;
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
    ssl_open: bool,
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
                _ if index == Field::Name as usize => "Connection Name",
                _ if (Field::CaFile as usize..=Field::KeyFile as usize).contains(&index) => {
                    "No file selected"
                }
                _ if index == Field::Database as usize && draft.kind == ConnectionKind::Sqlite => {
                    "No file selected"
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
            ssl_open: draft.ssl,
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

    pub(crate) fn render_form(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(form) = &self.form else {
            return div().into_any_element();
        };
        let theme = theme(cx);
        let kind = form.draft.kind;
        let color = label_color(&form.draft.label_color, theme);
        let title = match (form.draft.id, form.draft.name.is_empty()) {
            (None, _) => "New Connection".to_string(),
            (_, true) => form.draft.display_name(),
            _ => form.draft.name.clone(),
        };
        let back = icon_text_button(
            "all-connections",
            icons::ARROW_BACK,
            "All connections",
            ButtonKind::Plain,
            cx,
        );
        let back = small(back)
            .text_color(Hsla::from(theme.palette.gray.solid(10)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.form = None;
                cx.notify();
            }))
            .seen();
        let import = small(button(
            "import-url",
            "Import from URL",
            ButtonKind::Plain,
            cx,
        ))
        .on_click(cx.listener(|this, _, window, cx| this.ask_import_url(window, cx)))
        .seen();
        let choose_type = field_frame(false, cx)
            .id("connection-type")
            .role(Role::Button)
            .aria_label("Connection Type")
            .px(r(0.75))
            .gap(r(0.5))
            .cursor_pointer()
            .child(database_icon(kind.id(), 16., cx))
            .child(div().flex_1().child(kind_name(kind)))
            .child(icon(icons::ARROW_DROP_DOWN).text_size(z(16.)))
            .on_click(cx.listener(|this, _, window, cx| this.pick_type(window, cx)))
            .seen();

        let mut fields = match kind {
            ConnectionKind::Sqlite => self.render_sqlite(form, window, cx),
            _ => self.render_server(form, window, cx),
        };
        if kind == ConnectionKind::Redis {
            let text = "Redis support is still in beta. Please report any problems on our issue \
                        tracker.";
            let warning = alert(Tone::Warning, Some(icons::WARNING), text, cx)
                .id("redis-beta")
                .cursor_pointer()
                .on_click(|_, window, cx| {
                    window.dispatch_action(Box::new(crate::ContactSupport), cx);
                });
            fields.insert(0, warning.into_any_element());
        }
        let read_only = checkbox("read-only", "Read Only Mode", form.draft.read_only, cx)
            .on_click(cx.listener(|this, _, _, cx| {
                this.change_form(|form| form.draft.read_only = !form.draft.read_only, cx);
            }))
            .seen();
        let busy = form.testing || self.connecting;
        let test = button("test", "Test", ButtonKind::Flat, cx)
            .when(busy, |this| this.opacity(0.25))
            .when(!busy, |this| {
                this.on_click(cx.listener(|this, _, window, cx| {
                    this.test_connection(window, cx);
                }))
            })
            .seen();
        let connect = button("connect", "Connect", ButtonKind::Primary, cx)
            .when(busy, |this| this.opacity(0.25))
            .when(!busy, |this| {
                this.on_click(cx.listener(|this, _, window, cx| this.connect_form(window, cx)))
            })
            .seen();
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
        let save = button("save", "Save", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| this.save_form(window, cx)))
            .seen();

        let card = div()
            .relative()
            .my(r(0.8))
            .p(r(1.5))
            .rounded(z(8.))
            .bg(Hsla::from(theme.connection_form_card_bg))
            .when_some(color, |this, color| {
                this.pt(r(2.5)).child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .right(px(0.))
                        .h(r(1.))
                        .rounded_t(z(8.))
                        .bg(Hsla::from(color)),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(r(1.))
                    .mb(r(1.25))
                    .child(
                        div()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(r(1.25))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Hsla::from(theme.palette.gray.solid(12)))
                            .child(title),
                    )
                    .child(import),
            )
            .children(save_error)
            .child(labeled("Connection Type", choose_type))
            .children(fields)
            .child(div().flex().py(r(0.6)).child(read_only))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(r(0.5))
                    .py(r(0.4))
                    .child(test)
                    .child(connect),
            )
            .children(error)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(r(0.4))
                    .mt(r(1.))
                    .pt(r(1.))
                    .border_t_1()
                    .border_color(Hsla::from(theme.palette.gray.solid(6)))
                    .child(
                        div()
                            .text_size(r(1.1))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(Hsla::from(theme.palette.gray.solid(11)))
                            .child("Save Connection"),
                    )
                    .child(text_field(
                        "name",
                        form.input(Field::Name),
                        None,
                        window,
                        cx,
                    ))
                    .child(self.save_options(
                        form.draft.folder_id,
                        form.draft.remember_password,
                        &form.draft.label_color,
                        cx,
                    ))
                    .child(div().flex().justify_end().child(save)),
            );
        div()
            .w_full()
            .max_w(z(550.))
            .mx_auto()
            .my_auto()
            .child(div().flex().mt(r(1.25)).child(back))
            .child(card)
            .into_any_element()
    }

    /// The folder, whether to keep the password, and the color. For the form,
    /// and for the dialog that saves the open connection.
    pub(crate) fn save_options(
        &self,
        folder: Option<i64>,
        remember: bool,
        color: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        fn change(
            this: &mut Workspace,
            cx: &mut Context<Workspace>,
            change: impl FnOnce(&mut Option<i64>, &mut bool, &mut String),
        ) {
            if let Some(Dialog::Save(form)) = &mut this.dialog {
                change(
                    &mut form.folder,
                    &mut form.remember_password,
                    &mut form.color,
                );
            } else if let Some(form) = &mut this.form {
                let draft = &mut form.draft;
                change(
                    &mut draft.folder_id,
                    &mut draft.remember_password,
                    &mut draft.label_color,
                );
            }
            cx.notify();
        }
        let theme = theme(cx);
        let options = self.folder_options(FolderKind::Connections, None);
        let folders = (options.len() > 1).then(|| {
            let chosen = options.iter().find(|(id, ..)| *id == folder);
            let name = chosen.map_or("No folder".into(), |(_, name, _)| name.clone());
            let choices = move |this: &Self, _: &mut Window, _: &mut Context<Self>| {
                let options = this.folder_options(FolderKind::Connections, None);
                let options = options.into_iter().map(|(id, name, depth)| {
                    let name = format!("{}{name}", "  ".repeat(depth.saturating_sub(1)));
                    Item::new(
                        name,
                        move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                            change(this, cx, |folder, _, _| *folder = id);
                        },
                    )
                    .checked(id == folder)
                });
                options.collect()
            };
            labeled("Folder", self.select("folder", name, choices, cx))
        });
        let remember_box = checkbox("remember", "Save Passwords", remember, cx)
            .tooltip(tooltip("Passwords are encrypted when saved"))
            .on_click(cx.listener(|this, _, _, cx| {
                change(this, cx, |_, remember, _| *remember = !*remember);
            }))
            .seen();
        let colors = LABEL_COLORS.iter().map(|name| {
            let fill = label_color(name, theme).unwrap_or(theme.palette.gray.solid(6));
            let line = theme.palette.gray.solid(7);
            let none = label_color(name, theme).is_none();
            div()
                .id(SharedString::from(format!("color-{name}")))
                .aria_label(*name)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(z(20.))
                .rounded_full()
                .border_2()
                .border_color(match *name == color {
                    true => Hsla::from(theme.palette.gray.solid(9)),
                    false => transparent_black(),
                })
                .p(z(1.))
                .cursor_pointer()
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .when(none, |this| this.border_1().border_color(Hsla::from(line)))
                        .when(!none, |this| this.bg(Hsla::from(fill))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    change(this, cx, |_, _, color| *color = (*name).into());
                }))
                .seen()
        });
        let colors: Vec<_> = colors.collect();
        div()
            .flex()
            .flex_col()
            .gap(r(0.4))
            .children(folders)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .py(r(0.4))
                    .child(remember_box)
                    .child(div().flex().children(colors)),
            )
            .into_any_element()
    }

    fn render_server(
        &self,
        form: &Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let kind = form.draft.kind;
        let row = || div().flex().gap(r(0.8));
        let field = |id: &'static str, field: Field, window: &Window, cx: &App| {
            text_field(id, form.input(field), None, window, cx)
        };
        let mut fields = Vec::new();
        if kind != ConnectionKind::Redis {
            let mode = |socket| if socket { "Socket" } else { "Host and Port" };
            let choices = move |_: &Self, _: &mut Window, _: &mut Context<Self>| {
                let item = |socket: bool| {
                    Item::new(
                        mode(socket),
                        move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                            this.change_form(|form| form.draft.use_socket = socket, cx);
                        },
                    )
                };
                vec![item(false), item(true)]
            };
            let select = self.select("mode", mode(form.draft.use_socket), choices, cx);
            fields.push(labeled("Connection Mode", select).into_any_element());
        }
        // PostgreSQL names its socket after the port.
        let port =
            labeled("Port", field("port", Field::Port, window, cx)).flex_basis(relative(0.25));
        if form.draft.use_socket && kind != ConnectionKind::Redis {
            let socket = labeled("Socket Path", field("socket", Field::Socket, window, cx));
            let postgres = kind == ConnectionKind::Postgres;
            let line = row().child(socket.flex_basis(relative(0.75)));
            fields.push(
                line.when(postgres, |this| this.child(port))
                    .into_any_element(),
            );
        } else {
            let host =
                labeled("Host", field("host", Field::Host, window, cx)).flex_basis(relative(0.75));
            fields.push(row().child(host).child(port).into_any_element());
        }
        fields.push(self.render_ssl(form, window, cx));

        let (eye, title) = match form.show_password {
            true => (icons::VISIBILITY_OFF, "Hide password"),
            false => (icons::VISIBILITY, "Show password"),
        };
        let eye = icon_button("show-password", eye, title, 14., cx)
            .mr(z(6.))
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
        let password = text_field(
            "password",
            form.input(Field::Password),
            Some(eye),
            window,
            cx,
        );
        fields.push(
            row()
                .child(labeled("User", field("user", Field::User, window, cx)))
                .child(labeled("Password", password))
                .into_any_element(),
        );
        if matches!(kind, ConnectionKind::Mysql | ConnectionKind::Mariadb) {
            let on = form.option("enableClearText");
            let clear_text = checkbox("clear-text", "Enable Cleartext Plugin", on, cx)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_form(|form| form.set_option("enableClearText", !on), cx);
                }))
                .seen();
            fields.push(div().flex().py(r(0.4)).child(clear_text).into_any_element());
        }
        let database = field("database", Field::Database, window, cx);
        fields.push(labeled("Default Database", database).into_any_element());
        fields
    }

    fn file_field(
        &self,
        id: &'static str,
        form: &Form,
        field: Field,
        create: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choose = button((id, 1_usize), "Choose File", ButtonKind::Flat, cx)
            .on_click(cx.listener(move |this, _, window, cx| this.choose_file(field, window, cx)));
        let create = create.then(|| {
            button((id, 2_usize), "Create", ButtonKind::Flat, cx)
                .on_click(cx.listener(|this, _, window, cx| this.create_file(window, cx)))
        });
        let buttons = std::iter::once(choose).chain(create).collect();
        field_with_buttons(id, form.input(field), buttons, window, cx)
    }

    fn render_ssl(&self, form: &Form, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let on = form.draft.ssl;
        let toggle = switch("ssl", "Enable SSL", on, cx)
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(form) = &mut this.form {
                    form.draft.ssl = !on;
                    form.ssl_open = !on;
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
        let body = form.ssl_open.then(|| {
            let note = "Providing certificate files is optional. By default, the server \
                        certificate is trusted.";
            let files = [
                ("CA Cert (optional)", "ca-file", Field::CaFile),
                ("Certificate (optional)", "cert-file", Field::CertFile),
                ("Key File (optional)", "key-file", Field::KeyFile),
            ];
            let files: Vec<_> = files
                .into_iter()
                .map(|(label, id, field)| {
                    labeled(label, self.file_field(id, form, field, false, window, cx))
                })
                .collect();
            let reject = form.draft.ssl_reject_unauthorized;
            let reject = checkbox("reject", "Reject Unauthorized", reject, cx)
                .tooltip(tooltip(
                    "This only takes effect if you provide certificate files",
                ))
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
            div()
                .pt(r(0.8))
                .child(alert(Tone::Info, Some(icons::INFO), note, cx))
                .children(files)
                .child(div().flex().py(r(0.4)).child(reject))
        });
        let open = form.ssl_open;
        let toggle_open = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            this.change_form(|form| form.ssl_open = !open, cx);
        });
        section(
            "ssl-section",
            "Enable SSL",
            open,
            Some(toggle),
            body,
            toggle_open,
            cx,
        )
    }

    fn render_sqlite(
        &self,
        form: &Form,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let file = self.file_field("database-file", form, Field::Database, true, window, cx);
        let state = State::get(cx);
        let allowed = state.config.bool("security.allowRuntimeExtensions");
        let files = state.settings().sqlite_extension_files.clone();
        let open = form.extensions_open;
        let body = open.then(|| {
            let global = "This is a global setting that affects all SQLite connections.";
            let disabled = "Runtime extensions are disabled. Configured extensions will be \
                            ignored until you set allowRuntimeExtensions = true under [security] \
                            in your user config file.";
            let none = files
                .is_empty()
                .then(|| alert(Tone::Plain, None, "No extensions loaded", cx));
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
                        .child(div().flex_1().child(name));
                    alert(Tone::Plain, Some(icons::CHECK), line.child(remove), cx)
                })
                .collect();
            let add = icon_text_button(
                "add-extension",
                icons::ADD,
                "Add Extension",
                ButtonKind::Plain,
                cx,
            )
            .on_click(cx.listener(|this, _, window, cx| this.add_extension(window, cx)))
            .seen();
            div()
                .pt(r(0.8))
                .child(alert(Tone::Info, Some(icons::INFO), global, cx))
                .when(!allowed, |this| {
                    let glyph = Some(icons::ERROR_OUTLINE);
                    this.child(alert(Tone::Warning, glyph, disabled, cx))
                })
                .children(files)
                .children(none)
                .child(div().flex().justify_end().child(add))
        });
        let toggle_open = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
            this.change_form(|form| form.extensions_open = !open, cx);
        });
        vec![
            labeled("Database File", file).into_any_element(),
            section(
                "extensions-section",
                "Runtime Extensions",
                open,
                None,
                body,
                toggle_open,
                cx,
            ),
        ]
    }
}

/// Settings that are only shown when they are opened.
fn section(
    id: &'static str,
    title: &'static str,
    open: bool,
    end: Option<AnyElement>,
    body: Option<Div>,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = theme(cx);
    let chevron = if open {
        icons::EXPAND_MORE
    } else {
        icons::KEYBOARD_ARROW_RIGHT
    };
    div()
        .my(r(0.8))
        .py(r(0.8))
        .px(r(1.))
        .rounded(z(8.))
        .bg(Hsla::from(theme.palette.gray.alpha(2)))
        .child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .id(id)
                        .role(Role::Button)
                        .aria_label(title)
                        .aria_expanded(open)
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(r(0.3))
                        .text_size(r(0.9))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child(icon(chevron).text_size(z(20.)))
                        .child(title)
                        .on_click(toggle)
                        .seen(),
                )
                .children(end),
        )
        .children(body)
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
