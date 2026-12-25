//! Drives the real screen with real mouse and key events, and renders it with
//! Metal into images. Nothing appears on the desktop.
use gpui_kit::prelude::*;
use gpui_kit::*;
use gpui_kit::test::{TestEventExt as _, TestWindowExt as _};
use selisik_prototype::{
    grid::Value,
    screen::{Screen, Tab},
};
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Instant};

/// The result of a task that has already finished.
fn ready<T: 'static>(task: Task<T>) -> T {
    let mut task = std::pin::pin!(task);
    match task.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(out) => out,
        std::task::Poll::Pending => panic!("task has not finished"),
    }
}

struct App {
    cx: HeadlessAppContext,
    window: AnyWindowHandle,
    screen: Entity<Screen>,
}

impl App {
    fn open(tab: Tab, rows: usize, vim: bool) -> Self {
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(assets::Assets),
            platform::current_headless_renderer,
        );
        cx.update(selisik_prototype::init);
        let slot = Rc::new(RefCell::new(None));
        let out = slot.clone();
        let opening = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1280.), px(800.)),
                })),
                focus: true,
                show: false,
                ..Default::default()
            };
            open_window(options, cx, move |window, cx| {
                let screen = cx.new(|cx| Screen::new(tab, rows, vim, window, cx));
                *out.borrow_mut() = Some(screen.clone());
                screen
            })
        });
        cx.run_until_parked();
        let window = ready(opening).unwrap().0.into();
        let screen = slot.borrow_mut().take().unwrap();
        let mut app = Self { cx, window, screen };
        // The simulated window; carets are only painted while it is active.
        app.with(|w, _| w.activate_window());
        app.frame();
        app
    }

    fn with<R>(&mut self, f: impl FnOnce(&mut Window, &mut gpui_kit::App) -> R) -> R {
        let out = self.cx.update_window(self.window, |_, window, cx| f(window, cx)).unwrap();
        self.cx.run_until_parked();
        out
    }
    fn frame(&mut self) {
        self.with(|w, cx| w.render_frame(cx));
    }
    fn press(&mut self, keys: &str) {
        for key in keys.split(' ') {
            self.with(|w, cx| {
                w.press(key, cx);
            });
        }
    }
    fn typed(&mut self, text: &str) {
        self.with(|w, cx| {
            w.input(text, cx);
        });
    }
    fn down(&mut self, x: f32, y: f32) {
        self.with(|w, cx| w.pointer_down(point(px(x), px(y)), MouseButton::Left, cx));
    }
    fn drag(&mut self, x: f32, y: f32) {
        self.with(|w, cx| w.pointer_move(point(px(x), px(y)), Some(MouseButton::Left), cx));
    }
    fn up(&mut self, x: f32, y: f32) {
        self.with(|w, cx| w.pointer_up(point(px(x), px(y)), MouseButton::Left, cx));
    }
    fn data<R>(&mut self, f: impl FnOnce(&selisik_prototype::grid::Data) -> R) -> R {
        let screen = self.screen.clone();
        self.cx.update(|cx| f(screen.read(cx).grid.read(cx).table.read(cx).delegate()))
    }
    fn editor(&mut self) -> Entity<component::input::EditorState> {
        let screen = self.screen.clone();
        self.cx.update(|cx| screen.read(cx).editor.read(cx).state.clone())
    }
    fn sql(&mut self) -> String {
        let screen = self.screen.clone();
        self.cx.update(|cx| screen.read(cx).editor.read(cx).state.read(cx).value().to_string())
    }
    fn set_sql(&mut self, sql: &str, cursor: usize) {
        let state = self.editor();
        let sql = sql.to_string();
        self.with(|w, cx| {
            state.update(cx, |s, cx| {
                s.set_value(sql, w, cx);
                s.focus(w, cx);
                s.set_selected_range(cursor..cursor, cx);
            })
        });
        self.frame();
    }
    fn shot(&mut self, name: &str) {
        self.frame();
        let image = self.cx.capture_screenshot(self.window).expect("offscreen rendering");
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/screenshots");
        std::fs::create_dir_all(dir).unwrap();
        image.save(format!("{dir}/{name}.png")).unwrap();
    }
}

// Cell centers: sidebar 300, row numbers 40, tabs 34, toolbar 40, header 32.
const TOP: f32 = 40. + 33.6 + 40. + 32.;
fn y(row: usize) -> f32 {
    TOP + 30. * row as f32 + 15.
}
const ID: f32 = 400.;
const TITLE: f32 = 540.;
const TEXT: f32 = 800.;

fn grid_mouse() {
    let mut app = App::open(Tab::Table, 50_000, false);
    app.shot("table");
    app.down(TITLE, y(2));
    app.drag(TITLE, y(3));
    app.drag(TEXT, y(5));
    app.up(TEXT, y(5));
    assert_eq!(app.data(|d| d.range()), ((2, 1), (5, 2)));
    app.shot("table-range");
    app.press("secondary-c");
    let copied = app.cx.update(|cx| cx.read_from_clipboard()).unwrap().text().unwrap();
    assert_eq!(copied.lines().count(), 4);
    assert!(copied.lines().all(|l| l.matches('\t').count() == 1), "{copied}");
}

fn grid_resize() {
    let mut app = App::open(Tab::Table, 100, false);
    let edge = 300. + 40. + 125. + 190.;
    app.down(edge - 2., TOP - 16.);
    app.drag(edge + 40., TOP - 16.);
    app.drag(edge + 100., TOP - 16.);
    app.up(edge + 100., TOP - 16.);
    app.frame();
    app.down(edge + 50., y(0));
    app.up(edge + 50., y(0));
    assert_eq!(app.data(|d| d.head), (0, 1), "the title column grew over the old edge");
    app.shot("table-resized");
}

