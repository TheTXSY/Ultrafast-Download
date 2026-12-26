//! Public repository file pages and bounded file listings.
use super::{ASSETS_LIMIT, PAGE_LIMIT, asset, decoded_filename};
use crate::{
    Discovery,
    net::{
        DOCUMENT_ENCODINGS, Http, Traffic, checked, decoded_body, retry_read, send, validate_url,
    },
};
use anyhow::{Result, ensure};
use reqwest::header;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use url::Url;

// Keep query parameters on the supplied host. The normal client still checks
// every redirect, including redirects to temporary storage URLs.
pub(crate) fn file_url(url: &Url) -> Option<Url> {
    if url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let (index, operation) = match url.host_str()? {
        "github.com" => (2, "raw"),
        "huggingface.co"
            if url.path().starts_with("/datasets/") || url.path().starts_with("/spaces/") =>
        {
            (3, "resolve")
        }
        "huggingface.co" => (2, "resolve"),
        _ => return None,
    };
    let mut parts: Vec<_> = url.path_segments()?.collect();
    if parts.len() < index + 3 || parts[index] != "blob" || parts.iter().any(|s| s.is_empty()) {
        return None;
    }
    parts[index] = operation;
    let mut resolved = url.clone();
    resolved.set_path(&parts.join("/"));
    resolved.set_fragment(None);
    Some(resolved)
}

pub(super) async fn discover(http: &Http, url: &Url, parts: &[&str]) -> Result<Option<Discovery>> {
    if let Some(raw) = file_url(url) {
        let item = asset(raw, None);
        return Ok(Some(Discovery {
            title: item.title.clone(),
            assets: vec![item],
            note: None,
        }));
    }
    match url.host_str() {
        Some("github.com") => {
            if let Some(api) = release_api(parts)? {
                return Ok(Some(github(http, &api).await?));
            }
        }
        Some("huggingface.co") => {
            if let Some(tree) = Tree::parse(parts) {
                return Ok(Some(tree.list(http).await?));
            }
        }
        _ => (),
    }
    Ok(None)
}

pub(super) async fn listing(http: &Http, api: &Url) -> Result<Vec<u8>> {
    retry_read(&CancellationToken::new(), || async {
        let permit = http.admit(api, Traffic::Interactive).await?;
        let response = send(
            http.client(api, false)?
                .get(api.clone())
                .header(header::ACCEPT_ENCODING, DOCUMENT_ENCODINGS),
        )
        .await?;
        permit.observe(&response);
        decoded_body(checked(response)?, PAGE_LIMIT).await
    })
    .await
}

fn release_api(parts: &[&str]) -> Result<Option<Url>> {
    let [owner, repo, "releases", tail @ ..] = parts else {
        return Ok(None);
    };
    let tag = match tail {
        [] | ["latest"] => None,
        ["tag", _, ..] => {
            let tag = tail[1..].join("/");
            Some(decoded_filename(&tag).into_owned())
        }
        // Includes both /releases/download/... and /releases/latest/download/...
        _ => return Ok(None),
    };
    let mut api = Url::parse("https://api.github.com/")?;
    {
        let mut path = api
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("invalid GitHub API"))?;
        path.clear().extend(["repos", owner, repo, "releases"]);
        if let Some(tag) = tag {
            ensure!(
                !matches!(tag.as_str(), "." | ".."),
                "invalid GitHub release tag"
            );
            path.extend(["tags", &tag]);
        } else {
            path.push("latest");
        }
    }
    Ok(Some(api))
}

#[derive(Deserialize)]
struct Release {
    name: Option<String>,
    tag_name: String,
    assets: Vec<ReleaseAsset>,
}

#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    browser_download_url: Url,
    digest: Option<String>,
    size: u64,
}

async fn github(http: &Http, api: &Url) -> Result<Discovery> {
    let release: Release = serde_json::from_slice(&listing(http, api).await?)?;
    let assets = release
        .assets
        .into_iter()
        .take(ASSETS_LIMIT)
        .filter_map(|item| {
            validate_url(&item.browser_download_url, false).ok()?;
            let mut result = asset(item.browser_download_url, Some(&item.name));
            result.bytes = Some(item.size);
            result.sha256 = item
                .digest
                .as_deref()
                .and_then(|digest| digest.strip_prefix("sha256:"))
                .filter(|digest| {
                    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit())
                })
                .map(str::to_owned);
            Some(result)
        })
        .collect();
    Ok(Discovery {
        title: release.name.unwrap_or(release.tag_name),
        assets,
        note: None,
    })
}

#[derive(Deserialize)]
struct HubItem {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    size: Option<u64>,
    lfs: Option<HubLfs>,
}
#[derive(Deserialize)]
struct HubLfs {
    oid: String,
}

struct Tree<'a> {
    kind: &'static str,
    owner: &'a str,
    repo: &'a str,
    revision: String,
    folder: String,
}

