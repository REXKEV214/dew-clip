use super::*;
use crate::infrastructure::encryption;
use crate::infrastructure::repository::settings_repo::SettingsRepository;
use std::sync::Arc;

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
        .unwrap();
    conn
}

fn draft(
    provider: Provider,
    openai_base_url: &str,
    openai_key: Option<&str>,
) -> TranslationDraft {
    serde_json::from_value(serde_json::json!({
        "provider": provider,
        "openaiBaseUrl": openai_base_url,
        "openaiModel": DEFAULT_MODEL,
        "openaiKey": openai_key,
    }))
    .unwrap()
}

#[test]
fn get_settings_omits_both_translation_keys() {
    let conn = database();
    store(&conn, TRANSLATE_DEEPL_KEY, "plain:example:fx").unwrap();
    store(
        &conn,
        &TRANSLATE_OPENAI_KEY.to_uppercase(),
        "plain:example-openai",
    )
    .unwrap();
    store(&conn, TRANSLATE_PROVIDER, "deepl").unwrap();
    let repo = SqliteSettingsRepository::new(Arc::new(Mutex::new(conn)));
    assert_eq!(
        repo.get_all().unwrap().into_iter().collect::<Vec<_>>(),
        vec![(TRANSLATE_PROVIDER.into(), "deepl".into())],
    );
}

#[test]
fn config_availability_changes_when_saved_provider_or_key_changes() {
    let conn = Mutex::new(database());
    assert!(!get_config(&conn.lock().unwrap(), false).unwrap().available);
    assert!(get_config(&conn.lock().unwrap(), true).unwrap().available);

    let deepl =
        save_config(&conn, draft(Provider::DeepL, DEFAULT_BASE_URL, None), true).unwrap();
    assert!(!deepl.available);
    assert!(!deepl.deepl_key_set);
    let local = save_config(
        &conn,
        draft(Provider::OpenAi, "http://localhost:11434/v1", None),
        false,
    )
    .unwrap();
    assert!(local.available);
    assert!(!local.openai_key_set);

    let schema = serde_json::to_value(local).unwrap();
    assert_eq!(
        schema,
        serde_json::json!({
            "provider": "openai",
            "openaiBaseUrl": "http://localhost:11434/v1",
            "openaiModel": DEFAULT_MODEL,
            "deeplKeySet": false,
            "openaiKeySet": false,
            "appleSupported": false,
            "available": true,
        })
    );
}

#[test]
fn translation_keys_encrypted_with_another_master_key_can_be_replaced() {
    let conn = database();
    // 由另一把 AES-256-GCM 密钥生成的有效 enc1 数据。
    let foreign = "enc1:AAAAAAAAAAAAAAAAvs5Q38B4IZITmwVJx92X2K0a0jRuDeAjnzgC";
    store(&conn, TRANSLATE_PROVIDER, "deepl").unwrap();
    store(&conn, TRANSLATE_DEEPL_KEY, foreign).unwrap();
    store(&conn, TRANSLATE_OPENAI_KEY, foreign).unwrap();
    let conn = Mutex::new(conn);

    let config = get_config(&conn.lock().unwrap(), false).unwrap();
    assert!(config.available && config.deepl_key_set && config.openai_key_set);
    assert!(matches!(
        service_for_request(&conn, None),
        Err(error) if error == "secret_storage_unavailable"
    ));
    let openai = draft(Provider::OpenAi, DEFAULT_BASE_URL, None);
    assert!(matches!(
        service_for_request(&conn, Some(openai)),
        Err(error) if error == "secret_storage_unavailable"
    ));

    let mut replacement = draft(Provider::DeepL, DEFAULT_BASE_URL, Some("replacement-openai"));
    replacement.deepl_key = Some("replacement-deepl:fx".into());
    let saved = save_config(&conn, replacement, false).unwrap();
    assert!(saved.available && saved.deepl_key_set && saved.openai_key_set);
    assert!(matches!(
        service_for_request(&conn, None).unwrap(),
        TranslationService::DeepL { key } if key == "replacement-deepl:fx"
    ));
    let openai = draft(Provider::OpenAi, DEFAULT_BASE_URL, None);
    assert!(matches!(
        service_for_request(&conn, Some(openai)).unwrap(),
        TranslationService::OpenAi { key: Some(key), .. } if key == "replacement-openai"
    ));
}

