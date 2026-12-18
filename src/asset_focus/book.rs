//! Use only in-memory members of a security-checked ZIP. A member name is
//! display metadata, never a destination. No nested archives or active hosts.
use super::{Content, LIMIT, MAX_PARTS, Part, TEXT_LIMIT, UNSUPPORTED, category, picture, plain};
use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::Path,
};
use zip::{
    ZipArchive,
    read::{ArchiveOffset, Config},
};

type Book<'a> = ZipArchive<Cursor<&'a [u8]>>;
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Image,
    Text,
    Paragraphs,
    Sheet,
    Chapter,
}

fn open(bytes: &[u8]) -> Result<Book<'_>> {
    let book = ZipArchive::with_config(
        Config {
            archive_offset: ArchiveOffset::Known(0),
        },
        Cursor::new(bytes),
    )?;
    ensure!(
        book.len() <= 8192 && !book.has_duplicate_names(),
        UNSUPPORTED
    );
    Ok(book)
}

fn member(book: &mut Book<'_>, index: usize, limit: u64) -> Result<Vec<u8>> {
    let file = book.by_index(index)?;
    let size = file.size();
    ensure!(
        file.enclosed_name().is_some()
            && !file.is_symlink()
            && !file.encrypted()
            && file.is_file()
            && size > 0
            && size <= limit,
        UNSUPPORTED
    );
    let mut bytes = Vec::with_capacity(size as usize);
    file.take(size + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == size, UNSUPPORTED);
    Ok(bytes)
}

fn metadata(book: &mut Book<'_>, name: &str) -> Option<String> {
    let index = book.index_for_name(name)?;
    let bytes = member(book, index, TEXT_LIMIT as u64).ok()?;
    String::from_utf8(bytes).ok()
}

fn xml(body: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        body,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 150_000,
            ..Default::default()
        },
    )
    .context("无法读取这部分文字。")
}

fn tag<'a>(node: Node<'a, 'a>) -> &'a str {
    node.tag_name().name()
}

// Use the reading order where available. Internal references may only match
// an entry already present in the ZIP, never trigger a file or network read.
fn order(book: &mut Book<'_>) -> HashMap<String, (usize, String)> {
    let mut result = HashMap::new();
    for (base, stem, element) in [
        ("ppt", "presentation", "sldId"),
        ("xl", "workbook", "sheet"),
    ] {
        let Some(links) = metadata(book, &format!("{base}/_rels/{stem}.xml.rels")) else {
            continue;
        };
        let Some(content) = metadata(book, &format!("{base}/{stem}.xml")) else {
            continue;
        };
        let (Ok(links), Ok(doc)) = (xml(&links), xml(&content)) else {
            continue;
        };
        let map: HashMap<_, _> = links
            .descendants()
            .filter(|n| tag(*n) == "Relationship" && n.attribute("TargetMode") != Some("External"))
            .filter_map(|n| Some((n.attribute("Id")?, n.attribute("Target")?)))
            .collect();
        for (i, n) in doc
            .descendants()
            .filter(|n| tag(*n) == element)
            .take(MAX_PARTS)
            .enumerate()
        {
            let id = n
                .attributes()
                .find(|a| a.name() == "id" && a.namespace().is_some());
            if let Some(target) = id
                .and_then(|a| map.get(a.value()))
                .filter(|t| t.len() <= 500)
            {
                let name = if let Some(path) = target.strip_prefix('/') {
                    path.to_owned()
                } else {
                    format!("{base}/{target}")
                };
                result.insert(
                    name,
                    (
                        i,
                        n.attribute("name").unwrap_or("").chars().take(96).collect(),
                    ),
                );
            }
        }
    }
    if let Some(container) = metadata(book, "META-INF/container.xml")
        && let Ok(container) = xml(&container)
        && let Some(name) = container
            .descendants()
            .find(|n| tag(*n) == "rootfile")
            .and_then(|n| n.attribute("full-path"))
        && name.len() <= 500
        && let Some(content) = metadata(book, name)
        && let Ok(doc) = xml(&content)
    {
        let dir = name.rsplit_once('/').map_or("", |(d, _)| &name[..=d.len()]);
        let links: HashMap<_, _> = doc
            .descendants()
            .filter(|n| tag(*n) == "item")
            .filter_map(|n| Some((n.attribute("id")?, n.attribute("href")?)))
            .collect();
        for (i, item) in doc
            .descendants()
            .filter(|n| tag(*n) == "itemref")
            .take(MAX_PARTS)
            .enumerate()
        {
            if let Some(target) = item
                .attribute("idref")
                .and_then(|id| links.get(id))
                .filter(|t| t.len() <= 500)
            {
                let target = percent_encoding::percent_decode_str(target).decode_utf8_lossy();
                result.insert(format!("{dir}{target}"), (i, String::new()));
            }
        }
    }
    result
}

