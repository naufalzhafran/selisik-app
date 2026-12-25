//! Saves a diagram as an image.

use crate::Workspace;
use crate::diagram::{Curve, FONT, Graph, HEADER, Mark, ROW};
use crate::overlay::{Dialog, Run};
use crate::tools::{note, output_folder, remember_folder};
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_ui::controls::*;
use selisik_ui::{Theme, icons, theme};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// Around the tables.
const MARGIN: f32 = 40.;
/// The most pixels an image can have. This takes 400 MB of memory.
const MAX_PIXELS: f32 = 100_000_000.;
const FONTS: &str = "Helvetica Neue, Helvetica, Segoe UI, Arial, Noto Sans, DejaVu Sans, \
                     Liberation Sans, sans-serif";

/// The colors of a diagram.
#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub background: Hsla,
    pub dots: Hsla,
    pub frame: Hsla,
    pub table: Hsla,
    pub stripe: Hsla,
    pub text: Hsla,
    pub light: Hsla,
    pub primary: Hsla,
    pub foreign: Hsla,
    edge: Hsla,
    pub near: Hsla,
    pub selected: Hsla,
}

impl Colors {
    pub fn of(theme: &Theme) -> Self {
        let palette = &theme.palette;
        let gray = |step: usize| Hsla::from(palette.gray.solid(step));
        Self {
            background: theme.background.into(),
            dots: gray(6),
            frame: gray(6),
            table: gray(3),
            stripe: gray(2),
            text: gray(12),
            light: gray(9),
            primary: palette.orange.solid(9).into(),
            foreign: palette.primary.solid(9).into(),
            edge: gray(7),
            near: gray(10),
            selected: palette.primary.solid(9).into(),
        }
    }

    pub fn line(&self, mark: Mark) -> Hsla {
        match mark {
            Mark::None => self.edge,
            Mark::Near => self.near,
            Mark::Selected => self.selected,
        }
    }
}

fn hex(color: Hsla) -> String {
    let color = Rgba::from(color);
    let part = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        part(color.r),
        part(color.g),
        part(color.b)
    )
}

fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for letter in text.chars() {
        match letter {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            // Not allowed in XML.
            letter if letter.is_control() => escaped.push(' '),
            letter => escaped.push(letter),
        }
    }
    escaped
}

