use chrono::{Local, NaiveDate};
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::ffi::{c_void, CStr};
use std::sync::{LazyLock, Mutex};

mod policy;
use policy::{AuthorizationAction, PasteChecks};
pub use policy::{ClipboardAccess, PasteRoute, PermissionPage, PermissionScope, PermissionStatus};

static SYSTEM_VERSION: LazyLock<(isize, isize)> = LazyLock::new(|| {
    let version = objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion();
    (version.majorVersion, version.minorVersion)
});

impl PermissionPage {
    pub fn current() -> Self {
        Self::for_version(SYSTEM_VERSION.0, SYSTEM_VERSION.1)
    }
}

#[cfg(target_os = "macos")]
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString, CFType};
#[cfg(target_os = "macos")]
type CFTypeRef = *const c_void;
#[cfg(target_os = "macos")]
type Boolean = u8;

#[cfg(target_os = "macos")]
type CGEventSourceRef = *mut c_void;
#[cfg(target_os = "macos")]
type CGEventRef = *mut c_void;
#[cfg(target_os = "macos")]
type CGEventTapLocation = u32;
#[cfg(target_os = "macos")]
type CGEventFlags = u64;
#[cfg(target_os = "macos")]
type CGKeyCode = u16;
#[cfg(target_os = "macos")]
type CGEventSourceStateID = i32;

#[cfg(target_os = "macos")]
const K_CG_HID_EVENT_TAP: CGEventTapLocation = 0;
#[cfg(target_os = "macos")]
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 1 << 20;
#[cfg(target_os = "macos")]
const K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE: CGEventSourceStateID = 1;
#[cfg(target_os = "macos")]
const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: CGEventSourceStateID = 0;
#[cfg(target_os = "macos")]
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn dewclip_command_v_key_code() -> i32;
}

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> Boolean;
    fn AXIsProcessTrustedWithOptions(options: &CFDictionary<CFString, CFType>) -> Boolean;
    static kAXTrustedCheckOptionPrompt: &'static CFString;

    fn CGPreflightPostEventAccess() -> bool;
    fn CGEventSourceCreate(state_id: CGEventSourceStateID) -> CGEventSourceRef;
    fn CGEventSourceFlagsState(state_id: CGEventSourceStateID) -> CGEventFlags;
    fn CGEventSourceSecondsSinceLastEventType(state_id: CGEventSourceStateID, event_type: u32) -> f64;
    fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: Boolean,
    ) -> CGEventRef;
    fn CGEventSetFlags(event: CGEventRef, flags: CGEventFlags);
    fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
    fn CGEventPostToPid(pid: libc::pid_t, event: CGEventRef);
}

#[cfg(target_os = "macos")]
pub fn time_since_left_mouse_up() -> Option<std::time::Duration> {
    let seconds = unsafe {
        CGEventSourceSecondsSinceLastEventType(
            K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE,
            K_CG_EVENT_LEFT_MOUSE_UP,
        )
    };
    std::time::Duration::try_from_secs_f64(seconds).ok()
}

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
}

#[cfg(target_os = "macos")]
fn accessibility_options(
    prompt: bool,
    target: Option<(&CFString, &CFString)>,
) -> CFRetained<CFDictionary<CFString, CFType>> {
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let flag: &CFType = CFBoolean::new(prompt).as_ref();
    match target {
        Some((key, bundle)) => CFDictionary::from_slices(&[prompt_key, key], &[flag, bundle.as_ref()]),
        None => CFDictionary::from_slices(&[prompt_key], &[flag]),
    }
}

#[cfg(target_os = "macos")]
fn trusted_with_prompt(prompt: bool) -> bool {
    if !prompt {
        return unsafe { AXIsProcessTrusted() != 0 };
    }

    unsafe { AXIsProcessTrustedWithOptions(&accessibility_options(true, None)) != 0 }
}

fn legacy_grant() -> bool {
    trusted_with_prompt(false) || unsafe { CGPreflightPostEventAccess() }
}

struct TargetOptions {
    key: &'static CFString,
    all: &'static CFString,
}

// 系统导出的符号是 CFStringRef 变量，dlsym 返回变量地址。
unsafe fn exported_string(symbol: &CStr) -> Option<&'static CFString> {
    let address = unsafe { libc::dlsym(libc::RTLD_DEFAULT, symbol.as_ptr()) }.cast::<*const CFString>();
    unsafe { (*address.as_ref()?).as_ref() }
}

impl TargetOptions {
    fn load() -> Option<Self> {
        if PermissionPage::current() != PermissionPage::ProtectionOverride {
            return None;
        }
        unsafe {
            Some(Self {
                key: exported_string(c"kAXTrustedCheckOptionTargetBundleIdentifier")?,
                all: exported_string(c"kAXTrustedCheckTargetAllApplications")?,
            })
        }
    }

