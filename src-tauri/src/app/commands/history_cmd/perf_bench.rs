use super::*;
use crate::app::history_fixture::{image_path, seed_history, HISTORY_ROWS};
use crate::database::init_db;
use crate::infrastructure::repository::clipboard_repo::SqliteClipboardRepository;
use crate::infrastructure::repository::clipboard_repo::filter::DateField;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE_SIZE: i32 = 80;

struct BenchDir(PathBuf);

impl BenchDir {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("dewclip-history-bench-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}

impl Drop for BenchDir {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir_all(&self.0) {
            eprintln!(
                "Could not remove benchmark directory {}: {error}",
                self.0.display()
            );
        }
    }
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn seed_copies(conn: &rusqlite::Connection) {
    conn.execute_batch(
        "INSERT INTO history_copies(entry_id,entry_created_at,slot,source_key,source_app,copied_at,first_copied_at)
         SELECT id,created_at,(created_at + delta)/900000,source_app_path,source_app,created_at+delta,
                CASE WHEN delta=0 THEN created_at END
         FROM clipboard_history CROSS JOIN (
             SELECT 0 AS delta UNION ALL SELECT 86400000 UNION ALL SELECT 172800000 UNION ALL SELECT 259200000
         )",
    ).unwrap();
    assert_eq!(conn.query_row("SELECT count(*) FROM history_copies", [], |r| r.get::<_, usize>(0)).unwrap(), 200_000);
}

#[test]
#[ignore = "measures filtered pages with 50,000 entries and 200,000 copies"]
fn history_filter_pages() {
    let dir = BenchDir::new();
    let path = dir.0.join("clipboard.db");
    let mut writer = init_db(path.to_str().unwrap()).unwrap();
    seed_history(&mut writer, &dir.0, HISTORY_ROWS, 1_700_000_000_000).unwrap();
    seed_copies(&writer);
    let repo = SqliteClipboardRepository::with_reader(Arc::new(Mutex::new(writer)), &path).unwrap();
    let start = Instant::now();
    let sources = repo.history_sources(std::iter::empty()).unwrap();
    assert_eq!(sources[0].count, HISTORY_ROWS);
    eprintln!("sources in {:.2} ms", ms(start.elapsed()));
    for (app, date, field) in [
        (true, false, DateField::Copied),
        (false, true, DateField::Copied),
        (true, true, DateField::Copied),
        (false, true, DateField::First),
        (true, true, DateField::First),
    ] {
        let filter = HistoryFilter {
            source_key: app.then(|| sources[0].source_key.clone()),
            date_field: field,
            from: date.then_some(1_699_900_000_000),
            to: date.then_some(1_700_300_000_000),
        };
        for offset in [0, 80, 5000, 40_000] {
            let mut samples = Vec::new();
            for _ in 0..7 {
                let start = Instant::now();
                let mut page = repo.search_page(None, PAGE_SIZE+1, offset, false, false, None, vec![], Some(&filter)).unwrap();
                for item in &mut page { prepare_list_item(item, &dir.0); }
                let _encoded = serde_json::to_vec(&page).unwrap();
                samples.push(ms(start.elapsed()));
                assert_eq!(page.len(), PAGE_SIZE as usize + 1);
                assert_eq!(page.iter().map(|r| r.id).collect::<HashSet<_>>().len(), page.len());
            }
            samples.sort_by(f64::total_cmp);
            eprintln!("filter app={app} date={date} field={field:?} offset={offset} median={:.2} max={:.2} ms", samples[3], samples[6]);
        }
    }
}

#[test]
#[ignore = "measures individual capture commits with 50,000 stored entries"]
fn history_capture_cost() {
    let dir = BenchDir::new();
    let path = dir.0.join("clipboard.db");
    let mut writer = init_db(path.to_str().unwrap()).unwrap();
    seed_history(&mut writer, &dir.0, HISTORY_ROWS, 1_700_000_000_000).unwrap();
    seed_copies(&writer);
    for _ in 0..3 {
        let start = Instant::now();
        crate::infrastructure::repository::migrations::migrate_storage(&writer).unwrap();
        eprintln!("existing 200000 copies migration {:.2} ms", ms(start.elapsed()));
    }
    let conn = Arc::new(Mutex::new(writer));
    let repo = SqliteClipboardRepository::new(conn.clone());
    let mut item = repo.get_history(1, 0, Some("text")).unwrap().remove(0);
    let writer = conn.lock().unwrap();
    for new in [true, false] {
        let mut samples = Vec::new();
        for index in 0..101 {
            item.timestamp = 1_700_000_000_000 + index;
            item.sort_at = item.timestamp;
            if new {
                item.id = 0;
                item.created_at = item.timestamp;
                item.content = format!("DewClip capture {index}");
                item.preview = item.content.clone();
            }
            let hash = crate::database::calc_text_hash(&item.content) as i64;
            let start = Instant::now();
            item.id = repo.save_with_conn(&writer, &item, Some(&dir.0), Some(hash)).unwrap();
            if index > 0 { samples.push(ms(start.elapsed())); }
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("capture new={new} median={:.4} p95={:.4} ms", samples[49], samples[94]);
    }
}

#[test]
#[ignore = "measures clearing and restoring 50,000 SQLite rows"]
fn history_clear_and_undo() {
    let dir = BenchDir::new();
    let path = dir.0.join("clipboard.db");
    let mut writer = init_db(path.to_str().unwrap()).unwrap();
    seed_history(&mut writer, &dir.0, HISTORY_ROWS, 1_700_000_000_000).unwrap();
    seed_copies(&writer);
    writer.execute("UPDATE clipboard_history SET is_pinned=0, pinned_order=0 WHERE is_pinned=1", []).unwrap();
    let conn = Arc::new(Mutex::new(writer));
    let repo = SqliteClipboardRepository::with_reader(conn.clone(), &path).unwrap();
    let mut session = std::collections::VecDeque::new();
    let writer = conn.lock().unwrap();
    let start = Instant::now();
    let deleted = delete_history(&writer, &mut session, None).unwrap().unwrap();
    drop(writer);
    eprintln!("clear {HISTORY_ROWS} writer lock {:.2} ms", ms(start.elapsed()));
    assert_eq!(deleted.pending.count, HISTORY_ROWS);
    assert_eq!(repo.get_count().unwrap(), 0);

    let writer = conn.lock().unwrap();
    let start = Instant::now();
    let restored = undo_deletion(&repo, &writer, &mut session, Some(deleted.pending.undo_id)).unwrap();
    drop(writer);
    eprintln!("restore {HISTORY_ROWS} writer lock {:.2} ms", ms(start.elapsed()));
    assert_eq!(restored.count, HISTORY_ROWS);
    assert_eq!(restored.identities.len(), HISTORY_ROWS);
    assert_eq!(repo.get_count().unwrap(), HISTORY_ROWS as i64);
    assert!(restored.next.is_none());
}

#[test]
#[ignore = "measures a full page of matches at the end of 200 KiB entries"]
fn history_long_match_latency() {
    let dir = BenchDir::new();
    let db = init_db(dir.0.join("clipboard.db").to_str().unwrap()).unwrap();
    let db = Arc::new(Mutex::new(db));
    let repo = SqliteClipboardRepository::new(db.clone());
    for (prefix, term) in [("会议记录", "发票"), ("meeting notes ", "receipt")] {
        let size = 200 * 1024 - term.len();
        let padding = " ".repeat(size % prefix.len());
        let body = format!("{}{padding}{term}", prefix.repeat(size / prefix.len()));
        assert_eq!(body.len(), 200 * 1024);
        {
            let conn = db.lock().unwrap();
            conn.execute("DELETE FROM clipboard_history", []).unwrap();
            conn.execute(
                "WITH RECURSIVE entries(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM entries WHERE n<?1)
                 INSERT INTO clipboard_history(content_type,content,source_app,preview,timestamp,created_at,sort_at)
                 SELECT 'text',?2,'Notes',?3,n,n,n FROM entries",
                rusqlite::params![PAGE_SIZE, body, prefix],
            ).unwrap();
        }
        let mut samples = Vec::new();
        for index in 0..21 {
            let start = Instant::now();
            let page = repo.search_filtered(term, PAGE_SIZE, false, false, None).unwrap();
            let elapsed = ms(start.elapsed());
            assert_eq!(page.len(), PAGE_SIZE as usize);
            assert!(page.iter().all(|row| row.match_excerpt.as_ref().is_some_and(|hit| hit.text.ends_with(term))));
            if index > 0 { samples.push(elapsed); }
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("200 KiB x {PAGE_SIZE} ascii={} median={:.2} p95={:.2} ms",
            term.is_ascii(), samples[9], samples[18]);
    }
}

#[test]
#[ignore = "measures search on 50,000 real SQLite rows"]
fn history_search_latency() {
    let dir = BenchDir::new();
    let path = dir.0.join("clipboard.db");
    let mut conn = init_db(path.to_str().unwrap()).unwrap();
    seed_history(&mut conn, &dir.0, HISTORY_ROWS, 1_700_000_000_000).unwrap();
    seed_copies(&conn);
    conn.execute_batch("DROP INDEX idx_history_media_content").unwrap();
    drop(conn);
    let start = Instant::now();
    let conn = init_db(path.to_str().unwrap()).unwrap();
    eprintln!("existing library open and media index: {:.2} ms", ms(start.elapsed()));
    eprintln!("FTS5 compiled: {}", conn.query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| r.get::<_, bool>(0)).unwrap());
    let conn = Arc::new(Mutex::new(conn));
    let repo = SqliteClipboardRepository::new(conn.clone());
    measure_search(&repo);
    let start = Instant::now();
    let mut batches = 0;
    let mut worst = Duration::ZERO;
    while {
        let batch = Instant::now();
        let count = crate::infrastructure::repository::history_search_index::fill_batch(&conn.lock().unwrap()).unwrap();
        worst = worst.max(batch.elapsed());
        count != 0
    } { batches += 1; }
    let bytes: u64 = conn.lock().unwrap().query_row("SELECT (SELECT page_count FROM pragma_page_count('temp')) *
        (SELECT page_size FROM pragma_page_size('temp'))", [], |r| r.get(0)).unwrap();
    eprintln!("index built in {:.2} ms, batches={batches}, longest batch {:.2} ms, temp bytes={bytes}", ms(start.elapsed()), ms(worst));
    measure_search(&repo);
}

fn measure_search(repo: &SqliteClipboardRepository) {
    for (query, kind) in [("zzzz_nomatch", None), ("gamma", None), ("document", Some("file")), ("gamma TextEdit", None)] {
        let mut samples = Vec::new();
        let mut hits = 0;
        for index in 0..21 {
            let start = Instant::now();
            hits = repo.search_filtered(query, 81, false, false, kind).unwrap().len();
            if index > 0 { samples.push(ms(start.elapsed())); }
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("search {query:?} {kind:?} hits={hits} median={:.2} p95={:.2} ms", samples[9], samples[18]);
    }
}

#[test]
#[ignore = "seeds and reads a 50,000-row SQLite database"]
fn history_page_scaling() {
    let dir = BenchDir::new();
    let root = &dir.0;
    let db_path = root.join("clipboard.db");
    let path = db_path.to_str().unwrap();
    let mut conn = init_db(path).unwrap();
    let start = Instant::now();
    seed_history(&mut conn, root, HISTORY_ROWS, 1_700_000_000_000).unwrap();
    seed_copies(&conn);
    conn.execute_batch("DROP INDEX idx_history_type_display_order").unwrap();
    drop(conn);
    eprintln!(
        "seeded {HISTORY_ROWS} rows in {:?}, SQLite file {:.1} MB",
        start.elapsed(),
        db_path.metadata().unwrap().len() as f64 / 1_000_000.0
    );
    let start = Instant::now();
    let conn = init_db(path).unwrap();
    eprintln!("existing library startup with first type index: {:.2} ms", ms(start.elapsed()));
    let repo = SqliteClipboardRepository::new(Arc::new(Mutex::new(conn)));
    let page = |limit, offset, kind| {
        repo.history_with_session(vec![], limit, offset, kind, ClipboardSortMode::Manual)
            .unwrap()
    };
    for offset in [0, 80, 1000, 5000, 10_000, 20_000, 40_000] {
        for kind in [None, Some("image"), Some("video")] {
            let mut query_best = Duration::MAX;
            let mut total_best = Duration::MAX;
            let mut count = 0;
            let mut bytes = 0;
            for _ in 0..3 {
                let start = Instant::now();
                let mut rows = page(PAGE_SIZE + 1, offset, kind);
                query_best = query_best.min(start.elapsed());
                for item in &mut rows {
                    prepare_list_item(item, root);
                }
                bytes = serde_json::to_vec(&rows).unwrap().len();
                total_best = total_best.min(start.elapsed());
                count = rows.len();
            }
            eprintln!(
                "page offset={offset:>5} type={:<5} rows={count} query={:.2} ms total={:.2} ms JSON={bytes} B",
                kind.unwrap_or("all"), ms(query_best), ms(total_best)
            );
        }
    }

    let start = Instant::now();
    let mut worst = Duration::ZERO;
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let page_start = Instant::now();
        let rows = page(PAGE_SIZE + 1, offset, None).len() as i32;
        worst = worst.max(page_start.elapsed());
        offset += rows.min(PAGE_SIZE);
        pages += 1;
        if rows <= PAGE_SIZE {
            break;
        }
    }
    assert_eq!(offset as usize, HISTORY_ROWS);
    eprintln!(
        "full scroll {pages} pages in {:?}, worst {:.2} ms",
        start.elapsed(),
        ms(worst)
    );
    for term in ["gamma", "zzzz_nomatch"] {
        let start = Instant::now();
        let found = repo.search_filtered(term, 301, false, false, None).unwrap();
        eprintln!(
            "search {term:?}: {} rows in {:?}",
            found.len(),
            start.elapsed()
        );
    }
    for loaded in [800, 2000, 5000, 20_000] {
        let start = Instant::now();
        let mut rows = page(loaded + 1, 0, None);
        assert_eq!(rows.len(), loaded as usize + 1);
        for item in &mut rows {
            prepare_list_item(item, root);
        }
        let bytes = serde_json::to_vec(&rows).unwrap().len();
        eprintln!(
            "refresh loaded={loaded} in {:?}, JSON={bytes} B",
            start.elapsed()
        );
    }
    let id = page(1, 0, None)[0].id;
    let start = Instant::now();
    let mut updated = repo.get_entry_by_id(id).unwrap().unwrap();
    prepare_list_item(&mut updated, root);
    let bytes = serde_json::to_vec(&updated).unwrap().len();
    eprintln!("single history update in {:?}, JSON={bytes} B", start.elapsed());

    let cache = root.join("thumbnails");
    let original = image_path(root, 17);
    let (width, height) = image::image_dimensions(&original).unwrap();
    let original = original.to_str().unwrap();
    let start = Instant::now();
    let thumbnail = crate::app::commands::thumbnail_cmd::build_thumbnail(original, &cache).unwrap();
    let cold = start.elapsed();
    let start = Instant::now();
    let cached = crate::app::commands::thumbnail_cmd::build_thumbnail(original, &cache).unwrap();
    let warm = start.elapsed();
    assert_eq!(cached, thumbnail);
    let decoded = image::open(&thumbnail).unwrap();
    assert!(decoded.width().max(decoded.height()) <= 800);
    eprintln!(
        "thumbnail {width}x{height}: cold {:.2} ms warm {:.2} ms",
        ms(cold),
        ms(warm)
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "measures native file and app icon extraction"]
fn history_file_icons() {
    use crate::infrastructure::macos_api::apps::{get_executable_icon, get_file_icon};
    use std::collections::HashSet;
    let dir = BenchDir::new();
    let cache = dir.0.join("icons");
    let extensions = [
        "pdf", "docx", "xlsx", "key", "pages", "txt", "md", "zip", "png", "mov", "rs", "py",
        "html", "csv", "json", "swift", "mp3", "dmg", "psd", "sketch", "txt",
    ];
    let mut distinct_icons = HashSet::new();
    for (index, extension) in extensions.into_iter().enumerate() {
        let path = dir.0.join(format!("file-{index}.{extension}"));
        if extension == "png" {
            crate::app::history_fixture::write_image(&path, 0).unwrap();
        } else {
            std::fs::write(&path, "DewClip icon benchmark").unwrap();
        }
        let start = Instant::now();
        let icon = get_file_icon(path.to_str().unwrap(), &cache)
            .unwrap()
            .unwrap();
        eprintln!(
            "file icon {extension} ({index}): {:.2} ms, {} B",
            ms(start.elapsed()),
            std::fs::metadata(&icon).unwrap().len()
        );
        distinct_icons.insert(std::fs::read(&icon).unwrap());
    }
    let start = Instant::now();
    let icon = get_executable_icon("/System/Applications/TextEdit.app", &cache)
        .unwrap()
        .unwrap();
    eprintln!(
        "app icon TextEdit: {:.2} ms, {} B",
        ms(start.elapsed()),
        std::fs::metadata(&icon).unwrap().len()
    );
    distinct_icons.insert(std::fs::read(&icon).unwrap());
    eprintln!("distinct icon payloads: {}", distinct_icons.len());
}
