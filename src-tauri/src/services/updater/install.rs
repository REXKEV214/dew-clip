use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallError {
    Missing,
    Invalid,
    Failed,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPreview {
    pub requirement_matches: bool,
    pub automatic: bool,
}

#[cfg(target_os = "macos")]
pub(super) use macos::PreparedInstall;

#[cfg(not(target_os = "macos"))]
pub(super) struct PreparedInstall;

#[cfg(not(target_os = "macos"))]
impl PreparedInstall {
    pub fn preview(&self) -> InstallPreview {
        InstallPreview {
            requirement_matches: false,
            automatic: false,
        }
    }

    pub fn launch(self) -> Result<(), InstallError> {
        Err(InstallError::Failed)
    }
}

pub(super) fn cleanup_mounts() {
    #[cfg(target_os = "macos")]
    if macos::cleanup_mounts(&macos::mount_root()).is_err() {
        crate::error!("Update mount cleanup failed");
    }
}

pub(super) fn prepare(
    cache: &super::cache::UpdateCache,
    release: &super::Release,
) -> Result<PreparedInstall, InstallError> {
    #[cfg(target_os = "macos")]
    return macos::prepare(cache, release, &macos::mount_root());
    #[cfg(not(target_os = "macos"))]
    {
        cache.verify_dmg(release).map_err(image_error)?;
        Err(InstallError::Failed)
    }
}

fn image_error(error: std::io::Error) -> InstallError {
    match error.kind() {
        std::io::ErrorKind::NotFound => InstallError::Missing,
        std::io::ErrorKind::InvalidData => InstallError::Invalid,
        _ => InstallError::Failed,
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::{InstallError, InstallPreview};
    use crate::services::updater::{
        cache::{remove_file, UpdateCache},
        Release,
    };
    use std::ffi::{c_char, CString, OsStr};
    use std::fs;
    use std::io;
    use std::os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
        process::CommandExt,
    };
    use std::path::{Component, Path, PathBuf};
    use std::process::{Command, Stdio};

    extern "C" {
        fn dewclip_check_update_bundle(path: *const c_char, version: *const c_char) -> bool;
        fn dewclip_update_requirement(path: *const c_char, reference: *const c_char) -> i32;
    }

    fn c_path(path: &Path) -> Result<CString, InstallError> {
        CString::new(path.as_os_str().as_bytes()).map_err(|_| InstallError::Failed)
    }

    fn quiet(program: impl AsRef<OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }

    fn succeeded(command: &mut Command) -> bool {
        command.status().is_ok_and(|status| status.success())
    }

    struct Mount {
        dir: PathBuf,
        attached: bool,
        handed_off: bool,
    }

    const VOLUME: &str = "volume";
    const IMAGE: &str = "image.dmg";

    pub(super) fn mount_root() -> PathBuf {
        std::env::temp_dir().join(if cfg!(debug_assertions) {
            "dewclip-update-mounts.dev"
        } else {
            "dewclip-update-mounts"
        })
    }

    fn private_dir(path: &Path) -> io::Result<fs::Metadata> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir()
            || metadata.mode() & 0o077 != 0
            || metadata.uid() != unsafe { libc::geteuid() }
        {
            return Err(io::Error::from(io::ErrorKind::InvalidData));
        }
        Ok(metadata)
    }

    fn remove_dir(path: &Path) -> io::Result<()> {
        match fs::remove_dir(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn cleanup_files(work: &Path) -> io::Result<()> {
        remove_dir(&work.join(VOLUME))?;
        remove_file(&work.join(IMAGE))?;
        remove_dir(work)
    }

    fn detach_at_startup(
        volume: &Path,
        mounted_device: Option<u64>,
        running_device: u64,
        detach: &Path,
    ) -> io::Result<bool> {
        match mounted_device {
            None => Ok(true),
            Some(device) if device == running_device => Ok(false),
            Some(_) => Ok(quiet(detach)
                .args(["detach", "-quiet"])
                .arg(volume)
                .status()?
                .success()),
        }
    }

    fn cleanup_stale_mount(
        work: &Path,
        mounted_device: Option<u64>,
        running_device: u64,
        detach: &Path,
    ) -> io::Result<()> {
        if detach_at_startup(&work.join(VOLUME), mounted_device, running_device, detach)? {
            cleanup_files(work)?;
        }
        Ok(())
    }

    fn mounted_device(volume: &Path, backing_device: u64) -> io::Result<Option<u64>> {
        match fs::symlink_metadata(volume) {
            Ok(metadata) if metadata.is_dir() => {
                Ok(Some(metadata.dev()).filter(|device| *device != backing_device))
            }
            Ok(_) => Err(io::Error::from(io::ErrorKind::InvalidData)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn cleanup_mounts(root: &Path) -> io::Result<()> {
        let root_metadata = match private_dir(root) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let running_device = fs::metadata(std::env::current_exe()?)?.dev();
        let detach = Path::new("/usr/bin/hdiutil");
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            if !entry
                .file_name()
                .to_str()
                .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok())
            {
                continue;
            }
            let dir = entry.path();
            let metadata = fs::symlink_metadata(&dir)?;
            if !metadata.is_dir() {
                continue;
            }
            if metadata.dev() != root_metadata.dev() {
                // 较早的构建直接将工作目录用作挂载点。
                if detach_at_startup(&dir, Some(metadata.dev()), running_device, detach)? {
                    remove_dir(&dir)?;
                }
            } else {
                let device = mounted_device(&dir.join(VOLUME), metadata.dev())?;
                cleanup_stale_mount(&dir, device, running_device, detach)?;
            }
        }
        Ok(())
    }

    impl Mount {
        fn new(root: &Path) -> io::Result<Self> {
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            if let Err(error) = builder.create(root) {
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
            private_dir(root)?;
            let dir = root.join(uuid::Uuid::new_v4().to_string());
            builder.create(&dir)?;
            let mount = Self {
                dir,
                attached: false,
                handed_off: false,
            };
            builder.create(mount.volume())?;
            Ok(mount)
        }

        fn volume(&self) -> PathBuf {
            self.dir.join(VOLUME)
        }

        fn snapshot(&self) -> PathBuf {
            self.dir.join(IMAGE)
        }

        fn copy_snapshot(
            &self,
            cache: &UpdateCache,
            release: &Release,
        ) -> Result<(), InstallError> {
            cache
                .copy_verified_snapshot(release, &self.snapshot())
                .map_err(super::image_error)
        }

        fn attach_command(&self) -> Command {
            let mut command = quiet("/usr/bin/hdiutil");
            command
                .args([
                    "attach",
                    "-nobrowse",
                    "-readonly",
                    "-noautoopen",
                    "-mountpoint",
                ])
                .arg(self.volume())
                .arg(self.snapshot());
            command
        }

        fn attach(&mut self) -> Result<(), InstallError> {
            if !succeeded(&mut self.attach_command()) {
                // 挂载命令报错时也可能已经挂载了一个分区。
                self.attached = fs::symlink_metadata(&self.dir)
                    .ok()
                    .and_then(|metadata| {
                        mounted_device(&self.volume(), metadata.dev())
                            .ok()
                            .flatten()
                    })
                    .is_some();
                return Err(InstallError::Failed);
            }
            self.attached = true;
            Ok(())
        }

        fn detach(&mut self) -> Result<(), InstallError> {
            if self.attached {
                if !succeeded(
                    quiet("/usr/bin/hdiutil")
                        .args(["detach", "-quiet"])
                        .arg(self.volume()),
                ) && !succeeded(
                    quiet("/usr/bin/hdiutil")
                        .args(["detach", "-force", "-quiet"])
                        .arg(self.volume()),
                ) {
                    return Err(InstallError::Failed);
                }
                self.attached = false;
            }
            Ok(())
        }

        fn reveal(&mut self, open: &mut Command) -> Result<(), InstallError> {
            if !succeeded(open.arg(self.volume())) {
                return Err(InstallError::Failed);
            }
            self.handed_off = true;
            Ok(())
        }
    }

    impl Drop for Mount {
        fn drop(&mut self) {
            if self.handed_off {
                return;
            }
            if self.detach().is_err() || cleanup_files(&self.dir).is_err() {
                crate::error!("Update image detach failed");
            }
        }
    }

    pub(in crate::services::updater) struct PreparedInstall {
        mount: Mount,
        source: PathBuf,
        target: Option<PathBuf>,
        matches: bool,
    }

    impl PreparedInstall {
        pub fn preview(&self) -> InstallPreview {
            InstallPreview {
                requirement_matches: self.matches,
                automatic: self.target.is_some(),
            }
        }

        pub fn launch(self) -> Result<(), InstallError> {
            self.launch_with_open(Path::new("/usr/bin/open"))
        }

        fn launch_with_open(mut self, open: &Path) -> Result<(), InstallError> {
            if let Some(target) = &self.target {
                let parent = target.parent().ok_or(InstallError::Failed)?;
                let id = uuid::Uuid::new_v4();
                let staging = parent.join(format!(".DewClip.app.stage.{id}"));
                let backup = parent.join(format!(".DewClip.app.backup.{id}"));
                let mut helper = replacement_command(
                    std::process::id(),
                    [
                        &self.mount.volume(),
                        &self.source,
                        target,
                        &staging,
                        &backup,
                        open,
                    ],
                );
                unsafe {
                    helper.pre_exec(|| {
                        if libc::setsid() == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                helper.spawn().map_err(|_| InstallError::Failed)?;
                self.mount.handed_off = true;
            } else {
                self.mount.reveal(&mut quiet(open))?;
            }
            Ok(())
        }
    }

    fn replacement_command(pid: u32, paths: [&Path; 6]) -> Command {
        let mut command = quiet("/bin/sh");
        command
            .args(["-c", include_str!("install.sh"), "dewclip-install"])
            .arg(pid.to_string())
            .args(paths);
        command
    }

    fn writable(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
            && c_path(path).is_ok_and(|path| unsafe {
                libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0
            })
    }

    fn replacement_target(target: &Path, portable: bool) -> bool {
        !portable
            && !target.starts_with("/Volumes")
            && !target
                .components()
                .any(|component| component == Component::Normal("AppTranslocation".as_ref()))
            && target.parent().is_some_and(writable)
            && writable(target)
    }

    fn running_bundle() -> Option<PathBuf> {
        let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
        crate::infrastructure::app_path::app_bundle_for_executable(&executable).map(Path::to_owned)
    }

    pub(super) fn prepare(
        cache: &UpdateCache,
        release: &Release,
        mount_root: &Path,
    ) -> Result<PreparedInstall, InstallError> {
        let mut mount = Mount::new(mount_root).map_err(|_| InstallError::Failed)?;
        mount.copy_snapshot(cache, release)?;
        mount.attach()?;
        let entries = fs::read_dir(mount.volume()).map_err(|_| InstallError::Failed)?;
        let bundles = entries
            .filter_map(|entry| match entry {
                Ok(entry) if entry.path().extension().is_some_and(|ext| ext == "app") => {
                    Some(Ok(entry.path()))
                }
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| InstallError::Failed)?;
        let [source] = bundles.as_slice() else {
            return Err(InstallError::Failed);
        };
        if !source.ends_with("DewClip.app")
            || !fs::symlink_metadata(source).is_ok_and(|metadata| metadata.is_dir())
            || !fs::symlink_metadata(source.join("Contents"))
                .is_ok_and(|metadata| metadata.is_dir())
            || !fs::symlink_metadata(source.join("Contents/Info.plist"))
                .is_ok_and(|metadata| metadata.is_file())
        {
            return Err(InstallError::Failed);
        }
        let path = c_path(source)?;
        let version =
            CString::new(release.version.to_string()).map_err(|_| InstallError::Failed)?;
        if !unsafe { dewclip_check_update_bundle(path.as_ptr(), version.as_ptr()) }
            || !succeeded(
                quiet("/usr/bin/codesign")
                    .args(["--verify", "--deep", "--strict"])
                    .arg(source),
            )
        {
            return Err(InstallError::Failed);
        }
        let matches = match unsafe { dewclip_update_requirement(path.as_ptr(), std::ptr::null()) } {
            1 => true,
            0 => false,
            _ => return Err(InstallError::Failed),
        };
        let portable =
            cfg!(feature = "portable") || crate::app::setup::portable_data_dir().is_some();
        let target =
            running_bundle().filter(|target| matches && replacement_target(target, portable));
        Ok(PreparedInstall {
            mount,
            source: source.clone(),
            target,
            matches,
        })
    }

    #[cfg(test)]
    mod tests;
}
