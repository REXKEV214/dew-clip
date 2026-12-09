use rusqlite::{params, Connection};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub trait TagRepository {
    fn set_color(&self, name: &str, color: Option<String>) -> Result<(), String>;
    fn get_colors(&self) -> Result<HashMap<String, String>, String>;
    fn update_entry_tags(&self, id: i64, tags: Vec<String>) -> Result<(), String>;
}

pub struct SqliteTagRepository {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteTagRepository {
    pub fn new(conn: Arc<Mutex<Connection>>) -> Self {
        Self { conn }
    }
}

impl TagRepository for SqliteTagRepository {
    fn set_color(&self, name: &str, color: Option<String>) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if let Some(c) = color {
            conn.execute(
                "INSERT INTO saved_tags (name, color) VALUES (?1, ?2) 
                 ON CONFLICT(name) DO UPDATE SET color = ?2",
                params![name, c],
            )
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute(
                "UPDATE saved_tags SET color = NULL WHERE name = ?1",
                params![name],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn get_colors(&self) -> Result<HashMap<String, String>, String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT name, color FROM saved_tags WHERE color IS NOT NULL AND color != ''")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut map = HashMap::new();
        for row in rows {
            if let Ok((name, color)) = row {
                map.insert(name, color);
            }
        }
        Ok(map)
    }

    fn update_entry_tags(&self, id: i64, tags: Vec<String>) -> Result<(), String> {
        let mut guard = self.conn.lock().map_err(|e| e.to_string())?;
        let conn = guard.transaction().map_err(|e| e.to_string())?;
        let repo = crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository::new(self.conn.clone());
        repo.validate_entry_with_conn(&conn, id)?;
        let mut seen: HashSet<String> = HashSet::new();
        let mut cleaned: Vec<String> = Vec::new();
        for tag in tags {
            let t = tag.trim();
            if t.is_empty() {
                continue;
            }
            let t_owned = t.to_string();
            if seen.insert(t_owned.clone()) {
                cleaned.push(t_owned);
            }
        }

        conn.execute("DELETE FROM entry_tags WHERE entry_id = ?", params![id])
            .map_err(|e| e.to_string())?;
        for tag in &cleaned {
            conn.execute(
                "INSERT OR IGNORE INTO entry_tags (entry_id, tag) VALUES (?1, ?2)",
                params![id, tag],
            )
            .map_err(|e| e.to_string())?;
        }

        let tags_json = serde_json::to_string(&cleaned).unwrap_or_else(|_| "[]".to_string());
        if crate::database::has_sensitive_tag(&cleaned) {
            repo.encrypt_entry_with_conn(&conn, id)?;
        } else {
            repo.decrypt_entry_with_conn(&conn, id)?;
        }
        conn.execute(
            "UPDATE clipboard_history SET tags = ?, tags_updated_at = ? WHERE id = ?",
            params![tags_json, chrono::Utc::now().timestamp_millis(), id],
        )
        .map_err(|e| e.to_string())?;
        conn.commit().map_err(|e| e.to_string())
    }
}

#[cfg(all(test, not(feature = "portable")))]
#[test]
fn updating_entry_tags_preserves_sensitive_encryption() {
    let conn = Connection::open_in_memory().unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn.execute("INSERT INTO clipboard_history(id,content_type,content,source_app,timestamp,preview)
        VALUES(1,'text','private text','Notes',1,'private text')", []).unwrap();
    let repo = SqliteTagRepository::new(Arc::new(Mutex::new(conn)));
    let content = || repo.conn.lock().unwrap()
        .query_row("SELECT content FROM clipboard_history WHERE id=1", [], |r| r.get::<_, String>(0)).unwrap();
    repo.update_entry_tags(1, vec!["Password".into()]).unwrap();
    assert!(crate::infrastructure::encryption::is_modern_ciphertext(&content()));
    repo.update_entry_tags(1, vec!["work".into()]).unwrap();
    assert_eq!(content(), "private text");
}
