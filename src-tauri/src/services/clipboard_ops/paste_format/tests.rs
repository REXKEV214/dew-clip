use super::*;
use crate::infrastructure::repository::migrations::run_migrations;
use crate::services::clipboard_ops::{paste_target_ready, PasteDestination, PasteTarget};
use PasteFormat::{Markdown, Original, Plain};
use PasteRequest::{Copy, Favorite, History, Sequential};

const HTML: Option<&str> = Some("<a href=\"https://www.baidu.com\">点击跳转百度</a>");
const PICTURES: Option<&str> = Some("<img src=\"data:image/png;base64,AAAA\">");
const FORMATS: [PasteFormat; 3] = [Original, Plain, Markdown];

fn database() -> Mutex<Connection> {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    Mutex::new(conn)
}

fn notes() -> RuleApp {
    RuleApp {
        bundle_id: "com.apple.Notes".into(),
        name: "备忘录".into(),
        path: Some("/System/Applications/Notes.app".into()),
    }
}

#[test]
fn explicit_choices_override_every_rule_except_for_image_only_html() {
    for choice in FORMATS {
        for rule in [None, Some(Original), Some(Plain), Some(Markdown)] {
            let resolve = |kind, text, html| {
                resolve_paste_format(Some(choice), rule, kind, text, html, Plain)
            };
            assert_eq!(resolve("rich_text", "点击跳转百度", HTML), choice);
            assert_eq!(resolve("rich_text", "  ", PICTURES), choice);
            assert_eq!(resolve("rich_text", "", PICTURES), Original);
            for kind in ["text", "url", "code", "rich_text"] {
                let expected = if choice == Markdown { Markdown } else { Plain };
                assert_eq!(resolve(kind, "x", None), expected);
            }
        }
    }
}

#[test]
fn only_rich_text_with_a_body_uses_the_rule() {
    for default in [Plain, Original] {
        for rule in [None, Some(Original), Some(Plain), Some(Markdown)] {
            let resolve =
                |kind, text, html| resolve_paste_format(None, rule, kind, text, html, default);
            assert_eq!(
                resolve("rich_text", "点击跳转百度", HTML),
                rule.unwrap_or(default)
            );
            assert_eq!(resolve("rich_text", "", PICTURES), Original);
            assert_eq!(resolve("rich_text", "x", None), Plain);
            for kind in ["text", "url", "code", "image", "file", "video"] {
                assert_eq!(resolve(kind, "x", None), Plain);
                assert_eq!(resolve(kind, "x", HTML), default);
            }
        }
    }
}

#[test]
fn history_queue_and_favorites_use_the_same_target_rule_and_keep_their_defaults() {
    let db = database();
    let app = notes();
    let mut target = PasteApplication {
        pid: 83,
        bundle_id: Some(app.bundle_id),
        name: app.name,
        path: app.path,
    };
    let requests = [History(None), Sequential, Favorite { plain: false }];
    for rule in [None, Some(Original), Some(Plain), Some(Markdown)] {
        save_rule(&db.lock().unwrap(), notes(), rule).unwrap();
        for request in requests {
            let format = |target, kind, text, html| request.format(&db, target, kind, text, html);
            let default = if matches!(request, Sequential) {
                Plain
            } else {
                Original
            };
            assert_eq!(
                format(Some(&target), "rich_text", "点击跳转百度", HTML),
                rule.unwrap_or(Original)
            );
            assert_eq!(
                format(Some(&target), "rich_text", " 点击跳转百度", HTML),
                rule.unwrap_or(default)
            );
            assert_eq!(format(None, "rich_text", " 点击跳转百度", HTML), default);
            assert_eq!(format(Some(&target), "rich_text", "", PICTURES), Original);
            for kind in ["text", "url", "code"] {
                assert_eq!(format(Some(&target), kind, "x", None), Plain);
            }
        }
        for (request, expected) in [
            (History(Some(Original)), Original),
            (History(Some(Plain)), Plain),
            (History(Some(Markdown)), Markdown),
            (Favorite { plain: true }, Plain),
            (Copy, Original),
        ] {
            assert_eq!(
                request.format(&db, Some(&target), "rich_text", "点击跳转百度", HTML),
                expected
            );
            assert_eq!(
                request.format(&db, Some(&target), "rich_text", "", PICTURES),
                Original
            );
        }
    }
    for bundle_id in [None, Some("com.apple.Safari".into())] {
        target.bundle_id = bundle_id;
        let menu = menu_target(&db, Some(&target)).unwrap();
        assert_eq!(menu.is_some(), target.bundle_id.is_some());
        assert!(menu.and_then(|item| item.format).is_none());
        for request in requests {
            assert_eq!(
                request.format(&db, Some(&target), "rich_text", "点击跳转百度", HTML),
                Original
            );
            assert_eq!(
                request.format(&db, Some(&target), "rich_text", "", PICTURES),
                Original
            );
            for kind in ["text", "url", "code"] {
                assert_eq!(request.format(&db, Some(&target), kind, "x", None), Plain);
            }
        }
    }
}

