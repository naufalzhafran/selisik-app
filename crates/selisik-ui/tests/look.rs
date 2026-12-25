//! Draws each theme's main colors and all icons into one image, offscreen, in
//! `target/look/`. No window opens. Fails if an icon draws nothing,
//! or two draw the same, which is how a missing font shows.

#[cfg(not(windows))]
fn main() {
    sheet::run();
}

/// GPUI has no offscreen renderer for Windows yet.
#[cfg(windows)]
fn main() {}

#[cfg(not(windows))]
mod sheet {
    use gpui_kit::prelude::*;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::*;
    use selisik_ui::{Assets, Color, ThemeId, icons, metrics, theme};
    use std::sync::Arc;

    const WIDTH: f32 = 880.;
    const HEIGHT: f32 = 420.;
    const CELL: f32 = 40.;
    const COLUMNS: usize = 22;
    const ICONS_TOP: f32 = 180.;

    fn glyphs() -> Vec<(&'static str, char)> {
        use icons::*;
        let shared = [
            ADD, CHECK, CLOSE, DELETE, EDIT, FOLDER, HISTORY, SETTINGS, STORAGE, TAG,
        ];
        let mut glyphs: Vec<_> = shared.map(|icon| (FILLED, icon)).into();
        glyphs.extend(shared.map(|icon| (OUTLINED, icon)));
        glyphs
    }

    fn images() -> Vec<&'static str> {
        let databases = ["postgresql", "mysql", "mariadb", "sqlite", "redis"];
        let mut images: Vec<_> = databases
            .iter()
            .filter_map(|k| icons::database(k))
            .collect();
        for left in [true, false] {
            images.extend([false, true].map(|open| icons::sidebar_button(left, open)));
        }
        images.extend([
            icons::PIN,
            icons::PIN_OUTLINE,
            icons::BACKUP,
            icons::DATABASE,
            icons::GITHUB,
        ]);
        images
    }

    struct Sheet;

    impl Render for Sheet {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let theme = theme(cx);
            let hsla = |color: Color| Hsla::from(color);
            let palette = &theme.palette;
            let scales = [
                &palette.gray,
                &palette.primary,
                &palette.red,
                &palette.orange,
                &palette.yellow,
                &palette.green,
                &palette.blue,
                &palette.purple,
                &palette.pink,
            ];
            let sql = [
                ("SELECT ", theme.editor_keyword_fg),
                ("name", theme.editor_name_fg),
                (", ", theme.editor_punctuation_fg),
                ("42", theme.editor_number_fg),
                (" FROM ", theme.editor_keyword_fg),
                ("orders", theme.editor_name_fg),
                (" WHERE ", theme.editor_keyword_fg),
                ("city = ", theme.editor_name_fg),
                ("'Oslo'", theme.editor_string_fg),
                (" -- note", theme.editor_comment_fg),
            ];
            let cell = || {
                div()
                    .size(px(CELL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(24.))
            };
            div()
                .size_full()
                .bg(hsla(theme.app_bg))
                .text_color(hsla(theme.app_fg))
                .text_size(metrics::FONT_SIZE)
                .child(
                    div()
                        .h(px(ICONS_TOP))
                        .flex()
                        .gap(px(20.))
                        .p(px(10.))
                        .child(div().children(scales.map(|scale| {
                            div().flex().children((1..=12).map(|step| {
                                div().w(px(24.)).h(px(16.)).bg(hsla(scale.solid(step)))
                            }))
                        })))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex()
                                        .p(px(8.))
                                        .bg(hsla(theme.editor_bg))
                                        .font_family("monospace")
                                        .children(sql.map(|(text, color)| {
                                            div().text_color(hsla(color)).child(text)
                                        })),
                                )
                                .child(
                                    div()
                                        .p(px(8.))
                                        .rounded(metrics::RADIUS_PANEL)
                                        .bg(hsla(theme.panel_bg))
                                        .text_color(hsla(theme.panel_fg))
                                        .child("Panel"),
                                )
                                .child(
                                    div()
                                        .p(px(8.))
                                        .rounded(metrics::RADIUS_PANEL)
                                        .bg(hsla(theme.btn_primary_bg))
                                        .text_color(hsla(theme.btn_primary_fg))
                                        .child("Button"),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .children(
                            glyphs().into_iter().map(|(font, icon)| {
                                cell().font_family(font).child(icon.to_string())
                            }),
                        )
                        .children(images().into_iter().map(|path| {
                            cell().child(
                                svg()
                                    .path(path)
                                    .size(px(24.))
                                    .text_color(hsla(theme.app_fg)),
                            )
                        }))
                        .child(cell().child(img(icons::LOGO).size(px(24.)))),
                )
        }
    }

    /// The result of a task that has already finished.
    fn ready<T: 'static>(task: Task<T>) -> T {
        let mut task = std::pin::pin!(task);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match task.as_mut().poll(&mut context) {
            std::task::Poll::Ready(result) => result,
            std::task::Poll::Pending => panic!("the window has not opened"),
        }
    }

    pub fn run() {
        let mut cx = HeadlessAppContext::with_platform(
            platform::current_platform(true).text_system(),
            Arc::new(Assets),
            platform::current_headless_renderer,
        );
        cx.update(|cx| {
            gpui_kit::init(cx);
            selisik_ui::init(cx).expect("the icon fonts load");
        });
        let opening = cx.update(|cx| {
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(WIDTH), px(HEIGHT)),
                })),
                show: false,
                ..Default::default()
            };
            open_window(options, cx, |_, cx| cx.new(|_| Sheet))
        });
        cx.run_until_parked();
        let window: AnyWindowHandle = ready(opening).unwrap().0;

        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/look");
        std::fs::create_dir_all(&dir).unwrap();
        for id in ThemeId::ALL {
            for dark in [false, true] {
                cx.update_window(window, |_, window, cx| {
                    selisik_ui::set_theme(id, dark, cx);
                    window.refresh();
                    window.render_frame(cx);
                })
                .unwrap();
                cx.run_until_parked();
                let image = cx.capture_screenshot(window).expect("offscreen rendering");
                let mode = if dark { "dark" } else { "light" };
                image
                    .save(dir.join(format!("{}-{mode}.png", id.id())))
                    .unwrap();

                let scale = image.width() as f32 / WIDTH;
                let background = *image.get_pixel(image.width() - 2, 2);
                let cell = |index: usize| -> Vec<_> {
                    let left = ((index % COLUMNS) as f32 * CELL * scale) as u32;
                    let top = ((ICONS_TOP + (index / COLUMNS) as f32 * CELL) * scale) as u32;
                    let size = (CELL * scale) as u32;
                    let pixels = (0..size).flat_map(|y| (0..size).map(move |x| (x, y)));
                    pixels
                        .map(|(x, y)| *image.get_pixel(left + x, top + y))
                        .collect()
                };
                // Some icons look the same filled and outlined.
                let fonts = glyphs().len();
                let groups = [
                    0..fonts / 2,
                    fonts / 2..fonts,
                    fonts..fonts + images().len(),
                ];
                for group in groups {
                    let cells: Vec<_> = group.map(cell).collect();
                    for (index, icon) in cells.iter().enumerate() {
                        let name = format!("icon {index} in {} {mode}", id.id());
                        assert!(icon.iter().any(|p| *p != background), "{name} is blank");
                        assert!(!cells[..index].contains(icon), "{name} is not distinct");
                    }
                }
            }
        }
        println!("Images: {}", dir.display());
    }
}
