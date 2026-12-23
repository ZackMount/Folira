use super::{CURRENT_VERSION, DOWNLOAD_PREFIX, LATEST_PAGE, RELEASES_API_URL};
use anyhow::{Context, Result, ensure};
use std::{
    io::Read,
    process::{Command, Stdio},
    str::FromStr,
};

pub(super) const MANIFEST_URL: &str =
    "https://github.com/ZackMount/Folira/releases/latest/download/update.json";
pub(super) const MAX_BYTES: u64 = 512 * 1024;
pub(super) const MAX_COOLDOWN: i64 = 24 * 60 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Request<'a> {
    Latest,
    Manifest(Option<&'a str>),
    Checksums(&'a str),
    Api,
}

#[derive(Default)]
pub(super) struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub remaining: Option<u64>,
    pub reset: Option<i64>,
    pub retry_after: Option<String>,
    pub date: Option<i64>,
    pub redirect: Option<String>,
}

fn http_time(raw: &str) -> Option<i64> {
    let Ok(time) = httpdate::parse_http_date(raw) else {
        return None;
    };
    Some(chrono::DateTime::<chrono::Utc>::from(time).timestamp())
}

fn header_number<T: FromStr>(line: Option<&str>) -> Option<T> {
    let raw = line.filter(|s| !s.is_empty())?;
    if let Ok(n) = raw.parse() {
        Some(n)
    } else {
        crate::logging::warn("updater", "Invalid rate limit header");
        None
    }
}

impl Reply {
    // Only the release page stops at the first redirect. Asset requests
    // follow the CDN without recording intermediate signed URLs.
    fn parse(headers: &[u8], body: Vec<u8>) -> Result<Self> {
        let mut lines = std::str::from_utf8(headers)?.lines();
        let status = lines.next().context("missing HTTP status")?.parse()?;
        let remaining = header_number(lines.next());
        let reset = header_number(lines.next());
        let retry_after = lines.next().filter(|s| !s.is_empty()).map(str::to_owned);
        let date = lines.next().and_then(http_time);
        let redirect = lines.next().filter(|v| !v.is_empty()).map(str::to_owned);
        Ok(Self {
            status,
            body,
            remaining,
            reset,
            retry_after,
            date,
            redirect,
        })
    }

    pub fn cooldown(&self, now: i64) -> Option<i64> {
        let exhausted = self.remaining == Some(0);
        let limited = match self.status {
            429 => true,
            403 => {
                exhausted
                    || self.retry_after.is_some()
                    || String::from_utf8_lossy(&self.body)
                        .to_ascii_lowercase()
                        .contains("rate limit")
            }
            200 => exhausted,
            _ => false,
        };
        if !limited {
            return None;
        }
        let server = self.date.unwrap_or(now);
        let retry = self.retry_after.as_deref().and_then(|s| {
            if let Ok(delta) = s.parse::<u64>() {
                Some(i64::try_from(delta).unwrap_or(i64::MAX))
            } else {
                http_time(s).map(|t| t.saturating_sub(server))
            }
        });
        let reset = self
            .reset
            .filter(|_| exhausted)
            .map(|t| t.saturating_sub(server));
        let delay = retry.max(reset).filter(|&s| s > 0).unwrap_or(60);
        Some(now.saturating_add(delay.min(MAX_COOLDOWN)))
    }
}

pub(super) fn curl() -> Command {
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args([
        "--disable",
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "5",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--tlsv1.2",
        "--user-agent",
        &format!("{}/{CURRENT_VERSION}", crate::NAME),
    ])
    .stdin(Stdio::null());
    cmd
}

pub(super) fn fetch(request: Request<'_>) -> Result<Reply> {
    const HEADERS: &str = concat!(
        "%{http_code}\n%header{x-ratelimit-remaining}\n",
        "%header{x-ratelimit-reset}\n%header{retry-after}\n%header{date}\n%{redirect_url}\n"
    );
    let mut cmd = curl();
    let (url, accept) = match request {
        Request::Latest => {
            cmd.args(["--no-location", "--output", "/dev/null"]);
            (LATEST_PAGE.to_owned(), "text/html")
        }
        Request::Manifest(None) => (MANIFEST_URL.to_owned(), "application/json"),
        Request::Manifest(Some(tag)) => (
            format!("{DOWNLOAD_PREFIX}{tag}/update.json"),
            "application/json",
        ),
        Request::Checksums(tag) => (
            format!("{DOWNLOAD_PREFIX}{tag}/SHA256SUMS.txt"),
            "text/plain",
        ),
        Request::Api => (RELEASES_API_URL.to_owned(), "application/vnd.github+json"),
    };
    let file = if request == Request::Latest {
        None
    } else {
        let file = tempfile::NamedTempFile::new()?;
        cmd.arg("--output").arg(file.path());
        Some(file)
    };
    let result = cmd
        .args([
            "--connect-timeout",
            "5",
            "--max-time",
            "12",
            "--max-filesize",
            &MAX_BYTES.to_string(),
            "-H",
            &format!("Accept: {accept}"),
            "--write-out",
            HEADERS,
        ])
        .arg(url)
        .output()?;
    ensure!(result.status.success(), "curl {}", result.status);
    let mut body = Vec::new();
    if let Some(file) = file {
        file.take(MAX_BYTES + 1).read_to_end(&mut body)?;
    }
    ensure!(body.len() as u64 <= MAX_BYTES, "oversized release metadata");
    Reply::parse(&result.stdout, body)
}

#[cfg(test)]
mod tests {
    use super::{MAX_COOLDOWN, Reply};
    const HTTP_DATE: &str = "Sat, 19 Dec 2026 06:08:47 GMT";

    #[test]
    fn github_headers_distinguish_quota_from_other_forbidden_requests() {
        let epoch = 1_797_660_527;
        let denied = Reply::parse(
            format!("403\n0\n1797660982\n\n{HTTP_DATE}\n").as_bytes(),
            Vec::new(),
        )
        .unwrap();
        assert_eq!(denied.cooldown(epoch), Some(1_797_660_982));
        assert_eq!(denied.cooldown(100), Some(555));
        for status in [
            b"403\n\n\n\n\n".as_slice(),
            b"403\n42\n1797660982\n\n\n",
            b"500\n0\n1797660982\n\n\n",
        ] {
            assert_eq!(
                Reply::parse(status, Vec::new()).unwrap().cooldown(epoch),
                None
            );
        }
        let secondary = Reply::parse(
            b"403\n45\n1797660982\n\n\n",
            br#"{"message":"You have exceeded a secondary rate limit."}"#.to_vec(),
        )
        .unwrap();
        assert_eq!(secondary.cooldown(epoch), Some(epoch + 60));
    }

    #[test]
    fn retry_after_supports_dates_seconds_and_invalid_or_excessive_values() {
        for (value, expected) in [
            ("20", 20),
            ("Sat, 19 Dec 2026 06:10:47 GMT", 120),
            ("malformed", 60),
            ("0", 60),
            ("18446744073709551615", MAX_COOLDOWN),
        ] {
            let response = Reply::parse(
                format!("429\n\n\n{value}\n{HTTP_DATE}\n").as_bytes(),
                Vec::new(),
            )
            .unwrap();
            assert_eq!(response.cooldown(500), Some(500 + expected));
        }
        let both = Reply::parse(b"403\n0\n2100\n120\n\n", Vec::new()).unwrap();
        assert_eq!(both.cooldown(2000), Some(2120));
        assert_eq!(both.cooldown(500), Some(2100));
        assert!(Reply::parse(b"bad\n", Vec::new()).is_err());
    }
}
