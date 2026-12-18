use crate::cancel::operation;
use anyhow::{Result, bail};
use bytes::Bytes;
use reqwest::{Response, header};
use tokio_util::sync::CancellationToken;

pub(crate) const TRANSFER_CHUNK: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ContentRange {
    pub start: u64,
    pub end: u64,
    pub total: Option<u64>,
}

impl ContentRange {
    pub fn read(response: &Response) -> Option<Self> {
        Self::parse(single_header(response.headers(), header::CONTENT_RANGE)?)
    }

    fn parse(value: &str) -> Option<Self> {
        let (unit, value) = value.split_once(' ')?;
        if !unit.eq_ignore_ascii_case("bytes") {
            return None;
        }
        let (range, total) = value.split_once('/')?;
        let (start, end) = range.split_once('-')?;
        let decimal = |s: &str| {
            s.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| s.parse::<u64>().ok())
                .flatten()
        };
        let start = decimal(start)?;
        let end = decimal(end)?;
        end.checked_sub(start)?.checked_add(1)?;
        let total = if total == "*" {
            None
        } else {
            let total = decimal(total)?;
            if end >= total {
                return None;
            }
            Some(total)
        };
        Some(Self { start, end, total })
    }
}

fn single_header(headers: &header::HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

pub(crate) fn strong_etag(headers: &header::HeaderMap) -> Option<&str> {
    let tag = single_header(headers, header::ETAG)?;
    let opaque = tag.strip_prefix('"')?.strip_suffix('"')?;
    opaque
        .bytes()
        .all(|byte| byte == 0x21 || (0x23..=0x7e).contains(&byte))
        .then_some(tag)
}

pub(crate) fn identity_encoded(headers: &header::HeaderMap) -> bool {
    !headers.contains_key(header::CONTENT_ENCODING)
        || single_header(headers, header::CONTENT_ENCODING)
            .is_some_and(|value| value.eq_ignore_ascii_case("identity"))
}

pub(crate) enum Encoding {
    Gzip,
    Deflate,
    Brotli,
}

pub(crate) fn encoding(headers: &header::HeaderMap) -> Result<Encoding> {
    match single_header(headers, header::CONTENT_ENCODING)
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("gzip" | "x-gzip") => Ok(Encoding::Gzip),
        Some("deflate") => Ok(Encoding::Deflate),
        Some("br") => Ok(Encoding::Brotli),
        _ => bail!("unsupported or ambiguous content encoding"),
    }
}

pub(crate) async fn next_chunk(
    cancel: &CancellationToken,
    response: &mut Response,
) -> Result<Option<Bytes>> {
    Ok(operation(cancel, response.chunk())
        .await?
        .map_err(reqwest::Error::without_url)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use header::{CONTENT_ENCODING, ETAG, HeaderMap, HeaderValue};

    #[test]
    fn content_range_requires_valid_bounds_and_accepts_unknown_size() {
        assert_eq!(
            ContentRange::parse("bytes 3-7/8"),
            Some(ContentRange {
                start: 3,
                end: 7,
                total: Some(8)
            })
        );
        assert_eq!(
            ContentRange::parse("Bytes 3-7/*"),
            Some(ContentRange {
                start: 3,
                end: 7,
                total: None
            })
        );
        for value in [
            "bytes */8",
            "bytes 8-7/*",
            "bytes +3-7/8",
            "bytes 3-7/+8",
            "bytes 3-8/8",
            "bytes 0-18446744073709551615/*",
        ] {
            assert_eq!(ContentRange::parse(value), None, "{value}");
        }
    }

    #[test]
    fn identity_and_strong_etag_reject_ambiguous_headers() {
        let mut headers = HeaderMap::new();
        assert!(identity_encoded(&headers));
        headers.insert(CONTENT_ENCODING, HeaderValue::from_static("IDENTITY"));
        assert!(identity_encoded(&headers));
        headers.append(CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        assert!(!identity_encoded(&headers));
        headers.insert(ETAG, HeaderValue::from_static("W/\"source\""));
        assert!(strong_etag(&headers).is_none());
        headers.insert(ETAG, HeaderValue::from_static("\"source\""));
        assert_eq!(strong_etag(&headers), Some("\"source\""));
        headers.append(ETAG, HeaderValue::from_static("\"other\""));
        assert!(strong_etag(&headers).is_none());
    }
}
