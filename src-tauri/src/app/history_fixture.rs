use std::path::{Path, PathBuf};

use image::{Rgb, RgbImage};
use rusqlite::{params, Connection};

pub(crate) const HISTORY_ROWS: usize = 50_000;
const IMAGE_COUNT: usize = 40;

fn random(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *seed >> 33
}

fn text_of(len: usize, seed: &mut u64) -> String {
    let words = [
        "alpha",
        "beta",
        "gamma",
        "clipboard",
        "history",
        "测试",
        "数据",
        "function",
        "return",
        "value",
    ];
    let mut text = String::with_capacity(len + 16);
    while text.len() < len {
        text.push_str(words[(random(seed) % words.len() as u64) as usize]);
        text.push(if random(seed) % 12 == 0 { '\n' } else { ' ' });
    }
    text
}

pub(crate) fn write_image(path: &Path, index: usize) -> image::ImageResult<()> {
    let width = 640 + (index % 5) as u32 * 192;
    let height = 360 + (index % 7) as u32 * 128;
    RgbImage::from_fn(width, height, |x, y| {
        Rgb([
            ((x / 9 + index as u32 * 7) % 256) as u8,
            ((y / 5 + index as u32 * 17) % 256) as u8,
            (((x / 48) ^ (y / 48)) * 11 % 256) as u8,
        ])
    })
    .save(path)
}

pub(crate) fn image_path(root: &Path, index: usize) -> PathBuf {
    root.join("attachments")
        .join(format!("img_{index:016x}.png"))
}

pub(crate) fn seed_history(
    conn: &mut Connection,
    root: &Path,
    count: usize,
    last_timestamp: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(root.join("attachments"))?;
    for index in 0..IMAGE_COUNT {
        let path = image_path(root, index);
        if !path.try_exists()? {
            write_image(&path, index)?;
        }
    }
    let files = root.join("files");
    std::fs::create_dir_all(&files)?;
    for index in 0..IMAGE_COUNT {
        std::fs::write(
            files.join(format!("document_{index}.txt")),
            "DewClip history fixture\n",
        )?;
    }

    let mut seed = 42;
    let tx = conn.transaction()?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO clipboard_history
                 (content_type, content, source_app, source_app_path, timestamp, preview,
                  is_pinned, pinned_order, created_at, sort_at, last_used_at, tags, is_external)
             VALUES (?1, ?2, 'TextEdit', '/System/Applications/TextEdit.app', ?3, ?4,
                     ?5, ?6, ?3, ?3, 0, '[]', ?7)",
        )?;
        for index in 0..count {
            let bucket = random(&mut seed) % 1000;
            let timestamp = last_timestamp - (count - index) as i64 * 1000;
            let (kind, content) = match bucket {
                0..=599 => (
                    "text",
                    text_of(30 + (random(&mut seed) % 470) as usize, &mut seed),
                ),
                600..=689 => (
                    "text",
                    text_of(2_000 + (random(&mut seed) % 18_000) as usize, &mut seed),
                ),
                690..=699 => (
                    "text",
                    text_of(100_000 + (random(&mut seed) % 400_000) as usize, &mut seed),
                ),
                700..=749 => (
                    "code",
                    text_of(200 + (random(&mut seed) % 3000) as usize, &mut seed),
                ),
                750..=899 => (
                    "image",
                    image_path(root, index % IMAGE_COUNT)
                        .to_string_lossy()
                        .into_owned(),
                ),
                _ => (
                    "file",
                    files
                        .join(format!("document_{}.txt", index % IMAGE_COUNT))
                        .to_string_lossy()
                        .into_owned(),
                ),
            };
            let preview = if kind == "image" {
                "[Image Content]".to_string()
            } else {
                crate::services::clipboard::build_entry_preview(kind, &content, None)
            };
            let pinned = index % 1000 == 0;
            insert.execute(params![
                kind,
                content,
                timestamp,
                preview,
                pinned,
                if pinned { timestamp } else { 0 },
                kind == "image",
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}