/// The diagram as SVG, and its size.
fn svg(graph: &Graph, colors: &Colors) -> Option<(String, Size<f32>)> {
    let bounds = graph.bounds()?;
    let curves = graph.curves();
    // Lines can go around the tables.
    let ends = curves
        .iter()
        .flat_map(|(_, curve)| [curve.from, curve.bend[0], curve.bend[1], curve.to]);
    let (mut start, mut end) = (bounds.origin, bounds.bottom_right());
    for at in ends {
        start = point(start.x.min(at.x), start.y.min(at.y));
        end = point(end.x.max(at.x), end.y.max(at.y));
    }
    start = point(start.x - MARGIN, start.y - MARGIN);
    let area = size(end.x - start.x + MARGIN, end.y - start.y + MARGIN);
    let mut out = String::new();
    // Writing to a string cannot fail.
    let _ = write!(
        out,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="{x} {y} {w} {h}" font-family="{FONTS}" font-size="{FONT}"><rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"/>"#,
        x = start.x,
        y = start.y,
        w = area.width,
        h = area.height,
        fill = hex(colors.background),
    );
    for (name, frame) in graph.frames() {
        let (x, y) = (frame.origin.x, frame.origin.y);
        let _ = write!(
            out,
            r#"<rect x="{x}" y="{y}" width="{}" height="{}" rx="6" fill="none" stroke="{}" stroke-width="2" stroke-dasharray="6 4"/>"#,
            frame.size.width,
            frame.size.height,
            hex(colors.frame),
        );
        symbol(&mut out, icons::FOLDER, (x, y - 8.), 15., colors.light);
        text(&mut out, name, (x + 21., y - 9.), "bold", colors.text);
    }
    for (_, curve) in &curves {
        line(&mut out, curve, colors);
    }
    for (index, (_, node)) in graph.visible().enumerate() {
        let (x, y, width) = (node.at.x, node.at.y, node.width);
        let height = node.height(graph.all_columns);
        // Cuts off the corners of the stripes.
        let _ = write!(
            out,
            r#"<clipPath id="t{index}"><rect x="{x}" y="{y}" width="{width}" height="{height}" rx="6"/></clipPath><g clip-path="url(#t{index})"><rect x="{x}" y="{y}" width="{width}" height="{height}" fill="{}"/>"#,
            hex(colors.table),
        );
        symbol(
            &mut out,
            icons::GRID_ON,
            (x + 12., y + HEADER / 2. + 8.5),
            17.,
            colors.selected,
        );
        let title = (x + 36., y + HEADER / 2. + 5.);
        text(&mut out, &node.table.name, title, "bold", colors.text);
        for (row, column) in node.shown(graph.all_columns).enumerate() {
            let top = y + HEADER + ROW * row as f32;
            if row % 2 == 0 {
                let _ = write!(
                    out,
                    r#"<rect x="{x}" y="{top}" width="{width}" height="{ROW}" fill="{}"/>"#,
                    hex(colors.stripe),
                );
            }
            let base = top + ROW / 2. + 5.;
            if column.primary || column.foreign {
                let color = if column.foreign {
                    colors.foreign
                } else {
                    colors.primary
                };
                symbol(&mut out, icons::VPN_KEY, (x + 12., base + 3.5), 17., color);
            }
            text(
                &mut out,
                &column.name,
                (x + 36., base),
                "normal",
                colors.text,
            );
            let _ = write!(
                out,
                r#"<text x="{}" y="{base}" text-anchor="end" fill="{}">{}</text>"#,
                x + width - 14.,
                hex(colors.light),
                escape(&column.data_type),
            );
        }
        out.push_str("</g>");
    }
    out.push_str("</svg>");
    Some((out, area))
}

fn text(out: &mut String, text: &str, (x, y): (f32, f32), weight: &str, color: Hsla) {
    let (color, text) = (hex(color), escape(text));
    let _ = write!(
        out,
        r#"<text x="{x}" y="{y}" font-weight="{weight}" fill="{color}">{text}</text>"#
    );
}

fn symbol(out: &mut String, glyph: char, (x, y): (f32, f32), size: f32, color: Hsla) {
    let (font, color) = (icons::FILLED, hex(color));
    let _ = write!(
        out,
        r#"<text x="{x}" y="{y}" font-family="{font}" font-size="{size}" fill="{color}">{glyph}</text>"#
    );
}

fn line(out: &mut String, curve: &Curve, colors: &Colors) {
    let [one, two] = curve.bend;
    let mut path = format!(
        "M{} {}C{} {} {} {} {} {}",
        curve.from.x, curve.from.y, one.x, one.y, two.x, two.y, curve.to.x, curve.to.y
    );
    for [from, to] in curve.markers() {
        let _ = write!(path, "M{} {}L{} {}", from.x, from.y, to.x, to.y);
    }
    let color = hex(colors.line(curve.state));
    let _ = write!(
        out,
        r#"<path d="{path}" fill="none" stroke="{color}" stroke-width="2" stroke-linecap="round"/>"#
    );
}

/// Draws SVG into the bytes of a PNG file.
fn png(svg: &str, scale: f32) -> Result<Vec<u8>, String> {
    let mut options = resvg::usvg::Options::default();
    let fonts = options.fontdb_mut();
    fonts.load_system_fonts();
    for font in selisik_ui::icon_fonts() {
        fonts.load_font_data(font.into_owned());
    }
    let tree = resvg::usvg::Tree::from_str(svg, &options).map_err(|error| error.to_string())?;
    let size = tree.size();
    let (width, height) = (size.width() * scale, size.height() * scale);
    let pixels = resvg::tiny_skia::Pixmap::new(width.ceil() as u32, height.ceil() as u32);
    let mut pixels = pixels.ok_or("The image is too big")?;
    let scale = resvg::tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, scale, &mut pixels.as_mut());
    pixels.encode_png().map_err(|error| error.to_string())
}

