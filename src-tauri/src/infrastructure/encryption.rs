//! Local-at-rest encryption for sensitive clipboard / settings values.
//!
//! Format: `enc1:` + base64(nonce || ciphertext)  (AES-256-GCM)
//! Legacy:
//! - `plain:` + plaintext
//! - `dpapi:` + base64(CryptProtectData output) from older Windows builds
//!
//! Master key is stored in macOS Keychain or Windows DPAPI-protected file.

use base64::Engine;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::rand::{SecureRandom, SystemRandom};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

/// Current ciphertext prefix (AES-GCM).
pub const ENCRYPT_PREFIX: &str = "enc1:";
/// Legacy fake-encryption prefix from earlier builds.
pub const LEGACY_PLAIN_PREFIX: &str = "plain:";
/// Legacy per-value Windows DPAPI format used before the shared AES key format.
pub const LEGACY_DPAPI_PREFIX: &str = "dpapi:";

#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
const KEYCHAIN_SERVICE: &str = "io.github.rexkev214.dewclip.clipboard";
#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
const KEYCHAIN_ACCOUNT: &str = "master-key-v1";
/// Dev / non-OS-keystore fallback (0600 file under app data dir).
#[cfg(any(
    test,
    not(any(target_os = "macos", target_os = "windows")),
    all(target_os = "macos", debug_assertions)
))]
const FALLBACK_KEY_FILE: &str = "master.key";
const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const INVALID_STORED_VALUE: &str = "stored value cannot be decrypted; original data preserved";

// Option so a failed load (e.g. user denied Keychain access) is cached and we
// never re-prompt within the same session.
static MASTER_KEY: OnceLock<Option<[u8; KEY_LEN]>> = OnceLock::new();
static DATA_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);

pub(crate) fn fill_random(buf: &mut [u8]) -> Option<()> {
    SystemRandom::new().fill(buf).ok()
}

/// AES-256-GCM; output is `ciphertext || 16-byte tag`.
pub(crate) fn aes_gcm_seal(key: &[u8], nonce: &[u8], aad: &[u8], plain: &[u8]) -> Option<Vec<u8>> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut buf = plain.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::from(aad), &mut buf).ok()?;
    Some(buf)
}

pub(crate) fn aes_gcm_open(key: &[u8], nonce: &[u8], aad: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).ok()?);
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut buf = sealed.to_vec();
    let len = key.open_in_place(nonce, Aad::from(aad), &mut buf).ok()?.len();
    buf.truncate(len);
    Some(buf)
}

/// True if value is protected (modern or legacy wrapper).
pub fn is_encrypted_value(value: &str) -> bool {
    value.starts_with(ENCRYPT_PREFIX)
        || value.starts_with(LEGACY_PLAIN_PREFIX)
        || value.starts_with(LEGACY_DPAPI_PREFIX)
}

/// True if value uses the real AES-GCM format.
pub fn is_modern_ciphertext(value: &str) -> bool {
    value.starts_with(ENCRYPT_PREFIX)
}

/// Initialize encryption with the app data directory (call once at startup).
///
/// The master key loads on the first encrypt or decrypt, not here: reading the
/// Keychain at start made an ad-hoc signed build prompt after every rebuild,
/// for a key nothing needs unless a value is actually encrypted.
pub fn init(data_dir: &Path) {
    *DATA_DIR.write().unwrap() = Some(data_dir.to_path_buf());
}

fn get_master_key() -> Option<&'static [u8; KEY_LEN]> {
    master_key(false)
}

fn master_key(create_in_portable: bool) -> Option<&'static [u8; KEY_LEN]> {
    MASTER_KEY
        .get_or_init(|| match load_or_create_master_key(create_in_portable) {
            Ok(key) => Some(key),
            Err(e) => {
                eprintln!(">>> [ENCRYPTION] master key unavailable this session: {e}");
                None
            }
        })
        .as_ref()
}

#[allow(dead_code)]
fn data_dir() -> Option<PathBuf> {
    // Tests share one process and run in any order: one that reaches the key
    // before another calls init() cached "no key" for all of them.
    #[cfg(test)]
    return Some(std::env::temp_dir().join(format!("dewclip-test-encryption-{}", std::process::id())));
    #[cfg(not(test))]
    DATA_DIR.read().unwrap().clone()
}

