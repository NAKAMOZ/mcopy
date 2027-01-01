//! The GitHub Releases API client.
//!
//! Only one endpoint is used, unauthenticated: the release marked latest.
//! At one request per day the 60/hour anonymous rate limit is irrelevant, and
//! not sending a token keeps mcopy from ever holding a credential.

use std::time::Duration;

/// The `releases/latest` endpoint for this repository.
const API_URL: &str =
    "https://api.github.com/repos/NAKAMOZ/mcopy/releases/latest";

/// A launch must not wait on a slow network. Exceeding this simply means no
/// update prompt this run.
const CHECK_TIMEOUT: Duration = Duration::from_secs(6);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const READ_TIMEOUT: Duration = Duration::from_secs(30);

/// One downloadable file attached to a release.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(rename = "browser_download_url")]
    pub url: String,
}

#[derive(Debug, serde::Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

/// The latest published release.
#[derive(Debug)]
pub struct Release {
    pub version: semver::Version,
    pub assets: Vec<Asset>,
}

fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(format!("mcopy/{}", crate::platform::CURRENT_VERSION))
}

/// A package may take minutes. Bound each wait for data, not the whole body.
pub(super) fn download_client(
    read_timeout: Duration,
) -> reqwest::ClientBuilder {
    client()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(read_timeout)
}

pub(super) fn release_client() -> reqwest::ClientBuilder {
    client().timeout(CHECK_TIMEOUT)
}

/// Release metadata and checksum lists are small. Enforce the limit even
/// when a response is chunked or omits Content-Length.
pub(super) async fn metadata(
    mut response: reqwest::Response,
) -> anyhow::Result<Vec<u8>> {
    const LIMIT: usize = 2 * 1024 * 1024;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= LIMIT - body.len(),
            crate::i18n::t("Update metadata too large")
        );
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn release(raw: RawRelease) -> anyhow::Result<Release> {
    let tag = raw.tag_name;
    let version =
        semver::Version::parse(tag.strip_prefix('v').unwrap_or(&tag))?;
    // A filename from release metadata also becomes a local cache path.
    // Only take literal filenames from this repository and the selected tag.
    let prefix =
        format!("https://github.com/NAKAMOZ/mcopy/releases/download/{tag}/");
    let assets = raw
        .assets
        .into_iter()
        .filter(|asset| {
            !asset.name.starts_with('.')
                && !asset.name.is_empty()
                && asset
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_+".contains(&b))
                && asset.url.strip_prefix(&prefix) == Some(asset.name.as_str())
        })
        .collect();
    Ok(Release { version, assets })
}

/// Fetch and parse the latest release.
pub async fn fetch_latest_release() -> anyhow::Result<Release> {
    let response = release_client()
        .https_only(true)
        .build()?
        .get(API_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;
    release(serde_json::from_slice(&metadata(response).await?)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_payload_parses() {
        let payload = r#"{
            "tag_name": "v0.4.0",
            "assets": [
                {
                    "name": "mcopy-0.4.0-x86_64.AppImage",
                    "browser_download_url": "https://example.invalid/a.AppImage"
                }
            ]
        }"#;

        let raw: RawRelease = serde_json::from_str(payload).unwrap();
        assert_eq!(raw.tag_name, "v0.4.0");
        assert_eq!(raw.assets.len(), 1);
        assert_eq!(raw.assets[0].name, "mcopy-0.4.0-x86_64.AppImage");
        assert_eq!(raw.assets[0].url, "https://example.invalid/a.AppImage");
    }

    /// A release with no attached files is not an error, just nothing to offer.
    #[test]
    fn a_release_without_assets_parses() {
        let raw: RawRelease =
            serde_json::from_str(r#"{"tag_name": "v0.4.0"}"#).unwrap();
        assert!(raw.assets.is_empty());
    }

    #[test]
    fn the_v_prefix_is_stripped_before_parsing() {
        let version = semver::Version::parse("v0.4.0".trim_start_matches('v'))
            .expect("a tag must parse once the prefix is gone");
        assert_eq!(version, semver::Version::new(0, 4, 0));
    }

    #[test]
    fn assets_must_belong_to_the_selected_release_and_be_plain_names() {
        let base = "https://github.com/NAKAMOZ/mcopy/releases/download/v1.2.3";
        let asset = |name: &str| Asset {
            name: name.into(),
            url: format!("{base}/{name}"),
        };
        let mut wrong_tag = asset("wrong-tag.pkg");
        wrong_tag.url = wrong_tag.url.replace("v1.2.3", "v1.0.0");
        let mut other_host = asset("other-host.pkg");
        other_host.url =
            other_host.url.replace("github.com", "example.invalid");
        let parsed = release(RawRelease {
            tag_name: "v1.2.3".into(),
            assets: vec![
                asset("SHA256SUMS"),
                asset("mcopy-1.2.3.pkg"),
                asset("mcopy-../dir.pkg"),
                asset(r"mcopy-..\dir.pkg"),
                asset("mcopy-file:extra.pkg"),
                asset("mcopy-%2F.pkg"),
                other_host,
                wrong_tag,
            ],
        })
        .unwrap();
        let names: Vec<_> =
            parsed.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["SHA256SUMS", "mcopy-1.2.3.pkg"]);
    }
}
