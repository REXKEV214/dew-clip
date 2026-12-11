use super::{CheckError, Release, ReleaseAsset};
use semver::Version;
use serde::Deserialize;
use std::cmp::Ordering;
use std::time::Duration;
use tauri::Url;

pub(super) const ENDPOINT: &str = "https://api.github.com/repos/REXKEV214/dew-clip/releases/latest";
pub(super) const RELEASES: &str = "https://github.com/REXKEV214/dew-clip/releases/";
pub(super) const DOWNLOADS: &str = "https://github.com/REXKEV214/dew-clip/releases/download/";
pub(super) const MAX_ASSET_SIZE: u64 = 64 * 1024 * 1024;
const MAX_RETRY_AFTER_SECS: u64 = 24 * 60 * 60;
const NOTES_PREVIEW_LIMIT: usize = 1200;

#[derive(Default)]
pub(super) struct Response {
    status: i32,
    body: Vec<u8>,
    etag: String,
    rate_limit_reset: String,
    retry_after: String,
}

pub(super) enum CheckResult {
    Fresh {
        release: Option<Release>,
        etag: Option<String>,
    },
    Unchanged,
}

#[derive(Debug)]
pub(super) struct Failure {
    pub(super) kind: CheckError,
    pub(super) retry_after: Option<Duration>,
    pub(super) detail: &'static str,
}

impl Failure {
    pub(super) fn new(kind: CheckError, detail: &'static str) -> Self {
        Self {
            kind,
            retry_after: None,
            detail,
        }
    }
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    #[serde(default)]
    assets: serde_json::Value,
}

pub(super) fn dmg_name(version: &Version) -> String {
    format!("DewClip_{version}.dmg")
}

pub(super) fn valid_asset(asset: &ReleaseAsset, base: &str) -> bool {
    let raw = &asset.download_url;
    if asset.size == 0
        || asset.size > MAX_ASSET_SIZE
        || asset.sha256.len() != 64
        || !asset.sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
        || raw.len() > 512
        || !raw.starts_with(base)
        || raw.chars().any(|ch| ch.is_control() || ch == '\\')
    {
        return false;
    }
    let (Ok(url), Ok(base)) = (Url::parse(raw), Url::parse(base)) else {
        return false;
    };
    url.origin() == base.origin()
        && url.username().is_empty()
        && url.password().is_none()
        && url.path().starts_with(base.path())
        && url.as_str().len() <= 512
}

fn release_asset(
    assets: &serde_json::Value,
    version: &Version,
    base: &str,
) -> Option<ReleaseAsset> {
    let name = dmg_name(version);
    let mut matching = assets
        .as_array()?
        .iter()
        .filter(|asset| asset["name"].as_str() == Some(&name));
    let asset = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    let asset = ReleaseAsset {
        size: asset["size"].as_u64()?,
        sha256: asset["digest"]
            .as_str()?
            .strip_prefix("sha256:")?
            .to_ascii_lowercase(),
        download_url: asset["browser_download_url"].as_str()?.to_owned(),
    };
    valid_asset(&asset, base).then_some(asset)
}

pub(super) fn parse_version(tag: &str) -> Option<Version> {
    let tag = tag.trim();
    let version = tag.strip_prefix(['v', 'V']).unwrap_or(tag);
    if version.len() > 128 {
        return None;
    }
    Version::parse(version).ok()
}

pub(super) fn release_url(raw: &str, base: &str) -> String {
    if raw.len() <= 512
        && raw.starts_with(base)
        && !raw.chars().any(|ch| ch.is_control() || ch == '\\')
    {
        if let (Ok(url), Ok(base)) = (Url::parse(raw), Url::parse(base)) {
            if url.as_str().len() <= 512
                && url.origin() == base.origin()
                && url.username().is_empty()
                && url.password().is_none()
                && url.path().starts_with(base.path())
            {
                return url.into();
            }
        }
    }
    format!("{base}latest")
}

fn preview_notes(notes: &str) -> String {
    let mut preview = String::new();
    let mut blank_line = false;
    for line in notes.lines() {
        let mut clean_line = line.replace('\t', "    ");
        clean_line.retain(|ch| !ch.is_control());
        let line = clean_line.trim_end();
        if line.is_empty() {
            blank_line = true;
            continue;
        }

        let separator = if preview.is_empty() {
            ""
        } else if blank_line {
            "\n\n"
        } else {
            "\n"
        };
        if preview.len() + separator.len() + line.len() > NOTES_PREVIEW_LIMIT {
            if preview.is_empty() {
                let mut end = NOTES_PREVIEW_LIMIT;
                while !line.is_char_boundary(end) {
                    end -= 1;
                }
                preview.push_str(line[..end].trim_end());
            }
            if preview
                .lines()
                .next_back()
                .is_some_and(|last| last.trim_start().starts_with('#'))
            {
                let heading_start = preview.rfind('\n').map_or(0, |newline| newline + 1);
                preview.truncate(preview[..heading_start].trim_end().len());
            }
            break;
        }
        preview.push_str(separator);
        preview.push_str(line);
        blank_line = false;
    }
    preview
}