pub(super) fn index(bytes: &[u8]) -> Result<Vec<(String, Part)>> {
    let mut book = open(bytes)?;
    let has = |s| book.index_for_name(s).is_some();
    let office = has("[Content_Types].xml");
    let odf = has("content.xml") && has("META-INF/manifest.xml");
    let epub = has("META-INF/container.xml");
    let painted = has("mergedimage.png") && (has("maindoc.xml") || has("stack.xml"));
    let sketch = has("document.json") && has("meta.json");
    let order = order(&mut book);
    let mut parts = Vec::new();
    for i in 0..book.len() {
        let file = book.by_index_data(i)?;
        ensure!(
            file.enclosed_name().is_some() && !file.is_symlink(),
            UNSUPPORTED
        );
        if !file.is_file() || file.encrypted() || file.size() == 0 || file.size() > LIMIT {
            continue;
        }
        let name = file.name()?;
        if name.len() > 1024 || name.starts_with("__MACOSX/") {
            continue;
        }
        let class = category(Path::new(name.as_ref()));
        let lower = name.to_ascii_lowercase();
        let numbered = |prefix: &str| {
            lower
                .strip_prefix(prefix)?
                .strip_suffix(".xml")?
                .parse::<usize>()
                .ok()
        };
        let slide = numbered("ppt/slides/slide");
        let sheet = numbered("xl/worksheets/sheet");
        let (priority, kind) = if (office && (name == "word/document.xml" || slide.is_some()))
            || (odf && name == "content.xml")
        {
            (0, Kind::Paragraphs)
        } else if office && sheet.is_some() {
            (0, Kind::Sheet)
        } else if epub
            && (lower.ends_with(".xhtml") || lower.ends_with(".html") || lower.ends_with(".htm"))
        {
            (0, Kind::Chapter)
        } else if (painted && lower == "mergedimage.png")
            || (sketch && lower == "previews/preview.png")
        {
            (0, Kind::Image)
        } else if class == Some("image")
            || lower.ends_with(".svg")
            || class == Some("font")
            || (sketch && lower.starts_with("images/") && !lower[7..].contains('/'))
        {
            (1, Kind::Image)
        } else if !(office || odf || epub || sketch || painted) && class == Some("text") {
            (1, Kind::Text)
        } else {
            continue;
        };
        if kind != Kind::Image && file.size() > TEXT_LIMIT as u64 {
            continue;
        }
        let placement = order.get(name.as_ref());
        let pos = placement.map_or_else(
            || MAX_PARTS.saturating_add(slide.or(sheet).unwrap_or(i)),
            |(pos, _)| *pos,
        );
        let label = placement
            .map(|(_, n)| n.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&name);
        let label: String = label
            .chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect();
        parts.push((priority, pos, label, Part::Member(i, kind)));
        ensure!(parts.len() <= MAX_PARTS, "页数过多，请保存原文件。");
    }
    parts.sort_by_key(|(priority, pos, ..)| (*priority, *pos));
    Ok(parts
        .into_iter()
        .map(|(_, _, name, part)| (name, part))
        .collect())
}

pub(super) fn read(bytes: &[u8], index: usize, kind: Kind) -> Result<Content> {
    let mut book = open(bytes)?;
    let data = member(
        &mut book,
        index,
        if kind == Kind::Image {
            LIMIT
        } else {
            TEXT_LIMIT as u64
        },
    )?;
    if kind == Kind::Image {
        if super::vector::is_svg(&data) {
            return Ok(Content::Picture(super::vector::svg(&data)?));
        }
        if super::vector::is_font(&data) {
            return Ok(Content::Picture(super::vector::font(&data, 0)?));
        }
        if book
            .by_index_data(index)?
            .name()?
            .to_ascii_lowercase()
            .ends_with(".svg")
        {
            return Ok(Content::Text(plain(&data)?));
        }
        return Ok(Content::Picture(picture::decode(&data)?));
    }
    let raw = plain(&data)?;
    let text = match kind {
        Kind::Image => unreachable!(),
        Kind::Text => raw,
        Kind::Sheet => sheet(&raw, metadata(&mut book, "xl/sharedStrings.xml").as_deref())?,
        Kind::Paragraphs | Kind::Chapter => paragraphs(&raw, kind)?,
    };
    Ok(Content::Text(text))
}

