use super::*;
use crate::app::history_fixture::{image_path, seed_history, HISTORY_ROWS};
use crate::database::init_db;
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
