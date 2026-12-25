use super::{resolve_paste_application, PasteApplication};
use crate::database::{DbState, PASTE_FORMAT_RULES_KEY as KEY};
use crate::error::{AppError, AppResult};
use crate::infrastructure::repository::settings_repo::SqliteSettingsRepository;
use crate::services::clipboard::rich_paste_needs_exact_text;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, State};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PasteFormat {
    Original,
    Plain,
    Markdown,
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleApp {
    bundle_id: String,
    name: String,
    path: Option<String>,
}

impl RuleApp {
    fn valid(&self) -> bool {
        !self.bundle_id.trim().is_empty() && !self.name.trim().is_empty()
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct PasteFormatRule {
    #[serde(flatten)]
    app: RuleApp,
    format: PasteFormat,
}

#[derive(Serialize)]
pub struct MenuTarget {
    #[serde(flatten)]
    app: RuleApp,
    format: Option<PasteFormat>,
}

fn read_rules(conn: &Connection) -> AppResult<Vec<PasteFormatRule>> {
    let Some(raw) = SqliteSettingsRepository::get_raw(conn, KEY)? else {
        return Ok(Vec::new());
    };
    let Ok(items) = serde_json::from_str::<Vec<serde_json::Value>>(&raw) else {
        return Ok(Vec::new());
    };
    // 每条单独解析。相同应用保留最后一次有效选择。
    let mut seen = HashSet::new();
    let mut rules: Vec<_> = items
        .into_iter()
        .rev()
        .filter_map(|item| serde_json::from_value::<PasteFormatRule>(item).ok())
        .filter(|rule| rule.app.valid() && seen.insert(rule.app.bundle_id.clone()))
        .collect();
    rules.reverse();
    Ok(rules)
}

fn rule_for(conn: &Connection, bundle_id: &str) -> AppResult<Option<PasteFormat>> {
    Ok(read_rules(conn)?
        .into_iter()
        .find(|rule| rule.app.bundle_id == bundle_id)
        .map(|rule| rule.format))
}

pub(super) fn target_rule(reader: &Mutex<Connection>, bundle_id: Option<&str>) -> Option<PasteFormat> {
    let id = bundle_id?;
    match rule_for(&reader.lock().unwrap(), id) {
        Ok(format) => format,
        Err(error) => {
            crate::error!("Reading paste format rules: {error}");
            None
        }
    }
}

fn save_rule(conn: &Connection, app: RuleApp, format: Option<PasteFormat>) -> AppResult<()> {
    if !app.valid() {
        return Err(AppError::Validation("paste_target_unavailable".into()));
    }
    let mut rules = read_rules(conn)?;
    rules.retain(|rule| rule.app.bundle_id != app.bundle_id);
    if let Some(format) = format {
        rules.push(PasteFormatRule { app, format });
    }
    let value = serde_json::to_string(&rules)
        .map_err(|_| AppError::Internal("paste_rule_save_failed".into()))?;
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)",
        [KEY, &value],
    )?;
    Ok(())
}

fn menu_target(
    reader: &Mutex<Connection>,
    target: Option<&PasteApplication>,
) -> AppResult<Option<MenuTarget>> {
    let Some(target) = target else {
        return Ok(None);
    };
    let Some(bundle_id) = &target.bundle_id else {
        return Ok(None);
    };
    let app = RuleApp {
        bundle_id: bundle_id.clone(),
        name: target.name.clone(),
        path: target.path.clone(),
    };
    if !app.valid() {
        return Ok(None);
    }
    let format = rule_for(&reader.lock().unwrap(), &app.bundle_id)?;
    Ok(Some(MenuTarget { app, format }))
}

#[tauri::command(async)]
pub fn get_paste_target(state: State<'_, DbState>) -> AppResult<Option<MenuTarget>> {
    let destination = resolve_paste_application();
    menu_target(&state.repo.reader, destination.application.as_ref())
        .map_err(|_| AppError::Database("paste_rule_load_failed".into()))
}

#[tauri::command(async)]
pub fn get_paste_format_rules(state: State<'_, DbState>) -> AppResult<Vec<PasteFormatRule>> {
    read_rules(&state.repo.reader.lock().unwrap())
        .map_err(|_| AppError::Database("paste_rule_load_failed".into()))
}

#[tauri::command(async)]
pub fn set_paste_format_rule(
    app_handle: AppHandle,
    state: State<'_, DbState>,
    target: RuleApp,
    format: Option<PasteFormat>,
) -> AppResult<()> {
    // 整个读改写过程持有写连接，避免不同窗口互相覆盖。
    save_rule(&state.conn.lock().unwrap(), target, format)
        .map_err(|_| AppError::Database("paste_rule_save_failed".into()))?;
    notify_rules_changed(&app_handle);
    Ok(())
}

pub(crate) fn notify_rules_changed(app: &AppHandle) {
    let _ = app.emit("paste-format-rules-changed", ());
}

#[derive(Clone, Copy)]
pub(crate) enum PasteRequest {
    History(Option<PasteFormat>),
    Favorite { plain: bool },
    Sequential,
    Copy,
}

impl PasteRequest {
    fn explicit(self) -> Option<PasteFormat> {
        match self {
            Self::History(format) => format,
            Self::Favorite { plain: true } => Some(PasteFormat::Plain),
            Self::Favorite { plain: false } | Self::Sequential => None,
            Self::Copy => Some(PasteFormat::Original),
        }
    }

    pub(super) fn format(
        self,
        reader: &Mutex<Connection>,
        target: Option<&PasteApplication>,
        kind: &str,
        text: &str,
        html: Option<&str>,
    ) -> PasteFormat {
        let explicit = self.explicit();
        let rule = if explicit.is_none() && kind == "rich_text" && html.is_some() {
            target_rule(reader, target.and_then(|app| app.bundle_id.as_deref()))
        } else {
            None
        };
        let default = if matches!(self, Self::Sequential)
            && (kind != "rich_text"
                || html.is_some_and(|body| rich_paste_needs_exact_text(text, body)))
        {
            PasteFormat::Plain
        } else {
            PasteFormat::Original
        };
        resolve_paste_format(explicit, rule, kind, text, html, default)
    }
}

pub(super) fn resolve_paste_format(
    explicit: Option<PasteFormat>,
    rule: Option<PasteFormat>,
    kind: &str,
    text: &str,
    html: Option<&str>,
    default: PasteFormat,
) -> PasteFormat {
    let has_body = has_html_body(html);
    // 没有正文时，转换为纯文本或 Markdown 会丢掉图片。空白字符仍算正文。
    if text.is_empty() && has_body {
        return PasteFormat::Original;
    }
    let applicable = kind == "rich_text" && has_body;
    match explicit.or(rule.filter(|_| applicable)).unwrap_or(default) {
        PasteFormat::Original if html.is_none() => PasteFormat::Plain,
        format => format,
    }
}

pub(super) fn has_html_body(html: Option<&str>) -> bool {
    html.is_some_and(|body| !body.trim().is_empty())
}

#[cfg(test)]
mod tests;
