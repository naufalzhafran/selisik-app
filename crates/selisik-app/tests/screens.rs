//! Uses the app with real mouse and key events, and draws it offscreen into
//! `target/look/app-*.png`. No window opens.
//!
//! Tests with servers are left out unless `--ignored` or `--include-ignored` is
//! given. Start the servers with `crates/selisik-db/tests/databases.sh up`.

#[cfg(not(windows))]
fn main() {
    screens::run();
}

/// GPUI has no offscreen renderer for Windows yet.
#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
mod screens {
    use gpui_kit::test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::*;
    use selisik_app::{State, Workspace};
    use selisik_core::connection::{ConnectionKind, SavedConnection};
    use selisik_core::settings::Appearance as Mode;
    use selisik_db::{Limits, QueryOptions};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// The result of a task that has already finished.
    fn ready<T: 'static>(task: Task<T>) -> T {
        let mut task = std::pin::pin!(task);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match task.as_mut().poll(&mut context) {
            std::task::Poll::Ready(result) => result,
            std::task::Poll::Pending => panic!("the window has not opened"),
        }
    }

    struct Screen {
        cx: HeadlessAppContext,
        window: AnyWindowHandle,
        workspace: Entity<Workspace>,
        name: &'static str,
        shots: usize,
    }

    impl Screen {
        fn open(name: &'static str, dir: &Path) -> Self {
            Self::open_state(name, State::open(dir.to_path_buf(), None).unwrap())
        }

        fn open_state(name: &'static str, state: State) -> Self {
            let mut cx = HeadlessAppContext::with_platform(
                platform::current_platform(true).text_system(),
                Arc::new(selisik_ui::Assets),
                platform::current_headless_renderer,
            );
            // The databases answer on other threads.
            cx.allow_parking();
            cx.update(|cx| {
                selisik_app::init(state, cx).unwrap();
                State::update_settings(cx, |settings| settings.appearance = Mode::Light);
            });
            let opening = cx.update(|cx| {
                let options = WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: Default::default(),
                        size: size(px(1200.), px(800.)),
                    })),
                    show: false,
                    focus: true,
                    ..Default::default()
                };
                open_window(options, cx, |window, cx| {
                    cx.new(|cx| Workspace::new(window, cx))
                })
            });
            cx.run_until_parked();
            let (window, workspace) = ready(opening).unwrap();
            let mut screen = Self {
                cx,
                window,
                workspace,
                name,
                shots: 0,
            };
            screen.with(|window, _| window.activate_window());
            screen.frame();
            screen
        }

        fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut App) -> R) -> R {
            let result = self.cx.update_window(self.window, |_, w, cx| f(w, cx));
            self.cx.run_until_parked();
            result.unwrap()
        }

        fn resize(&mut self, width: Pixels, height: Pixels) {
            self.with(|window, _| window.resize(size(width, height)));
            // The headless window does not report it.
            self.with(|window, cx| window.bounds_changed(cx));
            self.frame();
        }

        fn frame(&mut self) {
            self.with(|window, cx| window.render_frame(cx));
        }

        fn labels(&mut self) -> Vec<String> {
            self.frame();
            self.with(|window, _| {
                let elements = window.elements().into_iter();
                let elements = elements.filter(|element| element.visible());
                elements
                    .filter_map(|element| element.label().map(|label| label.to_string()))
                    .collect()
            })
        }

        fn shows(&mut self, label: &str) -> bool {
            self.labels().iter().any(|other| other == label)
        }

        fn wait(&mut self, label: &str) {
            let start = Instant::now();
            while !self.shows(label) {
                if start.elapsed() > Duration::from_secs(8) {
                    self.shot("timeout");
                    panic!("no {label:?} in {:?}", self.labels());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        #[track_caller]
        fn has(&mut self, label: &str) {
            if !self.shows(label) {
                self.shot("missing");
                panic!("no {label:?} in {:?}", self.labels());
            }
        }

        #[track_caller]
        fn has_not(&mut self, label: &str) {
            assert!(!self.shows(label), "{label:?} is still there");
        }

        #[track_caller]
        fn center(&mut self, label: &str) -> Point<Pixels> {
            self.has(label);
            self.with(|window, _| {
                let mut found = window.find_all_by_label(label).into_iter();
                // The last one is on top.
                let found = found.rfind(|element| element.visible());
                found.unwrap().bounds().center()
            })
        }

        fn press_at(&mut self, at: Point<Pixels>, button: MouseButton) {
            self.with(|window, cx| {
                window.pointer_move(at, None, cx);
                window.pointer_down(at, button, cx);
                window.pointer_up(at, button, cx);
            });
            self.frame();
        }

        #[track_caller]
        fn click(&mut self, label: &str) {
            let at = self.center(label);
            self.press_at(at, MouseButton::Left);
        }

        #[track_caller]
        /// Some buttons only show while the mouse is over their sidebar.
        fn hover(&mut self, label: &str) {
            let at = self.center(label);
            self.with(|window, cx| window.pointer_move(at, None, cx));
            self.frame();
        }

        fn right_click(&mut self, label: &str) {
            let at = self.center(label);
            self.press_at(at, MouseButton::Right);
        }

        /// Scrolls the form until something can be clicked.
        fn reveal(&mut self, id: &ElementId) {
            for lines in [0., -100., 100.] {
                if lines != 0. {
                    let delta = ScrollDelta::Lines(point(0., lines));
                    self.with(|window, cx| {
                        let form = window.try_find("form-main").is_some();
                        let id = if form { "form-main" } else { "connection-main" };
                        window.scroll(id, delta, cx);
                    });
                }
                self.frame();
                let id = id.clone();
                let found = self.with(|window, _| window.try_find(id));
                if found.is_none_or(|element| element.visible()) {
                    return;
                }
            }
        }

        fn click_id(&mut self, id: impl Into<ElementId>) {
            let id = id.into();
            self.reveal(&id);
            self.with(|window, cx| window.click(id, cx));
            self.frame();
        }

        fn double_click_id(&mut self, id: impl Into<ElementId>) {
            self.frame();
            let id = id.into();
            self.with(|window, cx| window.double_click(id, cx));
            self.frame();
        }

        fn typed(&mut self, text: &str) {
            self.with(|window, cx| window.input(text, cx));
            self.frame();
        }

        fn press(&mut self, keys: &str) {
            for key in keys.split(' ') {
                let modifier = if cfg!(target_os = "macos") {
                    "cmd-"
                } else {
                    "ctrl-"
                };
                let key = key.replace("mod-", modifier);
                self.with(|window, cx| window.press(&key, cx));
            }
            self.frame();
        }

        /// Replaces what is in a field.
        fn fill(&mut self, id: impl Into<ElementId>, text: &str) {
            self.click_id(id);
            self.press("mod-a backspace");
            self.typed(text);
        }

        /// Replaces what is in the editor of the query that is shown.
        fn write(&mut self, text: &str) {
            self.click_id("editor");
            self.press("mod-a backspace");
            let item = ClipboardItem::new_string(text.into());
            self.with(|_, cx| cx.write_to_clipboard(item));
            self.press("mod-v");
        }

        /// The text in the editor of the query that is shown.
        fn written(&mut self) -> String {
            self.click_id("editor");
            self.press("mod-a mod-c right");
            self.copied()
        }

        /// Clicks a cell that is counted from the top left. `count` is how
        /// many columns are shown.
        fn cell(&mut self, row: usize, column: usize, count: usize) -> usize {
            let id = row * count + column;
            self.click_id(("cell", id));
            id
        }

        /// Waits for an error in the status bar.
        fn wait_status(&mut self, part: &str) {
            let start = Instant::now();
            while !self.labels().iter().any(|label| label.contains(part)) {
                assert!(start.elapsed() < Duration::from_secs(20), "no {part:?}");
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn copied(&mut self) -> String {
            let item = self.with(|_, cx| cx.read_from_clipboard());
            item.and_then(|item| item.text()).unwrap_or_default()
        }

        fn wait_not(&mut self, label: &str) {
            let start = Instant::now();
            while self.shows(label) {
                if start.elapsed() > Duration::from_secs(8) {
                    self.shot("stays");
                    panic!("{label:?} stays in {:?}", self.labels());
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        fn shot(&mut self, what: &str) {
            // Notifications slide in.
            self.frame();
            let image = self.cx.capture_screenshot(self.window).expect("offscreen");
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
            std::fs::create_dir_all(&dir).unwrap();
            self.shots += 1;
            let file = format!("app-{}-{:02}-{what}.png", self.name, self.shots);
            image.save(dir.join(file)).unwrap();
        }

        /// Lets notifications disappear.
        fn later(&mut self) {
            self.cx.advance_clock(Duration::from_secs(30));
            self.cx.run_until_parked();
            self.frame();
        }
    }

    fn sqlite_file(dir: &Path) -> String {
        let path = dir.join("shop.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch(
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, city VARCHAR(80));
             CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER, total REAL);
             CREATE TABLE products (id INTEGER PRIMARY KEY, title TEXT);
             CREATE VIEW big_orders AS SELECT * FROM orders WHERE total > 100;",
        )
        .unwrap();
        path.to_string_lossy().into_owned()
    }

    fn new_connection(screen: &mut Screen, kind: &str) {
        if screen.shows("Connection Type") {
            screen.click_id("close-form");
        }
        screen.click_id("new-connection");
        screen.click(kind);
    }

    /// The first start, and opening a file.
    fn first(dir: &Path) {
        let data = dir.join("data");
        let state = State::load(data, None).unwrap();
        let mut screen = Screen::open_state("first", state);
        screen.has("Demo Database");
        screen.shot("first");
        let path = dir.join("notes.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch("CREATE TABLE notes (id INTEGER)")
            .unwrap();
        let target = path.to_string_lossy().into_owned();
        screen
            .cx
            .update(|cx| selisik_app::open_targets(vec![target], cx));
        screen.wait("notes");
        screen.shot("opened");
        screen.click_id("connection-menu");
        screen.click("Disconnect");
        screen.later();
        // It is not saved, and can be opened by its path as well.
        screen.has("notes.db");
        screen.shot("home");
        screen.fill("connection-filter", &path.to_string_lossy());
        screen.shot("address");
        screen.click_id("connect-found");
        screen.wait("notes");
    }

    fn start(dir: &Path) {
        let mut screen = Screen::open("start", dir);
        screen.shot("home-empty");
        screen.click_id("new-connection");
        screen.shot("types");
        // The arrow keys and Enter choose as well.
        screen.press("down");
        screen.press("enter");
        // Only MySQL and MariaDB have it, and MySQL is second in the list.
        screen.has("Enable Cleartext Plugin");
        screen.click_id("connection-type");
        screen.shot("types-change");
        screen.press("escape");
        screen.click_id("close-form");
        screen.has("New Connection");

        for kind in ["PostgreSQL", "MySQL", "MariaDB", "SQLite", "Redis"] {
            new_connection(&mut screen, kind);
            screen.shot(&format!("form-{}", kind.to_lowercase()));
        }
        new_connection(&mut screen, "PostgreSQL");
        screen.click_id("ssl");
        screen.shot("form-ssl");
        screen.click_id("mode-socket");
        screen.has("Socket");
        screen.with(|_, cx| {
            State::update_settings(cx, |settings| settings.appearance = Mode::Dark);
        });
        screen.resize(px(800.), px(600.));
        screen.shot("form-narrow-dark");
        screen.resize(px(1200.), px(800.));
        screen.with(|_, cx| {
            State::update_settings(cx, |settings| settings.appearance = Mode::Light);
        });
        screen.click_id("mode-host");
        // The type can be left as it is, and Escape closes the form.
        screen.click_id("connection-type");
        screen.press("escape");
        screen.has("Connection Type");
        screen.press("escape");
        screen.has_not("Connection Type");
        new_connection(&mut screen, "PostgreSQL");
        screen.click_id("ssl");

        // A name is needed to save.
        screen.click_id("save");
        screen.has("Could not save connection information");
        screen.reveal(&"problem-text".into());
        screen.has("Name is required");
        // The notification is over the button.
        screen.later();
        screen.fill("host", "db.example.com");
        screen.fill("user", "ada");
        screen.fill("password", "secret");
        screen.fill("name", "Shop production");
        screen.click_id("save");
        screen.has("Connection Saved");
        screen.later();
        screen.has_not("Name is required");
        screen.shot("saved");
        let saved = screen.with(|_, cx| State::get(cx).database.connections().unwrap());
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].host.as_deref(), Some("db.example.com"));
        assert_eq!(saved[0].password.as_deref(), Some("secret"));
        assert!(saved[0].ssl);

        // From a URL.
        screen.click_id("close-form");
        screen.fill("connection-filter", "oracle://localhost");
        screen.has_not("Edit details");
        screen.press("enter");
        screen.wait_status("Unable to determine database type");
        screen.shot("bad-url");
        screen.fill("connection-filter", "/nowhere/shop.db");
        screen.press("enter");
        screen.wait_status("No file at /nowhere/shop.db");
        screen.later();
        screen.fill("connection-filter", "mysql://root@localhost:3307/shop");
        screen.shot("url");
        screen.click("Edit details");
        screen.fill("name", "Shop test");
        screen.click_id("save");
        let all = screen.with(|_, cx| State::get(cx).database.connections().unwrap());
        let test = all.iter().find(|c| c.name == "Shop test").unwrap();
        assert_eq!(test.kind, ConnectionKind::Mysql);
        assert_eq!(test.port, Some(3307));
        screen.click_id("close-form");

        // Folders, pins and names.
        screen.click_id("new-folder");
        screen.press("mod-a");
        screen.typed("Work");
        screen.press("enter");
        screen.has("Work");
        let test_id = all.iter().find(|c| c.name == "Shop test").unwrap().id;
        let test_row = ("saved-row", test_id.unwrap() as usize * 2);
        let folder_of = |screen: &mut Screen| {
            screen.with(|_, cx| {
                let id = test_id.unwrap();
                let saved = State::get(cx).database.connection(id).unwrap();
                saved.unwrap().folder_id
            })
        };
        screen.with(|window, cx| window.drag_to(test_row, ("folder", 1_u64), cx));
        assert_eq!(folder_of(&mut screen), Some(1));
        screen.frame();
        let production = ("saved-row", saved[0].id.unwrap() as usize * 2);
        screen.with(|window, cx| window.drag_to(test_row, production, cx));
        assert_eq!(folder_of(&mut screen), None);
        screen.later();
        // Out of a folder again.
        screen.with(|window, cx| window.drag_to(test_row, ("folder", 1_u64), cx));
        assert_eq!(folder_of(&mut screen), Some(1));
        screen.frame();
        screen.with(|window, cx| window.drag_to(test_row, "shelf-all", cx));
        assert_eq!(folder_of(&mut screen), None);
        screen.later();
        screen.with(|window, cx| window.right_click(test_row, cx));
        screen.shot("connection-menu");
        screen.click("Move");
        screen.shot("move");
        screen.click_id(("move-to", 1_u64));
        screen.click_id("dialog-accept");
        let row = ("saved-row", saved[0].id.unwrap() as usize * 2);
        screen.with(|window, cx| window.right_click(row, cx));
        screen.click("Pin");
        screen.later();
        screen.shot("home");
        let library = screen.with(|_, cx| {
            let database = &State::get(cx).database;
            (
                database.pinned_connections().unwrap(),
                database.connections().unwrap(),
            )
        });
        assert_eq!(library.0, [saved[0].id.unwrap()]);

        // Several are selected with a key held down.
        for id in [saved[0].id.unwrap(), test_id.unwrap()] {
            screen.with(|window, cx| {
                let row = window.find(("saved-row", id as usize * 2));
                let position = row.bounds().center();
                let modifiers = Modifiers::secondary_key(cx);
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                        first_mouse: false,
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position,
                        modifiers,
                        click_count: 1,
                    }),
                    cx,
                );
            });
            screen.frame();
        }
        screen.has("Delete");
        screen.has_not("New Connection");
        screen.shot("selected");
        screen.click_id("select-none");
        screen.has("New Connection");

        // The smallest window.
        screen.resize(px(800.), px(600.));
        screen.fill("connection-filter", "mysql://root@localhost:3307/shop");
        screen.shot("narrow");
        screen.fill("connection-filter", "");
        screen.resize(px(1200.), px(800.));
        screen.frame();

        // What the sidebar chooses, and the search.
        screen.click_id("shelf-pinned");
        screen.has("Shop production");
        screen.has_not("Shop test");
        screen.click_id("shelf-recent");
        screen.has_not("Shop production");
        screen.shot("recent-empty");
        screen.click_id(("folder", 1_u64));
        screen.has("Shop test");
        screen.has_not("Shop production");
        screen.shot("folder");
        screen.click_id("shelf-all");
        screen.fill("connection-filter", "3307");
        screen.has("Shop test");
        screen.has_not("Shop production");
        // The same button opens the only one that was found.
        screen.has("Connect");
        screen.has_not("New Connection");
        screen.shot("search");
        screen.fill("connection-filter", "nothing like it");
        screen.press("enter");
        screen.has_not("Connection Type");
        screen.shot("search-nothing");
        screen.has("New Connection");
        screen.click_id("shelf-all");
        let moved = library.1.iter().find(|c| c.name == "Shop test").unwrap();
        assert!(moved.folder_id.is_some());

        screen.frame();
        let row = ("saved-row", moved.id.unwrap() as usize * 2);
        screen.with(|window, cx| window.right_click(row, cx));
        screen.click("Delete");
        screen.shot("delete");
        // Deleting reads the list again, with these.
        screen.with(|_, cx| {
            let database = &State::get(cx).database;
            for (kind, name) in [
                (ConnectionKind::Mysql, "Orders"),
                (ConnectionKind::Mariadb, "Warehouse"),
                (ConnectionKind::Redis, "Sessions"),
                (ConnectionKind::Sqlite, "Notes"),
                (
                    ConnectionKind::Postgres,
                    "A name that is much too long for one card",
                ),
            ] {
                let connection = SavedConnection {
                    name: name.into(),
                    host: Some("db.example.com".into()),
                    username: Some("ada".into()),
                    ..SavedConnection::new(kind)
                };
                database.save_connection(&connection).unwrap();
            }
        });
        screen.click_id("dialog-accept");
        screen.has_not("Shop test");

        // A failed connection is explained in the form.
        screen.click_id("new-connection");
        screen.click("PostgreSQL");
        screen.fill("host", "127.0.0.1");
        screen.fill("port", "1");
        screen.click_id("connect");
        screen.wait("Error establishing a connection");
        screen.shot("failed");

        // Many cards, also with a dark theme.
        screen.later();
        screen.click_id("close-form");
        screen.has("Warehouse");
        screen.hover("Warehouse");
        screen.shot("many");
        screen.with(|_, cx| {
            State::update_settings(cx, |settings| settings.appearance = Mode::Dark);
        });
        screen.shot("many-dark");
    }

    fn sqlite(dir: &Path) {
        let file = sqlite_file(dir);
        let mut screen = Screen::open("sqlite", dir);
        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &file);
        screen.click_id("test");
        screen.wait("Connection looks good!");
        screen.fill("name", "Shop");
        screen.click_id("save");
        screen.click_id("connect");
        screen.wait("customers");
        screen.has("big_orders");
        screen.later();
        screen.shot("connected");

        // Tables have no lines for their columns.
        screen.has_not("Expand customers");
        screen.click("Collapse All");
        screen.has_not("customers");
        screen.click("Expand All");
        screen.right_click("customers");
        screen.shot("table-menu");
        screen.click("Copy Name");
        let copied = screen.with(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some("customers"));

        // Pins and hidden items come back after a new start.
        screen.right_click("products");
        screen.click("Hide");
        screen.has_not("products");
        screen.with(|window, cx| window.hover(("entity", 1_usize), cx));
        screen.click_id(("entity", 1_000_006_usize));
        screen.shot("pinned");
        screen.click("View hidden");
        screen.shot("hidden");
        screen.press("escape");

        // A table opens with one click. Queries have a page of their own.
        screen.click_id(("entity", 1_usize));
        screen.has("Count rows");
        screen.has("big_orders");
        screen.press("mod-t");
        screen.has("Query #1");
        screen.has_not("big_orders");
        screen.press("mod-t");
        screen.has("Query #2");
        screen.press("mod-1");
        screen.right_click("orders");
        screen.click("SQL: Create");
        screen.wait("SQL: orders");
        screen.shot("queries");
        screen.press("mod-w");
        screen.has_not("SQL: orders");
        screen.has("Query #2");
        screen.press("mod-shift-t");
        screen.has("SQL: orders");
        screen.right_click("Query #2");
        screen.shot("query-menu");
        screen.click("Close Others");
        screen.has_not("Query #1");
        screen.has_not("SQL: orders");
        screen.click_id("page-table");
        screen.has("Count rows");

        // Quick search.
        screen.click_id("search-button");
        screen.shot("search-empty");
        screen.typed("cus");
        screen.shot("search");
        screen.press("enter");
        screen.has_not("Quick Search");
        let tabs = |screen: &mut Screen| {
            screen.with(|_, cx| {
                let database = &State::get(cx).database;
                let id = database.connections().unwrap()[0].id.unwrap();
                let tabs = database.tabs(id).unwrap().into_iter();
                tabs.map(|tab| tab.title).collect::<Vec<_>>()
            })
        };
        let mut open = tabs(&mut screen);
        open.sort();
        assert_eq!(open, ["Query #2", "customers"]);

        // Rename, duplicate and drop.
        screen.right_click("orders");
        screen.click("Duplicate");
        screen.shot("duplicate");
        screen.press("enter");
        screen.wait("orders_copy");
        screen.right_click("orders_copy");
        screen.click("Rename");
        screen.press("mod-a");
        screen.typed("archive");
        screen.shot("rename");
        screen.press("enter");
        screen.click("Yes");
        screen.wait("archive");
        screen.right_click("archive");
        screen.click("Drop");
        screen.shot("drop");
        screen.click("Drop archive");
        screen.wait("archive dropped successfully");
        let start = Instant::now();
        while screen.shows("archive") {
            assert!(start.elapsed() < Duration::from_secs(10), "still listed");
        }

        // Sidebars and the connection menu.
        screen.later();
        screen.click("Toggle Secondary Sidebar");
        screen.click_id("connection-menu");
        screen.shot("connection-button");
        screen.press("escape");
        let edge = screen.with(|window, _| window.find("resize-primary").bounds().center());
        let to = point(edge.x + px(100.), edge.y);
        screen.with(|window, cx| window.drag(edge, to, cx));
        let width = screen.with(|_, cx| State::get(cx).settings().primary_sidebar_width);
        assert!((width - 340.).abs() < 2., "the sidebar is {width} wide");
        screen.click("Toggle Primary Sidebar");
        screen.has_not("big_orders");
        screen.shot("sidebars");
        screen.click("Toggle Primary Sidebar");
        screen.click("Toggle Secondary Sidebar");
        screen.with(|_, cx| {
            State::update_settings(cx, |settings| settings.appearance = Mode::Dark);
        });
        screen.press("mod-w");
        screen.shot("hints");
        screen.press("mod-shift-t");
        screen.has("Count rows");

        // The same after a new start.
        drop(screen);
        let mut screen = Screen::open("sqlite-again", dir);
        screen.shot("home");
        screen.double_click_id(("saved-row", 2_usize));
        screen.wait("orders");
        screen.has_not("products");
        assert_eq!(tabs(&mut screen).len(), 2);
        screen.shot("connected");
        screen.click_id("connection-menu");
        screen.click("Disconnect");
        screen.has("New Connection");
    }

    /// The data of tables.
    fn table(dir: &Path) {
        let path = dir.join("data.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch(
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name VARCHAR(80), city TEXT,
                born DATE, vip BOOLEAN, settings JSON);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL, note TEXT,
                customer_id INTEGER REFERENCES customers (id));
             CREATE TABLE logs (level TEXT, message TEXT);
             INSERT INTO customers VALUES
                (1, 'Ada', 'London', '1815-12-10', 1, '{\"theme\":\"dark\",\"sizes\":[1,2]}'),
                (2, 'Grace', 'New York', '1906-12-09', 0, NULL),
                (3, 'Edsger', '', NULL, 0, '{}');
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 250)
             INSERT INTO orders SELECT i, i * 1.5, 'Order ' || i, i % 3 + 1 FROM n;
             INSERT INTO logs VALUES ('info', 'started');",
        )
        .unwrap();
        let value = |sql: &str| -> String {
            let read = file.query_row(sql, [], |row| row.get::<_, rusqlite::types::Value>(0));
            format!("{:?}", read.unwrap())
        };
        let mut screen = Screen::open("table", dir);
        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &path.to_string_lossy());
        screen.fill("name", "Data");
        screen.click_id("save");
        screen.click_id("connect");
        screen.wait("customers");
        screen.later();

        // Reading, paging, counting and sorting.
        screen.double_click_id(("entity", 3_usize));
        screen.wait("Order 1");
        screen.shot("orders");
        screen.has_not("Order 101");
        screen.click("Next Page");
        screen.wait("Order 101");
        screen.click("Last Page");
        screen.wait("Order 201");
        screen.has("~250 rows");
        screen.shot("last-page");
        screen.click("First Page");
        screen.wait("Order 1");
        screen.click("Sort by id");
        screen.wait("Order 250");
        screen.fill("page-number", "3");
        screen.press("enter");
        screen.wait("Order 50");
        screen.has("Row 201");

        // Filters.
        screen.fill("filter-text", "total > 370");
        screen.press("enter");
        screen.wait("Order 247");
        screen.wait_not("Order 50");
        screen.shot("filter");
        screen.fill("filter-text", "nothing > 1");
        screen.click_id("filter-submit");
        screen.wait_not("Order 247");
        screen.shot("filter-error");
        screen.click("Clear");
        screen.click_id("filter-submit");
        screen.wait("Order 250");
        screen.click("Toggle Filter Type");
        screen.fill(("filter-value", 0_usize), "7");
        screen.press("enter");
        screen.wait("Order 7");
        screen.wait_not("Order 250");
        screen.click("Add filter");
        screen.click_id("filter-operator-1");
        screen.shot("filter-operators");
        screen.press("escape");
        screen.click("AND");
        screen.fill(("filter-value", 1_usize), "9");
        screen.click_id("filter-submit");
        screen.wait("Order 9");
        screen.has("Order 7");
        screen.shot("filter-builder");

        // Foreign keys.
        let id = screen.cell(0, 3, 4);
        screen.click_id(("open-key", id));
        screen.wait("Ada");
        screen.wait_not("Grace");
        screen.shot("foreign-key");
        screen.click("Toggle Filter Type");
        screen.fill("filter-text", "");
        screen.click_id("filter-submit");
        screen.wait("Grace");

        // The JSON viewer.
        screen.cell(0, 1, 6);
        screen.has("\"dark\"");
        screen.click_id(("viewer-fold", 6_usize));
        screen.has_not("\"dark\"");
        screen.click("Expand");
        screen.fill("viewer-filter", "theme");
        screen.has("\"dark\"");
        screen.shot("viewer");
        screen.fill("viewer-filter", "");

        // Edits.
        let ada = screen.cell(0, 1, 6);
        screen.double_click_id(("cell", ada));
        screen.press("mod-a");
        screen.typed("Ada L.");
        screen.shot("editing");
        screen.press("enter");
        screen.has("Apply");
        screen.has("Ada L.");
        // A value on the right stays there.
        let born = screen.cell(1, 3, 6);
        screen.double_click_id(("cell", born));
        screen.shot("editing-right");
        screen.press("escape");
        screen.cell(1, 2, 6);
        screen.right_click("New York");
        screen.shot("cell-menu");
        screen.click("Set as NULL");
        screen.shot("edited");
        screen.press("mod-z");
        screen.has("New York");
        screen.press("mod-shift-z");
        screen.has_not("New York");
        assert_eq!(
            value("SELECT name FROM customers WHERE id = 1"),
            "Text(\"Ada\")"
        );
        screen.press("mod-s");
        screen.wait_not("Apply");
        assert_eq!(
            value("SELECT name FROM customers WHERE id = 1"),
            "Text(\"Ada L.\")"
        );
        assert_eq!(value("SELECT city FROM customers WHERE id = 2"), "Null");

        // New, cloned and deleted rows.
        screen.click("Add row");
        screen.cell(0, 1, 6);
        screen.typed("Alan");
        screen.press("enter");
        screen.right_click("Edsger");
        screen.click("Clone row");
        screen.right_click("Grace");
        screen.click("Delete row");
        screen.shot("rows");
        screen.click_id("table-apply-menu");
        screen.click("Copy to SQL");
        screen.wait("SQL: customers");
        screen.shot("changes-sql");
        screen.press("mod-w");
        screen.click_id("page-table");
        screen.has("Apply");
        screen.click("Sort by name");
        screen.has("Confirmation");
        screen.shot("discard");
        screen.press("escape");
        // Its orders keep it.
        screen.click_id("table-apply");
        screen.wait_status("FOREIGN KEY constraint failed");
        screen.shot("refused");
        screen.later();
        file.execute_batch("UPDATE orders SET customer_id = 1")
            .unwrap();
        screen.click_id("table-apply");
        screen.wait("3 changes successfully applied");
        screen.later();
        assert_eq!(value("SELECT count(*) FROM customers"), "Integer(4)");
        assert_eq!(
            value("SELECT count(*) FROM customers WHERE name = 'Edsger'"),
            "Integer(2)"
        );
        assert_eq!(
            value("SELECT count(*) FROM customers WHERE name = 'Alan'"),
            "Integer(1)"
        );

        // What cannot be saved stays, and can be reset.
        file.execute_batch(
            "CREATE TRIGGER no BEFORE UPDATE ON customers
             BEGIN SELECT raise(ABORT, 'not today'); END",
        )
        .unwrap();
        screen.cell(0, 1, 6);
        screen.press("enter");
        screen.press("mod-a");
        screen.typed("Eve");
        screen.press("enter mod-s");
        screen.wait_status("not today");
        screen.shot("failed");
        screen.click("Discard");
        screen.has("Ada L.");

        // The value editor.
        screen.later();
        screen.click("Toggle Secondary Sidebar");
        screen.cell(0, 5, 6);
        screen.press("shift-enter");
        screen.has("Editing as");
        screen.has("JSON");
        screen.shot("value-editor");
        screen.press("mod-a");
        screen.typed("{\"a\":");
        screen.press("enter");
        screen.typed(" [true]}");
        screen.shot("value-typed");
        screen.click("Minify & Apply");
        screen.has("{\"a\":[true]}");
        screen.click("Discard");

        // A part of the JSON, in the viewer.
        screen.later();
        screen.click("Toggle Secondary Sidebar");
        screen.click("\"dark\"");
        screen.press("mod-a");
        screen.typed("\"light\"");
        screen.shot("viewer-editing");
        screen.press("enter");
        screen.has("Apply");
        screen.has("{\"theme\":\"light\",\"sizes\":[1,2]}");
        // Leaving asks first.
        screen.click_id("connection-menu");
        screen.click("Disconnect");
        screen.has("Confirmation");
        screen.press("escape");
        screen.click("Discard");
        screen.click("Toggle Secondary Sidebar");

        // Quick filters and pasting.
        screen.right_click("Alan");
        screen.click("Quick Filter");
        screen.shot("quick-filter");
        screen.click("name != Alan");
        screen.wait_not("Alan");
        screen.has("Ada L.");
        screen.with(|_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string("9\tBob\n10\tCid".into()));
        });
        screen.cell(0, 0, 6);
        screen.press("mod-shift-v");
        screen.has("Cid");
        screen.shot("pasted");
        screen.click("Discard");
        screen.has_not("Cid");
        screen.click("Toggle Filter Type");
        screen.fill("filter-text", "");
        screen.click_id("filter-submit");
        screen.wait("Alan");

        // Copies.
        let first = screen.cell(0, 0, 6);
        let last = ("cell", first + 7);
        screen.with(|window, cx| window.drag_to(("cell", first), last, cx));
        screen.press("mod-c");
        assert_eq!(screen.copied(), "1\tAda L.\n3\tEdsger");
        screen.right_click("Ada L.");
        screen.click("Copy as SQL");
        assert!(
            screen.copied().starts_with("insert into") || screen.copied().starts_with("INSERT")
        );
        println!("  {}", screen.copied());

        // A click on a selected column, Escape and the empty space deselect.
        let selected = |screen: &mut Screen| {
            screen.with(|_, cx| cx.write_to_clipboard(ClipboardItem::new_string("none".into())));
            screen.press("mod-c");
            screen.copied()
        };
        let column = ("column", 1_usize);
        screen.click_id(column);
        assert!(selected(&mut screen).starts_with("Ada L.\nEdsger"));
        screen.click_id(column);
        assert_eq!(selected(&mut screen), "none");
        screen.shot("deselected");
        screen.press("down");
        assert_eq!(selected(&mut screen), "1");
        screen.click_id(column);
        screen.press("escape");
        assert_eq!(selected(&mut screen), "none");
        screen.click_id(("row-number", 1_usize));
        assert!(selected(&mut screen).starts_with("3\tEdsger"));
        screen.click_id(("row-number", 1_usize));
        assert_eq!(selected(&mut screen), "none");
        screen.click_id(column);
        let cell = screen.with(|window, _| window.find(("cell", 1_usize)).bounds());
        let below = cell.center() + point(px(0.), px(300.));
        screen.press_at(below, MouseButton::Left);
        assert_eq!(selected(&mut screen), "none");

        // Columns.
        screen.right_click("born");
        screen.shot("column-menu");
        screen.click("Hide born");
        screen.has_not("born");
        screen.click("Hidden columns");
        screen.shot("columns");
        screen.press("escape");

        // Rows of other tables, in the viewer.
        screen.double_click_id(("entity", 3_usize));
        screen.wait("Order 7");
        screen.click("Toggle Secondary Sidebar");
        screen.click_id("viewer-menu");
        screen.shot("viewer-menu");
        screen.click("Always Expand Foreign Keys");
        screen.wait("\"Ada L.\"");
        screen.shot("viewer-key");
        screen.click("Toggle Secondary Sidebar");

        // Without a key, rows can only be added.
        screen.double_click_id(("entity", 2_usize));
        screen.wait("started");
        screen.has("Editing Disabled");
        screen.click("Add row");
        screen.cell(0, 0, 2);
        screen.typed("warn");
        screen.press("enter");
        screen.shot("no-key");
        screen.press("mod-s");
        screen.wait("1 change successfully applied");
        assert_eq!(
            value("SELECT count(*) FROM logs WHERE level = 'warn'"),
            "Integer(1)"
        );
        screen.with(|_, cx| {
            State::update_settings(cx, |settings| settings.appearance = Mode::Dark);
        });
        screen.later();
        screen.double_click_id(("entity", 1_usize));
        screen.wait("Ada L.");
        screen.shot("dark");

        // Filters and hidden columns come back after a new start.
        drop(screen);
        let mut screen = Screen::open("table-again", dir);
        screen.double_click_id(("saved-row", 2_usize));
        screen.wait("Ada L.");
        screen.has_not("Sort by born");
        screen.shot("again");
    }

    /// Many tables, to see that the list only draws what is visible.
    fn many(dir: &Path) {
        let path = dir.join("many.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch("BEGIN").unwrap();
        for index in 0..10_000 {
            let sql = format!("CREATE TABLE table_{index:05} (id INTEGER)");
            file.execute_batch(&sql).unwrap();
        }
        file.execute_batch("COMMIT").unwrap();
        let mut screen = Screen::open("many", dir);
        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &path.to_string_lossy());
        screen.click_id("connect");
        screen.wait("table_00000");
        let start = Instant::now();
        for _ in 0..20 {
            screen.frame();
        }
        println!("  10,000 tables: {:?} for a frame", start.elapsed() / 20);
        screen.click_id("search-button");
        let start = Instant::now();
        screen.typed("09876");
        println!("  10,000 tables: {:?} to search", start.elapsed());
        screen.has("table_09876");
        screen.shot("search");
    }

    struct Server {
        kind: ConnectionKind,
        port: u16,
        user: &'static str,
        password: &'static str,
        database: &'static str,
        setup: &'static str,
    }

    /// Connects to a new SQLite file made with `sql`.
    fn open_file(name: &'static str, sql: &str, dir: &Path) -> Screen {
        let mut screen = new_file(name, sql, dir);
        screen.click_id("connect");
        screen
    }

    /// Makes a file, and fills the form that connects to it.
    fn new_file(name: &'static str, sql: &str, dir: &Path) -> Screen {
        let path = dir.join("shop.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch(sql).unwrap();
        let mut screen = Screen::open(name, dir);
        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &path.to_string_lossy());
        screen
    }

    fn structure(dir: &Path) {
        let mut screen = open_file(
            "structure",
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT DEFAULT 'x', city VARCHAR(80));
             CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL,
                customer_id INTEGER REFERENCES customers(id) ON DELETE CASCADE);
             CREATE INDEX by_name ON customers (city, name DESC);
             CREATE TRIGGER t AFTER INSERT ON customers BEGIN SELECT 1; END;
             CREATE VIEW big_orders AS SELECT * FROM orders WHERE total > 100;",
            dir,
        );
        screen.wait("customers");
        screen.later();
        screen.right_click("customers");
        screen.click("View Columns");
        screen.wait("VARCHAR(80)");
        screen.shot("columns");

        // Columns can be renamed, added and dropped.
        screen.click("name");
        screen.press("mod-a");
        screen.typed("full_name");
        screen.press("enter");
        screen.has("Columns*");
        screen.click_id("structure-add");
        screen.click("VARCHAR(255)");
        screen.press("mod-a");
        screen.typed("big");
        screen.shot("types");
        screen.press("down enter");
        screen.has("BIGINT");
        screen.click("Delete row 3");
        screen.shot("changed");
        screen.press("mod-shift-s");
        screen.wait("SQL: customers");
        screen.shot("sql");
        let sql = screen.written();
        assert!(
            sql.contains("RENAME COLUMN \"name\" TO \"full_name\""),
            "{sql}"
        );
        assert!(sql.contains("ADD COLUMN \"column_4\" BIGINT"), "{sql}");
        screen.press("mod-shift-w");
        screen.click_id("page-table");
        // An index is on the column, so it cannot be dropped.
        screen.click_id("structure-apply");
        screen.wait_status("error in index");
        screen.shot("failed");
        screen.click("Undo row 3");
        screen.press("mod-s");
        screen.wait("customers Updated");
        screen.wait_not("Columns*");
        screen.has("full_name");

        // Filter and copy.
        screen.fill("structure-filter", "full");
        screen.later();
        screen.wait("1/4");
        screen.has_not("city");
        screen.click_id("structure-copy");
        screen.shot("copy");
        screen.click("Copy as CSV");
        assert_eq!(
            screen.copied(),
            "Name,Type,Nullable,Default Value,Primary\nfull_name,TEXT,true,'x',false"
        );
        screen.press("mod-a backspace");

        screen.click("Indexes");
        screen.has("city, full_name DESC");
        screen.press("mod-n");
        screen.shot("index");
        screen.press("mod-s");
        screen.has("Columns cannot be empty");
        screen.click_id(("field", 7_usize));
        screen.shot("index-columns");
        screen.click("full_name");
        screen.click("id DESC");
        screen.press("enter");
        screen.has("full_name, id DESC");
        screen.press("mod-s");
        screen.wait("Indexes Updated");
        screen.has("customers_index_2");
        screen.click("Relations");
        screen.has("No Relations");
        screen.click("Triggers");
        screen.shot("triggers");
        // The rows are in the same tab, and edits stay when it changes.
        screen.click("Columns");
        screen.click("full_name");
        screen.press("mod-a");
        screen.typed("full_nick");
        screen.press("enter");
        screen.has("Columns*");
        screen.click("Data");
        screen.wait("Count rows");
        screen.wait("full_name");
        screen.has("Columns*");
        screen.has_not("Triggers");
        screen.shot("data");
        screen.press("mod-w");
        screen.has("Really close customers?");
        screen.press("escape");
        // The tree tells that there are edits when another table is shown.
        screen.click("orders");
        screen.wait("customer_id");
        screen.shot("edits-elsewhere");
        screen.click("customers");
        screen.click("Columns*");
        screen.has("full_nick");
        screen.click_id("structure-reset");
        screen.has("Columns");
        // The menu goes to the open tab.
        screen.right_click("customers");
        screen.click("View Data");
        screen.has_not("Triggers");
        // Another table is shown in the same way.
        screen.click("Columns");
        screen.click("orders");
        screen.wait("customer_id");
        screen.has("Triggers");

        screen.right_click("orders");
        screen.click("View Columns");
        screen.wait("REAL");
        screen.click("Relations");
        screen.has("CASCADE");
        screen.shot("relations");
        screen.right_click("big_orders");
        screen.click("View Columns");
        screen.wait("Read Only");
        screen.has_not("Indexes");
        screen.shot("view");

        // A new table.
        screen.hover("Filter");
        screen.click("Add");
        screen.click("New Table");
        screen.wait("AUTOINCREMENT");
        screen.shot("builder");
        screen.fill("new-table-name", "invoices");
        screen.click_id("builder-add");
        screen.click("column_3");
        screen.press("mod-a");
        screen.typed("note");
        screen.press("tab");
        screen.shot("builder-tab");
        screen.press("escape");
        screen.click_id("create-table");
        screen.wait("invoices created");
        screen.wait("VARCHAR(255)");
        screen.has("invoices");
        screen.shot("created");
        screen.later();
    }

    const POSTGRES: &str = "
        DROP SCHEMA IF EXISTS sales CASCADE;
        DROP TABLE IF EXISTS app_customers CASCADE;
        DROP FUNCTION IF EXISTS app_add(integer, integer);
        CREATE SCHEMA sales;
        CREATE TABLE app_customers (id serial PRIMARY KEY, city varchar(80));
        CREATE TABLE sales.app_orders (id serial PRIMARY KEY, total numeric);
        CREATE VIEW app_names AS SELECT city FROM app_customers;
        CREATE MATERIALIZED VIEW app_totals AS SELECT sum(total) FROM sales.app_orders;
        CREATE FUNCTION app_add(a integer, b integer) RETURNS integer
            LANGUAGE sql AS 'SELECT a + b';
        DROP TABLE IF EXISTS app_data;
        DROP TYPE IF EXISTS app_mood;
        CREATE TYPE app_mood AS ENUM ('calm', 'happy');
        INSERT INTO app_customers (city) VALUES ('Oslo'), ('Rome');
        CREATE TABLE app_data (id serial PRIMARY KEY, name text, amount numeric(20, 4),
            big bigint, ok boolean, mood app_mood, info jsonb, bytes bytea,
            at timestamptz, day date, code uuid, tags text[],
            customer_id integer REFERENCES app_customers (id));
        INSERT INTO app_data (name, amount, big, ok, mood, info, bytes, at, day, code, tags,
            customer_id) VALUES
            ('first', 12345678901234.5678, 9007199254740993, true, 'calm', '{\"a\": 1.50}',
             'xyz', '2026-01-02 03:04:05.678+00', '2026-01-02',
             '6f1a1d3c-0000-4000-8000-000000000001', '{x,y}', 2),
            ('second', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);";
    const MYSQL: &str = "
        DROP VIEW IF EXISTS app_names;
        DROP TABLE IF EXISTS app_data;
        DROP TABLE IF EXISTS app_customers;
        DROP FUNCTION IF EXISTS app_add;
        CREATE TABLE app_customers (id INT PRIMARY KEY AUTO_INCREMENT, city VARCHAR(80));
        CREATE VIEW app_names AS SELECT city FROM app_customers;
        CREATE FUNCTION app_add(a INT, b INT) RETURNS INT DETERMINISTIC RETURN a + b;
        INSERT INTO app_customers (city) VALUES ('Oslo'), ('Rome');
        CREATE TABLE app_data (id INT PRIMARY KEY AUTO_INCREMENT, name TEXT,
            amount DECIMAL(20, 4), big BIGINT UNSIGNED, ok TINYINT(1),
            mood ENUM ('calm', 'happy'), info JSON, bytes BLOB, at DATETIME(3), day DATE,
            customer_id INT, FOREIGN KEY (customer_id) REFERENCES app_customers (id));
        INSERT INTO app_data (name, amount, big, ok, mood, info, bytes, at, day, customer_id)
            VALUES ('first', 12345678901234.5678, 18446744073709551615, 1, 'calm',
             '{\"a\": 1.5}', 'xyz', '2026-01-02 03:04:05.678', '2026-01-02', 2),
            ('second', NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL);";

    const SERVERS: [(&str, Server); 4] = [
        (
            "postgres",
            Server {
                kind: ConnectionKind::Postgres,
                port: 55416,
                user: "postgres",
                password: "example",
                database: "postgres",
                setup: POSTGRES,
            },
        ),
        (
            "mysql",
            Server {
                kind: ConnectionKind::Mysql,
                port: 55508,
                user: "root",
                password: "test",
                database: "test",
                setup: MYSQL,
            },
        ),
        (
            "mariadb",
            Server {
                kind: ConnectionKind::Mariadb,
                port: 55510,
                user: "root",
                password: "test",
                database: "test",
                setup: MYSQL,
            },
        ),
        (
            "redis",
            Server {
                kind: ConnectionKind::Redis,
                port: 55600,
                user: "",
                password: "",
                database: "0",
                setup: "SET app:greeting hello",
            },
        ),
    ];

    const SHOP: &str = "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, active BOOLEAN);
         INSERT INTO customers VALUES (1, 'Ada', 1), (2, 'Bob', 0), (3, NULL, 1);
         CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL);
         INSERT INTO orders VALUES (1, 9.5);
         CREATE VIEW active AS SELECT * FROM customers WHERE active;";

    /// The main screens with little data, to compare with another app or version.
    fn compare(dir: &Path) {
        let mut screen = new_file(
            "compare",
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, city VARCHAR(80), active BOOLEAN);
             INSERT INTO customers VALUES (1,'Ada','Oslo',1), (2,'Bob','Rome',0), (3,NULL,'Bandung',1);
             CREATE TABLE orders (id INTEGER PRIMARY KEY,
                customer_id INTEGER REFERENCES customers(id) ON DELETE CASCADE, total REAL);
             INSERT INTO orders VALUES (1,2,9.5), (2,1,12.25);
             CREATE VIEW active AS SELECT * FROM customers WHERE active;
             CREATE INDEX by_city ON customers(city);",
            dir,
        );
        screen.shot("form");
        screen.click_id("connect");
        screen.wait("customers");
        screen.later();
        screen.shot("connected");
        screen.right_click("customers");
        screen.shot("tree-menu");
        screen.click("View Data");
        screen.wait("Bandung");
        screen.shot("table");
        screen.right_click("active");
        screen.press("escape");
        screen.press("mod-shift-w");
        screen.right_click("customers");
        screen.click("View Columns");
        screen.wait("VARCHAR(80)");
        screen.shot("structure");
        screen.click("Indexes");
        screen.shot("indexes");
        screen.press("mod-shift-w");
        screen.right_click("orders");
        screen.click("View Columns");
        screen.wait("total");
        screen.click("Relations");
        screen.shot("relations");
        screen.press("mod-shift-w");
        screen.right_click("customers");
        screen.click("Export To File");
        screen.shot("export");
        screen.click_id("dialog-close");
        screen.press("mod-2");
        screen.write("SELECT id, name, city FROM customers WHERE id > 0");
        screen.press("mod-enter");
        screen.wait("Bandung");
        screen.shot("query");
        screen.press("mod-p");
        screen.typed("cust");
        screen.shot("quick-search");
        screen.press("escape");
        screen.shot("history");
        screen.later();
    }

    /// Opens a file, and makes a folder for others.
    fn open_shop(name: &'static str, dir: &Path) -> (Screen, PathBuf) {
        let mut screen = open_file(name, SHOP, dir);
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        screen.wait("customers");
        screen.later();
        (screen, out)
    }

    fn exports(dir: &Path) {
        let (mut screen, out) = open_shop("exports", dir);
        let folder = out.to_string_lossy().into_owned();
        let read = |name: &str| std::fs::read_to_string(out.join(name)).unwrap();
        // One table.
        screen.right_click("customers");
        screen.click("Export To File");
        screen.shot("export");
        screen.fill("export-folder", &folder);
        screen.fill("export-name", "all.csv");
        screen.click("Advanced Options");
        screen.click_id("export-format");
        screen.shot("formats");
        screen.click("SQL");
        screen.shot("export-sql");
        screen.has("Create Table Before Inserting");
        screen.click("Run");
        screen.wait("Export of customers complete");
        screen.shot("exported");
        let sql = read("all.sql");
        assert!(sql.contains("'Ada'"), "{sql}");
        // An existing file is not replaced at once.
        screen.later();
        screen.right_click("active");
        screen.click("Export To File");
        screen.fill("export-name", "all.sql");
        screen.click("Run");
        screen.has("all.sql already exists. Run again to replace it.");
        screen.fill("export-name", "active.csv");
        screen.click("Run");
        screen.wait("Export of active complete");
        assert_eq!(read("active.csv"), "id,name,active\n1,Ada,1\n3,,1\n");
        screen.later();

        // A query.
        screen.press("mod-t");
        screen.write("select name from customers where id < :max");
        screen.press("mod-i");
        screen.typed("3");
        screen.press("enter");
        screen.has("Export Query #1");
        screen.shot("export-query");
        screen.fill("export-name", "query.csv");
        screen.click("Run");
        screen.wait("Export of Query #1 complete");
        assert_eq!(read("query.csv"), "name\nAda\nBob\n");
        screen.later();

        // Many tables.
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::ExportData), cx));
        screen.wait("Select all");
        screen.shot("batch-tables");
        screen.click("Select all");
        screen.has("2 tables selected");
        screen.click("Configure Export");
        screen.fill("batch-folder", &folder);
        screen.fill("batch-file-name", "end");
        screen.shot("batch-options");
        screen.click_id("tool-next");
        screen.has("Ready to export 2 tables");
        screen.shot("batch-review");
        screen.click("Run Export");
        screen.wait("All Export processes completed");
        screen.shot("batch-done");
        assert_eq!(read("orders_end.csv"), "id,total\n1,9.5\n");
        screen.later();
    }

    fn imports(dir: &Path) {
        let (mut screen, out) = open_shop("imports", dir);
        // Rows for a table that is there.
        let path = out.join("in.csv");
        std::fs::write(&path, "Name;extra;ID;active\nCleo;x;4;true\n;y;5;no\n").unwrap();
        screen.right_click("customers");
        screen.click("Import From File");
        screen.shot("import-file");
        screen.fill("import-file", &path.to_string_lossy());
        screen.click_id("tool-next");
        screen.wait("Do not import");
        screen.shot("import-columns");
        screen.click("Review & Execute");
        screen.has("Columns: 3 of 4");
        screen.shot("import-review");
        screen.click("Run Import");
        screen.wait("2 rows added to customers");
        screen.shot("import-done");
        // The same keys again.
        screen.later();
        screen.click("Back");
        screen.click_id("tool-next");
        screen.click("Run Import");
        screen.wait_status("Nothing was imported.");
        screen.shot("import-failed");
        screen.press("mod-shift-w");

        // A new table.
        let path = out.join("people.json");
        std::fs::write(
            &path,
            "[{\"id\": 1, \"born\": \"2001-02-03\"}, {\"id\": 2}]",
        )
        .unwrap();
        screen.hover("Filter");
        screen.click_id("add-entity");
        screen.click("New Table From File");
        screen.fill("import-file", &path.to_string_lossy());
        screen.shot("import-new-file");
        screen.click_id("tool-next");
        screen.wait("DATE");
        screen.shot("import-new");
        screen.click("Review & Execute");
        screen.has("Table: people (new)");
        screen.click("Run Import");
        screen.wait("2 rows added to people");
        screen.click("View Data");
        screen.wait("2001-02-03");
        screen.later();
    }

    fn backups(dir: &Path) {
        let (mut screen, out) = open_shop("backups", dir);
        let folder = out.to_string_lossy().into_owned();
        // Backup and restore.
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::CreateBackup), cx));
        screen.wait("Configure");
        screen.fill("backup-folder", &folder);
        screen.fill("backup-name", "copy.db");
        screen.shot("backup");
        screen.click_id("tool-next");
        screen.click("Run Backup");
        screen.wait("Show File");
        screen.shot("backup-done");
        screen.later();
        screen.press("mod-t");
        screen.write("drop table orders");
        screen.press("mod-enter");
        screen.wait_not("Running");
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::Refresh), cx));
        screen.wait_not("orders");
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::RestoreBackup), cx));
        screen.wait("Configure");
        screen.fill("restore-file", &out.join("copy.db").to_string_lossy());
        screen.shot("restore");
        screen.click_id("tool-next");
        screen.click("Run Restore");
        screen.shot("restore-ask");
        screen.click("Restore");
        screen.wait("orders");
        screen.wait("Restore complete");
        screen.later();
    }

    fn diagram(dir: &Path) {
        let mut screen = new_file(
            "diagram",
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, city TEXT);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL,
                customer_id INTEGER REFERENCES customers(id));
             CREATE TABLE products (id INTEGER PRIMARY KEY, title TEXT);
             CREATE TABLE order_items (order_id INTEGER REFERENCES orders(id),
                product_id INTEGER REFERENCES products(id), amount INTEGER,
                PRIMARY KEY (order_id, product_id));
             CREATE TABLE profiles (id INTEGER PRIMARY KEY REFERENCES customers(id), photo BLOB);
             CREATE TABLE staff (id INTEGER PRIMARY KEY, boss INTEGER REFERENCES staff(id));
             CREATE TABLE settings (key TEXT, value TEXT);",
            dir,
        );
        screen.fill("name", "Shop");
        screen.click_id("save");
        screen.click_id("connect");
        screen.wait("customers");
        screen.later();
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::OpenDiagram), cx));
        screen.wait("7 tables");
        screen.has("shop.db - ERD");
        screen.shot("all");
        let table = |index: usize| ElementId::from(("diagram-table", index));
        let place = |screen: &mut Screen, index: usize| {
            screen.frame();
            let id = table(index);
            screen.with(|window, _| window.find(id).bounds())
        };
        // In the order of their names.
        let (customers, orders) = (0, 2);
        screen.click_id(table(orders));
        screen.shot("selected");

        // Moves a table, and finds it there again.
        let before = place(&mut screen, customers);
        let start = before.origin + point(px(60.), px(12.));
        let end = start + point(px(40.), px(90.));
        screen.with(|window, cx| {
            window.pointer_move(start, None, cx);
            window.pointer_down(start, MouseButton::Left, cx);
            window.pointer_move(end, Some(MouseButton::Left), cx);
            window.pointer_up(end, MouseButton::Left, cx);
        });
        let after = place(&mut screen, customers);
        assert_eq!(after.origin - before.origin, point(px(40.), px(90.)));

        screen.click_id("diagram-menu");
        screen.shot("menu");
        screen.click("Show All Columns");
        screen.shot("columns");
        let tall = place(&mut screen, customers).size.height;
        assert!(tall > after.size.height, "{tall:?}");

        // Hides and shows a table.
        let at = place(&mut screen, orders).origin + point(px(40.), px(12.));
        screen.press_at(at, MouseButton::Right);
        screen.shot("table-menu");
        screen.click("Hide orders");
        screen.has("6 tables");
        screen.click_id("diagram-hidden");
        screen.shot("hidden");
        screen.click("orders");
        screen.has("7 tables");

        // Zooms.
        screen.fill("diagram-zoom", "50");
        screen.press("enter");
        screen.shot("zoom");
        let small = place(&mut screen, customers).size.width;
        screen.click_id("diagram-in");
        assert!(place(&mut screen, customers).size.width > small);
        screen.click_id("diagram-menu");
        screen.click("Fit to Screen");

        // As an image.
        screen.click_id("diagram-menu");
        screen.click("Export as Image");
        screen.wait("Diagram image");
        screen.shot("export");
        screen.click("Copy to clipboard");
        screen.wait("Copied to the clipboard");
        let copied = screen.with(|_, cx| cx.read_from_clipboard()).unwrap();
        let ClipboardEntry::Image(image) = &copied.entries()[0] else {
            panic!("no image");
        };
        std::fs::write(dir.join("copied.png"), &image.bytes).unwrap();
        let look = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
        std::fs::write(look.join("app-diagram-image.png"), &image.bytes).unwrap();
        screen.click_id("dialog-cancel");
        screen.later();

        // Opened again, tables are where they were.
        let moved = place(&mut screen, customers).origin - place(&mut screen, orders).origin;
        screen.press("mod-shift-w");
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::OpenDiagram), cx));
        screen.wait("7 tables");
        let again = place(&mut screen, customers).origin - place(&mut screen, orders).origin;
        assert!((again.x - moved.x).abs() < px(2.) && (again.y - moved.y).abs() < px(2.));
        screen.press("mod-shift-w");

        // One table and what it is related to.
        screen.right_click("orders");
        screen.click("View ERD");
        // It is next to the other parts of the table.
        screen.wait("3 tables");
        screen.has("Triggers");
        screen.shot("one-table");
        screen.later();
        // The next table shows its diagram as well.
        screen.click_id(("entity", 7_usize));
        screen.wait("1 table");
        screen.shot("next-table");
        screen.click("Relations");
        screen.has("Copy structure");
        screen.has_not("1 table");
        screen.click("ER Diagram");
        screen.has("1 table");
        screen.click("Columns");
        screen.wait("boss");
        screen.has_not("1 table");
        screen.click("Data");
        screen.has("Count rows");
    }

    /// The dialogs of the View and Help menus, and importing connections.
    fn dialogs(dir: &Path) {
        let mut screen = Screen::open("dialogs", dir);
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::Appearance), cx));
        screen.has("Appearance");
        screen.shot("appearance");
        screen.click("Dracula");
        screen.click("Auto");
        screen.shot("appearance-auto");
        screen.click("Dark");
        screen.shot("appearance-dark");
        let settings = screen.with(|_, cx| State::get(cx).settings().clone());
        assert_eq!(
            (&*settings.theme_id, settings.appearance),
            ("dracula", Mode::Dark)
        );
        screen.click("Default");
        screen.click("Light");
        screen.press("escape");
        screen.has_not("Dracula");

        let open = Box::new(selisik_app::KeyboardShortcuts);
        screen.with(|window, cx| window.dispatch_action(open, cx));
        screen.has("Force Close");
        screen.shot("shortcuts");
        screen.typed("manual");
        screen.has("Manual Commit");
        screen.has_not("Force Close");
        screen.shot("shortcuts-found");
        screen.press("escape");

        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::PrivacyMode), cx));
        screen.shot("privacy");
        screen.click("Disable Privacy Mode");
        screen.has_not("Disable Privacy Mode");

        // Connections in files.
        let team = dir.join("team");
        std::fs::create_dir_all(team.join("shop")).unwrap();
        std::fs::write(
            team.join("shop/main.json"),
            r#"{"name": "Main shop", "connection_type": "postgresql", "host": "db.test"}"#,
        )
        .unwrap();
        std::fs::write(team.join("notes.txt"), "").unwrap();
        let open = Box::new(selisik_app::ImportConnections);
        screen.with(|window, cx| window.dispatch_action(open, cx));
        screen.shot("import");
        screen.click_id("import-type");
        screen.click("Recursive Directory");
        let workspace = screen.workspace.clone();
        screen.with(|_, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.set_connection_files(vec![team], cx);
            });
        });
        screen.shot("import-directory");
        screen.click("Import");
        screen.wait("Successfully imported 2 directories and 1 connection");
        screen.click("Generated 1 warning");
        screen.shot("imported");
        screen.click_id("dialog-cancel");
        screen.wait("Main shop");
        screen.shot("imported-list");
        screen.later();
    }

    /// The PIN, and disconnecting when nobody is there.
    fn pin(dir: &Path) {
        std::fs::write(
            dir.join("user.config.ini"),
            "[security]\nlockMode = pin\ndisconnectOnIdle = true\n",
        )
        .unwrap();
        let path = dir.join("shop.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch("CREATE TABLE customers (id INTEGER PRIMARY KEY)")
            .unwrap();
        let mut screen = Screen::open("pin", dir);
        screen.has("Create your PIN");
        screen.shot("create");
        // It has to be answered.
        screen.press("escape");
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::About), cx));
        screen.has("Create your PIN");
        screen.fill(("pin", 0_usize), "123");
        screen.click("Submit");
        screen.wait_status("PIN must be at least 6 characters long");
        screen.fill(("pin", 0_usize), "123456");
        screen.fill(("pin", 1_usize), "123457");
        screen.click("Submit");
        screen.wait_status("PINs do not match");
        screen.shot("mismatch");
        screen.fill(("pin", 1_usize), "123456");
        screen.press("enter");
        screen.wait_not("Create your PIN");
        screen.later();

        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &path.to_string_lossy());
        screen.click_id("connect");
        screen.has("Please input your PIN");
        screen.shot("ask");
        screen.typed("654321");
        screen.press("enter");
        screen.wait_status("Incorrect PIN.");
        screen.has_not("customers");
        screen.fill(("pin", 0_usize), "123456");
        screen.press("enter");
        screen.wait("customers");

        // Another PIN.
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::UpdatePin), cx));
        screen.has("Update your PIN");
        screen.shot("update");
        screen.typed("nope");
        screen.fill(("pin", 1_usize), "abcdef");
        screen.click("Submit");
        screen.wait_status("Old pin is incorrect");
        screen.fill(("pin", 0_usize), "123456");
        screen.click("Submit");
        screen.wait_not("Update your PIN");

        screen.later();
        screen.has("customers");
        for _ in 0..11 {
            screen.later();
        }
        screen.has_not("customers");
        screen.wait_status("Disconnected: User has been idle");
        screen.shot("idle");
    }

    /// The query editor, with what is saved from it.
    fn query(dir: &Path) {
        let path = dir.join("shop.db");
        let file = rusqlite::Connection::open(&path).unwrap();
        file.execute_batch(
            "CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT, city TEXT);
             CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER, total REAL);
             INSERT INTO customers VALUES (1, 'Ada', 'London'), (2, 'Grace', 'New York'),
                (10, 'Edsger', 'Rotterdam');
             INSERT INTO orders VALUES (1, 1, 9.5), (2, 1, 20), (3, 2, 7);",
        )
        .unwrap();
        let count = |sql: &str| -> i64 { file.query_row(sql, [], |row| row.get(0)).unwrap() };
        let mut screen = Screen::open("query", dir);
        new_connection(&mut screen, "SQLite");
        screen.fill("database-file", &path.to_string_lossy());
        screen.fill("name", "Shop");
        screen.click_id("save");
        screen.click_id("connect");
        screen.wait("customers");
        screen.later();
        screen.shot("tables");
        screen.click_id("page-query");
        screen.has("Query #1");
        screen.shot("empty");

        // Suggestions.
        screen.click_id("editor");
        screen.typed("select * from cus");
        std::thread::sleep(Duration::from_millis(100));
        screen.frame();
        screen.shot("suggestions");
        screen.press("enter");
        assert_eq!(screen.written(), "select * from customers");

        // Running, sorting and searching.
        screen.press("mod-enter");
        screen.wait("Edsger");
        screen.has("3 rows");
        screen.shot("result");
        screen.click("Sort by name");
        screen.has("Row 1");
        screen.click_id("editor");
        screen.press("mod-shift-enter");
        screen.wait("Edsger");

        // Finding, in the text and in the result.
        screen.press("mod-f");
        screen.shot("find");
        screen.press("escape");
        screen.cell(0, 1, 3);
        screen.press("mod-f");
        screen.typed("rotter");
        screen.has("1 / 3 rows");
        screen.shot("search");
        screen.press("escape");
        screen.has("3 rows");

        // Several queries.
        let two = "select 'first' as one;\n\nselect name, city from customers where id < 5;\n\
                   update orders set total = 8 where id = 3;";
        screen.write(two);
        screen.press("mod-enter");
        screen.wait("Grace");
        screen.shot("several");
        screen.click("Result 1: 1 row");
        screen.has("first");
        screen.click_id("editor");
        screen.press("mod-up mod-shift-enter");
        screen.wait("first");
        screen.has("1 row");
        screen.has_not("Grace");
        screen.shot("current");

        // Mistakes.
        screen.write("select nme from customers");
        screen.press("mod-enter");
        screen.wait_status("no such column: nme");
        screen.shot("error");

        // Values.
        screen.write("select name from customers where city = :city");
        screen.press("mod-enter");
        screen.has("Provide parameter values");
        screen.shot("parameters");
        screen.fill(("param", 0_usize), "'London'");
        screen.press("enter");
        screen.wait("Ada");
        screen.has("1 row");

        // Stopping.
        screen.write(
            "with recursive n(i) as (select 1 union all select i + 1 from n) \
             select count(*) from n",
        );
        screen.press("mod-enter");
        screen.has("Cancel");
        screen.shot("running");
        screen.press("escape");
        screen.wait("Query Execution Cancelled");

        // Changing results.
        screen.write("select id, name, city from customers");
        screen.press("mod-enter");
        screen.wait("Edsger");
        screen.click_id("result-edit");
        screen.cell(0, 2, 3);
        screen.typed("Paris");
        screen.press("enter");
        screen.shot("editing");
        screen.click_id("result-apply");
        screen.wait_not("Apply");
        assert_eq!(
            count("select count(*) from customers where city = 'Paris'"),
            1
        );
        screen.later();

        // Formatting.
        screen.write("select a.id, a.name from customers a where a.id > 1 and a.id < 9");
        screen.press("mod-shift-f");
        let formatted = screen.written();
        assert!(
            formatted.starts_with("select\n  a.id,\n  a.name\nfrom\n"),
            "{formatted}"
        );
        let at = screen.with(|window, _| window.find("editor").bounds().center());
        screen.press_at(at, MouseButton::Right);
        screen.shot("editor-menu");
        screen.click("Open Query Formatter");
        screen.has("Super Formatter");
        screen.shot("formatter");
        screen.click_id("format-keywords");
        screen.click("upper");
        screen.click_id("formatter-add");
        screen.typed("Loud");
        screen.press("enter");
        screen.has("Super Formatter");
        screen.later();
        screen.shot("preset");
        screen.click_id("dialog-accept");
        assert!(screen.written().starts_with("SELECT\n"));

        // Several queries, which are kept without saving.
        screen.write("select 1");
        screen.right_click("Query #1");
        screen.click("Rename");
        screen.press("mod-a");
        screen.typed("Numbers");
        screen.press("enter");
        screen.has("Numbers");
        screen.click_id("add-query");
        screen.has("Query #1");
        screen.write("select 'not saved'");
        screen.click("Numbers");
        assert_eq!(screen.written(), "select 1");
        screen.press("ctrl-tab");
        assert_eq!(screen.written(), "select 'not saved'");
        screen.shot("list");
        screen.click_id(("history", 0_usize));
        screen.has("Query #2");
        screen.shot("from-history");
        screen.press("mod-w");
        screen.has_not("Query #2");
        screen.click("Query #1");
        screen.click("History");
        screen.shot("no-history");

        // Vim.
        screen.click_id("editor-settings");
        screen.click("vim");
        screen.click_id("editor");
        screen.press("escape g g d w");
        screen.shot("vim");
        screen.typed("i");
        screen.typed("SELECT ");
        screen.press("escape");
        screen.typed(":");
        screen.typed("w");
        screen.press("enter");
        screen.click_id("editor-settings");
        screen.click("default");
        assert_eq!(screen.written(), "SELECT 'not saved'");
        // The text is written after a while.
        screen.later();

        // Everything is still there after a restart.
        screen.with(|window, _| window.remove_window());
        drop(screen);
        let mut screen = Screen::open("query-again", dir);
        screen.double_click_id(("saved-row", 2_usize));
        // No table was open, so it starts with the queries.
        screen.wait("Query #1");
        screen.has("Numbers");
        assert_eq!(screen.written(), "SELECT 'not saved'");
        screen.shot("restored");
        screen.click("Numbers");
        assert_eq!(screen.written(), "select 1");
    }

    fn server(name: &'static str, server: &Server, dir: &Path) {
        let connection = SavedConnection {
            host: Some("127.0.0.1".into()),
            port: Some(server.port),
            username: Some(server.user.into()).filter(|user: &String| !user.is_empty()),
            password: Some(server.password.into()).filter(|text: &String| !text.is_empty()),
            database: Some(server.database.into()),
            ..SavedConnection::new(server.kind)
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(async {
            let limits = Limits::default();
            let driver = selisik_db::connect(&connection, &limits);
            let driver = driver.await.unwrap();
            let options = QueryOptions::default();
            if server.kind != ConnectionKind::Redis {
                let sql = "DROP DATABASE IF EXISTS app_other";
                driver.query(sql, &options).await.unwrap();
            }
            driver.query(server.setup, &options).await.unwrap();
            driver.disconnect().await;
        });

        let mut screen = Screen::open(name, dir);
        let kind = match server.kind {
            ConnectionKind::Postgres => "PostgreSQL",
            ConnectionKind::Mysql => "MySQL",
            ConnectionKind::Mariadb => "MariaDB",
            _ => "Redis",
        };
        new_connection(&mut screen, kind);
        screen.fill("host", "127.0.0.1");
        screen.fill("port", &server.port.to_string());
        if !server.user.is_empty() {
            screen.fill("user", server.user);
            screen.fill("password", server.password);
        }
        screen.fill("database", server.database);
        screen.click_id("test");
        screen.wait("Connection looks good!");
        screen.click_id("connect");
        screen.wait("Toggle Primary Sidebar");
        screen.later();
        match server.kind {
            ConnectionKind::Redis => {
                screen.wait("keys");
            }
            _ => {
                screen.wait("app_customers");
                screen.has("app_names");
                screen.click("Expand app_add");
                screen.wait("RETURN");
            }
        }
        if server.kind == ConnectionKind::Postgres {
            screen.has("app_totals");
            screen.has_not("app_orders");
            screen.click("sales");
            screen.has("app_orders");
        }
        screen.shot("connected");

        match server.kind {
            ConnectionKind::Redis => keys(&mut screen),
            _ => data(&mut screen, &connection),
        }

        match server.kind {
            ConnectionKind::Redis => shell(&mut screen),
            _ => transactions(&mut screen, server.kind),
        }

        screen.click_id("page-table");
        if server.kind != ConnectionKind::Redis {
            screen.right_click("app_add");
            screen.click("SQL: Create");
            screen.wait("SQL: app_add");
            screen.click_id("page-table");
            screen.right_click("app_customers");
            screen.click("SQL: Select Top");
            screen.has("SQL: app_customers");
            screen.click_id("page-table");
            screen.click("Add Database");
            screen.shot("add-database");
            screen.typed("app_other");
            screen.press("enter");
            screen.wait("The database was created");
            // PostgreSQL has its own schemas in every database.
            screen.wait(match server.kind {
                ConnectionKind::Postgres => "pg_catalog",
                _ => "There are no entities in the app_other database",
            });
            screen.later();
            screen.click_id("databases");
            screen.click(server.database);
            screen.wait("app_customers");
        }

        // Another database.
        let other = match server.kind {
            ConnectionKind::Redis => "1",
            _ => "app_other",
        };
        screen.click_id("databases");
        screen.shot("databases");
        screen.click(other);
        let start = Instant::now();
        while screen.shows("app_customers") {
            assert!(start.elapsed() < Duration::from_secs(8), "still open");
            std::thread::sleep(Duration::from_millis(20));
        }
        screen.wait(other);
        screen.shot("other-database");
        screen.click_id("connection-menu");
        screen.click("Reconnect");
        screen.wait("Connected");
        screen.click_id("connection-menu");
        screen.click("Disconnect");
        screen.later();
        // Remembered.
        screen.shot("home");
    }

    /// The structure, diagram, import and backup of tables on a server.
    #[cfg(unix)]
    fn server_tools(name: &'static str, server: &Server, dir: &Path) {
        use std::os::unix::fs::PermissionsExt as _;
        const DATABASE: &str = "selisik_tools";
        let postgres = server.kind == ConnectionKind::Postgres;
        let connection = |database: &str| SavedConnection {
            host: Some("127.0.0.1".into()),
            port: Some(server.port),
            username: Some(server.user.into()),
            password: Some(server.password.into()),
            database: Some(database.into()),
            ..SavedConnection::new(server.kind)
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let run = |database: &str, queries: &[&str]| -> Vec<Vec<String>> {
            runtime.block_on(async {
                let limits = Limits::default();
                let connection = connection(database);
                let driver = selisik_db::connect(&connection, &limits).await.unwrap();
                let mut rows = Vec::new();
                for sql in queries {
                    let results = driver.query(sql, &QueryOptions::default()).await.unwrap();
                    let last = results.into_iter().next_back();
                    rows = last.map_or(vec![], |result| {
                        let rows = result.data.rows.iter();
                        let row = |row: &Vec<selisik_db::Value>| {
                            row.iter().map(|value| value.to_string()).collect()
                        };
                        rows.map(row).collect()
                    });
                }
                driver.disconnect().await;
                rows
            })
        };
        let drop = format!("DROP DATABASE IF EXISTS {DATABASE}");
        run(
            server.database,
            &[&drop, &format!("CREATE DATABASE {DATABASE}")],
        );
        run(
            DATABASE,
            &[
                "CREATE TABLE customers (id INTEGER PRIMARY KEY, name VARCHAR(80) DEFAULT 'x',
                 born DATE)",
                "CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER,
                 total DECIMAL(10, 2),
                 FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE CASCADE)",
                "INSERT INTO customers VALUES (1, 'Ada', '2001-02-03'), (2, NULL, NULL)",
                "INSERT INTO orders VALUES (1, 2, 9.50)",
            ],
        );
        if postgres {
            run(
                DATABASE,
                &[
                    "CREATE SCHEMA sales",
                    "CREATE TABLE sales.invoices (id SERIAL PRIMARY KEY,
                     order_id INTEGER REFERENCES orders (id))",
                ],
            );
        }

        let mut screen = Screen::open(name, dir);
        new_connection(
            &mut screen,
            match server.kind {
                ConnectionKind::Postgres => "PostgreSQL",
                ConnectionKind::Mysql => "MySQL",
                _ => "MariaDB",
            },
        );
        screen.fill("host", "127.0.0.1");
        screen.fill("port", &server.port.to_string());
        screen.fill("user", server.user);
        screen.fill("password", server.password);
        screen.fill("database", DATABASE);
        screen.click_id("connect");
        screen.wait("customers");
        screen.later();

        // Structure.
        screen.right_click("customers");
        screen.click("View Columns");
        screen.wait("born");
        screen.shot("columns");
        screen.click("name");
        screen.press("mod-a");
        screen.typed("full_name");
        screen.press("enter mod-s");
        screen.wait("customers Updated");
        screen.wait("full_name");
        screen.later();
        screen.click("Indexes");
        screen.press("mod-n");
        screen.shot("index");
        screen.press("mod-s");
        screen.has("Columns cannot be empty");
        screen.right_click("orders");
        screen.click("View Columns");
        screen.wait("total");
        screen.click("Relations");
        screen.has("CASCADE");
        screen.shot("relations");

        // Diagram.
        screen.with(|window, cx| window.dispatch_action(Box::new(selisik_app::OpenDiagram), cx));
        screen.wait(if postgres { "3 tables" } else { "2 tables" });
        screen.shot("diagram");
        // Only names in the tree are left.
        screen.press("mod-shift-w mod-shift-w");

        // Export and import.
        let out = dir.join("out");
        std::fs::create_dir(&out).unwrap();
        let folder = out.to_string_lossy().into_owned();
        screen.right_click("customers");
        screen.click("Export To File");
        screen.fill("export-folder", &folder);
        screen.fill("export-name", "all.csv");
        screen.click("Run");
        screen.wait("Export of customers complete");
        let text = std::fs::read_to_string(out.join("all.csv")).unwrap();
        assert_eq!(text, "id,full_name,born\n1,Ada,2001-02-03\n2,,\n");
        screen.later();
        let path = out.join("in.json");
        let rows = r#"[{"id": 3, "full_name": "Zoë \\ 'x'", "born": "1999-12-31"}, {"id": 4}]"#;
        std::fs::write(&path, rows).unwrap();
        screen.right_click("customers");
        screen.click("Import From File");
        screen.fill("import-file", &path.to_string_lossy());
        screen.click_id("tool-next");
        screen.wait("Table Column");
        screen.click("Review & Execute");
        screen.click("Run Import");
        screen.wait("2 rows added to customers");
        screen.shot("imported");
        screen.later();
        let names = "SELECT full_name FROM customers ORDER BY id";
        let before = run(DATABASE, &[names]);
        assert_eq!(before.len(), 4);
        assert_eq!(before[2][0], "Zoë \\ 'x'");

        // Backup and restore, with programs that are in the container.
        let program = |file: &str, port: u16| {
            let own = match (server.kind, name) {
                (ConnectionKind::Postgres, _) => "postgres16",
                (ConnectionKind::Mysql, _) => "mysql8",
                _ => "mariadb",
            };
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/in_container.sh");
            let text =
                format!("#!/bin/sh\nexec sh '{script}' selisik-test-{own} {file} {port} \"$@\"\n");
            let path = dir.join(file);
            std::fs::write(&path, text).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.to_string_lossy().into_owned()
        };
        let kinds: &[(&str, &str, &str)] = match server.kind {
            ConnectionKind::Postgres => &[
                ("Custom archive", "pg_dump", "pg_restore"),
                ("SQL script", "pg_dump", "psql"),
            ],
            ConnectionKind::Mysql => &[("", "mysqldump", "mysql")],
            _ => &[("", "mariadb-dump", "mariadb")],
        };
        let port = if postgres { 5432 } else { 3306 };
        for (index, (kind, dump, restore)) in kinds.iter().enumerate() {
            let dispatch = |screen: &mut Screen, action: Box<dyn Action>| {
                screen.with(|window, cx| window.dispatch_action(action, cx));
                screen.wait("Configure");
            };
            dispatch(&mut screen, Box::new(selisik_app::CreateBackup));
            if index > 0 {
                screen.click_id("backup-kind");
                screen.click(kind);
            }
            let file = format!("copy-{index}.backup");
            screen.fill("backup-name", &file);
            screen.fill("backup-folder", &folder);
            screen.fill("backup-program", &program(dump, port));
            screen.click_id("tool-next");
            screen.shot("backup");
            screen.click("Run Backup");
            screen.wait("Show File");
            screen.shot("backup-done");
            screen.later();
            screen.press("mod-shift-w");
            run(DATABASE, &["DROP TABLE orders CASCADE"]);
            run(DATABASE, &["DROP TABLE customers"]);
            if postgres {
                run(DATABASE, &["DROP SCHEMA sales CASCADE"]);
            }

            dispatch(&mut screen, Box::new(selisik_app::RestoreBackup));
            screen.fill("restore-file", &out.join(&file).to_string_lossy());
            screen.fill("backup-program", &program(restore, port));
            screen.click_id("tool-next");
            screen.click("Run Restore");
            screen.click("Restore");
            screen.wait("Restore complete");
            screen.shot("restored");
            screen.later();
            screen.press("mod-shift-w");
            assert_eq!(run(DATABASE, &[names]), before);
            assert_eq!(run(DATABASE, &["SELECT * FROM orders"]).len(), 1);
        }
        screen.click_id("connection-menu");
        screen.click("Disconnect");
        screen.later();
        run(server.database, &[&drop]);
    }

    /// Queries that only a server can run.
    fn transactions(screen: &mut Screen, kind: ConnectionKind) {
        screen.click_id("page-query");
        let count = "select count(*) as n from app_moves";
        screen.write("drop table if exists app_moves; create table app_moves (id int)");
        screen.press("mod-enter");
        screen.wait_status("No Results");
        // The tree reads the new table without being asked.
        screen.click_id("page-table");
        screen.wait("app_moves");
        screen.click_id("page-query");
        screen.later();

        screen.click_id("commit-manual");
        screen.write("insert into app_moves values (1), (2)");
        screen.press("mod-enter");
        screen.wait("Transaction active");
        screen.wait("2 affected");
        screen.shot("transaction");
        // Others do not see it yet.
        screen.click_id("add-query");
        screen.write(count);
        screen.press("mod-enter");
        screen.wait("0");
        screen.press("mod-w");
        screen.click_id("transaction-rollback");
        screen.wait_not("Transaction active");
        screen.click_id("editor");
        screen.press("mod-enter");
        screen.wait("Transaction active");
        screen.press("mod-shift-c");
        screen.wait_not("Transaction active");
        screen.click_id("commit-auto");
        screen.write(count);
        screen.press("mod-enter");
        screen.wait("2");

        // A transaction of a script.
        screen.write("begin; delete from app_moves;");
        screen.press("mod-enter");
        screen.wait("Transaction active");
        screen.write("rollback");
        screen.press("mod-enter");
        screen.wait_not("Transaction active");
        screen.write(count);
        screen.press("mod-enter");
        screen.wait("2");

        // One that is forgotten is rolled back.
        screen.write("begin; delete from app_moves;");
        screen.press("mod-enter");
        screen.wait("Transaction active");
        screen.press("mod-w");
        screen.shot("close-transaction");
        screen.press("escape");

        // Stopping, also in a transaction.
        let (sleep, wrong) = match kind {
            ConnectionKind::Postgres => ("select pg_sleep(30)", "nope"),
            _ => ("select sleep(30)", "nope"),
        };
        screen.write(sleep);
        screen.press("mod-enter");
        screen.has("Cancel");
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        screen.click_id("query-cancel");
        screen.wait("Query Execution Cancelled");
        assert!(start.elapsed() < Duration::from_secs(5));
        screen.click_id("transaction-rollback");
        screen.wait_not("Transaction active");
        screen.click_id("commit-auto");
        screen.write(&format!("select {wrong} from app_moves"));
        screen.press("mod-enter");
        screen.wait_status(wrong);
        screen.shot("error");

        screen.write("drop table app_moves");
        screen.press("mod-enter");
        screen.click_id("page-table");
        screen.wait_not("app_moves");
        screen.click_id("page-query");
        screen.press("mod-w");
        screen.later();
    }

    fn shell(screen: &mut Screen) {
        screen.click_id("page-query");
        screen.has("Shell #1");
        let run = |screen: &mut Screen, command: &str| {
            screen.typed(command);
            screen.press("enter");
        };
        run(screen, "set app:shell 'some text'");
        screen.wait_status("some text'\nOK");
        run(screen, "get app:shell");
        screen.wait_status("get app:shell\nsome text");
        run(screen, "hset app:hash a 1 b 2");
        screen.wait_status("a 1 b 2\n2");
        run(screen, "hgetall app:hash");
        screen.wait_status("\"b\": \"2\"");
        run(screen, "nonsense");
        screen.wait_status("unknown command");
        screen.shot("shell");
        screen.press("ctrl-up ctrl-up ctrl-up ctrl-up enter");
        screen.wait_status("get app:shell\nsome text");
        run(screen, "select 1");
        screen.wait_status("select 1\nOK");
        run(screen, "get app:shell");
        screen.wait_status("redis:1> get app:shell\nnull");
        run(screen, "select 0");
        screen.wait_status("select 0\nOK");
        run(screen, "del app:shell app:hash");
        screen.wait_status("app:hash\n2");
        run(screen, "clear");
        assert!(
            !screen
                .labels()
                .iter()
                .any(|label| label.starts_with("redis:0>"))
        );
        screen.later();
    }

    /// Reads and changes a table that has a column of every important type.
    fn data(screen: &mut Screen, connection: &SavedConnection) {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let value = |sql: &str| {
            runtime.block_on(async {
                let limits = Limits::default();
                let driver = selisik_db::connect(connection, &limits);
                let driver = driver.await.unwrap();
                let mut results = driver.query(sql, &QueryOptions::default()).await.unwrap();
                driver.disconnect().await;
                format!("{:?}", results.remove(0).data.rows)
            })
        };
        let postgres = connection.kind == ConnectionKind::Postgres;
        let count = if postgres { 13 } else { 11 };
        screen.click("Toggle Primary Sidebar");
        screen.click("Search tables, views and queries");
        screen.typed("app_data");
        screen.press("enter");
        screen.wait("first");
        screen.has("12345678901234.5678");
        screen.has(match postgres {
            true => "9007199254740993",
            false => "18446744073709551615",
        });
        screen.shot("data");

        // Text, a number, a choice and JSON.
        screen.cell(1, 1, count);
        screen.typed("Second");
        screen.press("tab");
        screen.typed("0.1000");
        screen.press("tab");
        screen.typed("77");
        screen.press("enter");
        screen.cell(1, 5, count);
        screen.press("enter");
        screen.shot("choices");
        screen.press("up enter");
        screen.cell(1, 6, count);
        screen.typed("{\"b\": 2.50}");
        screen.press("enter");
        screen.cell(0, 1, count);
        screen.press("backspace");
        screen.shot("edited");
        screen.press("mod-s");
        screen.wait_not("Apply");
        screen.shot("saved");
        let read = value("SELECT name, amount, big, mood, info FROM app_data ORDER BY id");
        println!("  {read}");
        for part in ["Second", "0.1000", "77", "happy", "2.5"] {
            assert!(read.contains(part), "no {part} in {read}");
        }
        assert!(!read.contains("first"));

        // A new and a deleted row.
        screen.click("Add row");
        screen.cell(0, 1, count);
        screen.typed("third");
        screen.press("enter");
        screen.right_click("Second");
        screen.click("Delete row");
        screen.press("mod-s");
        screen.wait("2 changes successfully applied");
        screen.later();
        screen.has("third");
        screen.has_not("Second");

        // What the server refuses.
        screen.cell(0, 6, count);
        screen.press("right right right enter mod-a");
        screen.typed("never");
        screen.press("enter mod-s");
        screen.wait_status("never");
        screen.shot("refused");
        screen.click("Discard");
        screen.later();

        // Filters and other tables.
        screen.fill("filter-text", "name = 'third'");
        screen.press("enter");
        screen.wait_not("12345678901234.5678");
        screen.fill("filter-text", "");
        screen.press("enter");
        screen.wait("12345678901234.5678");
        // The table is still scrolled to the right.
        screen.cell(0, 9, count);
        screen.press("mod-right");
        screen.cell(0, count - 1, count);
        screen.shot("end");
        screen.click_id(("open-key", count - 1));
        screen.wait("Rome");
        screen.has_not("Oslo");
        screen.click("Toggle Secondary Sidebar");
        screen.click("Toggle Primary Sidebar");
        screen.press("mod-w");
    }

    /// Keys of Redis are a table as well.
    fn keys(screen: &mut Screen) {
        screen.double_click_id(("entity", 0_usize));
        screen.wait("app:greeting");
        screen.shot("data");
        screen.right_click("hello");
        screen.shot("menu");
        screen.press("escape");
        screen.fill("filter-text", "nothing*");
        screen.press("enter");
        screen.wait_not("hello");
        screen.fill("filter-text", "app:*");
        screen.press("enter");
        screen.wait("hello");
        screen.click("hello");
        screen.press("enter mod-a");
        screen.typed("bye");
        screen.press("enter mod-s");
        screen.wait_not("Apply");
        screen.click("Refresh table");
        screen.wait("bye");
        screen.shot("saved");
    }

    /// Passes everything on to a server until it is dropped.
    struct Tunnel {
        port: u16,
        open: Arc<Mutex<Option<Vec<TcpStream>>>>,
    }

    impl Tunnel {
        fn new(to: u16, port: u16) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", port)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let open = Arc::new(Mutex::new(Some(Vec::new())));
            let shared = open.clone();
            std::thread::spawn(move || {
                for client in listener.incoming() {
                    let mut open = shared.lock().unwrap();
                    let Some(streams) = open.as_mut() else {
                        return;
                    };
                    let client = client.unwrap();
                    let server = TcpStream::connect(("127.0.0.1", to)).unwrap();
                    for (from, to) in [(&client, &server), (&server, &client)] {
                        let (mut from, mut to) =
                            (from.try_clone().unwrap(), to.try_clone().unwrap());
                        std::thread::spawn(move || std::io::copy(&mut from, &mut to));
                    }
                    streams.extend([client, server]);
                }
            });
            Self { port, open }
        }
    }

    impl Drop for Tunnel {
        fn drop(&mut self) {
            for stream in self.open.lock().unwrap().take().unwrap() {
                stream.shutdown(Shutdown::Both).ok();
            }
            // Ends the thread, which closes the port.
            TcpStream::connect(("127.0.0.1", self.port)).ok();
        }
    }

    fn lost(name: &'static str, kind: &str, server: &Server, dir: &Path) {
        let tunnel = Tunnel::new(server.port, 0);
        let port = tunnel.port;
        let mut screen = Screen::open(name, dir);
        new_connection(&mut screen, kind);
        screen.fill("host", "127.0.0.1");
        screen.fill("port", &port.to_string());
        screen.fill("user", server.user);
        screen.fill("password", server.password);
        screen.fill("database", server.database);
        screen.click_id("connect");
        screen.wait("app_customers");
        screen.click("Search tables, views and queries");
        screen.typed("app_customers");
        screen.press("enter");
        screen.wait("Oslo");
        screen.click("Oslo");
        screen.typed("Pisa");
        screen.press("enter");
        drop(tunnel);
        screen.press("mod-s");
        screen.wait("Lost Connection");
        screen.shot("dialog");
        screen.click("Reconnect");
        screen.wait("Reconnection failed. Would you like to try again?");
        screen.later();
        let _tunnel = Tunnel::new(server.port, port);
        screen.click_id("connection-menu");
        screen.click("Reconnect");
        screen.wait("Connected");
        screen.wait("app_customers");
        // The change was not saved, and can be saved now.
        screen.has("Pisa");
        screen.later();
        screen.press("mod-s");
        screen.wait_not("Apply");
        screen.shot("again");
        // For the next run.
        screen.click("Pisa");
        screen.typed("Oslo");
        screen.press("enter mod-s");
        screen.wait_not("Apply");
    }

    /// A transaction that is left open ends on its own.
    fn forgotten(server: &Server, dir: &Path) {
        let settings =
            "[db.postgres]\nmanualTransactionTimeout = 4000\nautoRollbackWarningWindow = 2500\n";
        std::fs::write(dir.join("user.config.ini"), settings).unwrap();
        let mut screen = Screen::open("forgotten", dir);
        new_connection(&mut screen, "PostgreSQL");
        screen.fill("host", "127.0.0.1");
        screen.fill("port", &server.port.to_string());
        screen.fill("user", server.user);
        screen.fill("password", server.password);
        screen.fill("database", server.database);
        screen.click_id("connect");
        screen.wait("app_customers");
        screen.click_id("page-query");
        screen.write("begin; select 1 as one");
        screen.press("mod-enter");
        screen.wait("Transaction active");
        let start = Instant::now();
        let mut warned = false;
        while screen.shows("Transaction active") {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(200));
            screen.cx.advance_clock(Duration::from_secs(1));
            screen.cx.run_until_parked();
            if !warned && screen.shows("Keep Alive") {
                warned = true;
                screen.shot("warning");
            }
        }
        assert!(warned && start.elapsed() > Duration::from_secs(3));
    }

    pub fn run() {
        let args: Vec<_> = std::env::args().skip(1).collect();
        let ignored = args.iter().any(|arg| arg == "--ignored");
        let all = args.iter().any(|arg| arg == "--include-ignored");
        let names: Vec<_> = args.iter().filter(|arg| !arg.starts_with('-')).collect();
        type Test = Box<dyn Fn(&Path)>;
        let mut tests: Vec<(&str, Test)> = Vec::new();
        if !ignored {
            tests.push(("first", Box::new(first)));
            tests.push(("start", Box::new(start)));
            tests.push(("sqlite", Box::new(sqlite)));
            tests.push(("table", Box::new(table)));
            tests.push(("many", Box::new(many)));
            tests.push(("query", Box::new(query)));
            tests.push(("structure", Box::new(structure)));
            tests.push(("exports", Box::new(exports)));
            tests.push(("imports", Box::new(imports)));
            tests.push(("backups", Box::new(backups)));
            tests.push(("diagram", Box::new(diagram)));
            tests.push(("dialogs", Box::new(dialogs)));
            tests.push(("pin", Box::new(pin)));
            tests.push(("compare", Box::new(compare)));
        }
        if ignored || all {
            let [(_, postgres), (_, mysql), ..] = SERVERS;
            for (name, settings) in SERVERS {
                tests.push((name, Box::new(move |dir| server(name, &settings, dir))));
            }
            #[cfg(unix)]
            for (name, server) in ["pg-tools", "my-tools", "maria-tools"]
                .into_iter()
                .zip(SERVERS)
            {
                let (_, server) = server;
                tests.push((name, Box::new(move |dir| server_tools(name, &server, dir))));
            }
            // After the others, whose tables they show.
            tests.push((
                "lost-pg",
                Box::new(move |dir| lost("lost-pg", "PostgreSQL", &postgres, dir)),
            ));
            tests.push(("forgotten", Box::new(|dir| forgotten(&SERVERS[0].1, dir))));
            tests.push((
                "lost-my",
                Box::new(move |dir| lost("lost-my", "MySQL", &mysql, dir)),
            ));
        }
        let mut failed = Vec::new();
        for (name, test) in tests {
            if !names.is_empty() && !names.iter().any(|part| name.contains(part.as_str())) {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let start = Instant::now();
            let result = catch_unwind(AssertUnwindSafe(|| test(dir.path())));
            let word = if result.is_ok() { "ok  " } else { "FAIL" };
            println!("{word} {name} ({} ms)", start.elapsed().as_millis());
            if result.is_err() {
                failed.push(name);
            }
        }
        assert!(failed.is_empty(), "failed: {failed:?}");
    }
}