    fn check(&self, target: &CFString, prompt: bool) -> bool {
        let options = accessibility_options(prompt, Some((self.key, target)));
        unsafe { AXIsProcessTrustedWithOptions(&options) != 0 }
    }
}

pub fn permission_status() -> PermissionStatus {
    let page = PermissionPage::current();
    let scope = if page == PermissionPage::ProtectionOverride {
        let all = TargetOptions::load().map(|options| options.check(options.all, false));
        PermissionScope::for_display(all, trusted_with_prompt(false))
    } else if legacy_grant() {
        PermissionScope::All
    } else {
        PermissionScope::None
    };
    PermissionStatus { page, scope }
}

pub fn clipboard_access() -> ClipboardAccess {
    if !ClipboardAccess::available_on(*SYSTEM_VERSION) {
        return ClipboardAccess::NoNotice;
    }
    objc2::rc::autoreleasepool(|_| {
        ClipboardAccess::from_behavior(objc2_app_kit::NSPasteboard::generalPasteboard().accessBehavior())
    })
}

static LAST_REQUEST_BY_APP: LazyLock<Mutex<HashMap<String, NaiveDate>>> =
    LazyLock::new(Default::default);

pub(super) fn application_activated(bundle_id: &str) {
    // 用户可能刚把目标应用加入「先询问」，允许下次粘贴再次请求。
    if bundle_id == "com.apple.systempreferences" {
        LAST_REQUEST_BY_APP.lock().unwrap().clear();
    }
}

pub fn paste_route(bundle_id: Option<&str>) -> PasteRoute {
    let page = PermissionPage::current();
    let bundle_id = bundle_id.filter(|id| !id.trim().is_empty());
    let mut checks = PasteChecks {
        page,
        legacy_grant: false,
        all: None,
        target: None,
        has_identifier: bundle_id.is_some(),
    };
    if page != PermissionPage::ProtectionOverride {
        checks.legacy_grant = legacy_grant();
        return checks.route();
    }
    let Some(options) = TargetOptions::load() else { return checks.route() };
    checks.all = Some(options.check(options.all, false));
    if let (Some(false), Some(id)) = (checks.all, bundle_id) {
        checks.target = Some(options.check(&CFString::from_str(id), false));
        if checks.target == Some(false) && checks.record_prompt_if_due(
            &mut LAST_REQUEST_BY_APP.lock().unwrap(), id, Local::now().date_naive(),
        ) {
            let id = id.to_owned();
            tauri::async_runtime::spawn_blocking(move || {
                if let Some(options) = TargetOptions::load() {
                    options.check(&CFString::from_str(&id), true);
                }
            });
        }
    }
    checks.route()
}

pub fn prompt_accessibility_permission() {
    #[cfg(target_os = "macos")]
    let _ = trusted_with_prompt(true);
}

/// What asking for the permission led to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionRequest {
    Granted,
    /// macOS shows its own dialog; its button opens System Settings.
    Prompted,
    /// macOS may stay silent: the caller should open System Settings itself.
    Failed,
    OpenSettings,
}

/// Clear what macOS remembers about this app for `service`.
#[cfg(target_os = "macos")]
fn forget_permission_record(service: &str, bundle_id: &str) -> bool {
    match std::process::Command::new("/usr/bin/tccutil")
        .args(["reset", service, bundle_id])
        .output()
    {
        Ok(output) if output.status.success() => {
            crate::info!(">>> [PERMISSION] cleared the {service} record");
            true
        }
        Ok(output) => {
            crate::error!(
                ">>> [PERMISSION] tccutil {service}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
            false
        }
        Err(error) => {
            crate::error!(">>> [PERMISSION] tccutil {service}: {error}");
            false
        }
    }
}

pub fn request_accessibility_permission(bundle_id: &str) -> PermissionRequest {
    #[cfg(target_os = "macos")]
    {
        let can_prompt = match permission_status().authorize() {
            AuthorizationAction::AlreadyGranted => return PermissionRequest::Granted,
            AuthorizationAction::RequestThenOpenSettings => {
                // 请求使 DewClip 出现在「最近请求」中，随后由前端打开系统设置。
                trusted_with_prompt(true);
                return PermissionRequest::OpenSettings;
            }
            AuthorizationAction::Prompt => true,
            AuthorizationAction::ResetAndPrompt => {
                // 旧系统会记住之前版本的签名或拒绝记录，导致应用无法出现在列表里。
                let accessibility = forget_permission_record("Accessibility", bundle_id);
                let post_event = forget_permission_record("PostEvent", bundle_id);
                accessibility && post_event
            }
        };
        if trusted_with_prompt(true) {
            return PermissionRequest::Granted;
        }
        let outcome = if can_prompt {
            PermissionRequest::Prompted
        } else {
            PermissionRequest::Failed
        };
        crate::info!(">>> [PERMISSION] requested: {outcome:?}");
        return outcome;
    }

}

pub fn keyboard_modifier_flags() -> u64 {
    unsafe { CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE) }
}

