#[cfg(target_os = "macos")]
use std::ffi::c_void;

#[cfg(target_os = "macos")]
use objc2_core_foundation::{CFBoolean, CFDictionary, CFRetained, CFString};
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
    fn AXIsProcessTrustedWithOptions(options: &CFDictionary<CFString, CFBoolean>) -> Boolean;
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
fn accessibility_prompt_options() -> CFRetained<CFDictionary<CFString, CFBoolean>> {
    CFDictionary::from_slices(&[unsafe { kAXTrustedCheckOptionPrompt }], &[CFBoolean::new(true)])
}

#[cfg(target_os = "macos")]
fn trusted_with_prompt(prompt: bool) -> bool {
    if !prompt {
        return unsafe { AXIsProcessTrusted() != 0 };
    }

    unsafe { AXIsProcessTrustedWithOptions(&accessibility_prompt_options()) != 0 }
}

/// Pasting only needs to post Cmd+V. System Settings shows one switch, but
/// macOS records it under two services, so either grant counts.
pub fn has_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        return trusted_with_prompt(false) || unsafe { CGPreflightPostEventAccess() };
    }

}

pub fn prompt_accessibility_permission() {
    #[cfg(target_os = "macos")]
    let _ = trusted_with_prompt(true);
}

/// What asking for the permission led to.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PermissionRequest {
    Granted,
    /// macOS shows its own dialog; its button opens System Settings.
    Prompted,
    /// macOS may stay silent: the caller should open System Settings itself.
    Failed,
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

/// Put this app in the Accessibility list of System Settings. It lands there
/// switched off: only the user can switch it on.
///
/// macOS asks once per app. A record for an older build (its signature no
/// longer matches) or a past "Don't Allow" makes the request do nothing, and
/// the app stays out of the list. Without the permission there is nothing to
/// lose by clearing that record first. Exactly one request: each one is a
/// system dialog of its own.
pub fn request_accessibility_permission(bundle_id: &str) -> PermissionRequest {
    #[cfg(target_os = "macos")]
    {
        if has_accessibility_permission() {
            return PermissionRequest::Granted;
        }
        let accessibility_cleared = forget_permission_record("Accessibility", bundle_id);
        let post_event_cleared = forget_permission_record("PostEvent", bundle_id);
        if trusted_with_prompt(true) {
            return PermissionRequest::Granted;
        }
        let outcome = if accessibility_cleared && post_event_cleared {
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

pub fn send_command_v(key_code: u16) -> bool {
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
            CGEventPost(K_CG_HID_EVENT_TAP, key_down);
            CGEventPost(K_CG_HID_EVENT_TAP, key_up);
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
    fn permission_prompt_matches_a_separately_created_string_key() {
        let key = CFString::from_str(&unsafe { kAXTrustedCheckOptionPrompt }.to_string());
        let prompt = accessibility_prompt_options().get(&key).unwrap();
        assert!(prompt.as_bool());
    }
}