fn load_or_create_master_key(create_in_portable: bool) -> Result<[u8; KEY_LEN], String> {
    // 测试始终使用独立文件。macOS 调试构建也使用文件，避免重签名后反复请求钥匙串。
    #[cfg(any(
        test,
        not(any(target_os = "macos", target_os = "windows")),
        all(target_os = "macos", debug_assertions)
    ))]
    {
        #[cfg(all(target_os = "macos", debug_assertions, not(test)))]
        eprintln!(
            ">>> [ENCRYPTION] debug build: using local master.key (Keychain disabled)"
        );
        load_or_create_file_key(create_in_portable)
    }

    #[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
    {
        match load_key_from_keychain() {
            Ok(key) => return Ok(key),
            // Only create a fresh key when the item truly does not exist.
            // Access-denied / user-cancel must NOT overwrite the existing key,
            // otherwise previously encrypted data becomes undecryptable.
            Err(KeychainLoadError::NotFound) => {
                if cfg!(feature = "portable") && !create_in_portable {
                    return Err("existing master key not found".into());
                }
                // The key stays in the Keychain of the Mac that made it, so
                // a data folder moved to a new Mac brings values nothing here
                // can open. Refusing a new key left every password save
                // failing; as on Windows, start one and the lost values are
                // re-entered. The old ones stay stored, untouched.
                if ensure_no_orphaned_ciphertext().is_err() {
                    eprintln!(
                        ">>> [ENCRYPTION] encrypted data from another Mac; starting a new master key"
                    );
                }
                let key = generate_key();
                store_key_in_keychain(&key)?;
                return Ok(key);
            }
            Err(KeychainLoadError::Other(msg)) => return Err(msg),
        }
    }
}

fn ensure_no_orphaned_ciphertext() -> Result<(), String> {
    let Some(dir) = data_dir() else { return Ok(()); };
    let path = dir.join("clipboard.db");
    if !path.exists() { return Ok(()); }
    let conn = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("cannot verify existing encrypted database: {e}"))?;
    for (table, fields) in [("settings", vec!["value"]), ("clipboard_history", vec!["content", "preview", "html_content"]), ("favorites", vec!["content", "preview", "html_content"])] {
        let exists: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)", [table], |r| r.get(0)).map_err(|e| e.to_string())?;
        if !exists { continue; }
        for field in fields {
            let protected = if table == "favorites" { " AND is_encrypted = 1" } else { "" };
            if table == "favorites" && !conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('favorites') WHERE name = 'is_encrypted')",
                [], |row| row.get::<_, bool>(0),
            ).map_err(|e| e.to_string())? {
                break;
            }
            let sql = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {field} GLOB 'enc1:*'{protected})");
            if conn.query_row(&sql, [], |r| r.get::<_, bool>(0)).map_err(|e| e.to_string())? {
                return Err("existing encrypted data has no accessible master key; restore the original key before saving".into());
            }
        }
    }
    Ok(())
}

#[cfg(any(
    test,
    not(any(target_os = "macos", target_os = "windows")),
    all(target_os = "macos", debug_assertions)
))]
fn key_path() -> Result<PathBuf, String> {
    let dir = data_dir().ok_or_else(|| "encryption data dir not set".to_string())?;
    Ok(dir.join(FALLBACK_KEY_FILE))
}

#[cfg(any(
    test,
    not(any(target_os = "macos", target_os = "windows")),
    all(target_os = "macos", debug_assertions)
))]
fn read_file_key(path: &Path) -> Result<Option<[u8; KEY_LEN]>, String> {
    match std::fs::read(path) {
        Ok(bytes) => bytes.try_into().map(Some).map_err(|_| "invalid fallback key length".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(any(
    test,
    not(any(target_os = "macos", target_os = "windows")),
    all(target_os = "macos", debug_assertions)
))]
fn load_or_create_file_key(create_in_portable: bool) -> Result<[u8; KEY_LEN], String> {
    let path = key_path()?;
    if let Some(key) = read_file_key(&path)? {
        return Ok(key);
    }
    if cfg!(feature = "portable") && !create_in_portable {
        return Err("existing master key not found".into());
    }
    ensure_no_orphaned_ciphertext()?;
    let key = generate_key();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, key).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(key)
}

fn generate_key() -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    fill_random(&mut key).expect("system random generator unavailable");
    key
}

