use super::*;
use image::{DynamicImage, Rgba, RgbaImage};
use std::collections::HashSet;

#[test]
fn crop_uses_the_oriented_source_and_preserves_alpha() -> Result<()> {
    let expected = RgbaImage::from_fn(1607, 16, |x, y| {
        Rgba([x as u8, (x / 16) as u8, y as u8, (x ^ y) as u8])
    });
    let bytes = picture::png(DynamicImage::ImageRgba8(expected.clone()))?;
    let catalog = Catalog::read(bytes)?;
    let FocusPage::Picture { png, width, height } = catalog.content(0)?.preview(0)? else {
        panic!("image")
    };
    assert_eq!((width, height), (1607, 16));
    assert_eq!(picture::decode(&png)?.width(), 1440);
    let crop = catalog.content(0)?.excerpt(Excerpt::Picture {
        x: 1500,
        y: 12,
        width: 107,
        height: 4,
    })?;
    let saved = picture::decode(&crop)?.into_rgba8();
    assert_eq!(
        saved,
        image::imageops::crop_imm(&expected, 1500, 12, 107, 4).to_image()
    );
    Ok(())
}

#[test]
fn never_clamp_changed_or_forged_coordinates() -> Result<()> {
    let image = || Content::Picture(DynamicImage::new_rgba8(4, 2));
    for (x, y, width, height) in [
        (1, 1, 4, 1),
        (0, 0, 0, 1),
        (0, 0, 1, 0),
        (1, 0, u32::MAX, 2),
        (u32::MAX, 0, 1, 2),
        (0, u32::MAX, 1, 2),
    ] {
        assert!(
            image()
                .excerpt(Excerpt::Picture {
                    x,
                    y,
                    width,
                    height
                })
                .is_err()
        );
    }
    assert!(image().preview(1).is_err());
    assert!(
        image()
            .excerpt(Excerpt::Text {
                page: 0,
                start: 0,
                end: 1
            })
            .is_err()
    );
    let text = Catalog::read(b"reading".to_vec())?;
    assert!(text.content(1).is_err());
    assert!(
        text.content(0)?
            .excerpt(Excerpt::Picture {
                x: 0,
                y: 0,
                width: 1,
                height: 1
            })
            .is_err()
    );
    Ok(())
}

#[test]
fn bound_decoded_dimensions_even_with_a_small_encoded_source() -> Result<()> {
    let png = picture::png(DynamicImage::new_rgba8(16_385, 1))?;
    assert!(png.len() < 4096);
    assert!(picture::decode(&png).is_err());
    assert!(plain(&vec![b'a'; TEXT_LIMIT + 1]).is_err());
    assert!(Catalog::read(Vec::new()).is_err());
    Ok(())
}

#[test]
fn large_text_keeps_graphemes_and_utf16_ranges_intact() -> Result<()> {
    let prefix = "x".repeat(PAGE_CHARS - 1);
    let suffix = "👩‍💻e\u{301}\r\ny";
    let normalized = plain(format!("{prefix}{suffix}").as_bytes())?;
    assert_eq!(text_pages(&normalized)?, [&prefix, "👩‍💻e\u{301}\ny"]);
    let select = |page, start, end| {
        Content::Text(normalized.clone()).excerpt(Excerpt::Text { page, start, end })
    };
    assert_eq!(select(1, 0, 5)?, "👩‍💻".as_bytes());
    assert_eq!(select(1, 5, 7)?, "e\u{301}".as_bytes());
    for (page, start, end) in [
        (1, 0, 1),
        (1, 4, 6),
        (2, 0, 1),
        (1, 3, 3),
        (1, 7, 2),
        (1, 3, u32::MAX),
    ] {
        assert!(select(page, start, end).is_err());
    }
    let text = Catalog::read(normalized.into_bytes())?;
    assert_eq!(text.parts.len(), 2);
    let Content::Text(second) = text.content(1)? else {
        panic!("text")
    };
    assert_eq!(second, "👩‍💻e\u{301}\ny");
    Ok(())
}

#[test]
fn distinguish_an_ascii_image_from_the_same_prefix_in_a_note() -> Result<()> {
    let image = Catalog::read(b"P3\n1 1\n255\n23 68 98\n".to_vec())?;
    let Content::Picture(pixel) = image.content(0)? else {
        panic!("image")
    };
    assert_eq!(pixel.into_rgb8().into_raw(), [23, 68, 98]);
    for note in ["P1. Introduction", "P2 开场", "BMI Data"] {
        let source = Catalog::read(note.as_bytes().to_vec())?;
        let Content::Text(value) = source.content(0)? else {
            panic!("text")
        };
        assert_eq!(note, value);
    }
    Ok(())
}

#[test]
fn dependent_svg_stays_inert_and_raster_fill_is_visible() -> Result<()> {
    for child in [
        r#"<image href="file:///x"/>"#,
        r#"<script/>"#,
        r#"<g onload="a"/>"#,
        r#"<use/>"#,
    ] {
        let bytes =
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{child}</svg>"#).into_bytes();
        let catalog = Catalog::read(bytes)?;
        assert!(matches!(catalog.content(0)?, Content::Text(_)));
    }
    let result = vector::svg(br#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="1"><rect width="1" height="1" fill="red"/></svg>"#)?.into_rgba8();
    assert_eq!(result.get_pixel(300, 300).0, [255, 0, 0, 255]);
    assert_eq!(result.get_pixel(1600, 300).0, [0, 0, 0, 0]);
    Ok(())
}

#[test]
fn shared_picker_list_is_unique_and_excludes_executables() {
    let mut seen = HashSet::new();
    for line in include_str!("formats.txt").lines() {
        let mut words = line.split_ascii_whitespace();
        let group = words.next().unwrap();
        let kind = if group.starts_with("win-") && !cfg!(windows) {
            None
        } else {
            Some(group.strip_prefix("win-").unwrap_or(group))
        };
        for ext in words {
            assert!(seen.insert(ext), "duplicate picker format: {ext}");
            assert_eq!(
                category(Path::new(&format!("x.{}", ext.to_uppercase()))),
                kind
            );
        }
    }
    for file in [
        "x.exe",
        "x.scr",
        "x.lnk",
        "x.dll",
        "x.bat",
        "x.docm",
        "x.pptm",
        "x.xlsm",
        "x.txt.exe",
    ] {
        assert!(!supports_path(Path::new(file)));
    }
}
