use super::*;

/// Only Windows saying "another install or account" sets a key aside; a
/// damaged file is an ordinary error, so a fresh key never replaces it.

#[test]
fn unreadable_key_files_are_set_aside_never_deleted() {
    let dir = std::env::temp_dir().join(format!("dewclip-unreadable-key-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("master.key.dpapi");

    std::fs::write(&path, b"old install 1").unwrap();
    let first = keep_unreadable_key_file(&path).unwrap();
    std::fs::write(&path, b"old install 2").unwrap();
    let second = keep_unreadable_key_file(&path).unwrap();

    assert!(!path.exists());
    assert_eq!(first.file_name().unwrap(), "master.key.dpapi.unreadable");
    assert_eq!(second.file_name().unwrap(), "master.key.dpapi.unreadable.1");
    assert_eq!(std::fs::read(&first).unwrap(), b"old install 1");
    assert_eq!(std::fs::read(&second).unwrap(), b"old install 2");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// What Windows 0.3.3 stored: "dpapi:" + base64(CryptProtectData(text)),
/// user scope, CRYPTPROTECT_UI_FORBIDDEN, no entropy.

/// An upgrade from Windows 0.3.3 on the same machine: its DPAPI values
/// (sensitive settings and records tagged sensitive) must come out readable
/// and re-encrypted, not as errors.

#[test]
fn legacy_plain_decrypts() {
    assert_eq!(decrypt_value("plain:hello").as_deref(), Some("hello"));
    assert!(is_encrypted_value("plain:hello"));
    assert!(!is_modern_ciphertext("plain:hello"));
}

#[test]
fn legacy_dpapi_is_recognized_without_being_modern_ciphertext() {
    assert!(is_encrypted_value("dpapi:AA=="));
    assert!(!is_modern_ciphertext("dpapi:AA=="));
}

#[test]
#[cfg(not(feature = "portable"))]
fn legacy_migration_backs_up_only_if_values_need_upgrading() {
    let root = std::env::temp_dir().join(format!("dewclip-encryption-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let db = root.join("clipboard.db");
    let conn = rusqlite::Connection::open(&db).unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    assert_eq!(migrate_legacy_ciphertexts(&conn).unwrap(), 0);
    assert!(!root.join("clipboard.db.pre-encryption-v1.bak").exists());

    conn.execute("DELETE FROM app_migrations", []).unwrap();
    conn.execute("INSERT INTO settings VALUES ('mqtt_password', 'plain:secret')", []).unwrap();
    assert_eq!(migrate_legacy_ciphertexts(&conn).unwrap(), 1);
    assert_eq!(migrate_legacy_ciphertexts(&conn).unwrap(), 0);
    let backup = rusqlite::Connection::open(root.join("clipboard.db.pre-encryption-v1.bak")).unwrap();
    let value = |conn: &rusqlite::Connection| {
        conn.query_row("SELECT value FROM settings WHERE key = 'mqtt_password'", [], |row| row.get::<_, String>(0)).unwrap()
    };
    assert_eq!(value(&backup), "plain:secret");
    let cipher = value(&conn);
    assert!(is_modern_ciphertext(&cipher));
    assert_eq!(decrypt_stored_value(&cipher).unwrap(), "secret");
    drop(backup);
    drop(conn);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[cfg(not(feature = "portable"))]
fn migration_preserves_undecryptable_dpapi_values() {
    let conn = rusqlite::Connection::open_in_memory().expect("open database");
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn.execute_batch(
         "INSERT INTO settings (key, value)
             VALUES ('mqtt_password', 'dpapi:not-valid-base64');
             INSERT INTO clipboard_history (id, content, preview, html_content, content_type, timestamp, source_app)
             VALUES (
                 1,
                 'dpapi:not-valid-base64',
                 'dpapi:not-valid-base64',
                 'dpapi:not-valid-base64', 'text', 1, 'Notes'
             );",
    )
    .expect("create legacy rows");

    assert!(migrate_legacy_ciphertexts(&conn).is_err());
    assert_eq!(conn.query_row("SELECT count(*) FROM app_migrations", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
    let setting: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'mqtt_password'",
            [],
            |row| row.get(0),
        )
        .expect("read setting");
    let fields: (String, String, Option<String>) = conn
        .query_row(
            "SELECT content, preview, html_content
                 FROM clipboard_history WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .expect("read clipboard row");

    assert_eq!(setting, "dpapi:not-valid-base64");
    assert_eq!(fields.0, "dpapi:not-valid-base64");
    assert_eq!(fields.1, "dpapi:not-valid-base64");
    assert_eq!(fields.2.as_deref(), Some("dpapi:not-valid-base64"));
}


#[cfg(all(target_os = "windows", not(feature = "portable")))]
#[test]
fn modern_ciphertext_can_unwrap_a_legacy_dpapi_value() {
    let test_data_dir = std::env::temp_dir().join(format!(
        "dewclip-encryption-test-{}",
        std::process::id()
    ));
    init(&test_data_dir);

    let protected = dpapi_protect(b"old-secret").expect("protect legacy value");
    let encoded = base64::engine::general_purpose::STANDARD.encode(protected);
    let legacy = format!("{LEGACY_DPAPI_PREFIX}{encoded}");
    let modern = encrypt_value(&legacy).expect("wrap legacy value");
    assert_eq!(decrypt_value(&modern).as_deref(), Some("old-secret"));
}

#[test]
fn legacy_upgrade_skips_an_entry_replaced_before_writeback() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO clipboard_history (content_type, content, source_app, timestamp, created_at, preview)
             VALUES ('text', 'replacement', 'Notes', 20, 20, 'replacement');",
    ).unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    let original = crate::domain::models::EntryIdentity { id: 1, created_at: 10 };
    assert_eq!(
        write_upgraded_history(&tx, original, "upgraded", "preview", None).unwrap(),
        0
    );
    tx.commit().unwrap();
    let content: String = conn
        .query_row("SELECT content FROM clipboard_history WHERE id = 1", [], |row| row.get(0))
        .unwrap();
    assert_eq!(content, "replacement");
}

fn isolated_key_test(name: &str) -> bool {
    const CHILD: &str = "DEWCLIP_TEST_KEY_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // 另起进程来隔离其他测试已经加载的全局密钥。
        let module = module_path!().strip_prefix("dewclip::").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("{module}::{name}")])
            .env(CHILD, "1")
            .output()
            .unwrap();
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        return false;
    }
    true
}

#[cfg(feature = "portable")]
#[test]
fn missing_portable_read_key_allows_an_explicit_credential_save() {
    if !isolated_key_test("missing_portable_read_key_allows_an_explicit_credential_save") {
        return;
    }
    assert!(get_master_key().is_none());
    let encrypted = encrypt_translation_key("credential").unwrap();
    assert_eq!(decrypt_value(&encrypted).as_deref(), Some("credential"));
    std::fs::remove_dir_all(key_path().unwrap().parent().unwrap()).unwrap();
}

#[cfg(not(feature = "portable"))]
#[test]
fn corrupt_ciphertexts_are_rejected_before_loading_a_key() {
    if !isolated_key_test("corrupt_ciphertexts_are_rejected_before_loading_a_key") {
        return;
    }

    let path = key_path().unwrap();
    let truncated = base64::engine::general_purpose::STANDARD
        .encode(vec![0; NONCE_LEN + AES_256_GCM.tag_len() - 1]);
    let readonly = ReadOnlyDecryption::default();
    for value in ["enc1:!".to_string(), format!("enc1:{truncated}")] {
        assert_eq!(decrypt_value(&value), None);
        assert_eq!(readonly.decrypt(&value).unwrap_err(), INVALID_STORED_VALUE);
    }
    assert!(keys().key.get().is_none());
    assert!(readonly.0.get().is_none());
    assert!(!path.exists());
}

#[cfg(not(feature = "portable"))]
#[test]
fn read_only_decryption_respects_a_cached_master_key_failure() {
    if !isolated_key_test("read_only_decryption_respects_a_cached_master_key_failure") {
        return;
    }
    let path = key_path().unwrap();
    let dir = path.parent().unwrap();
    std::fs::create_dir(dir).unwrap();
    let key = generate_key();
    let ciphertext = seal_value(&key, "").unwrap();
    std::fs::write(&path, key).unwrap();
    let readonly = ReadOnlyDecryption::default();
    assert_eq!(readonly.decrypt(&ciphertext).unwrap(), "");

    std::fs::write(&path, b"invalid key").unwrap();
    assert!(get_master_key().is_none());
    assert!(keys().retry.lock().unwrap().is_some());
    std::fs::write(&path, key).unwrap();
    let fresh = ReadOnlyDecryption::default();
    for reader in [&readonly, &fresh] {
        assert_eq!(
            reader.decrypt(&ciphertext).unwrap_err(),
            "master key unavailable this session"
        );
    }
    assert!(fresh.0.get().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(feature = "portable"))]
#[test]
fn read_only_decryption_neither_creates_a_key_nor_caches_a_missing_key() {
    if !isolated_key_test("read_only_decryption_neither_creates_a_key_nor_caches_a_missing_key") {
        return;
    }
    let path = key_path().unwrap();
    let dir = path.parent().unwrap();
    std::fs::create_dir(dir).unwrap();
    let original_key = generate_key();
    let ciphertext = seal_value(&original_key, "previously encrypted").unwrap();
    let missing = ReadOnlyDecryption::default();
    let error = missing.decrypt(&ciphertext).unwrap_err();
    assert!(error.contains("existing master key not found"));
    assert!(dir.read_dir().unwrap().next().is_none());
    assert!(keys().key.get().is_none());

    std::fs::write(&path, original_key).unwrap();
    assert_eq!(missing.decrypt(&ciphertext).unwrap_err(), error);
    assert_eq!(
        ReadOnlyDecryption::default().decrypt(&ciphertext).unwrap(),
        "previously encrypted"
    );
    assert!(keys().key.get().is_none());
    std::fs::remove_file(&path).unwrap();

    let saved = encrypt_value("new protected value").unwrap();
    assert!(path.is_file());
    assert_eq!(
        ReadOnlyDecryption::default().decrypt(&saved).unwrap(),
        "new protected value"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn key_reads_retry_transient_failures_after_cooldown_and_remember_denials() {
    let cache = KeyCache::default();
    let now = Instant::now();
    let key = generate_key();
    assert!(cache.load(now, false, || Err(KeyFailure::Temporary("locked".into()))).is_none());
    assert!(cache.load(now + Duration::from_secs(59), false, || panic!("early retry")).is_none());
    assert_eq!(cache.load(now + Duration::from_secs(61), false, || Ok(key)), Some(&key));
    assert_eq!(cache.load(now, false, || panic!("key already loaded")), Some(&key));
    let authentication = KeyCache::default();
    assert!(authentication.load(now, false, || Err(KeyFailure::Authentication)).is_none());
    assert!(authentication.load(now + Duration::from_secs(61), true, || panic!("repeated authentication")).is_none());
    assert_eq!(authentication.load(now + Duration::from_secs(601), false, || Ok(key)), Some(&key));
    let denied = KeyCache::default();
    assert!(denied.load(now, false, || Err(KeyFailure::Denied)).is_none());
    assert!(denied.load(now + Duration::from_secs(86400), true, || panic!("repeated prompt")).is_none());
    let missing = KeyCache::default();
    assert!(missing.load(now, false, || Err(KeyFailure::Missing)).is_none());
    assert_eq!(missing.load(now, true, || Ok(key)), Some(&key));
}
