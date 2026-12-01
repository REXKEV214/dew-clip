use std::borrow::Cow;
use std::path::{Path, PathBuf};

#[cfg(target_os = "macos")]
pub(crate) fn app_bundle_for_executable(executable: &Path) -> Option<&Path> {
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    (macos.ends_with("MacOS")
        && contents.ends_with("Contents")
        && bundle.extension().is_some_and(|ext| ext == "app"))
    .then_some(bundle)
}

pub(crate) fn canonical_app_path(path: &Path) -> Option<PathBuf> {
    let canonical = path.canonicalize().ok()?;
    (canonical.extension()?.eq_ignore_ascii_case("app") && canonical.is_dir()).then_some(canonical)
}

pub(crate) fn normalize_app_path(path: &str) -> Cow<'_, str> {
    let literal = path.trim().trim_end_matches('/');
    let candidate = Path::new(literal);
    if candidate.is_absolute()
        && candidate
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
    {
        if let Some(canonical) =
            canonical_app_path(candidate).and_then(|path| path.into_os_string().into_string().ok())
        {
            return Cow::Owned(canonical);
        }
    }
    Cow::Borrowed(literal)
}