#[test]
fn a_changed_previous_app_cannot_redirect_the_format_focus_or_keystroke() {
    let db = database();
    let own = 77;
    let mut previous = 83;
    let app = notes();
    let destination = PasteDestination {
        target: PasteTarget::select_for_sequential_paste(true, own, own, previous),
        application: Some(PasteApplication {
            pid: previous,
            bundle_id: Some(app.bundle_id),
            name: app.name,
            path: app.path,
        }),
    };
    let menu = menu_target(&db, destination.application.as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(menu.app, notes());
    assert_eq!(menu.format, None);
    previous = 19;
    save_rule(&db.lock().unwrap(), menu.app, Some(Plain)).unwrap();
    let saved = menu_target(&db, destination.application.as_ref())
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(saved).unwrap(),
        serde_json::json!({
            "bundleId": "com.apple.Notes", "name": "备忘录",
            "path": "/System/Applications/Notes.app", "format": "plain",
        })
    );
    let target = destination.target;
    assert_eq!(
        History(None).format(
            &db,
            destination.application.as_ref(),
            "rich_text",
            "点击跳转百度",
            HTML
        ),
        Plain
    );
    assert_eq!(target.handoff_pid(true, previous, own), Some(83));
    assert!(!paste_target_ready(target.pid(), previous, own));
    assert!(paste_target_ready(target.pid(), 83, own));
    assert_eq!(
        PasteTarget::ForegroundApp(83).handoff_pid(true, previous, own),
        None
    );
}

#[test]
fn unreadable_rules_do_not_block_startup_other_settings_or_saving_a_new_rule() {
    let db = std::sync::Arc::new(database());
    let repo = SqliteSettingsRepository::new(db.clone());
    db.lock()
        .unwrap()
        .execute(
            "INSERT OR REPLACE INTO settings VALUES ('app.language','en'),(?,CAST(x'ff' AS TEXT))",
            [KEY],
        )
        .unwrap();
    assert_eq!(
        crate::app::setup::load_settings(&repo).unwrap().language,
        "en"
    );
    let conn = db.lock().unwrap();
    assert_eq!(
        SqliteSettingsRepository::all_from(&conn).unwrap()["app.language"],
        "en"
    );
    assert!(read_rules(&conn).unwrap().is_empty());
    save_rule(&conn, notes(), Some(Plain)).unwrap();
    assert_eq!(rule_for(&conn, "com.apple.Notes").unwrap(), Some(Plain));
}

#[test]
fn broken_settings_are_ignored_and_only_the_last_valid_rule_per_app_survives() {
    let db = database();
    let conn = db.lock().unwrap();
    let store = |raw: &str| {
        conn.execute("INSERT OR REPLACE INTO settings VALUES (?, ?)", [KEY, raw])
            .unwrap();
    };
    for bad in ["{", "true", "{}", "null", "[]"] {
        store(bad);
        assert!(read_rules(&conn).unwrap().is_empty());
    }
    store(
        r#"[
        {"bundleId":"com.apple.Notes","name":"Notes","format":"original"},
        null, {"name":"Safari","format":"plain"}, {"bundleId":" ","name":"Notes","format":"plain"},
        {"bundleId":"com.apple.Safari","name":"Safari","format":"markdown"},
        {"bundleId":"com.apple.Notes","name":"备忘录","format":"plain"},
        {"bundleId":"com.apple.Notes","name":"Notes","format":"unknown"}
    ]"#,
    );
    assert_eq!(read_rules(&conn).unwrap().len(), 2);
    assert_eq!(rule_for(&conn, "com.apple.Notes").unwrap(), Some(Plain));
    save_rule(&conn, notes(), Some(Original)).unwrap();
    let rules = read_rules(&conn).unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(
        rules[1],
        PasteFormatRule {
            app: notes(),
            format: Original
        }
    );
    save_rule(&conn, notes(), None).unwrap();
    assert_eq!(rule_for(&conn, "com.apple.Notes").unwrap(), None);
    assert_eq!(rule_for(&conn, "com.apple.Safari").unwrap(), Some(Markdown));
}