pub fn command_v_key_code() -> Option<u16> {
    u16::try_from(unsafe { dewclip_command_v_key_code() }).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventDestination {
    System,
    Process(libc::pid_t),
}

pub fn send_command_v(key_code: u16, destination: EventDestination) -> bool {
    #[cfg(target_os = "macos")]
    {
        let source = unsafe { CGEventSourceCreate(K_CG_EVENT_SOURCE_STATE_HID_SYSTEM_STATE) };
        if source.is_null() {
            return false;
        }

        let key_down = unsafe { CGEventCreateKeyboardEvent(source, key_code, 1) };
        let key_up = unsafe { CGEventCreateKeyboardEvent(source, key_code, 0) };
        if key_down.is_null() || key_up.is_null() {
            if !key_down.is_null() {
                unsafe { CFRelease(key_down as CFTypeRef) };
            }
            if !key_up.is_null() {
                unsafe { CFRelease(key_up as CFTypeRef) };
            }
            unsafe { CFRelease(source as CFTypeRef) };
            return false;
        }

        unsafe {
            CGEventSetFlags(key_down, K_CG_EVENT_FLAG_MASK_COMMAND);
            CGEventSetFlags(key_up, K_CG_EVENT_FLAG_MASK_COMMAND);
            match destination {
                EventDestination::System => {
                    CGEventPost(K_CG_HID_EVENT_TAP, key_down);
                    CGEventPost(K_CG_HID_EVENT_TAP, key_up);
                }
                EventDestination::Process(pid) => {
                    CGEventPostToPid(pid, key_down);
                    CGEventPostToPid(pid, key_up);
                }
            }
            CFRelease(key_down as CFTypeRef);
            CFRelease(key_up as CFTypeRef);
            CFRelease(source as CFTypeRef);
        }
        true
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn only_activating_system_settings_allows_another_prompt_today() {
        let checks = PasteChecks {
            page: PermissionPage::ProtectionOverride,
            legacy_grant: false,
            all: Some(false),
            target: Some(false),
            has_identifier: true,
        };
        let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let request = |id| checks.record_prompt_if_due(&mut LAST_REQUEST_BY_APP.lock().unwrap(), id, today);
        let notes = "com.apple.Notes";
        let mail = "com.apple.mail";
        assert!(request(notes));
        assert!(request(mail));
        assert!(!request(notes));
        application_activated("com.apple.Safari");
        assert!(!request(notes));
        assert!(!request(mail));
        application_activated("com.apple.systempreferences");
        assert!(request(notes));
        assert!(!request(notes));
        assert!(request(mail));
        assert!(!request(mail));
        application_activated("com.apple.systempreferences");
        assert!(LAST_REQUEST_BY_APP.lock().unwrap().is_empty());
    }

    #[test]
    fn permission_prompt_matches_a_separately_created_string_key() {
        let key = CFString::from_str(&unsafe { kAXTrustedCheckOptionPrompt }.to_string());
        let prompt = accessibility_options(true, None).get(&key).unwrap();
        assert_eq!(prompt.downcast::<CFBoolean>().unwrap().as_bool(), true);
    }

    #[test]
    fn dynamic_string_lookup_reads_the_exported_value_and_handles_missing_symbols() {
        let exported = unsafe { exported_string(c"kAXTrustedCheckOptionPrompt") }.unwrap();
        assert!(std::ptr::eq(exported, unsafe { kAXTrustedCheckOptionPrompt }));
        assert!(unsafe { exported_string(c"missingDewClipPastePermissionOption") }.is_none());
    }

    #[test]
    fn targeted_options_keep_the_boolean_prompt_and_string_identifier() {
        let key = CFString::from_str("target");
        let id = CFString::from_str("com.apple.Notes");
        for prompt in [false, true] {
            let options = accessibility_options(prompt, Some((&key, &id)));
            let flag = options.get(unsafe { kAXTrustedCheckOptionPrompt }).unwrap();
            assert_eq!(flag.downcast::<CFBoolean>().unwrap().as_bool(), prompt);
            assert_eq!(options.get(&key).unwrap().downcast::<CFString>().unwrap(), id);
        }
    }
}
