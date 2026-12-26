//! The signed catalog selects fields and a small allowlist of public endpoints.
//! A pack cannot provide a CSS expression, a request template or executable code.
use super::{AssetKind, SiteRule, page_link, structured::Emit};
use dom_query::Document;
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

impl SiteRule {
    pub(crate) fn valid_extension(&self) -> bool {
        let Some((source, key)) = self.attribute.split_once(':') else {
            return false;
        };
        if source == "adapter" {
            return matches!(
                (self.host.as_str(), key),
                ("github.com", "github-tree")
                    | ("archive.org", "archive")
                    | ("arxiv.org", "arxiv")
                    | ("www.dropbox.com" | "dropbox.com", "dropbox")
            );
        }
        matches!(source, "json" | "meta" | "link")
            && (1..=64).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_:-.".contains(&b))
    }
}

pub(crate) fn allowed(base: &Url, raw: &str) -> Option<Url> {
    let raw = raw.trim();
    if raw.len() > 8192
        || !raw.contains(['/', '.'])
        || raw.starts_with(['#', '?'])
        || raw.chars().any(char::is_control)
        || raw.contains(['\\', '{', '}'])
    {
        return None;
    }
    let url = page_link(base, raw)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query_pairs().any(|(key, _)| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "code"
                    | "access_token"
                    | "id_token"
                    | "refresh_token"
                    | "samlresponse"
                    | "oauth_verifier"
                    | "password"
                    | "authorization"
            )
        })
    {
        return None;
    }
    Some(url)
}

#[derive(Default)]
pub(super) struct Fields<'a> {
    json: HashMap<&'a str, AssetKind>,
    remaining: usize,
    hits: usize,
}

impl<'a> Fields<'a> {
    pub(super) fn collect(
        doc: &Document,
        url: &Url,
        base: &Url,
        rules: &'a [SiteRule],
        emit: Emit<'_>,
    ) -> Self {
        let mut fields = Self {
            remaining: 32_768,
            hits: 512,
            ..Self::default()
        };
        let host = url.host_str().unwrap_or_default();
        let mut tags = HashMap::new();
        let mut attrs = HashMap::new();
        for rule in rules {
            if rule.host != "*"
                && host != rule.host
                && !host
                    .strip_suffix(&rule.host)
                    .is_some_and(|s| s.ends_with('.'))
            {
                continue;
            }
            match rule.attribute.split_once(':') {
                Some(("json", key)) => {
                    fields.json.insert(key, rule.kind);
                }
                Some((source @ ("meta" | "link"), key)) => {
                    tags.insert((source, key.to_ascii_lowercase()), rule.kind);
                }
                None if rule.attribute.starts_with("data-") => {
                    attrs.insert(rule.attribute.as_str(), rule.kind);
                }
                _ => (),
            }
        }
        if !attrs.is_empty() {
            // One document traversal even with all packs active. Keep DOM order deterministic.
            let mut keys: Vec<_> = attrs.keys().copied().collect();
            keys.sort_unstable();
            let selector = format!("[{}]", keys.join("],["));
            for node in doc.select(&selector).nodes().iter().take(1024) {
                for &key in &keys {
                    if let Some(value) = node.attr(key)
                        && let Some(link) = allowed(base, &value)
                    {
                        emit(link.as_str(), None, Some(attrs[key]));
                    }
                }
            }
        }
        if !tags.is_empty() {
            for node in doc
                .select("meta[content],link[rel][href]")
                .nodes()
                .iter()
                .take(512)
            {
                let (tag, keys, raw) = if let Some(rel) = node.attr("rel") {
                    ("link", Some(rel), node.attr("href"))
                } else {
                    (
                        "meta",
                        node.attr("name").or_else(|| node.attr("property")),
                        node.attr("content"),
                    )
                };
                if let (Some(keys), Some(raw)) = (keys, raw)
                    && keys.len() <= 256
                    && let Some(kind) = keys
                        .split_ascii_whitespace()
                        .find_map(|key| tags.get(&(tag, key.to_ascii_lowercase())))
                    && let Some(link) = allowed(base, &raw)
                {
                    emit(link.as_str(), None, Some(*kind));
                }
            }
        }
        fields
    }

    pub(super) fn json(&mut self, base: &Url, v: &Value, emit: Emit<'_>) {
        if self.json.is_empty() || self.remaining == 0 || self.hits == 0 {
            return;
        }
        self.remaining -= 1;
        match v {
            Value::Array(items) => {
                for item in items {
                    if self.remaining == 0 || self.hits == 0 {
                        break;
                    }
                    self.json(base, item, emit);
                }
            }
            Value::Object(obj) => {
                if super::structured::blocked(obj) {
                    return;
                }
                for (key, item) in obj {
                    if self.remaining == 0 || self.hits == 0 {
                        break;
                    }
                    if let Some(kind) = self.json.get(key.as_str()) {
                        for raw in item
                            .as_array()
                            .map(Vec::as_slice)
                            .unwrap_or(std::slice::from_ref(item))
                            .iter()
                            .take(64)
                            .filter_map(Value::as_str)
                        {
                            if self.hits == 0 {
                                break;
                            }
                            if let Some(url) = allowed(base, raw) {
                                self.hits -= 1;
                                emit(url.as_str(), None, Some(*kind));
                            }
                        }
                    }
                    self.json(base, item, emit);
                }
            }
            _ => (),
        }
    }
}
