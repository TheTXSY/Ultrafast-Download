//! Decode display names and HTML text without rewriting signed request URLs.
use crate::net::decoded_body;
use anyhow::{Result, ensure};
use encoding_rs::{Encoding, UTF_8};
use reqwest::{Response, header};

fn extended(value: &str) -> Option<String> {
    let (charset, rest) = value.split_once('\'')?;
    let (_, text) = rest.split_once('\'')?;
    if text.split('%').skip(1).any(|s| {
        !s.as_bytes()
            .get(..2)
            .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
    }) {
        return None;
    }
    let bytes = percent_encoding::percent_decode_str(text).collect::<Vec<_>>();
    if charset.eq_ignore_ascii_case("utf-8") {
        String::from_utf8(bytes).ok()
    } else if charset.eq_ignore_ascii_case("iso-8859-1") {
        Some(bytes.into_iter().map(char::from).collect())
    } else {
        None
    }
}

pub(super) fn attachment_name(disposition: &str) -> Option<String> {
    let (_, mut params) = disposition.split_once(';')?;
    let mut basic = None;
    while let Some((key, rest)) = params.trim_start().split_once('=') {
        let key = key.trim();
        let mut value = String::new();
        if let Some(quoted) = rest.trim_start().strip_prefix('"') {
            let mut chars = quoted.chars();
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(c) => value.push(c),
                        None => return basic,
                    },
                    Some(c) => value.push(c),
                    None => return basic,
                }
            }
            params = chars.as_str().split_once(';').map_or("", |(_, tail)| tail);
        } else {
            let (raw, tail) = rest.split_once(';').unwrap_or((rest, ""));
            value.push_str(raw.trim());
            params = tail;
        }
        let extended_name = key.eq_ignore_ascii_case("filename*");
        if extended_name {
            let Some(decoded) = extended(&value) else {
                continue;
            };
            value = decoded;
        } else if !key.eq_ignore_ascii_case("filename") {
            continue;
        }
        // Only a leaf name is a suggestion. safe_filename is still applied by asset().
        if value.chars().any(char::is_control) {
            continue;
        }
        let leaf = value.rsplit(['/', '\\']).next()?.trim();
        if matches!(leaf, "" | "." | "..") {
            continue;
        }
        if extended_name {
            return Some(leaf.to_owned());
        }
        basic.get_or_insert_with(|| leaf.to_owned());
    }
    basic
}

fn charset(content_type: &str) -> Option<&'static Encoding> {
    content_type.split(';').skip(1).find_map(|part| {
        let (key, label) = part.trim().split_once('=')?;
        if !key.trim().eq_ignore_ascii_case("charset") {
            return None;
        }
        Encoding::for_label(label.trim().trim_matches(['"', '\'']).as_bytes())
    })
}

fn meta_charset(body: &[u8]) -> Option<&'static Encoding> {
    // Only sniff an undeclared, non-UTF-8 document. Parse a bounded prefix
    // as markup so comments and JavaScript strings cannot pose as meta tags.
    if std::str::from_utf8(body).is_ok() {
        return None;
    }
    let prefix = String::from_utf8_lossy(&body[..body.len().min(1024)]);
    let doc = dom_query::Document::from(prefix.as_ref());
    let metas = doc.select("meta[charset], meta[http-equiv][content]");
    metas
        .nodes()
        .iter()
        .find_map(|meta| {
            if let Some(label) = meta.attr("charset") {
                return Encoding::for_label(label.as_bytes());
            }
            if meta
                .attr("http-equiv")?
                .trim()
                .eq_ignore_ascii_case("content-type")
            {
                return charset(&meta.attr("content")?);
            }
            None
        })
        .filter(|encoding| encoding.is_ascii_compatible())
}

pub(super) async fn html_body(response: Response, limit: usize) -> Result<Vec<u8>> {
    let declared = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(charset);
    let body = decoded_body(response, limit).await?;
    let encoding = Encoding::for_bom(&body)
        .map(|(encoding, _)| encoding)
        .or(declared)
        .or_else(|| meta_charset(&body));
    let Some(encoding) = encoding.filter(|e| *e != UTF_8) else {
        return Ok(body);
    };
    let (text, _, _) = encoding.decode(&body);
    ensure!(text.len() <= limit, "decoded HTML exceeds {limit} bytes");
    Ok(text.into_owned().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_only_real_meta_elements_at_the_start_of_legacy_html() {
        let bytes = b"<!-- <meta charset=big5> -->\n<script>'<meta charset=big5>'</script><meta charset=gb2312>\xd6\xd0";
        assert_eq!(meta_charset(bytes), Some(encoding_rs::GBK));
        assert_eq!(meta_charset(b"<meta content='text/html; charset=windows-1252' http-equiv='Content-Type'>caf\xe9"), Some(encoding_rs::WINDOWS_1252));
        let mut late = vec![b' '; 1024];
        late.extend_from_slice(bytes);
        assert!(meta_charset(&late).is_none());
        assert!(meta_charset(b"<meta charset='gbk'>plain UTF-8").is_none());
    }

    #[test]
    fn content_disposition_prefers_extended_names_and_preserves_quoted_delimiters() {
        for (header, name) in [
            (
                "attachment; filename=old; filename*=UTF-8'zh'%E8%AE%B2%E7%A8%BF%20A+B.pdf",
                "讲稿 A+B.pdf",
            ),
            ("inline; FILENAME=\"a;b.mp3\"", "a;b.mp3"),
            (
                "attachment; filename=\"fallback.ogg\"; filename*=UTF-8''%ZZ",
                "fallback.ogg",
            ),
            (
                "attachment; filename*=iso-8859-1''%2Ftmp%2Fcaf%E9.flac",
                "café.flac",
            ),
            (
                "attachment; filename=\"file.txt\"; filename*=UTF-8''%0d%0atest",
                "file.txt",
            ),
        ] {
            assert_eq!(attachment_name(header).as_deref(), Some(name));
        }
        assert!(attachment_name("attachment; filename=../..").is_none());
        assert_eq!(
            charset("text/html; CHARSET = \"gbk\""),
            Some(encoding_rs::GBK)
        );
    }
}
