//! Checking GitHub for a newer mcopy, and installing it when the user agrees.
//!
//! Three rules shape this module:
//!
//! - **It never blocks the work.** The check runs only on a bare `mcopy`
//!   launch, never from `copy` or `paste` — those are invoked once per selected
//!   item by the file manager and must not wait on the network.
//! - **It is quiet.** At most one request a day (see [`cache`]), and nothing is
//!   shown unless there is genuinely a newer version.
//! - **It verifies before it executes.** Check the download against the
//!   release's `SHA256SUMS` and require a matching Windows publisher.

mod asset;
mod cache;
mod github;
mod installer;

use crate::{log_info, log_warn};

pub use asset::UpdateStyle;
pub use installer::open_releases_page;

/// A release newer than the running build.
#[derive(Clone, Debug)]
pub struct UpdateInfo {
    /// The new version.
    pub version: semver::Version,
    /// The version running now, for the prompt's "x → y" line.
    pub current: semver::Version,
    /// How this build can be updated.
    pub style: UpdateStyle,
    /// The artifact for this platform. Absent for [`UpdateStyle::Manual`].
    asset: Option<github::Asset>,
    /// The release's checksum manifest.
    checksums: Option<github::Asset>,
}

/// Check for a newer release, subject to the daily throttle.
///
/// Returns `None` whenever there is nothing to show the user: not due yet,
/// offline, already current, or a release that carries no artifact this
/// platform can use. Every failure is logged and swallowed — an update check
/// must never be the reason mcopy fails to start.
pub async fn check_for_update() -> Option<UpdateInfo> {
    if !cache::is_due() {
        return None;
    }

    // Recorded before the request: a server that hangs until the timeout must
    // not leave every later launch retrying it.
    cache::record_checked_now();

    let current = match semver::Version::parse(crate::platform::CURRENT_VERSION)
    {
        Ok(current) => current,
        Err(error) => {
            log_warn!("could not parse the running version: {error}");
            return None;
        },
    };

    let release = match github::fetch_latest_release().await {
        Ok(release) => release,
        Err(error) => {
            log_warn!("update check failed: {error}");
            return None;
        },
    };

    if release.version <= current {
        log_info!("already at the latest version ({current})");
        return None;
    }

    let style = asset::update_style();
    let picked = asset::pick_for_this_platform(&release.assets).cloned();
    let checksums = release
        .assets
        .iter()
        .find(|candidate| candidate.name == asset::CHECKSUM_ASSET)
        .cloned();

    if style == UpdateStyle::Automatic {
        // A release without both the installer and its checksums can only
        // be offered through the manual path.
        if picked.is_none() || checksums.is_none() {
            log_warn!(
                "release {} has no verifiable artifact for this platform",
                release.version
            );
            return Some(UpdateInfo {
                version: release.version,
                current,
                style: UpdateStyle::Manual,
                asset: None,
                checksums: None,
            });
        }
    }

    Some(UpdateInfo {
        version: release.version,
        current,
        style,
        asset: picked,
        checksums,
    })
}

/// Download the update, verify it, and hand it to the OS installer.
///
/// Only meaningful for [`UpdateStyle::Automatic`]; the manual path opens the
/// releases page instead.
pub async fn download_and_install(
    info: &UpdateInfo,
) -> anyhow::Result<Outcome> {
    use installer::{UpdateInstaller, Updater};

    let asset = info.asset.as_ref().ok_or_else(|| {
        anyhow::anyhow!(crate::i18n::t("no artifact for this platform"))
    })?;
    let checksums = info.checksums.as_ref().ok_or_else(|| {
        anyhow::anyhow!(crate::i18n::t("this release publishes no checksums"))
    })?;

    let client = github::download_client(github::READ_TIMEOUT)
        .https_only(true)
        .build()?;
    let destination = Updater::download_path(&asset.name)?;
    let expected =
        download_verified(&client, asset, checksums, &destination).await?;
    #[cfg(target_os = "windows")]
    let _guard = installer::verified_installer(&destination, &expected)?;
    #[cfg(not(target_os = "windows"))]
    let _ = expected;
    Updater::install(&destination)?;

    Ok(Outcome {
        message: Updater::completion_message(),
        should_exit: Updater::should_exit_after_install(),
    })
}

/// What the caller should do once an install has been handed off.
pub struct Outcome {
    pub message: &'static str,
    pub should_exit: bool,
}

/// Keep the temporary file alive through verification. An error or dropped
/// future at either stage removes only this attempt's file.
async fn download_verified(
    client: &reqwest::Client,
    asset: &github::Asset,
    checksums: &github::Asset,
    destination: &std::path::Path,
) -> anyhow::Result<String> {
    use futures::StreamExt;
    use std::io::Write;

    let dir = destination.parent().ok_or_else(|| {
        anyhow::anyhow!(crate::i18n::t("missing download directory"))
    })?;
    let response = client.get(&asset.url).send().await?.error_for_status()?;
    let mut stream = response.bytes_stream();
    let mut file = tempfile::NamedTempFile::new_in(dir)?;

    while let Some(chunk) = stream.next().await {
        file.write_all(&chunk?)?;
    }
    file.flush()?;
    let expected = verify(client, checksums, &asset.name, file.path()).await?;
    file.persist(destination)?;
    Ok(expected)
}