fn paragraphs(raw: &str, kind: Kind) -> Result<String> {
    // XHTML books commonly use the short HTML doctype. Never resolve entities.
    let clean;
    let body = if kind == Kind::Chapter {
        clean = raw
            .replacen("<!DOCTYPE html>", "", 1)
            .replacen("<!doctype html>", "", 1);
        &clean
    } else {
        raw
    };
    let doc = xml(body)?;
    let root = doc
        .descendants()
        .find(|n| tag(*n) == "body")
        .unwrap_or(doc.root_element());
    let mut output = String::new();
    // A bounded walk prevents deep nesting and repeated paragraph traversals.
    fn walk(node: Node<'_, '_>, out: &mut String, depth: u8) -> Result<()> {
        ensure!(depth <= 96, UNSUPPORTED);
        if let Some(text) = node.text().filter(|_| node.is_text()) {
            if !text.trim().is_empty() || !text.contains('\n') {
                out.push_str(text);
            }
            return Ok(());
        }
        if !node.is_element() {
            return Ok(());
        }
        let name = tag(node);
        match name {
            "script" | "style" | "head" | "del" | "instrText" | "iframe" | "object" => {
                return Ok(());
            }
            "tab" => out.push('\t'),
            "br" | "line-break" => out.push('\n'),
            "s" if node.attributes().len() == 0 => out.push(' '),
            _ => {}
        }
        for child in node.children() {
            walk(child, out, depth + 1)?;
        }
        if matches!(
            name,
            "p" | "h" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "div" | "tr" | "table-row"
        ) && !out.ends_with('\n')
        {
            out.push('\n');
        }
        Ok(())
    }
    walk(root, &mut output, 0)?;
    Ok(output.trim().to_string())
}

fn sheet(raw: &str, shared: Option<&str>) -> Result<String> {
    let worksheet = xml(raw)?;
    let table = shared.map(xml).transpose()?;
    let strings: Vec<_> = table
        .iter()
        .flat_map(|d| d.root_element().children())
        .filter(|n| tag(*n) == "si")
        .map(|n| {
            n.descendants()
                .filter(|n| tag(*n) == "t")
                .filter_map(|n| n.text())
                .collect::<String>()
        })
        .collect();
    let mut out = String::new();
    for row in worksheet
        .descendants()
        .find(|n| tag(*n) == "sheetData")
        .context(UNSUPPORTED)?
        .children()
        .filter(|n| tag(*n) == "row")
    {
        let mut column = 0usize;
        for cell in row.children().filter(|n| tag(*n) == "c") {
            let number = cell
                .attribute("r")
                .unwrap_or("")
                .bytes()
                .take_while(u8::is_ascii_uppercase)
                .fold(0usize, |v, b| {
                    (v * 26 + usize::from(b - b'A' + 1)).min(16384)
                });
            let col = number.max(column + 1);
            let tabs = if column == 0 { col - 1 } else { col - column };
            let value = cell
                .children()
                .find(|n| tag(*n) == "v")
                .and_then(|n| n.text())
                .unwrap_or("");
            let inline;
            let text = match cell.attribute("t") {
                Some("s") => strings
                    .get(value.parse::<usize>()?)
                    .context(UNSUPPORTED)?
                    .as_str(),
                Some("inlineStr") => {
                    inline = cell
                        .descendants()
                        .filter(|n| tag(*n) == "t")
                        .filter_map(|n| n.text())
                        .collect::<String>();
                    &inline
                }
                _ => value,
            };
            ensure!(
                out.len() + tabs + text.len() <= TEXT_LIMIT,
                "文字过长，请保存原文件。"
            );
            out.extend(std::iter::repeat_n('\t', tabs));
            out.push_str(text);
            column = col;
        }
        out.push('\n');
    }
    Ok(out.trim_end_matches('\n').to_string())
}
