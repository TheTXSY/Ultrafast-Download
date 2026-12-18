//! Passive vector previews. Only render bounded self-contained shapes. No
//! system font registration, hinting program, script host or URI resolution.
use super::{Part, UNSUPPORTED};
use anyhow::{Context, Result, ensure};
use image::{DynamicImage, RgbaImage};
use resvg::{
    tiny_skia::{self as sk, Pixmap, Transform},
    usvg,
};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

fn image(pixmap: Pixmap) -> Result<DynamicImage> {
    Ok(DynamicImage::ImageRgba8(
        RgbaImage::from_raw(pixmap.width(), pixmap.height(), pixmap.take_demultiplied())
            .context(UNSUPPORTED)?,
    ))
}

fn shapes(bytes: &[u8]) -> Option<roxmltree::Document<'_>> {
    if bytes.len() > 1024 * 1024 {
        return None;
    }
    let xml = std::str::from_utf8(bytes).ok()?;
    if !xml.contains("<svg") {
        return None;
    }
    let doc = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 12_000,
            ..Default::default()
        },
    )
    .ok()?;
    if doc.root_element().tag_name().name() != "svg" {
        return None;
    }
    for n in doc.descendants().filter(|n| n.is_element()) {
        // Fall back to source text for active or dependent content, references
        // that could multiply work, and typography that needs an external font.
        if n.ancestors().take(33).count() > 32
            || !matches!(
                n.tag_name().name(),
                "svg"
                    | "g"
                    | "defs"
                    | "path"
                    | "rect"
                    | "circle"
                    | "ellipse"
                    | "polygon"
                    | "polyline"
                    | "line"
                    | "title"
                    | "desc"
                    | "metadata"
                    | "linearGradient"
                    | "radialGradient"
                    | "stop"
                    | "clipPath"
                    | "style"
            )
            || n.attributes()
                .any(|a| a.name().starts_with("on") || a.name() == "href")
        {
            return None;
        }
    }
    Some(doc)
}

pub(super) fn is_svg(bytes: &[u8]) -> bool {
    shapes(bytes).is_some()
}

pub(super) fn svg(bytes: &[u8]) -> Result<DynamicImage> {
    let doc = shapes(bytes).context(UNSUPPORTED)?;
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &options).context(UNSUPPORTED)?;
    ensure!(!tree.root().children().is_empty(), UNSUPPORTED);
    let size = tree.size();
    let scale = 2048. / size.width().max(size.height());
    ensure!(
        scale.is_finite() && (0.0001..=4096.).contains(&scale),
        UNSUPPORTED
    );
    let w = (size.width() * scale).round().clamp(1., 2048.) as u32;
    let h = (size.height() * scale).round().clamp(1., 2048.) as u32;
    let mut pixmap = Pixmap::new(w, h).context(UNSUPPORTED)?;
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    image(pixmap)
}

pub(super) fn is_font(bytes: &[u8]) -> bool {
    #[cfg(windows)]
    if super::system::is_webfont(bytes) {
        return true;
    }
    matches!(bytes.get(..4), Some(b"OTTO" | b"\0\x01\0\0" | b"ttcf"))
        && Face::parse(bytes, 0).is_ok()
}

pub(super) fn faces(bytes: &[u8]) -> Result<Vec<(String, Part)>> {
    let count = ttf_parser::fonts_in_collection(bytes).unwrap_or(1);
    ensure!((1..=64).contains(&count), UNSUPPORTED);
    Ok((0..count).map(|i| (String::new(), Part::Font(i))).collect())
}

#[derive(Default)]
struct Outline {
    path: sk::PathBuilder,
    steps: u32,
}
impl Outline {
    fn point(&mut self) -> bool {
        self.steps = self.steps.saturating_add(1);
        self.steps <= 16_384
    }
}
impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        if self.point() {
            self.path.move_to(x, y);
        }
    }
    fn line_to(&mut self, x: f32, y: f32) {
        if self.point() {
            self.path.line_to(x, y);
        }
    }
    fn quad_to(&mut self, x: f32, y: f32, a: f32, b: f32) {
        if self.point() {
            self.path.quad_to(x, y, a, b);
        }
    }
    fn curve_to(&mut self, x: f32, y: f32, a: f32, b: f32, c: f32, d: f32) {
        if self.point() {
            self.path.cubic_to(x, y, a, b, c, d);
        }
    }
    fn close(&mut self) {
        if self.point() {
            self.path.close();
        }
    }
}

pub(super) fn font(bytes: &[u8], index: u32) -> Result<DynamicImage> {
    #[cfg(windows)]
    let unpacked = if super::system::is_webfont(bytes) {
        Some(super::system::unpack_font(bytes)?)
    } else {
        None
    };
    #[cfg(windows)]
    let bytes = unpacked.as_deref().unwrap_or(bytes);
    let face = Face::parse(bytes, index).map_err(|_| anyhow::anyhow!(UNSUPPORTED))?;
    let mut pixmap = Pixmap::new(1800, 900).context(UNSUPPORTED)?;
    let mut paint = sk::Paint::default();
    paint.set_color_rgba8(29, 54, 54, 255);
    let em = f32::from(face.units_per_em());
    let mut strokes = 0;
    let mut ink = false;
    let mut glyph = |id: GlyphId, x: f32, y: f32, s: f32| -> Result<()> {
        let mut outline = Outline::default();
        face.outline_glyph(id, &mut outline);
        strokes += outline.steps;
        ensure!(outline.steps <= 16_384 && strokes <= 400_000, UNSUPPORTED);
        if let Some(path) = outline.path.finish() {
            pixmap.fill_path(
                &path,
                &paint,
                sk::FillRule::Winding,
                Transform::from_row(s, 0., 0., -s, x, y),
                None,
            );
            ink = true;
        }
        Ok(())
    };
    let lines = [
        ("In Focus", 288., 255.),
        ("ABCDEFGHIJKLMNOPQRSTUVWXYZ", 459., 94.),
        ("abcdefghijklmnopqrstuvwxyz", 594., 105.),
        ("0123456789  ·  !? & @ # %", 740., 99.),
        ("春江潮水连海平，海上明月共潮生。", 865., 95.),
    ];
    let mut shown = 0;
    for (text, baseline, size) in lines {
        let glyphs: Vec<_> = text.chars().filter_map(|c| face.glyph_index(c)).collect();
        if glyphs.len() < 5 {
            continue;
        }
        let advance = |id| f32::from(face.glyph_hor_advance(id).unwrap_or(face.units_per_em()));
        let length = glyphs.iter().copied().map(advance).sum::<f32>();
        let scale = (size / em).min(1640. / length.max(1.));
        let mut x = 80.;
        for id in glyphs {
            glyph(id, x, baseline, scale)?;
            x += advance(id) * scale;
            shown += 1;
        }
    }
    // Icon fonts may not map ordinary Latin or CJK characters.
    if shown == 0 {
        for n in 1..face.number_of_glyphs().min(97) {
            let k = n - 1;
            glyph(
                GlyphId(n),
                32. + f32::from(k % 16) * 110.,
                125. + f32::from(k / 16) * 144.,
                84. / em,
            )?;
        }
    }
    ensure!(ink, UNSUPPORTED);
    image(pixmap)
}