#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
enum KeychainLoadError {
    NotFound,
    Other(String),
}

#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
fn load_key_from_keychain() -> Result<[u8; KEY_LEN], KeychainLoadError> {
    use security_framework::passwords::get_generic_password;

    // errSecItemNotFound = -25300
    const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

    let bytes = get_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).map_err(|e| {
        if e.code() == ERR_SEC_ITEM_NOT_FOUND {
            KeychainLoadError::NotFound
        } else {
            KeychainLoadError::Other(format!("keychain get: {e}"))
        }
    })?;
    if bytes.len() != KEY_LEN {
        return Err(KeychainLoadError::Other(
            "invalid keychain key length".into(),
        ));
    }
    let mut key = [0u8; KEY_LEN];
    key.copy_from_slice(&bytes);
    Ok(key)
}

#[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
fn store_key_in_keychain(key: &[u8; KEY_LEN]) -> Result<(), String> {
    use security_framework::passwords::set_generic_password;
    set_generic_password(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, key)
        .map_err(|e| format!("keychain set: {e}"))
}


/// Renames a key file nothing here can open (never deletes it: it is the only
/// way back to what it encrypted, should the old Windows account return) and
/// returns where it went.
#[cfg(any(target_os = "windows", test))]
fn keep_unreadable_key_file(path: &Path) -> Result<std::path::PathBuf, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "invalid key file name".to_string())?;
    let mut kept = path.with_file_name(format!("{name}.unreadable"));
    let mut n = 1;
    while kept.exists() {
        kept = path.with_file_name(format!("{name}.unreadable.{n}"));
        n += 1;
    }
    std::fs::rename(path, &kept).map_err(|e| format!("cannot set aside unreadable key: {e}"))?;
    Ok(kept)
}

/// NTE_BAD_KEY_STATE, "Key not valid for use in specified state": DPAPI data
/// protected under a different Windows install or user account.







pub fn encrypt_value(plain: &str) -> Option<String> {
    #[cfg(feature = "portable")]
    {
        let _ = plain;
        return None;
    }
    #[cfg(not(feature = "portable"))]
    {
        seal_value(get_master_key()?, plain)
    }
}

fn seal_value(key: &[u8; KEY_LEN], plain: &str) -> Option<String> {
    let mut nonce_bytes = [0u8; NONCE_LEN];
    fill_random(&mut nonce_bytes)?;
    let ciphertext = aes_gcm_seal(key, &nonce_bytes, &[], plain.as_bytes())?;
    let mut packed = Vec::with_capacity(NONCE_LEN + ciphertext.len());
    packed.extend_from_slice(&nonce_bytes);
    packed.extend_from_slice(&ciphertext);
    let encoded = base64::engine::general_purpose::STANDARD.encode(packed);
    Some(format!("{ENCRYPT_PREFIX}{encoded}"))
}

/// Translation credentials require encryption even in portable builds.
pub fn encrypt_translation_key(value: &str) -> Result<String, String> {
    master_key(true)
        .and_then(|key| seal_value(key, value))
        .ok_or_else(|| "encryption unavailable; value was not saved".into())
}

pub fn decrypt_value(cipher: &str) -> Option<String> {
    decrypt_value_inner(cipher, || {
        get_master_key().copied().ok_or_else(|| INVALID_STORED_VALUE.into())
    }).ok()
}

/// Decode one storage envelope. Modern plaintext is never recursively unwrapped.
pub fn decrypt_stored_value(value: &str) -> Result<String, String> {
    decrypt_value(value).ok_or_else(|| INVALID_STORED_VALUE.into())
}

/// 预检不创建密钥，也不把加载失败写入常规密钥缓存。
#[derive(Default)]
pub(crate) struct ReadOnlyDecryption(OnceLock<Result<[u8; KEY_LEN], String>>);