impl<'a> Tree<'a> {
    fn parse(parts: &[&'a str]) -> Option<Self> {
        let (kind, path) = match parts {
            ["datasets", rest @ ..] => ("datasets", rest),
            ["spaces", rest @ ..] => ("spaces", rest),
            [
                "docs" | "organizations" | "collections" | "settings" | "api" | "blog" | "papers"
                | "models",
                ..,
            ] => return None,
            _ => ("models", parts),
        };
        let [owner, repo, tail @ ..] = path else {
            return None;
        };
        let (revision, folder) = match tail {
            [] => ("main".to_owned(), String::new()),
            ["tree", rev, dir @ ..] => (
                decoded_filename(rev).into_owned(),
                decoded_filename(&dir.join("/")).into_owned(),
            ),
            _ => return None,
        };
        if !valid_path(&revision) || (!folder.is_empty() && !valid_path(&folder)) {
            return None;
        }
        Some(Self {
            kind,
            owner,
            repo,
            revision,
            folder,
        })
    }

    fn api(&self) -> Result<Url> {
        let mut api = Url::parse("https://huggingface.co/")?;
        {
            let mut path = api
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid Hub API"))?;
            path.clear().extend([
                "api",
                self.kind,
                self.owner,
                self.repo,
                "tree",
                &self.revision,
            ]);
            if !self.folder.is_empty() {
                path.push(&self.folder);
            }
        }
        api.set_query(Some("recursive=true"));
        Ok(api)
    }

    fn files(&self, items: Vec<HubItem>) -> Result<Discovery> {
        let mut base = Url::parse("https://huggingface.co/")?;
        {
            let mut path = base
                .path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid Hub URL"))?;
            path.clear();
            if self.kind != "models" {
                path.push(self.kind);
            }
            path.extend([self.owner, self.repo, "resolve", &self.revision]);
        }
        let mut assets = Vec::new();
        let mut truncated = false;
        for item in items {
            if item.kind != "file"
                || !valid_path(&item.path)
                || (!self.folder.is_empty()
                    && !item
                        .path
                        .strip_prefix(&self.folder)
                        .is_some_and(|rest| rest.starts_with('/')))
            {
                continue;
            }
            if assets.len() == ASSETS_LIMIT {
                truncated = true;
                break;
            }
            let mut url = base.clone();
            url.path_segments_mut()
                .map_err(|_| anyhow::anyhow!("invalid Hub URL"))?
                .extend(item.path.split('/'));
            let mut asset = asset(url, item.path.rsplit('/').next());
            asset.sha256 = item
                .lfs
                .map(|lfs| lfs.oid)
                .filter(|oid| oid.len() == 64 && oid.bytes().all(|byte| byte.is_ascii_hexdigit()));
            asset.bytes = item.size;
            assets.push(asset);
        }
        Ok(Discovery {
            title: format!("{}/{}", self.owner, self.repo),
            assets,
            note: truncated.then(|| {
                "Showing the first 512 files. Open a subfolder to narrow the list.".into()
            }),
        })
    }

    async fn list(&self, http: &Http) -> Result<Discovery> {
        let bytes = listing(http, &self.api()?).await?;
        self.files(serde_json::from_slice(&bytes)?)
    }
}

pub(super) fn valid_path(path: &str) -> bool {
    path.split('/').all(|part| {
        !matches!(part, "" | "." | "..")
            && !part.contains('\\')
            && !part.chars().any(char::is_control)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_pages_keep_escaping_and_query_on_the_same_origin() -> Result<()> {
        for (input, expected) in [
            (
                "https://github.com/author/project/blob/main/docs/a%20b.pdf?raw=true#L1",
                "https://github.com/author/project/raw/main/docs/a%20b.pdf?raw=true",
            ),
            (
                "https://huggingface.co/a/b/blob/refs%2Fpr%2F7/file.gguf",
                "https://huggingface.co/a/b/resolve/refs%2Fpr%2F7/file.gguf",
            ),
            (
                "https://huggingface.co/datasets/a/b/blob/main/dir/data.parquet",
                "https://huggingface.co/datasets/a/b/resolve/main/dir/data.parquet",
            ),
        ] {
            assert_eq!(file_url(&Url::parse(input)?), Some(Url::parse(expected)?));
        }
        for other in [
            "https://github.com.example.org/a/b/blob/main/a",
            "https://github.com/a/b/tree/main",
            "https://github.com:8443/a/b/blob/main/x",
        ] {
            assert!(file_url(&Url::parse(other)?).is_none());
        }
        Ok(())
    }

    #[test]
    fn github_release_files_do_not_resolve_to_the_listing() -> Result<()> {
        for path in [
            "a/b/releases/latest/download/app.zip",
            "a/b/releases/download/v1/pkg.tar.gz",
        ] {
            assert!(release_api(&path.split('/').collect::<Vec<_>>())?.is_none());
        }
        let tag = release_api(&["a", "b", "releases", "tag", "release", "v1%20test"])?.unwrap();
        assert_eq!(tag.path(), "/repos/a/b/releases/tags/release%2Fv1%20test");
        Ok(())
    }

    #[test]
    fn hub_subtrees_respect_the_folder_and_keep_large_file_digests() -> Result<()> {
        let tree = Tree::parse(&[
            "datasets",
            "owner",
            "repo",
            "tree",
            "refs%2Fpr%2F4",
            "nested",
            "test%20data",
        ])
        .unwrap();
        assert_eq!(
            tree.api()?.path(),
            "/api/datasets/owner/repo/tree/refs%2Fpr%2F4/nested%2Ftest%20data"
        );
        let digest = "a".repeat(64);
        let listing = tree.files(serde_json::from_value(serde_json::json!([
            {"type":"file","path":"nested/test data/文档.parquet","size":123,"lfs":{"oid":digest}},
            {"type":"file","path":"nested/test data/../unrelated.bin"},
            {"type":"file","path":"nested/test data2/other"},
            {"type":"directory","path":"nested/test data/folder"}
        ]))?)?;
        assert_eq!(listing.assets.len(), 1);
        let item = &listing.assets[0];
        assert_eq!(
            item.url.path(),
            "/datasets/owner/repo/resolve/refs%2Fpr%2F4/nested/test%20data/%E6%96%87%E6%A1%A3.parquet"
        );
        assert_eq!(item.sha256.as_deref(), Some(digest.as_str()));
        assert_eq!(item.bytes, Some(123));
        assert_eq!(item.title, "文档.parquet");
        Ok(())
    }
}