fn release_from_body(body: &[u8], base: &str) -> Result<Option<Release>, Failure> {
    let remote: GithubRelease = serde_json::from_slice(body)
        .map_err(|_| Failure::new(CheckError::Failed, "invalid release JSON"))?;
    let Some(version) = parse_version(&remote.tag_name) else {
        return Ok(None);
    };
    if remote.draft || remote.prerelease || !version.pre.is_empty() {
        return Ok(None);
    }
    Ok(Some(Release {
        asset: release_asset(&remote.assets, &version, &format!("{base}download/")),
        version,
        release_url: release_url(&remote.html_url, base),
        notes_preview: preview_notes(remote.body.as_deref().unwrap_or_default()),
    }))
}

pub(super) fn newer_than(version: &Version, other: &Version) -> bool {
    version.cmp_precedence(other) == Ordering::Greater
}

pub(super) fn valid_etag(etag: &str) -> bool {
    !etag.is_empty() && etag.len() <= 512 && etag.bytes().all(|byte| (0x20..=0x7e).contains(&byte))
}

impl Response {
    pub(super) fn interpret(self, base: &str, now_ms: i64) -> Result<CheckResult, Failure> {
        match self.status {
            200 => Ok(CheckResult::Fresh {
                release: release_from_body(&self.body, base)?,
                etag: valid_etag(&self.etag).then_some(self.etag),
            }),
            304 => Ok(CheckResult::Unchanged),
            404 => Ok(CheckResult::Fresh {
                release: None,
                etag: None,
            }),
            403 | 429 => {
                let now = now_ms.div_euclid(1000);
                let until = |seconds: i64| u64::try_from(seconds.saturating_sub(now)).ok();
                let reset = self.rate_limit_reset.parse::<i64>().ok().and_then(until);
                let retry = self.retry_after.parse::<u64>().ok().or_else(|| {
                    chrono::DateTime::parse_from_rfc2822(&self.retry_after)
                        .ok()
                        .and_then(|date| until(date.timestamp()))
                });
                Err(Failure {
                    kind: CheckError::RateLimited,
                    retry_after: reset
                        .max(retry)
                        .map(|seconds| Duration::from_secs(seconds.min(MAX_RETRY_AFTER_SECS))),
                    detail: "GitHub rate limit",
                })
            }
            -1 => Err(Failure::new(CheckError::Offline, "network unavailable")),
            -2 => Err(Failure::new(CheckError::Timeout, "request timed out")),
            -4 => Err(Failure::new(
                CheckError::Failed,
                "release response exceeds 256 KB",
            )),
            _ => Err(Failure::new(CheckError::Failed, "release request failed")),
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn fetch(endpoint: &str, etag: Option<&str>) -> Response {
    use std::ffi::{c_char, c_void, CStr, CString};

    type Callback = unsafe extern "C" fn(
        *mut c_void,
        i32,
        *const u8,
        usize,
        *const c_char,
        *const c_char,
        *const c_char,
    );
    extern "C" {
        fn dewclip_fetch_latest_release(
            url: *const c_char,
            etag: *const c_char,
            context: *mut c_void,
            callback: Callback,
        );
    }

    unsafe extern "C" fn receive(
        context: *mut c_void,
        status: i32,
        body: *const u8,
        len: usize,
        etag: *const c_char,
        reset: *const c_char,
        retry: *const c_char,
    ) {
        let header = |ptr| {
            if ptr == std::ptr::null() {
                String::new()
            } else {
                unsafe { CStr::from_ptr(ptr) }
                    .to_string_lossy()
                    .into_owned()
            }
        };
        // The bridge calls back synchronously once, with buffers alive through this function.
        *context.cast::<Response>() = Response {
            status,
            body: if len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(body, len).to_vec()
            },
            etag: header(etag),
            rate_limit_reset: header(reset),
            retry_after: header(retry),
        };
    }

    let endpoint = CString::new(endpoint).expect("release endpoint without NUL");
    let etag = CString::new(etag.unwrap_or_default()).expect("validated ETag");
    let mut response = Response::default();
    unsafe {
        dewclip_fetch_latest_release(
            endpoint.as_ptr(),
            etag.as_ptr(),
            (&mut response as *mut Response).cast(),
            receive,
        );
    }
    response
}

#[cfg(not(target_os = "macos"))]
pub(super) fn fetch(_endpoint: &str, _etag: Option<&str>) -> Response {
    Response::default()
}

#[cfg(test)]
mod tests;