#[test]
fn empty_key_saves_keep_ciphertext_and_explicit_clear_removes_it() {
    let conn = Mutex::new(database());
    let mut first = draft(Provider::DeepL, DEFAULT_BASE_URL, Some("example-openai"));
    first.deepl_key = Some("example:fx".into());
    let saved = save_config(&conn, first, false).unwrap();
    assert!(saved.available && saved.deepl_key_set && saved.openai_key_set);
    let service = service_for_request(&conn, None).unwrap();
    assert!(matches!(service, TranslationService::DeepL { key } if key == "example:fx"));
    let before = {
        let conn = conn.lock().unwrap();
        [
            read(&conn, TRANSLATE_DEEPL_KEY).unwrap().unwrap(),
            read(&conn, TRANSLATE_OPENAI_KEY).unwrap().unwrap(),
        ]
    };
    assert!(before
        .iter()
        .all(|value| encryption::is_modern_ciphertext(value)));
    let mut next = draft(
        Provider::DeepL,
        "https://api.openai.com/proxy/v1",
        Some("  "),
    );
    next.deepl_key = Some(String::new());
    save_config(&conn, next, false).unwrap();
    {
        let conn = conn.lock().unwrap();
        assert_eq!(
            read(&conn, TRANSLATE_DEEPL_KEY).unwrap().as_ref(),
            Some(&before[0])
        );
        assert_eq!(
            read(&conn, TRANSLATE_OPENAI_KEY).unwrap().as_ref(),
            Some(&before[1])
        );
    }

    let mut clear = draft(Provider::DeepL, "https://api.openai.com/proxy/v1", None);
    clear.clear_deepl_key = true;
    let cleared = save_config(&conn, clear, false).unwrap();
    assert!(!cleared.available && !cleared.deepl_key_set);
    assert!(cleared.openai_key_set);
}

#[test]
fn openai_host_change_drops_old_key_for_testing_and_after_saving() {
    let conn = database();
    store(&conn, TRANSLATE_OPENAI_KEY, "plain:example-old-host").unwrap();
    store(&conn, TRANSLATE_PROVIDER, "openai").unwrap();
    let conn = Mutex::new(conn);
    let same = service_for_request(
        &conn,
        Some(draft(
            Provider::OpenAi,
            "https://API.OPENAI.COM/proxy/v1",
            None,
        )),
    )
    .unwrap();
    assert!(
        matches!(same, TranslationService::OpenAi { key: Some(key), .. } if key == "example-old-host")
    );
    let different = "http://localhost:11434/v1";
    let tested =
        service_for_request(&conn, Some(draft(Provider::OpenAi, different, None))).unwrap();
    assert!(matches!(
        tested,
        TranslationService::OpenAi { key: None, .. }
    ));
    assert!(
        get_config(&conn.lock().unwrap(), false)
            .unwrap()
            .openai_key_set
    );
    let replaced = service_for_request(
        &conn,
        Some(draft(Provider::OpenAi, different, Some("example-new-host"))),
    )
    .unwrap();
    assert!(
        matches!(replaced, TranslationService::OpenAi { key: Some(key), .. } if key == "example-new-host")
    );
    let saved = save_config(&conn, draft(Provider::OpenAi, different, None), false).unwrap();
    assert!(!saved.openai_key_set);
    assert!(read(&conn.lock().unwrap(), TRANSLATE_OPENAI_KEY)
        .unwrap()
        .is_none());
}

#[test]
fn translation_settings_roll_back_when_database_rejects_a_write() {
    let conn = database();
    store(&conn, TRANSLATE_OPENAI_KEY, "plain:example-old-host").unwrap();
    conn.execute_batch(
        "CREATE TRIGGER reject_model BEFORE INSERT ON settings
             WHEN NEW.key = 'app.translate_openai_model'
             BEGIN SELECT RAISE(ABORT, 'read only'); END;",
    )
    .unwrap();
    let conn = Mutex::new(conn);
    let result = save_config(
        &conn,
        draft(Provider::OpenAi, "http://localhost:11434/v1", None),
        false,
    );
    assert!(matches!(result, Err(error) if error == "config_unavailable"));
    let config = get_config(&conn.lock().unwrap(), false).unwrap();
    assert!(config.provider == Provider::Apple && config.openai_key_set);
    assert_eq!(config.openai_base_url, DEFAULT_BASE_URL);
}