impl ReadOnlyDecryption {
    pub(crate) fn decrypt(&self, value: &str) -> Result<String, String> {
        decrypt_value_inner(value, || match MASTER_KEY.get() {
            Some(key) => (*key).ok_or_else(|| "master key unavailable this session".into()),
            None => self.0.get_or_init(load_existing_master_key).clone(),
        })
    }
}

fn load_existing_master_key() -> Result<[u8; KEY_LEN], String> {
    #[cfg(all(target_os = "macos", not(debug_assertions), not(test)))]
    {
        load_key_from_keychain().map_err(|error| match error {
            KeychainLoadError::NotFound => "existing master key not found".into(),
            KeychainLoadError::Other(message) => message,
        })
    }
    #[cfg(any(
        test,
        not(any(target_os = "macos", target_os = "windows")),
        all(target_os = "macos", debug_assertions)
    ))]
    {
        read_file_key(&key_path()?)?.ok_or_else(|| "existing master key not found".into())
    }
}

pub(crate) fn encode_plain_for_storage(value: &str) -> String {
    if is_encrypted_value(value) {
        format!("{LEGACY_PLAIN_PREFIX}{value}")
    } else {
        value.to_string()
    }
}

/// Encode literal plaintext for storage; portable builds deliberately save plaintext.
/// Call decrypt_stored_value explicitly before passing an existing storage envelope.
pub fn encrypt_for_storage(value: &str) -> Result<String, String> {
    #[cfg(feature = "portable")]
    {
        Ok(encode_plain_for_storage(value))
    }
    #[cfg(not(feature = "portable"))]
    { encrypt_value(value).ok_or_else(|| "encryption unavailable; value was not saved".into()) }
}

fn decrypt_value_inner(
    cipher: &str,
    key: impl Fn() -> Result<[u8; KEY_LEN], String>,
) -> Result<String, String> {
    if let Some(payload) = cipher.strip_prefix(LEGACY_PLAIN_PREFIX) {
        return Ok(payload.to_string());
    }

    if cipher.starts_with(LEGACY_DPAPI_PREFIX) {
        return Err(INVALID_STORED_VALUE.into());
    }

    let Some(payload) = cipher.strip_prefix(ENCRYPT_PREFIX) else {
        // Unprefixed plaintext (or unknown format)
        return Ok(cipher.to_string());
    };
    let packed = base64::engine::general_purpose::STANDARD
        .decode(payload.as_bytes())
        .map_err(|_| INVALID_STORED_VALUE.to_string())?;
    if packed.len() < NONCE_LEN + AES_256_GCM.tag_len() {
        return Err(INVALID_STORED_VALUE.into());
    }
    let (nonce_bytes, ciphertext) = packed.split_at(NONCE_LEN);
    let plain = aes_gcm_open(&key()?, nonce_bytes, &[], ciphertext)
        .ok_or_else(|| INVALID_STORED_VALUE.to_string())?;
    String::from_utf8(plain).map_err(|_| INVALID_STORED_VALUE.into())
}

/// Upgrade legacy values atomically, keeping a backup only if rows change.
pub fn migrate_legacy_ciphertexts(conn: &rusqlite::Connection) -> Result<usize, String> {
    if cfg!(feature = "portable") {
        return Ok(0);
    }
    migrate_legacy_inner(conn).map_err(|e| e.to_string())
}

fn write_upgraded_history(
    conn: &rusqlite::Connection,
    entry: crate::domain::models::EntryIdentity,
    content: &str,
    preview: &str,
    html: Option<&str>,
) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE clipboard_history SET content = ?1, preview = ?2, html_content = ?3
         WHERE id = ?4 AND created_at = ?5",
        rusqlite::params![content, preview, html, entry.id, entry.created_at],
    )
}

