//! A small common subset of the release asset and GitHub's releases/latest response.
use super::{
    DOWNLOAD_PREFIX, InstallFiles, REPO_URL, ReleaseAsset, ReleaseInfo, UpdateEvent,
    parse_release_notes, parse_sha256sums,
};
use anyhow::{Context, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(super) enum Source {
    Manifest,
    Api,
}

#[derive(Debug, Deserialize, Serialize)]
struct Asset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    digest: Option<String>,
}

impl Asset {
    fn checksum(&self) -> Option<&str> {
        self.digest
            .as_deref()?
            .strip_prefix("sha256:")
            .filter(|hash| is_sha256(hash))
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub(super) struct Release {
    schema_version: Option<u32>,
    tag_name: String,
    #[serde(default)]
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

pub(super) fn version(tag: &str) -> Result<Version> {
    let raw = tag.trim();
    let raw = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    Version::parse(raw).context("invalid release version")
}

pub(super) fn stable_tag(tag: &str) -> Result<Version> {
    let latest = version(tag)?;
    ensure!(
        latest.pre.is_empty() && latest.build.is_empty() && tag == format!("v{latest}"),
        "not a stable release tag"
    );
    Ok(latest)
}

// A new tag must be backed by validated assets. A cached redirect alone
// can only confirm that the installed version is current.
pub(super) fn from_page(
    tag: &str,
    sums: Option<&str>,
    current: &str,
    arch: &str,
) -> Result<UpdateEvent> {
    let latest = stable_tag(tag)?;
    let installed = version(current)?;
    if latest.cmp_precedence(&installed).is_le() {
        return Ok(UpdateEvent::UpToDate(installed.to_string()));
    }
    let sums = sums.context("release needs installer metadata")?;
    let name = format!("Folira-{latest}-{arch}.dmg");
    let digest = parse_sha256sums(sums, &name).context("invalid installer checksum")?;
    let file = |name: String, size, sha256| ReleaseAsset {
        download_url: format!("{DOWNLOAD_PREFIX}{tag}/{name}"),
        name,
        size,
        sha256,
    };
    Ok(UpdateEvent::Available(ReleaseInfo {
        version: latest.to_string(),
        html_url: format!("{REPO_URL}/releases/tag/{tag}"),
        notes: Vec::new(),
        files: Some(std::sync::Arc::new(InstallFiles {
            dmg: file(name, 0, Some(digest)),
            checksums: file("SHA256SUMS.txt".into(), sums.len() as u64, None),
        })),
    }))
}

pub(super) fn is_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

impl Release {
    pub(super) fn matches_tag(&self, tag: &str) -> bool {
        self.tag_name == tag
    }

    fn asset(&self, name: &str) -> Option<&Asset> {
        let mut matches = self.assets.iter().filter(|a| a.name == name);
        let asset = matches.next()?;
        let expected = format!("{DOWNLOAD_PREFIX}{}/{name}", self.tag_name);
        (matches.next().is_none()
            && asset.browser_download_url == expected
            && (asset.digest.is_none() || asset.checksum().is_some()))
        .then_some(asset)
    }

    fn file(&self, name: &str) -> Option<ReleaseAsset> {
        self.asset(name).map(|asset| ReleaseAsset {
            name: asset.name.clone(),
            download_url: asset.browser_download_url.clone(),
            size: asset.size,
            sha256: asset.checksum().map(str::to_ascii_lowercase),
        })
    }

    /// The same checks apply on disk and on the wire. Only exact versioned
    /// assets are installable, never an arbitrary URL supplied by the feed.
    pub(super) fn resolve(&self, source: Source, current: &str, arch: &str) -> Result<UpdateEvent> {
        let latest = version(&self.tag_name)?;
        ensure!(
            !self.prerelease && !self.draft && latest.pre.is_empty() && latest.build.is_empty(),
            "not a stable release"
        );
        let tag = &self.tag_name;
        let page = format!("{REPO_URL}/releases/tag/{tag}");
        if source == Source::Manifest {
            ensure!(
                self.schema_version == Some(1),
                "unsupported manifest schema"
            );
            ensure!(
                *tag == format!("v{latest}") && self.html_url == page && self.body.is_some(),
                "invalid release metadata"
            );
            for name in [
                format!("Folira-{latest}-arm64.dmg"),
                format!("Folira-{latest}-x86_64.dmg"),
                "SHA256SUMS.txt".to_owned(),
            ] {
                ensure!(
                    self.asset(&name)
                        .is_some_and(|a| a.size > 0 && a.checksum().is_some()),
                    "invalid or missing {name}"
                );
            }
        }
        let installed = version(current)?;
        if latest.cmp_precedence(&installed).is_le() {
            return Ok(UpdateEvent::UpToDate(installed.to_string()));
        }
        let name = format!("Folira-{latest}-{arch}.dmg");
        let files = self
            .file(&name)
            .zip(self.file("SHA256SUMS.txt"))
            .map(|(dmg, checksums)| std::sync::Arc::new(InstallFiles { dmg, checksums }));
        Ok(UpdateEvent::Available(ReleaseInfo {
            version: latest.to_string(),
            html_url: if page == self.html_url {
                page
            } else {
                format!("{REPO_URL}/releases")
            },
            notes: self.body.as_deref().map_or_default(parse_release_notes),
            files,
        }))
    }
}
