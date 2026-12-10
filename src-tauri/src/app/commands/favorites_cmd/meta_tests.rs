use super::{add_text, edit_meta, edit_text};
use crate::infrastructure::repository::favorites_repo::{self as repo, NewFavorite};
use rusqlite::Connection;

fn db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    conn
}

fn tags(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn meta_rows(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM favorite_meta", [], |row| row.get(0)).unwrap()
}

fn rich(conn: &Connection) -> repo::Favorite {
    repo::insert(
        conn,
        &NewFavorite {
            content_type: "rich_text",
            content: "bold",
            html_content: Some("<b>bold</b>"),
            preview: "bold",
            source_app: "Pages",
        },
        10,
    )
    .unwrap()
}

#[test]
fn renaming_a_tag_updates_every_matching_favorite_and_merges_duplicates() {
    let mut conn = db();
    let a = add_text(&conn, "hello", "Greeting", &tags(&["work", "Project"]), 1).unwrap();
    let b = rich(&conn);
    repo::set_meta(&conn, &b, "Rich", &tags(&["work", "Other"]), 1).unwrap();
    super::rename_tag(&mut conn, "work", "Project").unwrap();
    assert_eq!(repo::get(&conn, a.id).unwrap().unwrap().tags, ["Project"]);
    let updated = repo::get(&conn, b.id).unwrap().unwrap();
    assert_eq!(updated.tags, ["Project", "Other"]);
    assert_eq!(updated.title, "Rich");
    assert_eq!(updated.html_content, b.html_content);
    assert!(super::rename_tag(&mut conn, "Project", " ").is_err());
}

#[test]
fn renaming_a_tag_respells_the_new_name_on_favorites_without_the_old_tag() {
    let mut conn = db();
    let a = add_text(&conn, "alpha", "", &tags(&["work"]), 1).unwrap();
    let b = add_text(&conn, "beta", "", &tags(&["Project", "Other"]), 1).unwrap();
    let c = add_text(&conn, "gamma", "", &tags(&["Other"]), 1).unwrap();
    super::rename_tag(&mut conn, "work", "project").unwrap();
    assert_eq!(repo::get(&conn, a.id).unwrap().unwrap().tags, ["project"]);
    assert_eq!(repo::get(&conn, b.id).unwrap().unwrap().tags, ["project", "Other"]);
    assert_eq!(repo::get(&conn, c.id).unwrap().unwrap().tags, ["Other"]);
}

#[test]
fn adding_keeps_title_and_tags_and_refuses_the_same_text() {
    let conn = db();
    let saved = add_text(&conn, "hello", " Greeting ", &tags(&["work"]), 1).unwrap();
    assert_eq!(saved.title, "Greeting");
    assert_eq!(saved.tags, ["work"]);
    let error = add_text(&conn, "hello", "", &[], 2).unwrap_err().to_string();
    assert!(error.contains("favorite_duplicate"), "{error}");
    assert_eq!(repo::list(&conn).unwrap().len(), 1);
    assert!(add_text(&conn, "  ", "", &[], 3).is_err());
}

#[test]
fn title_and_tag_edits_keep_the_rich_format() {
    let conn = db();
    let favorite = rich(&conn);
    let mut dropped = false;
    edit_text(&conn, favorite.id, "bold", "Title", &tags(&["a"]), 11, |_, _| {
        dropped = true;
        Ok(())
    })
    .unwrap();
    assert!(!dropped);
    let edited = repo::get(&conn, favorite.id).unwrap().unwrap();
    assert_eq!(edited.content_type, "rich_text");
    assert_eq!(edited.html_content.as_deref(), Some("<b>bold</b>"));
    assert_eq!((edited.title.as_str(), edited.tags.clone()), ("Title", tags(&["a"])));
    let updated_at: i64 = conn
        .query_row("SELECT updated_at FROM favorites WHERE id = ?1", [favorite.id], |row| row.get(0))
        .unwrap();
    assert_eq!(updated_at, 10, "the favorites row is not touched");

    edit_text(&conn, favorite.id, "plain now", "Title", &tags(&["a"]), 12, |_, old| {
        dropped = old.html_content.is_some();
        Ok(())
    })
    .unwrap();
    assert!(dropped);
    let edited = repo::get(&conn, favorite.id).unwrap().unwrap();
    assert_eq!((edited.content_type.as_str(), edited.html_content), ("text", None));
    assert_eq!(edited.title, "Title");
}

#[test]
fn media_takes_titles_and_tags_but_never_text() {
    let conn = db();
    let image = repo::insert(
        &conn,
        &NewFavorite { content_type: "image", content: "f/a.png", html_content: None, preview: "Image", source_app: "" },
        5,
    )
    .unwrap();
    let error = edit_text(&conn, image.id, "text", "", &[], 6, |_, _| Ok(())).unwrap_err();
    assert!(error.to_string().contains("favorite_not_text"));
    edit_meta(&conn, image.id, "Logo", &tags(&["brand"]), 7).unwrap();
    let edited = repo::get(&conn, image.id).unwrap().unwrap();
    assert_eq!((edited.content.as_str(), edited.title.as_str()), ("f/a.png", "Logo"));
    // Clearing both leaves no row behind.
    edit_meta(&conn, image.id, " ", &tags(&[" "]), 8).unwrap();
    assert_eq!(meta_rows(&conn), 0);
    assert!(edit_meta(&conn, 999, "x", &[], 9).is_err());
    assert_eq!(meta_rows(&conn), 0, "no row for a missing favorite");
}

#[test]
fn titles_and_tags_are_normalized() {
    let conn = db();
    let long_tag = "标".repeat(30);
    let mut many = tags(&[" Prompt ", "", "prompt", "PROMPT", "  ", "😀😀"]);
    many.push(long_tag);
    many.extend((0..10).map(|n| format!("t{n}")));
    let saved = add_text(&conn, "x", &format!("  {}  ", "长".repeat(100)), &many, 1).unwrap();
    assert_eq!(saved.title.chars().count(), 80);
    assert_eq!(saved.tags.len(), 8);
    assert_eq!(&saved.tags[..3], ["Prompt", "😀😀", &"标".repeat(24)]);
    assert_eq!(saved.tags[3], "t0");
    assert_eq!(repo::normalize_title(&format!("{}  b", "a".repeat(79))), "a".repeat(79));
}

#[test]
fn stale_rows_are_ignored_and_deleted_and_deletes_cascade() {
    let conn = db();
    let favorite = rich(&conn);
    conn.execute(
        "INSERT INTO favorite_meta (favorite_id, favorite_created_at, title, tags, updated_at)
             VALUES (?1, 999, 'old', '[\"old\"]', 1)",
        [favorite.id],
    )
    .unwrap();
    conn.execute_batch("PRAGMA query_only=ON").unwrap();
    let listed = repo::list(&conn).unwrap();
    assert!(listed[0].html_content.is_none());
    assert!(repo::get(&conn, favorite.id).unwrap().unwrap().html_content.is_some());
    conn.execute_batch("PRAGMA query_only=OFF").unwrap();
    assert_eq!(meta_rows(&conn), 1);
    crate::infrastructure::repository::migrations::run_migrations(&conn).unwrap();
    assert_eq!((listed[0].title.as_str(), listed[0].tags.len()), ("", 0));
    assert_eq!(meta_rows(&conn), 0);

    edit_meta(&conn, favorite.id, "Kept", &tags(&["a"]), 2).unwrap();
    assert_eq!(meta_rows(&conn), 1);
    let tx = conn.unchecked_transaction().unwrap();
    repo::delete(&tx, favorite.id).unwrap();
    tx.commit().unwrap();
    assert_eq!(meta_rows(&conn), 0);
    // The next favorite may reuse the id; it starts with no title.
    let next = add_text(&conn, "new", "", &[], 3).unwrap();
    assert_eq!(next.title, "");
}

#[cfg(not(feature = "portable"))]
#[test]
fn titles_and_tags_of_an_encrypted_favorite_are_encrypted() {
    use crate::infrastructure::encryption;
    let mut conn = db();
    let secret = repo::insert_with_protection(
        &conn,
        &NewFavorite { content_type: "text", content: "secret", html_content: None, preview: "secret", source_app: "" },
        1,
        true,
    )
    .unwrap();
    edit_text(&conn, secret.id, "secret", "Bank", &tags(&["pin"]), 2, |_, _| Ok(())).unwrap();
    let (title, stored_tags): (String, String) = conn
        .query_row("SELECT title, tags FROM favorite_meta", [], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap();
    assert!(encryption::is_modern_ciphertext(&title));
    assert!(encryption::is_modern_ciphertext(&stored_tags));
    let read = repo::get(&conn, secret.id).unwrap().unwrap();
    assert_eq!((read.title.as_str(), read.tags.clone()), ("Bank", tags(&["pin"])));
    super::rename_tag(&mut conn, "pin", "private").unwrap();
    assert_eq!(repo::get(&conn, secret.id).unwrap().unwrap().tags, ["private"]);
    let stored: String = conn.query_row("SELECT tags FROM favorite_meta WHERE favorite_id = ?1",
        [secret.id], |row| row.get(0)).unwrap();
    assert!(encryption::is_modern_ciphertext(&stored));

    // A plain favorite that later turns sensitive takes its title along.
    let plain = add_text(&conn, "later", "Visible", &tags(&["x"]), 3).unwrap();
    let mut found = repo::find_text(&conn, "text", "later").unwrap().unwrap();
    assert_eq!(found.title, "Visible");
    repo::protect(&conn, &mut found).unwrap();
    let title: String = conn
        .query_row("SELECT title FROM favorite_meta WHERE favorite_id = ?1", [plain.id], |row| row.get(0))
        .unwrap();
    assert!(encryption::is_modern_ciphertext(&title));
    assert_eq!(repo::get(&conn, plain.id).unwrap().unwrap().title, "Visible");
}