/// Confirm the download matches the digest the release published.
async fn verify(
    client: &reqwest::Client,
    checksums: &github::Asset,
    asset_name: &str,
    downloaded: &std::path::Path,
) -> anyhow::Result<String> {
    let response = client
        .get(&checksums.url)
        .send()
        .await?
        .error_for_status()?;
    let manifest = String::from_utf8(github::metadata(response).await?)?;

    let expected =
        asset::expected_digest(&manifest, asset_name).ok_or_else(|| {
            anyhow::anyhow!(crate::tf!(
                "{asset_name} is not listed in {}",
                "{asset_name} şu listede bulunamadı: {}",
                checksums.name
            ))
        })?;

    let actual = asset::digest_of(downloaded)?;
    if actual != expected {
        anyhow::bail!(crate::i18n::t(
            "the download did not match its published checksum and was discarded"
        ));
    }

    log_info!("verified {asset_name} against {}", checksums.name);
    Ok(expected)
}

/// Exposed for the prompt window, which shows the file it is about to fetch.
impl UpdateInfo {
    pub fn asset_name(&self) -> Option<&str> {
        self.asset.as_ref().map(|asset| asset.name.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Send the first part immediately, then one byte per interval.
    async fn serve(body: &str, delay: Duration, tail: &str) -> String {
        let listener =
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len() + tail.len()
        );
        let tail = tail.to_owned();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
            socket.write_all(response.as_bytes()).await.unwrap();
            for byte in tail.bytes() {
                tokio::time::sleep(delay).await;
                if socket.write_u8(byte).await.is_err() {
                    break;
                }
            }
        });
        format!("http://{address}/asset")
    }

    #[tokio::test]
    async fn release_body_has_a_total_deadline_even_with_progress() {
        let url = serve("a", Duration::from_secs(1), "bcdefgh").await;
        let response = github::release_client()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        assert!(response.bytes().await.unwrap_err().is_timeout());
    }

    #[tokio::test]
    async fn a_progressing_download_can_outlast_the_release_check() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package");
        let package = package("a", Duration::from_secs(1), "bcdefgh").await;
        let checksums = manifest(
            "9c56cc51b374c3ba189210d5b6d4bf57790d351c96c47c02190ecf1e430635ab",
        )
        .await;
        let client = github::download_client(github::READ_TIMEOUT)
            .no_proxy()
            .build()
            .unwrap();
        download_verified(&client, &package, &checksums, &path)
            .await
            .unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"abcdefgh");
    }

    async fn package(start: &str, delay: Duration, end: &str) -> github::Asset {
        github::Asset {
            name: "package".into(),
            url: serve(start, delay, end).await,
        }
    }

    async fn manifest(digest: &str) -> github::Asset {
        github::Asset {
            name: asset::CHECKSUM_ASSET.into(),
            url: serve(&format!("{digest}  package\n"), Duration::ZERO, "")
                .await,
        }
    }

    #[tokio::test]
    async fn a_stalled_download_times_out_and_removes_partial_data() {
        let package = package("a", Duration::from_secs(10), "b").await;
        assert_timeout_cleans_up(package, manifest("").await).await;
    }

    #[tokio::test]
    async fn oversized_metadata_is_rejected() {
        let url =
            serve(&"a".repeat(2 * 1024 * 1024 + 1), Duration::ZERO, "").await;
        let response = github::release_client()
            .no_proxy()
            .build()
            .unwrap()
            .get(url)
            .send()
            .await
            .unwrap();
        let error = github::metadata(response).await.unwrap_err();
        assert!(error.to_string().contains("too large"));
    }

    #[tokio::test]
    async fn a_stalled_manifest_leaves_no_unverified_package() {
        let package = package("unverified", Duration::ZERO, "").await;
        let checksums = github::Asset {
            name: asset::CHECKSUM_ASSET.into(),
            url: serve("0", Duration::from_secs(10), "0").await,
        };
        assert_timeout_cleans_up(package, checksums).await;
    }

    async fn assert_timeout_cleans_up(
        package: github::Asset,
        checksums: github::Asset,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package");
        let client = github::download_client(Duration::from_millis(300))
            .no_proxy()
            .build()
            .unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(3),
            download_verified(&client, &package, &checksums, &path),
        )
        .await
        .expect("stalled connection did not time out");
        assert!(
            result
                .unwrap_err()
                .downcast_ref::<reqwest::Error>()
                .unwrap()
                .is_timeout()
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_failed_checksum_never_replaces_an_existing_download() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("package");
        std::fs::write(&path, "previous").unwrap();
        let package = package("unverified", Duration::ZERO, "").await;
        let checksums = manifest(&"0".repeat(64)).await;
        let client = github::download_client(github::READ_TIMEOUT)
            .no_proxy()
            .build()
            .unwrap();
        let error = download_verified(&client, &package, &checksums, &path)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("checksum"));
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
        assert_eq!(std::fs::read(path).unwrap(), b"previous");
    }

    fn info(style: UpdateStyle) -> UpdateInfo {
        UpdateInfo {
            version: semver::Version::new(0, 4, 0),
            current: semver::Version::new(0, 3, 1),
            style,
            asset: None,
            checksums: None,
        }
    }

    /// The whole point of the check: a strictly newer version is an update, an
    /// equal or older one is not. A string compare would get 0.3.10 wrong.
    #[test]
    fn versions_compare_numerically() {
        let current = semver::Version::parse("0.3.9").unwrap();
        let newer = semver::Version::parse("0.3.10").unwrap();
        assert!(newer > current);
        assert!(current <= current.clone());
    }

    /// An automatic update with nothing to download must not be offered as one
    /// — pressing the button would fail with no artifact to fetch.
    #[test]
    fn an_automatic_update_without_an_asset_cannot_install() {
        let info = info(UpdateStyle::Automatic);
        assert!(info.asset_name().is_none());
    }

    #[test]
    fn a_manual_update_has_no_asset() {
        let info = info(UpdateStyle::Manual);
        assert_eq!(info.style, UpdateStyle::Manual);
        assert!(info.asset_name().is_none());
    }
}
