use super::{
    cache::{Part, UpdateCache},
    http, Release,
};
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    Mutex,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Deferred {
    Slow,
    Restricted,
    Space,
    Storage,
    Failed,
}

#[derive(Default)]
pub(super) struct Transfer {
    pub cancelled: AtomicBool,
    pub received: AtomicU64,
    preparing: Mutex<()>,
}

impl Transfer {
    pub fn cancel(&self) {
        let _preparing = self.preparing.lock().unwrap();
        self.cancelled.store(true, Relaxed);
    }
}

#[derive(Serialize)]
pub(super) struct Policy<'a> {
    pub base: &'a str,
    pub hosts: &'a [&'a str],
    pub size: u64,
    pub idle: f64,
    pub grace: f64,
    pub sample: f64,
    pub window: f64,
    #[serde(rename = "minimumRate")]
    pub minimum_rate: f64,
    pub total: f64,
}

impl Policy<'_> {
    pub fn production(size: u64) -> Self {
        Self {
            base: http::DOWNLOADS,
            hosts: &[
                "github.com",
                "release-assets.githubusercontent.com",
                "objects.githubusercontent.com",
                "github-releases.githubusercontent.com",
            ],
            size,
            idle: 15.0,
            grace: 5.0,
            sample: 2.0,
            window: 10.0,
            minimum_rate: 100.0 * 1024.0,
            total: (size as f64 / (64.0 * 1024.0)).clamp(120.0, 300.0),
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) fn free_space(path: &std::path::Path) -> std::io::Result<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let stats = unsafe { stats.assume_init() };
    Ok(u64::from(stats.f_bavail).saturating_mul(stats.f_frsize))
}

#[cfg(not(target_os = "macos"))]
pub(super) fn free_space(_path: &std::path::Path) -> std::io::Result<u64> {
    Err(std::io::Error::from(std::io::ErrorKind::Unsupported))
}

pub(super) fn download(
    cache: &UpdateCache,
    release: &Release,
    manual: bool,
    transfer: &Transfer,
    policy: &Policy<'_>,
    available_space: impl FnOnce(&std::path::Path) -> std::io::Result<u64>,
) -> Result<Part, Deferred> {
    let asset = release.asset.as_ref().ok_or(Deferred::Failed)?;
    if !http::valid_asset(asset, policy.base) || asset.size != policy.size {
        return Err(Deferred::Failed);
    }
    let part = {
        let _preparing = transfer.preparing.lock().unwrap();
        if transfer.cancelled.load(Relaxed) {
            return Err(Deferred::Failed);
        }
        cache.ensure_dir().map_err(|_| Deferred::Storage)?;
        let required = (asset.size * 3 + 100 * 1024 * 1024).max(200 * 1024 * 1024);
        if available_space(&cache.root).map_err(|_| Deferred::Storage)? < required {
            return Err(Deferred::Space);
        }
        cache
            .temporary(&http::dmg_name(&release.version))
            .map_err(|_| Deferred::Storage)?
    };
    receive(
        &asset.download_url,
        &asset.sha256,
        &part,
        manual,
        transfer,
        policy,
    )?;
    part.file.sync_all().map_err(|_| Deferred::Storage)?;
    Ok(part)
}

#[cfg(target_os = "macos")]
fn receive(
    url: &str,
    sha256: &str,
    part: &Part,
    manual: bool,
    transfer: &Transfer,
    policy: &Policy<'_>,
) -> Result<(), Deferred> {
    use sha2::{Digest, Sha256};
    use std::ffi::{c_char, c_void, CString};
    use std::os::fd::AsRawFd;
    use std::sync::atomic::Ordering::Relaxed;

    type Progress = unsafe extern "C" fn(*mut c_void, *const u8, usize) -> bool;
    extern "C" {
        fn dewclip_download_update(
            url: *const c_char,
            policy: *const c_char,
            fd: i32,
            manual: bool,
            context: *mut c_void,
            progress: Progress,
        ) -> i32;
    }
    struct Context<'a> {
        transfer: &'a Transfer,
        digest: Sha256,
    }
    unsafe extern "C" fn progress(context: *mut c_void, bytes: *const u8, len: usize) -> bool {
        let context = &mut *context.cast::<Context<'_>>();
        if context.transfer.cancelled.load(Relaxed) {
            return false;
        }
        if len != 0 {
            context
                .digest
                .update(std::slice::from_raw_parts(bytes, len));
            context.transfer.received.fetch_add(len as u64, Relaxed);
        }
        true
    }

    let url = CString::new(url).map_err(|_| Deferred::Failed)?;
    let options = CString::new(serde_json::to_vec(policy).map_err(|_| Deferred::Failed)?)
        .map_err(|_| Deferred::Failed)?;
    let mut context = Context {
        transfer,
        digest: Sha256::new(),
    };
    // Swift calls progress serially and finishes all callbacks before returning.
    let status = unsafe {
        dewclip_download_update(
            url.as_ptr(),
            options.as_ptr(),
            part.file.as_raw_fd(),
            manual,
            (&mut context as *mut Context<'_>).cast(),
            progress,
        )
    };
    let received = transfer.received.load(Relaxed);
    crate::info!("Update download ended (status {status}, bytes {received})");
    match status {
        200 if received == policy.size && format!("{:x}", context.digest.finalize()) == sha256 => {
            Ok(())
        }
        -2 => Err(Deferred::Slow),
        -3 => Err(Deferred::Restricted),
        -4 => Err(Deferred::Storage),
        _ => Err(Deferred::Failed),
    }
}

#[cfg(not(target_os = "macos"))]
fn receive(
    _url: &str,
    _sha256: &str,
    _part: &Part,
    _manual: bool,
    _transfer: &Transfer,
    _policy: &Policy<'_>,
) -> Result<(), Deferred> {
    Err(Deferred::Failed)
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
