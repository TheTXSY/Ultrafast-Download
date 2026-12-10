//! Read inline media configurations without executing JavaScript.
use super::{
    AssetKind,
    structured::{self, Emit},
};
use dom_query::Document;
use serde_json::{Map, Value};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use tree_sitter::{Node, ParseOptions, Parser};

pub(super) const SCRIPT_LIMIT: usize = 192 * 1024;

pub(super) fn is_javascript(ty: &str) -> bool {
    matches!(
        ty.split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "" | "module"
            | "text/javascript"
            | "application/javascript"
            | "text/ecmascript"
            | "application/ecmascript"
    )
}

pub(super) fn scripts(doc: &Document, push: Emit<'_>) {
    let mut parser = Parser::new();
    let mut budget = 512 * 1024;
    let deadline = Instant::now() + Duration::from_millis(220);
    for node in doc.select("script:not([src])").nodes().iter().take(96) {
        if Instant::now() >= deadline {
            break;
        }
        if !is_javascript(&node.attr("type").unwrap_or_default()) {
            continue;
        }
        let code = node.text();
        if code.len() <= SCRIPT_LIMIT && code.len() <= budget {
            budget -= code.len();
            scan(&mut parser, &code, deadline, push);
        }
    }
}

pub(super) fn external_script(code: &str, push: Emit<'_>) {
    scan(
        &mut Parser::new(),
        code,
        Instant::now() + Duration::from_millis(55),
        push,
    );
}

fn scan(parser: &mut Parser, code: &str, deadline: Instant, push: Emit<'_>) {
    if code.len() > SCRIPT_LIMIT
        || ![
            "loadSource",
            "attachSource",
            "initialize",
            "setup",
            "setSrc",
            ".src",
            ".source",
            "Audio(",
            "Howl(",
            "jPlayer",
            "videojs(",
        ]
        .iter()
        .any(|k| code.contains(k))
    {
        return;
    }

    if parser.language().is_none()
        && parser
            .set_language(&tree_sitter_javascript::LANGUAGE.into())
            .is_err()
    {
        return;
    }
    if [
        "setProtectionData",
        "requestMediaKeySystemAccess",
        "setMediaKeys",
        "emeEnabled",
    ]
    .iter()
    .any(|k| code.contains(k))
    {
        return;
    }
    let stop = deadline.min(Instant::now() + Duration::from_millis(55));
    let mut cancel = |_: &tree_sitter::ParseState| Instant::now() >= stop;
    let tree = parser.parse_with_options(
        &mut |i, _| code.as_bytes().get(i..).unwrap_or_default(),
        None,
        Some(ParseOptions::new().progress_callback(&mut cancel)),
    );
    let Some(tree) = tree else {
        parser.reset();
        return;
    };
    let root = tree.root_node();
    if root.has_error() || root.descendant_count() > 32_000 {
        return;
    }
    inspect(root, code, push);
}

fn text<'s>(node: Node<'_>, code: &'s str) -> &'s str {
    &code[node.byte_range()]
}