fn grid_keyboard() {
    let mut app = App::open(Tab::Table, 50_000, false);
    app.down(TITLE, y(0));
    app.up(TITLE, y(0));
    app.press("down down shift-right shift-down");
    assert_eq!(app.data(|d| d.range()), ((2, 1), (3, 2)));
    app.press("secondary-down");
    assert_eq!(app.data(|d| d.head), (49_999, 2));
    app.shot("table-end");
    app.press("secondary-a");
    assert_eq!(app.data(|d| d.range()), ((0, 0), (49_999, 11)));
}

fn grid_edit() {
    let mut app = App::open(Tab::Table, 50_000, false);
    app.down(TITLE, y(1));
    app.up(TITLE, y(1));
    app.press("enter");
    assert!(app.data(|d| d.is_editing()));
    app.typed("Édité 日本");
    app.shot("table-editing");
    app.press("enter");
    assert_eq!(app.data(|d| d.value((1, 1)).clone()), Value::Text("Édité 日本".into()));
    app.press("right enter");
    app.typed("dropped");
    app.press("escape");
    assert_eq!(app.data(|d| d.edits.len()), 1);
    // The primary key is read-only.
    app.down(ID, y(1));
    app.up(ID, y(1));
    app.press("enter");
    assert!(!app.data(|d| d.is_editing()));
    app.shot("table-edited");
}

fn editor_completion() {
    let mut app = App::open(Tab::Query, 1000, false);
    app.shot("query");
    app.set_sql("select f. from film f", 9);
    app.typed("ti");
    app.shot("query-completion");
    app.press("enter");
    assert_eq!(app.sql(), "select f.title from film f");
}

fn editor_multiple_cursors() {
    let mut app = App::open(Tab::Query, 1000, false);
    app.set_sql("a\nb\nc", 0);
    let state = app.editor();
    app.with(|_, cx| {
        state.update(cx, |s, cx| {
            s.add_selection(2..2, cx);
            s.add_selection(4..4, cx);
        })
    });
    app.typed("x.");
    assert_eq!(app.sql(), "x.a\nx.b\nx.c");
    app.shot("query-cursors");
}

fn editor_vim() {
    let mut app = App::open(Tab::Query, 1000, true);
    app.set_sql("select id\nfrom users\nwhere x", 0);
    app.press("j d d");
    assert_eq!(app.sql(), "select id\nwhere x");
    app.press("u");
    assert_eq!(app.sql(), "select id\nfrom users\nwhere x");
    app.press("ctrl-r");
    assert_eq!(app.sql(), "select id\nwhere x");
    app.press("g g w c i w");
    app.typed("name");
    app.press("escape");
    assert_eq!(app.sql(), "select name\nwhere x");
    app.press("shift-v");
    app.shot("query-vim");
    app.press("d");
    assert_eq!(app.sql(), "where x");
}

/// Time to lay out and paint one full frame while scrolling 50,000 rows.
fn grid_speed() {
    let mut app = App::open(Tab::Table, 50_000, false);
    let table = {
        let screen = app.screen.clone();
        app.cx.update(|cx| screen.read(cx).grid.read(cx).table.clone())
    };
    let mut times: Vec<f64> = (0..200)
        .map(|i| {
            let row = i * 241 % 50_000;
            let start = Instant::now();
            app.with(|w, cx| {
                table.update(cx, |t, cx| t.scroll_to_row(row, cx));
                w.render_frame(cx);
            });
            start.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("    frame median {:.2} ms, p95 {:.2} ms", times[100], times[190]);
}

/// Time from a key press to a painted frame, in a 5,000-line script.
fn editor_speed() {
    let mut app = App::open(Tab::Query, 1000, false);
    let sql = selisik_prototype::data::SQL.repeat(450);
    app.set_sql(&sql, sql.len() / 2);
    let mut times: Vec<f64> = (0..100)
        .map(|_| {
            let start = Instant::now();
            app.typed("x");
            app.frame();
            start.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!("    key press median {:.2} ms, p95 {:.2} ms", times[50], times[95]);
}

/// Process start to first painted frame, and memory with 50,000 rows open.
fn startup() {
    let start = Instant::now();
    let mut app = App::open(Tab::Table, 50_000, false);
    app.cx.capture_screenshot(app.window).unwrap();
    let ms = start.elapsed().as_secs_f64() * 1000.;
    let pid = std::process::id().to_string();
    let ps = std::process::Command::new("ps").args(["-o", "rss=", "-p", &pid]).output().unwrap();
    let kb: f64 = String::from_utf8(ps.stdout).unwrap().trim().parse().unwrap();
    println!("    first frame {ms:.0} ms, memory {:.0} MB", kb / 1024.);
}

fn main() {
    let only = std::env::args().skip(1).find(|a| !a.starts_with('-'));
    let tests: [(&str, fn()); 10] = [
        ("grid_mouse", grid_mouse),
        ("grid_resize", grid_resize),
        ("startup", startup),
        ("editor_speed", editor_speed),
        ("grid_keyboard", grid_keyboard),
        ("grid_edit", grid_edit),
        ("editor_completion", editor_completion),
        ("editor_multiple_cursors", editor_multiple_cursors),
        ("editor_vim", editor_vim),
        ("grid_speed", grid_speed),
    ];
    let mut failed = 0;
    for (name, test) in tests {
        if only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            continue;
        }
        let ok = std::panic::catch_unwind(test).is_ok();
        println!("{} {name}", if ok { "ok  " } else { "FAIL" });
        failed += usize::from(!ok);
    }
    std::process::exit(i32::from(failed > 0));
}