/// The dialog that exports a diagram.
pub(crate) struct PictureForm {
    svg: Arc<str>,
    size: Size<f32>,
    scale: f32,
    /// A small one that is shown.
    preview: Option<Arc<Image>>,
    /// Whether an image is being made.
    busy: bool,
    error: Option<String>,
}

impl PictureForm {
    /// `None` if there is nothing to show.
    pub fn new(graph: &Graph, colors: &Colors) -> Option<Self> {
        let (svg, size) = svg(graph, colors)?;
        Some(Self {
            svg: svg.into(),
            size,
            scale: 1.,
            preview: None,
            busy: false,
            error: None,
        })
    }

    fn fits(&self, scale: f32) -> bool {
        self.size.width * self.size.height * scale * scale <= MAX_PIXELS
    }
}

impl Workspace {
    fn picture(&mut self) -> Option<&mut PictureForm> {
        match &mut self.dialog {
            Some(Dialog::Picture(form)) => Some(form),
            _ => None,
        }
    }

    /// Makes the image and gives it to `then`.
    fn make_picture(
        &mut self,
        scale: f32,
        then: impl FnOnce(&mut Self, Vec<u8>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.picture().filter(|form| !form.busy) else {
            return;
        };
        (form.busy, form.error) = (true, None);
        let svg = form.svg.clone();
        let work = async move {
            let drawn = tokio::task::spawn_blocking(move || png(&svg, scale)).await;
            drawn.map_err(|error| error.to_string())?
        };
        let done = move |this: &mut Self, result, window: &mut Window, cx: &mut Context<Self>| {
            // The dialog may be closed by now.
            let Some(form) = this.picture() else {
                return;
            };
            form.busy = false;
            match result {
                Ok(bytes) => then(this, bytes, window, cx),
                Err(error) => form.error = Some(error),
            }
        };
        self.run(work, done, window, cx);
        cx.notify();
    }

    /// Draws the preview.
    pub(crate) fn draw_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.picture() else {
            return;
        };
        let scale = (900. / form.size.width)
            .min(560. / form.size.height)
            .min(2.);
        let show = |this: &mut Self, bytes, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(form) = this.picture() {
                form.preview = Some(Arc::new(Image::from_bytes(ImageFormat::Png, bytes)));
            }
            cx.notify();
        };
        self.make_picture(scale, show, window, cx);
    }

    fn copy_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scale) = self.picture().map(|form| form.scale) else {
            return;
        };
        let copy = |this: &mut Self, bytes, window: &mut Window, cx: &mut Context<Self>| {
            let image = Image::from_bytes(ImageFormat::Png, bytes);
            cx.write_to_clipboard(ClipboardItem::new_image(&image));
            this.toast(Tone::Success, "Copied to the clipboard", window, cx);
        };
        self.make_picture(scale, copy, window, cx);
    }

    pub(crate) fn save_picture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scale) = self.picture().map(|form| form.scale) else {
            return;
        };
        let folder = PathBuf::from(output_folder(cx));
        let path = cx.prompt_for_new_path(&folder, Some("schema-diagram.png"));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(path))) = path.await {
                this.update_in(cx, |this, window, cx| {
                    this.write_picture(scale, path, window, cx);
                })
                .ok();
            }
        })
        .detach();
    }

    fn write_picture(
        &mut self,
        scale: f32,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let write =
            move |this: &mut Self, bytes: Vec<u8>, window: &mut Window, cx: &mut Context<Self>| {
                if let Err(error) = std::fs::write(&path, bytes) {
                    if let Some(form) = this.picture() {
                        form.error = Some(error.to_string());
                    }
                    return;
                }
                if let Some(folder) = path.parent() {
                    remember_folder(folder, cx);
                }
                this.close_dialog(window, cx);
                let show: Run = Rc::new(move |_, _, cx| cx.reveal_path(&path));
                this.toast_with(
                    Tone::Success,
                    "Diagram exported",
                    vec![("Show", show)],
                    window,
                    cx,
                );
            };
        self.make_picture(scale, write, window, cx);
    }

    pub(crate) fn render_picture(
        &self,
        form: &PictureForm,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let preview = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .h(z(280.))
            .rounded(z(8.))
            .overflow_hidden()
            .bg(Hsla::from(theme(cx).palette.gray.solid(3)));
        let preview = match &form.preview {
            Some(image) => preview
                .id("picture-preview")
                .aria_label("Diagram image")
                .child(
                    img(image.clone())
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .seen(),
            None => preview
                .child(
                    div()
                        .w(z(200.))
                        .child(progress_bar("picture-progress", None, cx)),
                )
                .into_any_element(),
        };
        let scales = [(1., "1x"), (2., "2x"), (4., "4x")].map(|(scale, name)| {
            let kind = match form.scale == scale {
                true => ButtonKind::Primary,
                false => ButtonKind::Flat,
            };
            let fits = form.fits(scale);
            small(button(name, name, kind, cx))
                .when(!fits, |this| {
                    this.opacity(0.5)
                        .tooltip(tooltip("The image would be too big"))
                })
                .when(fits, |this| {
                    this.on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(form) = this.picture() {
                            form.scale = scale;
                        }
                        cx.notify();
                    }))
                })
                .seen()
        });
        let (width, height) = (form.size.width * form.scale, form.size.height * form.scale);
        let mut body = vec![
            div().child("Preview").into_any_element(),
            preview,
            div().mt(r(0.6)).child("Scale").into_any_element(),
            note("Adjust the size of the exported image", cx).into_any_element(),
            div()
                .flex()
                .items_center()
                .gap(r(0.4))
                .children(scales)
                .child(note(format!("{width:.0} × {height:.0}"), cx).ml(r(0.4)))
                .into_any_element(),
        ];
        if let Some(error) = &form.error {
            body.push(error_box("picture-error", error.clone(), cx));
        }
        let off = form.busy || !form.fits(form.scale);
        let copy = icon_text_button(
            "picture-copy",
            icons::CONTENT_COPY,
            "Copy to clipboard",
            ButtonKind::Primary,
            cx,
        )
        .when(off, |this| this.opacity(0.5))
        .when(!off, |this| {
            this.on_click(cx.listener(|this, _, window, cx| this.copy_picture(window, cx)))
        })
        .seen();
        let save = icon_text_button(
            "picture-save",
            icons::DOWNLOAD,
            "Export as PNG",
            ButtonKind::Primary,
            cx,
        )
        .when(off, |this| this.opacity(0.5))
        .when(!off, |this| {
            this.on_click(cx.listener(|this, _, window, cx| this.save_picture(window, cx)))
        })
        .seen();
        let close = button("dialog-cancel", "Close", ButtonKind::Flat, cx)
            .on_click(cx.listener(|this, _, window, cx| this.close_dialog(window, cx)))
            .seen();
        (body, vec![close, copy, save])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram::tests::graph;
    use core::prelude::v1::test;

    #[test]
    fn draws_pictures() {
        let gray = Hsla::from(rgb(0x808080));
        let mut graph = graph();
        graph.nodes[1].table.schema = Some("a & b".into());
        graph.all_columns = true;
        let colors = Colors {
            background: white(),
            dots: gray,
            frame: gray,
            table: gray,
            stripe: gray,
            text: black(),
            light: gray,
            primary: gray,
            foreign: gray,
            edge: gray,
            near: gray,
            selected: gray,
        };
        let form = PictureForm::new(&graph, &colors).unwrap();
        assert!(form.svg.contains("name &lt;b&gt;") && form.svg.contains("a &amp; b"));
        let bytes = png(&form.svg, 0.5).unwrap();
        let image = image::load_from_memory(&bytes).unwrap().to_rgb8();
        assert!((image.width() as f32 - form.size.width / 2.).abs() <= 1.);
        assert_eq!(image.get_pixel(0, 0).0, [255; 3]);
        assert!(image.pixels().any(|pixel| pixel.0[0] < 60), "has text");
        assert!(form.fits(1.) && !form.fits(100.));
        assert!(PictureForm::new(&Graph::default(), &colors).is_none());
    }
}
