use regex::Regex;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq)]
pub enum CleanupAction {
    Replace(String),
    /// 「不记录」: content the pattern matches is not recorded.
    Ignore,
}

/// One rule per `pattern => replacement` line. A `# action: ignore` comment
/// line (written by the settings page) applies to the rule line after it.
pub fn parse_cleanup_rules(raw_rules: &str) -> Vec<(Regex, CleanupAction)> {
    let mut rules = Vec::new();
    let mut ignore_next = false;
    for line in raw_rules.lines().map(str::trim) {
        if line.is_empty() {
            continue;
        }
        if let Some(comment) = line.strip_prefix('#') {
            if let Some((key, value)) = comment.split_once(':') {
                if key.trim().eq_ignore_ascii_case("action") {
                    ignore_next = value.trim().eq_ignore_ascii_case("ignore");
                }
            }
            continue;
        }

        let ignore = std::mem::take(&mut ignore_next);
        let Some((pattern, replacement)) = line.split_once("=>") else {
            continue;
        };
        let pattern = pattern.trim();
        if pattern.is_empty() {
            continue;
        }
        let action = if ignore {
            CleanupAction::Ignore
        } else {
            CleanupAction::Replace(
                replacement
                    .trim()
                    .replace(r"\n", "\n")
                    .replace(r"\r", "\r")
                    .replace(r"\t", "\t"),
            )
        };
        if let Ok(regex) = Regex::new(pattern) {
            rules.push((regex, action));
        }
    }
    rules
}

/// Runs the rules top to bottom; None when an ignore rule matches.
pub fn apply_cleanup_rules(text: &str, rules: &[(Regex, CleanupAction)]) -> Option<String> {
    let mut text = text.to_string();
    for (regex, action) in rules {
        match action {
            CleanupAction::Ignore if regex.is_match(&text) => return None,
            CleanupAction::Ignore => {}
            CleanupAction::Replace(replacement) => {
                text = regex.replace_all(&text, replacement.as_str()).into_owned();
            }
        }
    }
    Some(text)
}

#[derive(Clone, Default)]
pub struct CaptureCleanup {
    pub global: std::sync::Arc<[(Regex, CleanupAction)]>,
    pub apps: std::sync::Arc<[(AppCleanupPolicy, Vec<(Regex, CleanupAction)>)]>,
}

impl CaptureCleanup {
    pub fn set_global(&mut self, rules: &str) {
        self.global = parse_cleanup_rules(rules).into();
    }

    pub fn set_apps(&mut self, policies: &str) {
        self.apps = parse_app_cleanup_policies(policies).into_iter().map(|policy| {
            let rules = parse_cleanup_rules(&policy.cleanup_rules);
            (policy, rules)
        }).collect();
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppCleanupPolicy {
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    pub id: String,
    #[serde(default = "default_policy_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub app_name: String,
    #[serde(default)]
    pub app_path: String,
    #[serde(default = "default_policy_action")]
    pub action: String,
    #[serde(default = "default_policy_content_types")]
    pub content_types: Vec<String>,
    #[serde(default)]
    pub cleanup_rules: String,
}

fn default_policy_enabled() -> bool {
    true
}

fn default_policy_action() -> String {
    "clean".to_string()
}

fn default_policy_content_types() -> Vec<String> {
    vec![
        "text".to_string(),
        "code".to_string(),
        "url".to_string(),
        "rich_text".to_string(),
        "image".to_string(),
        "file".to_string(),
        "video".to_string(),
    ]
}

fn normalize_executable_name(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }

    let segment = trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).trim();
    if segment.is_empty() {
        return None;
    }

    let lower = segment.to_ascii_lowercase();
    let normalized = lower.strip_suffix(".exe").unwrap_or(&lower).trim();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized.to_string())
    }
}

