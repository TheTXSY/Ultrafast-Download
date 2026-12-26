//! Extra public link shapes enabled by signed packs. Never copy query strings
//! onto an API endpoint. A failed listing falls back to normal page discovery.
use super::{ASSETS_LIMIT, Discovery, Http, SiteRule, asset, decoded_filename, repository};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use url::Url;

fn segment(s: &str) -> bool {
    !matches!(s, "" | "." | "..")
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn public_view(url: &Url) -> bool {
    url.query_pairs().all(|(key, _)| {
        matches!(
            key.as_ref(),
            "utm_source" | "utm_medium" | "utm_campaign" | "utm_term" | "utm_content"
        ) || (url.host_str() == Some("github.com")
            && matches!(key.as_ref(), "tab" | "plain" | "short_path" | "ref_type"))
    })
}

fn paper(parts: &[&str]) -> Option<Discovery> {
    fn digits(s: &str, range: std::ops::RangeInclusive<usize>) -> bool {
        range.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
    }
    let ["abs" | "html", path @ ..] = parts else {
        return None;
    };
    let last = path.last()?;
    let number = match last.split_once('v') {
        Some((number, version)) if digits(version, 1..=4) && !version.starts_with('0') => number,
        Some(_) => return None,
        None => *last,
    };
    match path {
        [_] => {
            let (date, serial) = number.split_once('.')?;
            if !digits(date, 4..=4) || !digits(serial, 4..=5) {
                return None;
            }
        }
        [category, _]
            if segment(category)
                && category.starts_with(|c: char| c.is_ascii_alphabetic())
                && digits(number, 7..=7) => {}
        _ => return None,
    }
    let id = path.join("/");
    let name = format!("{}.pdf", path.join("-"));
    Some(Discovery {
        title: format!("arXiv {id}"),
        assets: vec![asset(
            Url::parse(&format!("https://arxiv.org/pdf/{id}")).ok()?,
            Some(&name),
        )],
        note: None,
    })
}

pub(super) async fn resolve(http: &Http, url: &Url, rules: &[SiteRule]) -> Option<Discovery> {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let host = url.host_str()?;
    let adapter = rules
        .iter()
        .find(|r| r.host == host && r.attribute.starts_with("adapter:"))?;
    let raw = url.path().trim_matches('/');
    let parts: Vec<_> = raw.split('/').take(128).collect();
    if parts.len() >= 128 {
        return None;
    }
    if adapter.attribute == "adapter:dropbox" {
        return shared_file(url, &parts);
    }
    if !public_view(url) {
        return None;
    }
    let (api, base, title, folder, github) = match (adapter.attribute.as_str(), parts.as_slice()) {
        ("adapter:arxiv", _) => return paper(&parts),
        ("adapter:archive", ["details" | "download", id]) if segment(id) => (
            format!("https://archive.org/metadata/{id}"),
            format!("https://archive.org/download/{id}"),
            id.to_string(),
            String::new(),
            false,
        ),
        ("adapter:github-tree", [owner, repo, tail @ ..])
            if segment(owner) && segment(repo) && !repo.ends_with(".git") =>
        {
            let (revision, folder) = match tail {
                [] => ("HEAD", String::new()),
                ["tree", rev, dir @ ..] if segment(rev) => (
                    *rev,
                    dir.iter()
                        .map(|s| decoded_filename(s))
                        .collect::<Vec<_>>()
                        .join("/"),
                ),
                _ => return None,
            };
            if !folder.is_empty() && !repository::valid_path(&folder) {
                return None;
            }
            (
                format!(
                    "https://api.github.com/repos/{owner}/{repo}/git/trees/{revision}?recursive=1"
                ),
                format!("https://raw.githubusercontent.com/{owner}/{repo}/{revision}"),
                format!("{owner}/{repo}"),
                folder,
                true,
            )
        }
        _ => return None,
    };
    let api = Url::parse(&api).ok()?;
    let buf = tokio::time::timeout(Duration::from_secs(6), repository::listing(http, &api))
        .await
        .ok()?
        .ok()?;
    files(
        &serde_json::from_slice(&buf).ok()?,
        Url::parse(&base).ok()?,
        title,
        &folder,
        github,
    )
}

fn shared_file(url: &Url, parts: &[&str]) -> Option<Discovery> {
    let (["s", _, name] | ["scl", "fi", _, name]) = parts else {
        return None;
    };
    let mut link = super::extensions::allowed(url, url.as_str())?;
    let fields: Vec<_> = link
        .query_pairs()
        .filter(|(k, _)| k != "dl" && k != "raw")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    link.set_query(None);
    link.query_pairs_mut()
        .extend_pairs(fields)
        .append_pair("dl", "1");
    let item = asset(link, Some(&decoded_filename(name)));
    Some(Discovery {
        title: item.title.clone(),
        assets: vec![item],
        note: None,
    })
}

fn files(data: &Value, base: Url, title: String, folder: &str, github: bool) -> Option<Discovery> {
    let mut assets = Vec::new();
    let mut seen = HashSet::new();
    let mut truncated = data["truncated"] == true;
    let (key, name) = if github {
        ("tree", "path")
    } else {
        ("files", "name")
    };
    for entry in data[key].as_array()? {
        if github
            && (entry["type"] != "blob"
                || !matches!(entry["mode"].as_str(), Some("100644" | "100755")))
        {
            continue;
        }
        if !github
            && !(entry["private"].is_null()
                || entry["private"] == false
                || entry["private"] == "false")
        {
            continue;
        }
        let Some(path) = entry[name].as_str() else {
            continue;
        };
        if !repository::valid_path(path)
            || path.len() > 2048
            || (!folder.is_empty()
                && !path
                    .strip_prefix(folder)
                    .is_some_and(|s| s.starts_with('/')))
            || !seen.insert(path)
        {
            continue;
        }
        if assets.len() == ASSETS_LIMIT {
            truncated = true;
            break;
        }
        let mut url = base.clone();
        url.path_segments_mut().ok()?.extend(path.split('/'));
        let mut item = asset(url, None);
        item.bytes = entry["size"]
            .as_u64()
            .or_else(|| entry["size"].as_str()?.parse().ok());
        item.sha256 = entry["sha256"]
            .as_str()
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_owned);
        assets.push(item);
    }
    (!assets.is_empty()).then(|| Discovery {
        title,
        assets,
        note: truncated
            .then(|| "Partial file listing. Check the original for additional files.".into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn public_files_only_and_no_directory_escape() {
        let base = Url::parse("https://archive.org/download/id").unwrap();
        let page=files(&json!({"files":[{"name":"books/1 #.pdf","size":"42"},{"name":"a","private":"true"},{"name":"../bad"},{"name":"books/1 #.pdf"}]}),base,"id".into(),"",false).unwrap();
        assert_eq!(page.assets.len(), 1);
        assert_eq!(page.assets[0].bytes, Some(42));
        assert_eq!(page.assets[0].url.path(), "/download/id/books/1%20%23.pdf");
        let base = Url::parse("https://raw.githubusercontent.com/foo/bar/HEAD").unwrap();
        let page=files(&json!({"tree":[{"path":"foo/a.txt","type":"blob","mode":"100644"},{"path":"fooo/a","type":"blob","mode":"100755"},{"path":"foo/link","type":"blob","mode":"120000"}]}),base,"repo".into(),"foo",true).unwrap();
        assert_eq!(page.assets.len(), 1);
        assert_eq!(page.assets[0].url.path(), "/foo/bar/HEAD/foo/a.txt");
    }
    #[test]
    fn public_views_do_not_replay_arbitrary_query_or_authentication() {
        for (value, expected) in [
            (
                "https://github.com/org/repo/tree/main?plain=1&utm_source=news",
                true,
            ),
            ("https://github.com/org/repo?tab=readme-ov-file", true),
            ("https://github.com/org/repo?tab=files&token=private", false),
            ("https://archive.org/details/id?access_token=secret", false),
            ("https://arxiv.org/abs/1706.03762?tab=files", false),
        ] {
            assert_eq!(public_view(&Url::parse(value).unwrap()), expected);
        }
    }
    #[test]
    fn versioned_and_legacy_arxiv_publications() {
        for id in [
            "1706.03762",
            "2402.1234v2",
            "hep-th/9711200v3",
            "math.GT/0309136",
        ] {
            let input = format!("abs/{id}");
            let result = paper(&input.split('/').collect::<Vec<_>>()).unwrap();
            assert_eq!(result.assets[0].url.path(), format!("/pdf/{id}"));
            assert!(result.assets[0].title.ends_with(".pdf"));
        }
        assert!(paper(&["html", "2401.12345v1"]).is_some());
        for bad in [
            "abs/23.pdf",
            "abs/1706.12345v",
            "abs/../9711200",
            "abs/2020.bad",
            "abs/1706.12345/file",
            "pdf/1706.12345",
        ] {
            assert!(paper(&bad.split('/').collect::<Vec<_>>()).is_none());
        }
    }
    #[test]
    fn shares_keep_access_parameters_on_original_host() {
        let url = Url::parse("https://www.dropbox.com/scl/fi/example/test.zip?rlkey=sample&dl=0")
            .unwrap();
        let page = shared_file(&url, &["scl", "fi", "example", "test.zip"]).unwrap();
        assert_eq!(
            page.assets[0].url.as_str(),
            "https://www.dropbox.com/scl/fi/example/test.zip?rlkey=sample&dl=1"
        );
        assert!(shared_file(&url, &["scl", "fo", "example", "test.zip"]).is_none());
    }
}