fn literal(node: Node<'_>, code: &str) -> Option<String> {
    if !matches!(node.kind(), "string" | "template_string")
        || node.end_byte() - node.start_byte() > 8194
    {
        return None;
    }
    let raw = text(node, code);
    if raw.starts_with('"')
        && let Ok(s) = serde_json::from_str::<String>(raw)
    {
        return Some(s);
    }
    let raw = raw.get(1..raw.len().checked_sub(1)?)?;
    if node.kind() == "template_string" && raw.contains("${") {
        return None;
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let c = chars.next()?;
        match c {
            '\\' | '/' | '"' | '\'' | '\x60' => out.push(c),
            'x' | 'u' => {
                let mut point = 0;
                let digits = if c == 'x' { 2 } else { 4 };
                for _ in 0..digits {
                    point = point * 16 + chars.next()?.to_digit(16)?;
                }
                out.push(char::from_u32(point)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

type Bindings<'a> = HashMap<&'a str, Option<(usize, usize, String)>>;

fn scope(mut n: Node<'_>) -> Option<usize> {
    for _ in 0..128 {
        if matches!(n.kind(), "statement_block" | "program") {
            return Some(n.id());
        }
        n = n.parent()?;
    }
    None
}

fn static_string(n: Node<'_>, code: &str, bindings: &Bindings<'_>) -> Option<String> {
    if n.kind() != "identifier" {
        return literal(n, code);
    }
    let (block, pos, value) = bindings.get(text(n, code))?.as_ref()?;
    (*pos < n.start_byte() && scope(n) == Some(*block)).then(|| value.clone())
}

fn inspect(root: Node<'_>, code: &str, push: Emit<'_>) {
    let mut bindings = Bindings::new();
    let mut uses = Vec::new();
    let mut cursor = root.walk();
    'walk: loop {
        let n = cursor.node();
        match n.kind() {
            "variable_declarator" => {
                if let Some(id) = n
                    .child_by_field_name("name")
                    .filter(|id| id.kind() == "identifier")
                {
                    let value = n
                        .child_by_field_name("value")
                        .and_then(|v| literal(v, code));
                    let entry = scope(n).zip(value).map(|(s, v)| (s, n.end_byte(), v));
                    bindings
                        .entry(text(id, code))
                        .and_modify(|v| *v = None)
                        .or_insert(entry);
                }
            }
            "assignment_expression" | "augmented_assignment_expression" | "update_expression" => {
                let left = n
                    .child_by_field_name("left")
                    .or_else(|| n.child_by_field_name("argument"));
                if let Some(id) = left.filter(|id| id.kind() == "identifier") {
                    bindings.insert(text(id, code), None);
                } else if n.kind() == "assignment_expression" {
                    uses.push(n);
                }
            }
            "call_expression" | "new_expression" => uses.push(n),
            _ => (),
        }
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    let has_hls = code.contains("new Hls(");
    let has_dash = code.contains("dashjs.MediaPlayer(");
    let mut budget = 8192;
    for n in uses {
        if budget == 0 {
            break;
        }
        if let Some((value, kind)) = media_input(n, code, has_hls, has_dash)
            && let Some(data) = project(value, code, &bindings, 0, &mut budget)
        {
            structured::player(&data, kind, push);
        }
    }
}

fn media_input<'a>(
    n: Node<'a>,
    code: &str,
    has_hls: bool,
    has_dash: bool,
) -> Option<(Node<'a>, Option<AssetKind>)> {
    let member = match n.kind() {
        "new_expression" => {
            let args = n.child_by_field_name("arguments")?;
            return match text(n.child_by_field_name("constructor")?, code) {
                "Audio" | "Howl" => Some((args.named_child(0)?, Some(AssetKind::Audio))),
                "jPlayerPlaylist" => Some((args.named_child(1)?, None)),
                _ => None,
            };
        }
        "assignment_expression" => n.child_by_field_name("left")?,
        "call_expression" => {
            let function = n.child_by_field_name("function")?;
            if function.kind() == "identifier" && text(function, code) == "videojs" {
                return Some((n.child_by_field_name("arguments")?.named_child(1)?, None));
            }
            function
        }
        _ => return None,
    };
    if member.kind() != "member_expression" {
        return None;
    }
    let method = text(member.child_by_field_name("property")?, code);
    let receiver = text(member.child_by_field_name("object")?, code);
    let named_player = matches!(
        receiver,
        "player" | "video" | "audio" | "plyr" | "jwplayer" | "hls" | "dashPlayer"
    ) || receiver.starts_with("jwplayer(")
        || receiver.starts_with("videojs(");
    let args = n.child_by_field_name("arguments");
    let arg = |i| args?.named_child(i);
    match (method, n.kind()) {
        ("loadSource", "call_expression") if receiver == "hls" || has_hls => {
            Some((arg(0)?, Some(AssetKind::Playlist)))
        }
        ("attachSource", "call_expression") if named_player || receiver.starts_with("dashjs.") => {
            Some((arg(0)?, Some(AssetKind::Playlist)))
        }
        ("initialize", "call_expression")
            if (named_player || receiver.starts_with("dashjs.")) && has_dash =>
        {
            Some((arg(1)?, Some(AssetKind::Playlist)))
        }
        ("jPlayer", "call_expression") if literal(arg(0)?, code).as_deref() == Some("setMedia") => {
            Some((arg(1)?, None))
        }
        ("src" | "setup" | "setSrc", "call_expression") if named_player => Some((arg(0)?, None)),
        ("source" | "src", "assignment_expression") if named_player => {
            let kind = match receiver {
                "audio" => Some(AssetKind::Audio),
                "video" => Some(AssetKind::Video),
                _ => None,
            };
            Some((n.child_by_field_name("right")?, kind))
        }
        _ => None,
    }
}

// Only project literal media fields. A computed key or spread can change
// the meaning of a configuration, so ignore that object entirely.
fn project(
    n: Node<'_>,
    code: &str,
    bindings: &Bindings<'_>,
    depth: usize,
    budget: &mut usize,
) -> Option<Value> {
    if depth > 12 || *budget == 0 {
        return None;
    }
    *budget -= 1;
    match n.kind() {
        "string" | "template_string" | "identifier" => {
            static_string(n, code, bindings).map(Value::String)
        }
        "object" => {
            let mut result = Map::new();
            let mut cursor = n.walk();
            for p in n.named_children(&mut cursor) {
                if p.kind() == "comment" {
                    continue;
                }
                if p.kind() != "pair" {
                    return None;
                }
                let key = p.child_by_field_name("key")?;
                let key = if key.kind() == "property_identifier" {
                    text(key, code).into()
                } else {
                    literal(key, code)?
                };
                let value = p.child_by_field_name("value")?;
                if structured::protection_key(&key) && !matches!(value.kind(), "false" | "null") {
                    return None;
                }
                if (structured::PLAYER_FORMATS
                    .iter()
                    .any(|(format, _)| *format == key)
                    || matches!(
                        key.as_str(),
                        "file"
                            | "src"
                            | "url"
                            | "sources"
                            | "source"
                            | "playlist"
                            | "title"
                            | "label"
                            | "type"
                            | "mimeType"
                    ))
                    && let Some(v) = project(value, code, bindings, depth + 1, budget)
                {
                    result.insert(key, v);
                }
            }
            Some(Value::Object(result))
        }
        "array" => {
            let mut cursor = n.walk();
            Some(Value::Array(
                n.named_children(&mut cursor)
                    .take(512)
                    .filter_map(|item| project(item, code, bindings, depth + 1, budget))
                    .collect(),
            ))
        }
        _ => None,
    }
}