fn executable_name_matches(left: &str, right: &str) -> bool {
    match (
        normalize_executable_name(left),
        normalize_executable_name(right),
    ) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn app_id_matches_process_path(app_id: &str, process_path: &str) -> bool {
    let trimmed_app_id = app_id.trim();
    let trimmed_process_path = process_path.trim();
    if trimmed_app_id.is_empty() || trimmed_process_path.is_empty() || !trimmed_app_id.contains('!')
    {
        return false;
    }

    let package_family = trimmed_app_id.split('!').next().unwrap_or("").trim();
    let Some((package_name, publisher_id)) = package_family.rsplit_once('_') else {
        return false;
    };

    let normalized_path = trimmed_process_path.replace('/', "\\").to_ascii_lowercase();
    let package_name = package_name.trim().to_ascii_lowercase();
    let publisher_id = publisher_id.trim().to_ascii_lowercase();

    !package_name.is_empty()
        && !publisher_id.is_empty()
        && normalized_path.contains(&package_name)
        && normalized_path.contains(&publisher_id)
}

pub fn parse_app_cleanup_policies(raw_policies: &str) -> Vec<AppCleanupPolicy> {
    serde_json::from_str::<Vec<AppCleanupPolicy>>(raw_policies)
        .unwrap_or_default()
        .into_iter()
        .filter(|policy| {
            policy.enabled
                && (!policy.app_path.trim().is_empty() || !policy.app_name.trim().is_empty())
        })
        .collect()
}

pub fn app_cleanup_policy_matches(
    policy: &AppCleanupPolicy,
    source_app: &str,
    source_app_path: Option<&str>,
    content_type: &str,
) -> bool {
    let allowed = if policy.action.eq_ignore_ascii_case("ignore") {
        // "Don't record this app" covers every kind of content. contentTypes is
        // not editable in the UI and saved policies default to text kinds only,
        // so honouring it here let images and files through.
        true
    } else {
        !policy.content_types.is_empty()
            && policy
                .content_types
                .iter()
                .any(|kind| kind.eq_ignore_ascii_case(content_type))
    };
    if !allowed {
        return false;
    }

    let source_app = source_app.trim();
    let source_app_path = source_app_path.unwrap_or("").trim().trim_end_matches('/');
    let policy_path = policy.app_path.trim();
    let literal_policy_path = policy_path.trim_end_matches('/');
    if !policy_path.is_empty() && !source_app_path.is_empty() {
        if policy_path.len() >= 2 && policy_path.starts_with('/') && policy_path.ends_with('/')
            && !literal_policy_path.to_ascii_lowercase().ends_with(".app")
        {
            let re_str = &policy_path[1..policy_path.len() - 1];
            if let Ok(re) = Regex::new(re_str) {
                if re.is_match(source_app_path) {
                    return true;
                }
            }
        }
        let normalize = crate::infrastructure::app_path::normalize_app_path;
        if literal_policy_path.eq_ignore_ascii_case(source_app_path)
            || normalize(literal_policy_path).eq_ignore_ascii_case(&normalize(source_app_path))
        {
            return true;
        }
        if executable_name_matches(literal_policy_path, source_app_path)
            || app_id_matches_process_path(literal_policy_path, source_app_path)
        {
            return true;
        }
    }

    let policy_name = policy.app_name.trim();
    if !policy_name.is_empty() {
        if policy_name.len() >= 2 && policy_name.starts_with('/') && policy_name.ends_with('/') {
            let re_str = &policy_name[1..policy_name.len() - 1];
            if let Ok(re) = Regex::new(re_str) {
                if re.is_match(source_app) {
                    return true;
                }
            }
        }
        if policy_name.eq_ignore_ascii_case(source_app) {
            return true;
        }
        if executable_name_matches(policy_name, source_app)
            || executable_name_matches(policy_name, source_app_path)
        {
            return true;
        }
    }

    if !literal_policy_path.is_empty()
        && !source_app.is_empty()
        && executable_name_matches(literal_policy_path, source_app)
    {
        return true;
    }
    false
}
