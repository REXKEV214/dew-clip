use chrono::NaiveDate;
use objc2_app_kit::NSPasteboardAccessBehavior;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionPage {
    Accessibility,
    DeviceControl,
    ProtectionOverride,
}

impl PermissionPage {
    pub(super) fn for_version(major: isize, minor: isize) -> Self {
        match (major, minor) {
            (..=26, _) => Self::Accessibility,
            (27, ..=2) => Self::DeviceControl,
            _ => Self::ProtectionOverride,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionScope {
    None,
    Partial,
    All,
}

impl PermissionScope {
    // AXIsProcessTrusted 在仅授权部分应用时也可能为真，只用于显示。
    pub fn for_display(all: Option<bool>, trusted: bool) -> Self {
        if all == Some(true) {
            Self::All
        } else if trusted {
            Self::Partial
        } else {
            Self::None
        }
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct PermissionStatus {
    pub page: PermissionPage,
    pub scope: PermissionScope,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AuthorizationAction {
    AlreadyGranted,
    ResetAndPrompt,
    Prompt,
    RequestThenOpenSettings,
}

impl PermissionStatus {
    pub(super) fn authorize(self) -> AuthorizationAction {
        match (self.page, self.scope) {
            (PermissionPage::ProtectionOverride, _) => AuthorizationAction::RequestThenOpenSettings,
            (_, PermissionScope::All) => AuthorizationAction::AlreadyGranted,
            (PermissionPage::Accessibility, _) => AuthorizationAction::ResetAndPrompt,
            (PermissionPage::DeviceControl, _) => AuthorizationAction::Prompt,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardAccess {
    NoNotice,
    Ask,
    Denied,
}

impl ClipboardAccess {
    pub(super) fn available_on(version: (isize, isize)) -> bool {
        version >= (15, 4)
    }

    pub fn from_behavior(behavior: NSPasteboardAccessBehavior) -> Self {
        match behavior {
            NSPasteboardAccessBehavior::AlwaysDeny => Self::Denied,
            NSPasteboardAccessBehavior::Ask => Self::Ask,
            _ => Self::NoNotice,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasteRoute {
    System,
    Target,
    CopyOnly,
}

pub struct PasteChecks {
    pub page: PermissionPage,
    pub legacy_grant: bool,
    pub all: Option<bool>,
    pub target: Option<bool>,
    pub has_identifier: bool,
}

impl PasteChecks {
    pub fn route(&self) -> PasteRoute {
        if self.page != PermissionPage::ProtectionOverride {
            return if self.legacy_grant {
                PasteRoute::System
            } else {
                PasteRoute::CopyOnly
            };
        }
        match (self.all, self.has_identifier, self.target) {
            (Some(true), _, _) => PasteRoute::System,
            (Some(false), true, Some(true)) => PasteRoute::Target,
            _ => PasteRoute::CopyOnly,
        }
    }

    // 每个应用当天只问一次。跨日或重新打开系统设置后可以再问。
    pub fn record_prompt_if_due(
        &self,
        requested: &mut HashMap<String, NaiveDate>,
        identifier: &str,
        today: NaiveDate,
    ) -> bool {
        if self.page != PermissionPage::ProtectionOverride
            || self.all != Some(false)
            || !self.has_identifier
            || self.target != Some(false)
            || requested.get(identifier) == Some(&today)
        {
            return false;
        }
        requested.insert(identifier.to_owned(), today);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_grant_cannot_authorize_an_unlisted_target_or_the_system_stream() {
        let mut checks = PasteChecks {
            page: PermissionPage::for_version(27, 3),
            legacy_grant: true,
            all: Some(false),
            target: Some(false),
            has_identifier: true,
        };
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.target = Some(true);
        assert_eq!(checks.route(), PasteRoute::Target);
    }

    #[test]
    fn permission_pages_use_numeric_versions_and_reset_is_limited_to_older_systems() {
        use PermissionPage::*;
        for (major, minor, expected) in [
            (26, 7, Accessibility),
            (27, 0, DeviceControl),
            (27, 2, DeviceControl),
            (27, 3, ProtectionOverride),
            (27, 10, ProtectionOverride),
            (28, 0, ProtectionOverride),
        ] {
            let page = PermissionPage::for_version(major, minor);
            assert_eq!(page, expected);
            let status = PermissionStatus {
                page,
                scope: PermissionScope::None,
            };
            assert_eq!(
                status.authorize() == AuthorizationAction::ResetAndPrompt,
                major < 27
            );
        }
    }

    #[test]
    fn older_systems_only_use_the_legacy_grant_and_the_system_event_stream() {
        for page in [PermissionPage::Accessibility, PermissionPage::DeviceControl] {
            let mut checks = PasteChecks {
                page,
                legacy_grant: true,
                all: None,
                target: None,
                has_identifier: false,
            };
            assert_eq!(checks.route(), PasteRoute::System);
            checks.legacy_grant = false;
            checks.has_identifier = true;
            checks.all = Some(true);
            checks.target = Some(true);
            assert_eq!(checks.route(), PasteRoute::CopyOnly);
            let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
            assert!(!checks.record_prompt_if_due(&mut HashMap::new(), "com.apple.Notes", today));
        }
    }

    #[test]
    fn only_protection_override_requests_then_opens_settings_directly() {
        use AuthorizationAction::*;
        use PermissionPage::*;
        let action = |page, scope| PermissionStatus { page, scope }.authorize();
        assert_eq!(action(Accessibility, PermissionScope::None), ResetAndPrompt);
        assert_eq!(action(DeviceControl, PermissionScope::None), Prompt);
        for page in [Accessibility, DeviceControl] {
            assert_eq!(action(page, PermissionScope::All), AlreadyGranted);
        }
        for scope in [
            PermissionScope::None,
            PermissionScope::Partial,
            PermissionScope::All,
        ] {
            assert_eq!(action(ProtectionOverride, scope), RequestThenOpenSettings);
        }
    }

    #[test]
    fn full_access_allows_pasting_into_a_process_without_a_bundle_identifier() {
        let mut checks = PasteChecks {
            page: PermissionPage::ProtectionOverride,
            legacy_grant: false,
            all: Some(true),
            target: None,
            has_identifier: false,
        };
        assert_eq!(checks.route(), PasteRoute::System);
        checks.all = Some(false);
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.all = None;
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
    }

    #[test]
    fn unknown_constants_and_unconfirmed_target_grants_never_send() {
        let mut checks = PasteChecks {
            page: PermissionPage::ProtectionOverride,
            legacy_grant: true,
            all: Some(true),
            target: None,
            has_identifier: true,
        };
        assert_eq!(checks.route(), PasteRoute::System);
        checks.all = None;
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.target = Some(true);
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.all = Some(false);
        assert_eq!(checks.route(), PasteRoute::Target);
        checks.has_identifier = false;
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.has_identifier = true;
        checks.target = None;
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        checks.target = Some(false);
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
    }

    #[test]
    fn each_app_can_prompt_again_the_next_day_without_a_successful_check() {
        let mut requested = HashMap::new();
        let checks = PasteChecks {
            page: PermissionPage::ProtectionOverride,
            legacy_grant: false,
            all: Some(false),
            target: Some(false),
            has_identifier: true,
        };
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let tomorrow = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        for date in [today, tomorrow] {
            assert!(checks.record_prompt_if_due(&mut requested, "com.apple.Notes", date));
            assert!(checks.record_prompt_if_due(&mut requested, "com.apple.mail", date));
            assert!(!checks.record_prompt_if_due(&mut requested, "com.apple.Notes", date));
            assert!(!checks.record_prompt_if_due(&mut requested, "com.apple.mail", date));
        }
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
    }

    #[test]
    fn a_successful_check_does_not_allow_another_prompt_on_the_same_day() {
        let mut requested = HashMap::new();
        let mut checks = PasteChecks {
            page: PermissionPage::ProtectionOverride,
            legacy_grant: false,
            all: Some(false),
            target: None,
            has_identifier: true,
        };
        let today = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
        let tomorrow = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
        let notes = "com.apple.Notes";
        assert!(!checks.record_prompt_if_due(&mut requested, notes, today));
        checks.target = Some(false);
        assert!(checks.record_prompt_if_due(&mut requested, notes, today));
        checks.target = Some(true);
        assert!(!checks.record_prompt_if_due(&mut requested, notes, today));
        assert_eq!(checks.route(), PasteRoute::Target);
        checks.target = Some(false);
        assert_eq!(checks.route(), PasteRoute::CopyOnly);
        assert!(!checks.record_prompt_if_due(&mut requested, notes, today));
        assert!(checks.record_prompt_if_due(&mut requested, notes, tomorrow));
    }

    #[test]
    fn display_scope_distinguishes_full_partial_and_missing_permission() {
        use PermissionScope::*;
        assert_eq!(PermissionScope::for_display(Some(true), true), All);
        assert_eq!(PermissionScope::for_display(Some(false), true), Partial);
        assert_eq!(PermissionScope::for_display(Option::None, true), Partial);
        assert_eq!(PermissionScope::for_display(Some(false), false), None);
    }

    #[test]
    fn clipboard_notices_start_at_15_4_and_only_describe_explicit_denial_or_asking() {
        use NSPasteboardAccessBehavior as Behavior;
        assert!(!ClipboardAccess::available_on((14, 7)));
        assert!(!ClipboardAccess::available_on((15, 3)));
        assert!(ClipboardAccess::available_on((15, 4)));
        assert!(ClipboardAccess::available_on((26, 0)));
        for (behavior, notice) in [
            (Behavior::Default, ClipboardAccess::NoNotice),
            (Behavior::AlwaysAllow, ClipboardAccess::NoNotice),
            (Behavior::AlwaysDeny, ClipboardAccess::Denied),
            (Behavior::Ask, ClipboardAccess::Ask),
            (Behavior(100), ClipboardAccess::NoNotice),
        ] {
            assert_eq!(ClipboardAccess::from_behavior(behavior), notice);
        }
    }
}