fn migrate_legacy_inner(conn: &rusqlite::Connection) -> Result<usize, Box<dyn std::error::Error>> {
    const MIGRATION: &str = "legacy-encryption-v1";
    if conn.query_row("SELECT EXISTS(SELECT 1 FROM app_migrations WHERE name = ?)", [MIGRATION], |row| row.get::<_, bool>(0))? {
        return Ok(0);
    }
    let settings = {
        let mut stmt = conn.prepare("SELECT key, value FROM settings WHERE value NOT GLOB 'enc1:*'")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?;
        let mut pending = Vec::new();
        for row in rows {
            let (key, value) = row?;
            if crate::database::is_sensitive_key(&key) {
                pending.push((key, encrypt_for_storage(&decrypt_stored_value(&value)?)?));
            }
        }
        pending
    };
    let history = {
        let mut stmt = conn.prepare(
            "SELECT id, content, preview, html_content, created_at FROM clipboard_history
             WHERE content GLOB 'plain:*' OR preview GLOB 'plain:*' OR html_content GLOB 'plain:*'
                OR content GLOB 'dpapi:*' OR preview GLOB 'dpapi:*' OR html_content GLOB 'dpapi:*'",
        )?;
        let mut rows = stmt.query([])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            let entry = crate::domain::models::EntryIdentity { id: row.get(0)?, created_at: row.get(4)? };
            let html: Option<String> = row.get(3)?;
            pending.push((entry, upgrade_field(row.get(1)?)?, upgrade_field(row.get(2)?)?, html.map(upgrade_field).transpose()?));
        }
        pending
    };
    if !settings.is_empty() || !history.is_empty() {
        backup_before_migration(conn)?;
    }
    let tx = conn.unchecked_transaction()?;
    for (key, value) in &settings {
        tx.execute("UPDATE settings SET value = ?1 WHERE key = ?2", rusqlite::params![value, key])?;
    }
    for (entry, content, preview, html) in &history {
        if write_upgraded_history(&tx, *entry, content, preview, html.as_deref())? != 1 {
            return Err("Clipboard history changed during encryption migration".into());
        }
    }
    tx.execute("INSERT INTO app_migrations (name) VALUES (?)", [MIGRATION])?;
    tx.commit()?;
    Ok(settings.len() + history.len())
}

fn backup_before_migration(conn: &rusqlite::Connection) -> Result<(), Box<dyn std::error::Error>> {
    let path: String = conn.query_row("SELECT file FROM pragma_database_list WHERE name = 'main'", [], |row| row.get(0))?;
    let backup = PathBuf::from(format!("{path}.pre-encryption-v1.bak"));
    if path.is_empty() || backup.try_exists()? {
        return Ok(());
    }
    let temporary = backup.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    drop(options.open(&temporary)?);
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        conn.backup(rusqlite::DatabaseName::Main, &temporary, None)?;
        std::fs::File::open(&temporary)?.sync_all()?;
        std::fs::hard_link(&temporary, backup)?;
        Ok(())
    })();
    let _ = std::fs::remove_file(temporary);
    result
}

/// A plain envelope around a reserved prefix is escaped literal user text
/// (see encode_plain_for_storage), not a legacy value: keep it as stored.
fn is_escaped_literal(value: &str) -> bool {
    value
        .strip_prefix(LEGACY_PLAIN_PREFIX)
        .is_some_and(is_encrypted_value)
}

fn upgrade_field(value: String) -> Result<String, String> {
    if is_escaped_literal(&value) {
        return Ok(value);
    }
    if value.starts_with(LEGACY_PLAIN_PREFIX) || value.starts_with(LEGACY_DPAPI_PREFIX) {
        return encrypt_for_storage(&decrypt_stored_value(&value)?);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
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

    #[cfg(not(feature = "portable"))]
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
        assert!(MASTER_KEY.get().is_none());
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
        assert_eq!(MASTER_KEY.get(), Some(&None));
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
        assert!(MASTER_KEY.get().is_none());

        std::fs::write(&path, original_key).unwrap();
        assert_eq!(missing.decrypt(&ciphertext).unwrap_err(), error);
        assert_eq!(
            ReadOnlyDecryption::default().decrypt(&ciphertext).unwrap(),
            "previously encrypted"
        );
        assert!(MASTER_KEY.get().is_none());
        std::fs::remove_file(&path).unwrap();

        let saved = encrypt_value("new protected value").unwrap();
        assert!(path.is_file());
        assert_eq!(
            ReadOnlyDecryption::default().decrypt(&saved).unwrap(),
            "new protected value"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
