use super::{
    app_cleanup_policy_matches, apply_cleanup_rules, attach_rich_image_fallback,
    attach_rich_named_formats, build_entry_preview, collapse_preview_whitespace,
    derive_rich_text_content, entry_matches_search, extract_animated_image_data_url_from_html,
    extract_animated_image_data_url_from_text, extract_first_image_data_url_from_html,
    infer_rich_html_from_plain_text, normalize_clipboard_line_endings,
    normalize_clipboard_plain_text, parse_app_cleanup_policies, parse_cf_html,
    html_is_image_only, parse_cleanup_rules, plain_text_from_tabular_html, sanitize_tabular_html_for_paste,
    split_rich_html_and_image_fallback, split_rich_html_and_named_formats,
    truncate_html_for_preview, visible_whitespace_preview, AppCleanupPolicy, CleanupAction,
    HTML_TRUNCATION_SUFFIX,
};
use crate::domain::models::ClipboardEntry;
use base64::Engine;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn sample_entry(content_type: &str, content: &str, preview: &str) -> ClipboardEntry {
    ClipboardEntry {
        id: 1,
        content_type: content_type.to_string(),
        content: content.to_string(),
        html_content: None,
        source_app: "Notes".to_string(),
        source_app_path: None,
        timestamp: 0,
        created_at: 0,
        last_used_at: 0,
        sort_at: 0,
        preview: preview.to_string(),
        is_pinned: false,
        tags: vec![],
        note: String::new(),
        ocr_text: None,
        ocr_match: false,
        session_copied_at: None,
        matched_copy: None,
        match_excerpt: None,
        use_count: 0,
        is_external: false,
        pinned_order: 0,
        file_preview_exists: true,
        image_width: None,
        image_height: None,
    }
}

fn create_test_png_file(name: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir =
        std::env::temp_dir().join(format!("dewclip_clip_utils_{}_{}", std::process::id(), unique));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let bytes = base64::engine::general_purpose::STANDARD
        .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4////fwAJ+wP9KobjigAAAABJRU5ErkJggg==")
        .unwrap();
    fs::write(&path, bytes).unwrap();
    path
}

fn cleanup_test_path(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = fs::remove_dir_all(dir);
    }
}

fn file_url_for(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    if raw.starts_with('/') {
        format!("file://{}", raw)
    } else {
        format!("file:///{}", raw)
    }
}

#[test]
fn entry_matches_search_uses_preview_not_image_path() {
    let entry = sample_entry(
        "image",
        "/Users/me/Library/clipboard/screenshot-test.png",
        "[Image Content]",
    );

    assert!(!entry_matches_search(&entry, "screenshot", false, false));
    assert!(!entry_matches_search(&entry, "test", false, false));
}

#[test]
fn session_search_matches_file_names_and_skips_parent_paths() {
    let single = sample_entry("file", "/parent-only/REPORT.PDF", "");
    let multiple = sample_entry(
        "file",
        "/parent-only/first.txt\n\n C:\\parent-only\\报告[Final].pdf \r\n",
        "",
    );
    let video = sample_entry("video", "/parent-only/报告.MOV", "");
    assert!(entry_matches_search(&single, "report.pdf", false, false));
    assert!(entry_matches_search(&multiple, "first.txt", false, false));
    assert!(entry_matches_search(&multiple, " 报告[final] ", false, false));
    assert!(entry_matches_search(&video, "报告.mov", false, false));
    for entry in [&single, &multiple, &video] {
        assert!(!entry_matches_search(entry, "parent-only", false, false));
    }
    assert!(entry_matches_search(&multiple, "first.txt\n报告", false, false));
    assert!(entry_matches_search(&multiple, "notes 报告", false, false));
    assert!(!entry_matches_search(&multiple, "报告", false, true));
    assert!(!entry_matches_search(&video, "报告", true, false));
}

#[test]
fn entry_matches_search_finds_full_text_and_preview() {
    let body = format!("{}hidden", "a".repeat(600));
    let entry = sample_entry("text", &body, "hello world");

    assert!(entry_matches_search(&entry, "hello", false, false));
    assert!(entry_matches_search(&entry, "hidden", false, false));
}

#[test]
fn empty_search_does_not_match_an_image_with_ocr_text() {
    let mut entry = sample_entry("image", "/tmp/image.png", "[Image Content]");
    entry.ocr_text = Some("recognized words".into());
    assert!(!entry_matches_search(&entry, " ", false, false));
    assert!(entry_matches_search(&entry, "recognized", false, false));
}

#[test]
fn entry_matches_search_still_matches_tags_and_source_app() {
    let mut entry = sample_entry("image", "/tmp/a.png", "[Image Content]");
    entry.tags = vec!["work".to_string()];

    assert!(entry_matches_search(&entry, "work", false, false));
    assert!(entry_matches_search(&entry, "notes", false, false));
}

#[test]
fn entry_matches_search_matches_note() {
    let mut entry = sample_entry("image", "/tmp/a.png", "[Image Content]");
    entry.source_app = "Finder".to_string();
    entry.note = "客户跟进纪要".to_string();

    assert!(entry_matches_search(&entry, "跟进", false, false));
    assert!(!entry_matches_search(&entry, "无关词", false, false));
}

#[test]
fn entry_matches_search_tag_only_requires_exact_tag_name() {
    let mut entry = sample_entry("text", "hello", "hello");
    entry.tags = vec!["AI".to_string(), "AI工具".to_string()];

    assert!(entry_matches_search(&entry, "ai", true, false));
    assert!(entry_matches_search(&entry, "AI工具", true, false));
    assert!(!entry_matches_search(&entry, "工具", true, false));
}

#[test]
fn entry_matches_search_note_only_matches_note_field() {
    let mut entry = sample_entry("text", "hello", "hello");
    entry.note = "客户跟进".to_string();
    assert!(entry_matches_search(&entry, "跟进", false, true));
    assert!(!entry_matches_search(&entry, "跟进", true, false));
}

#[test]
fn entry_matches_search_note_only_empty_term_requires_note() {
    let mut with_note = sample_entry("text", "hello", "hello");
    with_note.note = "todo".to_string();
    let mut without_note = sample_entry("text", "hello", "hello");
    without_note.note.clear();
    assert!(entry_matches_search(&with_note, "", false, true));
    assert!(!entry_matches_search(&without_note, "", false, true));
}

#[test]
fn rich_text_preview_prefers_readable_html_text() {
    let html = "<table><tr><td>Alpha</td><td>Beta</td></tr><tr><td>Gamma</td><td>Delta</td></tr></table>";
    let preview = build_entry_preview("rich_text", "table border=0 cellpadding=0", Some(html));

    assert_eq!(preview, "Alpha Beta Gamma Delta");
}

#[test]
fn rich_text_preview_hides_markup_only_plain_text() {
    let preview = build_entry_preview(
        "rich_text",
        "table border=0 cellpadding=0 cellspacing=0 width=288",
        None,
    );

    assert_eq!(preview, "[Rich Text Content]");
}

#[test]
fn rich_text_preview_strips_office_style_definition_noise() {
    let html = concat!(
        "Normal 0 false false false EN-US ZH-CN X-NONE ",
        "/* Style Definitions */ ",
        "table.MsoNormalTable {mso-style-name:普通表格; mso-style-noshow:yes;} ",
        "<table><tr><td>学院意见</td><td>通过</td></tr></table>"
    );

    let preview = build_entry_preview("rich_text", html, Some(html));

    assert_eq!(preview, "学院意见 通过");
}

#[test]
fn build_entry_preview_preserves_whitespace_only_content() {
    assert_eq!(build_entry_preview("text", "   ", None), "···");
    assert_eq!(build_entry_preview("text", "\t\t", None), "→→");
}

#[test]
fn build_entry_preview_shows_edge_whitespace() {
    assert_eq!(build_entry_preview("text", " test", None), "·test");
    assert_eq!(build_entry_preview("text", "test ", None), "test·");
}

#[test]
fn derive_rich_text_content_prefers_plain_whitespace_over_html() {
    let html = "<html><body>test</body></html>";
    assert_eq!(derive_rich_text_content(" test", Some(html)), " test");
    assert_eq!(derive_rich_text_content("test ", Some(html)), "test ");
    assert_eq!(derive_rich_text_content("test\t", Some(html)), "test\t");
    assert_eq!(derive_rich_text_content("   ", Some(html)), "   ");
}

#[test]
fn resolve_clipboard_capture_preserves_trailing_whitespace() {
    let resolved = super::resolve_clipboard_text_capture(
        Some("copied text  \t"),
        Some("<html><body>copied text</body></html>"),
        None,
        true,
        "Browser",
        None,
    )
    .expect("clipboard text should be capturable");

    assert_eq!(resolved.text, "copied text  \t");
}

#[test]
fn normalize_clipboard_line_endings_preserves_whitespace() {
    assert_eq!(normalize_clipboard_line_endings(" \t\r\n"), " \t\n");
    assert_eq!(normalize_clipboard_line_endings(" test "), " test ");
}

#[test]
fn normalize_plain_text_for_clipboard_paste_preserves_edge_whitespace() {
    assert_eq!(
        super::normalize_plain_text_for_clipboard_paste(" test "),
        " test "
    );
    assert_eq!(
        super::normalize_plain_text_for_clipboard_paste("   "),
        "   "
    );
    assert_eq!(
        super::normalize_plain_text_for_clipboard_paste("\t\t"),
        "\t\t"
    );
}

#[test]
fn derive_rich_text_content_preserves_whitespace_from_html_only() {
    let html = "<html><body>   </body></html>";
    assert_eq!(derive_rich_text_content("", Some(html)), "   ");
}

#[test]
fn calc_text_hash_distinguishes_whitespace_only_content() {
    use crate::database::calc_text_hash;

    assert_ne!(calc_text_hash("   "), calc_text_hash(""));
    assert_ne!(calc_text_hash(" test "), calc_text_hash("test"));
}

#[test]
fn build_exact_paste_html_preserves_edge_whitespace() {
    let html = super::build_exact_paste_html(" test ");
    assert!(html.contains("white-space:pre-wrap"));
    assert!(html.contains(" test "));
}

#[test]
fn plain_text_requires_exact_paste_detects_edge_and_blank_content() {
    assert!(super::plain_text_requires_exact_paste(" test"));
    assert!(super::plain_text_requires_exact_paste("test "));
    assert!(super::plain_text_requires_exact_paste("   "));
    assert!(!super::plain_text_requires_exact_paste("hello world"));
    assert!(super::plain_text_requires_exact_paste("  indented\n"));
    assert!(super::plain_text_requires_exact_paste("\n"));
    // Excel rows and Word paragraphs end with a line break.
    assert!(!super::plain_text_requires_exact_paste("a\tb\r\n"));
    assert!(!super::plain_text_requires_exact_paste("Paragraph\r\n"));
}

#[test]
fn tables_keep_their_html_when_pasted() {
    let row = "<table><tr><td>a</td><td></td></tr></table>";
    assert!(!super::rich_paste_needs_exact_text("a\t\r\n", row));
    assert!(super::rich_paste_needs_exact_text("  code", "<span>  code</span>"));
}

#[test]
fn visible_whitespace_preview_renders_spaces_and_tabs() {
    assert_eq!(visible_whitespace_preview(" a\tb "), "·a→b·");
}

#[test]
fn rich_text_content_prefers_renderable_html_over_wps_plain_text_noise() {
    let text =
        "1 1 1 1 MicrosoftInternetExplorer4 0 2 DocumentNotSpecified 7.8 磅 Normal 0 顶顶顶顶";
    let html = "<html><head><meta charset=\"utf-8\"><style>body{font-family:\"Times New Roman\";}</style></head><body><p>顶顶顶顶</p></body></html>";

    let content = derive_rich_text_content(text, Some(html));

    assert_eq!(content, "顶顶顶顶");
}

#[test]
fn rich_text_preview_ignores_wps_body_metadata_prefix() {
    let html = "<html><body>1 1 1 1 MicrosoftInternetExplorer4 0 2 DocumentNotSpecified 7.8 磅 Normal 0 <span>顶顶顶顶</span></body></html>";

    let preview = build_entry_preview("rich_text", html, Some(html));

    assert_eq!(preview, "顶顶顶顶");
}

#[test]
fn rich_text_content_preserves_obsidian_callout_markdown() {
    let text = "> [!note]- Important\n> Keep the markdown callout syntax";
    let html =
        "<blockquote><p>Important</p><p>Keep the markdown callout syntax</p></blockquote>";

    let content = derive_rich_text_content(text, Some(html));

    assert_eq!(content, text);
}

#[test]
fn resolve_clipboard_text_capture_html_only_payload() {
    let html = "<html><body><p>WPS 内容</p></body></html>";
    let resolved =
        super::resolve_clipboard_text_capture(None, Some(html), None, true, "WPS Office", None)
            .expect("html-only clipboard should be capturable");

    assert_eq!(resolved.text, "WPS 内容");
    assert_eq!(resolved.html.as_deref(), Some(html));
}

#[test]
fn localized_textedit_uses_its_bundle_identifier_for_rtf() {
    assert!(super::app_likely_word_processor("文本编辑", Some("com.apple.TextEdit")));
    assert!(super::app_likely_word_processor("Microsoft Word", None));
    assert!(!super::app_likely_word_processor("Numbers", Some("com.apple.iWork.Numbers")));
}

#[test]
fn single_rtf_uses_one_encoding_and_old_entries_still_paste() {
    let html = "<b>Notes</b>";
    let data = format!("{{\\rtf1 {} }}", "Notes ".repeat(3000)).into_bytes();
    let format = crate::domain::models::NamedClipboardFormat { name: "Rich Text Format".into(), data: data.clone() };
    let stored = attach_rich_named_formats(html, &[format]);
    let encoded = base64::engine::general_purpose::STANDARD.encode(&data);
    assert!(stored.len() < encoded.len() + 100);
    let legacy_json = serde_json::json!([{ "name": "Rich Text Format", "data_base64": encoded }]);
    let legacy = format!("{html}<!--DEWCLIP_RICH_FORMATS:{}-->",
        base64::engine::general_purpose::STANDARD.encode(legacy_json.to_string()));
    for record in [&legacy, &stored] {
        let (clean, formats) = split_rich_html_and_named_formats(record);
        assert_eq!(clean, html);
        assert_eq!(super::rtf_bytes_from_named_formats(&formats).as_ref(), Some(&data));
    }
}

#[test]
fn rtf_bytes_from_named_formats_finds_rich_text_format() {
    let formats = vec![
        crate::domain::models::NamedClipboardFormat {
            name: "Rich Text Format".to_string(),
            data: b"{\\rtf1\\ansi test}".to_vec(),
        },
    ];

    assert_eq!(
        super::rtf_bytes_from_named_formats(&formats).as_deref(),
        Some(b"{\\rtf1\\ansi test}" as &[u8])
    );
}

#[test]
fn infer_rich_html_from_plain_text_promotes_wps_table_fragment() {
    let text =
        "table border=0 cellpadding=0 cellspacing=0><tr><td>学院意见</td><td>通过</td></tr>";

    let html = infer_rich_html_from_plain_text(
        text,
        "WPS Office",
        Some("C:\\Program Files\\Kingsoft\\wps.exe"),
    )
    .expect("wps html-ish text should promote to rich html");

    assert!(html.starts_with("<table"));
    assert!(html.contains("<td>学院意见</td>"));
    assert_eq!(
        collapse_preview_whitespace(&derive_rich_text_content(text, Some(&html))),
        "学院意见 通过"
    );
}

#[test]
fn infer_rich_html_from_plain_text_keeps_html_source_from_editor_as_code() {
    let text = "<div class=\"note\">hello</div>";

    let html = infer_rich_html_from_plain_text(
        text,
        "Visual Studio Code",
        Some("C:\\Program Files\\Microsoft VS Code\\Code.exe"),
    );

    assert!(html.is_none());
}

#[test]
fn table_html_preview_keeps_valid_table_markup() {
    let row = "<tr><td>WPS</td><td>Preview</td><td>Cell</td></tr>";
    let html = format!(
        "<table border=0 cellpadding=0 cellspacing=0 style='border-collapse:collapse'>{}</table>",
        row.repeat(120)
    );

    let truncated = truncate_html_for_preview(&html).expect("table preview should exist");

    assert!(truncated.starts_with("<table"));
    assert!(truncated.contains("WPS"));
    assert!(truncated.ends_with("</table>"));
}

#[test]
fn mixed_html_preview_keeps_text_context_instead_of_images_only() {
    let html = format!(
        "<div class='card'><img src='https://example.com/card.jpg' alt='cover' /><h2>巴林牵头 阿拉伯国家在理会试图推动武力破局</h2><p>{}</p></div>",
        "后续描述".repeat(2000)
    );

    let truncated = truncate_html_for_preview(&html).expect("mixed html preview should exist");

    assert!(truncated.contains("<img"));
    assert!(truncated.contains("巴林牵头"));
    assert!(!truncated.starts_with("<div style=\"display:flex;flex-wrap:wrap;gap:4px;\">"));
}

#[test]
fn truncated_html_preview_keeps_rich_image_fallback_marker() {
    let base_html = format!("<div><p>GIF 标题</p><p>{}</p></div>", "内容".repeat(3000));
    let html = attach_rich_image_fallback(
        &base_html,
        "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==",
    );

    let truncated = truncate_html_for_preview(&html).expect("html preview should exist");
    let (cleaned, fallback) = split_rich_html_and_image_fallback(&truncated);

    assert!(cleaned.contains("GIF 标题"));
    assert_eq!(
        fallback.as_deref(),
        Some("data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==")
    );
}

#[test]
fn html_preview_prefers_renderable_body_over_leading_head_noise() {
    let html = format!(
        "<html><head><style>{}</style></head><body><div><p>真正可见的网页内容</p></div></body></html>",
        "x".repeat(7000)
    );

    let truncated = truncate_html_for_preview(&html).expect("html preview should exist");

    assert!(truncated.contains("真正可见的网页内容"));
    assert_ne!(truncated.trim(), HTML_TRUNCATION_SUFFIX);
}

#[test]
fn rich_named_formats_round_trip_without_touching_html() {
    let html = "<table><tr><td>A</td><td>B</td></tr></table>";
    let formats = vec![
        crate::domain::models::NamedClipboardFormat {
            name: "Rich Text Format".to_string(),
            data: b"{\\rtf1\\ansi A\\tab B}".to_vec(),
        },
        crate::domain::models::NamedClipboardFormat {
            name: "Biff8".to_string(),
            data: vec![1, 2, 3, 4],
        },
    ];

    let tagged = attach_rich_named_formats(html, &formats);
    let (cleaned, restored) = split_rich_html_and_named_formats(&tagged);

    assert_eq!(cleaned, html);
    assert_eq!(restored, formats);
}

#[test]
fn rich_named_formats_and_image_fallback_can_coexist() {
    let html = "<table><tr><td>Excel</td></tr></table>";
    let html = attach_rich_image_fallback(html, "data:image/png;base64,AAAA");
    let formats = vec![
        crate::domain::models::NamedClipboardFormat {
            name: "Biff12".to_string(),
            data: vec![9, 8, 7],
        },
    ];

    let tagged = attach_rich_named_formats(&html, &formats);
    let (without_formats, restored_formats) = split_rich_html_and_named_formats(&tagged);
    let (cleaned, restored_image) = split_rich_html_and_image_fallback(&without_formats);

    assert_eq!(restored_formats, formats);
    assert_eq!(
        restored_image.as_deref(),
        Some("data:image/png;base64,AAAA")
    );
    assert_eq!(cleaned, "<table><tr><td>Excel</td></tr></table>");
}

#[test]
fn browser_image_markup_counts_as_image_only() {
    // What Chrome puts on the clipboard next to the bitmap for "Copy image".
    assert!(html_is_image_only(
        "<meta charset='utf-8'><img src=\"https://example.com/cat.png\" alt=\"\"/>"
    ));
    assert!(!html_is_image_only("<p>caption</p><img src=\"https://example.com/cat.png\">"));
    assert!(!html_is_image_only("<p>no picture</p>"));
}

#[test]
fn sanitize_tabular_html_for_paste_removes_trailing_empty_excel_rows() {
    let html = concat!(
        "<table><tr><td>A</td></tr>",
        "<tr><td></td></tr>",
        "<tr><td>B</td></tr>",
        "<tr><td></td></tr>",
        "<tr><td>&nbsp;</td></tr></table>"
    );

    let sanitized = sanitize_tabular_html_for_paste(html);

    // The blank row between A and B is data; the two after B are padding.
    assert_eq!(
        sanitized,
        "<table><tr><td>A</td></tr><tr><td></td></tr><tr><td>B</td></tr></table>"
    );
    assert_eq!(
        plain_text_from_tabular_html(&sanitized).as_deref(),
        Some("A\r\n\r\nB")
    );
}

#[test]
fn plain_text_from_tabular_html_matches_visible_rows() {
    let html = "<table><tr><td>A</td></tr><tr><td>B</td></tr></table>";

    assert_eq!(
        plain_text_from_tabular_html(html).as_deref(),
        Some("A\r\nB")
    );
}

#[test]
fn extract_animated_image_data_url_from_html_prefers_data_gif() {
    let gif_data_url =
        "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";
    let html = format!(r#"<div><img src="{gif_data_url}" alt="gif" /></div>"#);

    let extracted = extract_animated_image_data_url_from_html(&html);

    assert_eq!(extracted.as_deref(), Some(gif_data_url));
}

#[test]
fn extract_animated_image_data_url_from_html_ignores_static_png() {
    let html = r#"<div><img src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA" /></div>"#;

    let extracted = extract_animated_image_data_url_from_html(html);

    assert!(extracted.is_none());
}

#[test]
fn extract_first_image_data_url_from_html_accepts_static_png_data_url() {
    let png_data_url = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUA";
    let html = format!(r#"<div><img src="{png_data_url}" alt="png" /></div>"#);

    let extracted = extract_first_image_data_url_from_html(&html);

    assert_eq!(extracted.as_deref(), Some(png_data_url));
}

#[test]
fn captured_image_urls_keep_default_paths_and_escape_only_unsafe_characters() {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("source.png");
    fs::write(&input, include_bytes!("../../../../icons/tray-icon.png")).unwrap();
    let html = format!("<img src='{}'>", file_url_for(&input));
    for (folder, expected) in [
        ("Library/Application Support/io.github.rexkev214.dewclip", "Library/Application Support/io.github.rexkev214.dewclip"),
        ("John's SSD/中文 %20#?\"<>&", "John%27s SSD/中文 %2520%23%3F%22%3C%3E%26"),
    ] {
        let mut pending = crate::database::PendingAttachments::default();
        let saved = super::process_local_images_in_html(&html, &tmp.path().join(folder), &mut pending);
        let path = &pending.paths()[0];
        assert_eq!(saved, format!("<img src='{}'>", file_url_for(path).replace(folder, expected)));
        assert!(super::embed_local_images(&saved).contains("data:image/png;"));
    }
}

#[test]
fn local_images_respect_encoded_and_literal_separators_before_url_parameters() {
    let path = create_test_png_file("图片#1.png");
    let url = file_url_for(&path);
    let encoded = url.replace('#', "%23");
    for src in [encoded.clone(), url.clone(), format!("{url}?v=1#preview")] {
        let html = format!("<img src='{src}'>");
        assert!(super::embed_local_images(&html).contains("data:image/png;base64,"));
    }
    let absent = format!("<img src='{encoded}%23missing'>");
    assert_eq!(super::embed_local_images(&absent), absent);
    cleanup_test_path(&path);
}

#[test]
fn extract_first_image_data_url_from_html_reads_local_file_url() {
    let path = create_test_png_file("rich_local.png");
    let html = format!(
        r#"<div><img src="{}?v=1#preview" /></div>"#,
        file_url_for(&path)
    );

    let extracted = extract_first_image_data_url_from_html(&html);

    assert!(extracted
        .as_deref()
        .map(|value| value.starts_with("data:image/png;base64,"))
        .unwrap_or(false));

    cleanup_test_path(&path);
}

#[test]
fn extract_animated_image_data_url_from_text_accepts_direct_gif_data_url() {
    let gif_data_url =
        "data:image/gif;base64,R0lGODlhAQABAPAAAP///wAAACH5BAAAAAAALAAAAAABAAEAAAICRAEAOw==";

    let extracted = extract_animated_image_data_url_from_text(gif_data_url);

    assert_eq!(extracted.as_deref(), Some(gif_data_url));
}

#[test]
fn parse_cf_html_repairs_missing_opening_bracket() {
    let raw = b"Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n<!--StartFragment-->table border=0 cellpadding=0 cellspacing=0><tr><td>A</td></tr><!--EndFragment-->";
    let parsed = parse_cf_html(raw).expect("cf_html should parse");

    assert!(parsed.starts_with("<table"));
    assert!(parsed.contains("<td>A</td>"));
}

#[test]
fn parse_cf_html_handles_fragment_offsets_without_line_break_separator() {
    let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000189\r\nStartFragment:0000000141EndFragment:0000000173\r\n<!--StartFragment--><p>Hello</p><!--EndFragment-->";
    let parsed = parse_cf_html(raw)
        .expect("cf_html should parse from markers when offsets are malformed");

    assert!(!parsed.contains("StartHTML:"));
    assert!(!parsed.contains("StartFragment:"));
    assert!(parsed.contains("<p>Hello</p>"));
}

#[test]
fn parse_cf_html_does_not_return_raw_header_when_only_fragment_like_payload_survives() {
    let raw = b"Version:0.9\r\nStartHTML:0000000105\r\nEndHTML:0000000829\r\nStartFragment:0000000141EndFragment:0000000793\r\ntable border=0 cellpadding=0 cellspacing=0><tr><td>A</td></tr>";
    let parsed = parse_cf_html(raw).expect("cf_html should recover fragment-like payload");

    assert!(parsed.starts_with("<table"), "parsed={parsed:?}");
    assert!(parsed.contains("<td>A</td>"));
    assert!(!parsed.contains("Version:0.9"));
    assert!(!parsed.contains("StartHTML:"));
}

#[test]
fn parse_cf_html_offsets_inside_a_character_fall_back_to_markers() {
    // StartFragment points one byte into 你 (and EndFragment into 界).
    let header = "Version:0.9\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    let start = header.len() + "<!--StartFragment-->".len() + 1;
    let end = start + "你好世界".len() - 2;
    let raw = format!(
        "Version:0.9\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<!--StartFragment-->你好世界<!--EndFragment-->"
    );

    let parsed = parse_cf_html(raw.as_bytes()).expect("markers should still parse");

    assert!(parsed.contains("你好世界"), "parsed={parsed:?}");
}

#[test]
fn normalize_clipboard_plain_text_reads_cf_html_offsets_of_the_crlf_text() {
    // Four CRLFs: offsets read against LF-only text would land inside 好.
    let header = "Version:0.9\r\nSourceURL:about:blank\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n";
    let start = header.len() + "<!--StartFragment-->".len();
    let end = start + "你好世界".len();
    let text = format!(
        "Version:0.9\r\nSourceURL:about:blank\r\nStartFragment:{start:010}\r\nEndFragment:{end:010}\r\n<!--StartFragment-->你好世界<!--EndFragment-->"
    );

    assert_eq!(normalize_clipboard_plain_text(&text), "你好世界");
}

#[test]
fn normalize_clipboard_plain_text_strips_cf_html_header_prefix() {
    let text = "Version:0.9 StartHTML:0000000105 EndHTML:0000000829 StartFragment:0000000141 EndFragment:0000000793 ddd";

    let normalized = normalize_clipboard_plain_text(text);

    assert_eq!(normalized, "ddd");
}

#[test]
fn text_preview_drops_cf_html_header_noise_for_plain_text_items() {
    let text = "Version:0.9 StartHTML:0000000105 EndHTML:0000000829 StartFragment:0000000141 EndFragment:0000000793 ddd";

    let preview = build_entry_preview("text", text, None);

    assert_eq!(preview, "ddd");
}

#[test]
fn cleanup_rules_parse_and_apply_replacements() {
    let rules = parse_cleanup_rules(
        r"(?i)token\s*:\s*\S+ => token: [REDACTED]
\b1[3-9]\d{9}\b => [PHONE]",
    );

    let cleaned = apply_cleanup_rules("token: abc123 13812345678", &rules);

    assert_eq!(cleaned.as_deref(), Some("token: [REDACTED] [PHONE]"));
}

#[test]
fn cleanup_rule_marked_ignore_skips_matching_content() {
    // As the settings page writes it; the leftover replacement is unused.
    let rules = parse_cleanup_rules(
        "# label: API keys\n# action: ignore\nsk-[A-Za-z0-9]+ => old\n\n(?i)token => [T]",
    );

    assert_eq!(rules.len(), 2);
    assert_eq!(rules[0].1, CleanupAction::Ignore);
    assert_eq!(apply_cleanup_rules("key sk-abc123", &rules), None);
    assert_eq!(
        apply_cleanup_rules("Token here", &rules).as_deref(),
        Some("[T] here")
    );
}

#[test]
fn app_cleanup_policy_parse_filters_disabled_or_unbound_items() {
    let policies = parse_app_cleanup_policies(
        r#"[
                {"id":"1","enabled":true,"appName":"WeChat","contentTypes":["text"]},
                {"id":"2","enabled":false,"appName":"Slack","contentTypes":["text"]},
                {"id":"3","enabled":true,"contentTypes":["text"]}
            ]"#,
    );

    assert_eq!(policies.len(), 1);
    assert_eq!(policies[0].id, "1");
}

#[test]
fn app_cleanup_policy_match_prefers_path_and_respects_content_type() {
    let policy = AppCleanupPolicy {
        id: "1".to_string(),
        enabled: true,
        app_name: "WeChat".to_string(),
        app_path: "C:\\Program Files\\Tencent\\WeChat.exe".to_string(),
        action: "clean".to_string(),
        content_types: vec!["text".to_string(), "url".to_string()],
        cleanup_rules: String::new(),
    };

    assert!(app_cleanup_policy_matches(
        &policy,
        "Different Name",
        Some("C:\\Program Files\\Tencent\\WeChat.exe"),
        "text",
    ));
    assert!(!app_cleanup_policy_matches(
        &policy,
        "WeChat",
        Some("C:\\Program Files\\Tencent\\WeChat.exe"),
        "image",
    ));
}

#[test]
fn app_ignore_policy_covers_every_content_type() {
    // Policies saved by the settings UI carry the text-only default list.
    let policies = parse_app_cleanup_policies(
        r#"[{"id":"1","enabled":true,"appName":"WeChat",
                "appPath":"C:\\Program Files\\Tencent\\WeChat.exe","action":"ignore",
                "contentTypes":["text","code","url","rich_text"],"cleanupRules":""}]"#,
    );
    assert_eq!(policies.len(), 1);
    let path = Some("C:\\Program Files\\Tencent\\WeChat.exe");
    for kind in ["text", "code", "url", "rich_text", "image", "file", "video"] {
        assert!(
            app_cleanup_policy_matches(&policies[0], "WeChat", path, kind),
            "ignore policy should match {kind}"
        );
    }
    // A different app is still recorded.
    assert!(!app_cleanup_policy_matches(
        &policies[0],
        "Notepad",
        Some("C:\\Windows\\notepad.exe"),
        "image",
    ));
}

#[test]
fn mac_app_bundle_paths_with_trailing_slashes_are_literal() {
    for path in ["/Applications/Safe[Box].app", "/Applications/Safe[Box].app/"] {
        let policy = AppCleanupPolicy {
            id: String::new(),
            enabled: true,
            app_name: String::new(),
            app_path: path.into(),
            action: "ignore".into(),
            content_types: vec!["text".into()],
            cleanup_rules: String::new(),
        };
        for kind in ["text", "image", "video", "file"] {
            assert!(app_cleanup_policy_matches(&policy, "SafeBox", Some("/Applications/Safe[Box].app/"), kind));
            assert!(!app_cleanup_policy_matches(&policy, "SafeBox", Some("/Applications/SafeB.app"), kind));
        }
    }
}

#[test]
fn app_policies_match_symlink_and_running_bundle_paths() {
    let root = std::env::temp_dir().join(format!("dewclip-ignored-app-{}", uuid::Uuid::new_v4()));
    let bundle = root.join("System/Browser.app");
    let alias = root.join("Applications/Alternate Name.app");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::create_dir(alias.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&bundle, &alias).unwrap();
    let mut policy = AppCleanupPolicy {
        id: String::new(),
        enabled: true,
        app_name: String::new(),
        app_path: format!("{}/", alias.display()),
        action: "ignore".into(),
        content_types: Vec::new(),
        cleanup_rules: String::new(),
    };
    assert!(app_cleanup_policy_matches(&policy, "Browser", bundle.to_str(), "image"));
    policy.app_path = bundle.to_string_lossy().into_owned();
    assert!(app_cleanup_policy_matches(&policy, "Alternate Name", alias.to_str(), "text"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn app_policy_executable_name_fallback_trims_trailing_slashes() {
    let policy = AppCleanupPolicy {
        id: String::new(),
        enabled: true,
        app_name: String::new(),
        app_path: "/Volumes/Old Disk/Browser.app/".into(),
        action: "ignore".into(),
        content_types: Vec::new(),
        cleanup_rules: String::new(),
    };
    assert!(app_cleanup_policy_matches(&policy, "Browser", Some("/Applications/Browser.app"), "text"));
    assert!(app_cleanup_policy_matches(&policy, "Browser.app", None, "text"));
}

#[test]
fn app_cleanup_policy_match_accepts_executable_name_variant() {
    let policy = AppCleanupPolicy {
        id: "1".to_string(),
        enabled: true,
        app_name: "Codex".to_string(),
        app_path: String::new(),
        action: "clean".to_string(),
        content_types: vec!["text".to_string()],
        cleanup_rules: String::new(),
    };

    assert!(app_cleanup_policy_matches(
        &policy,
        "Codex.exe",
        Some(
            "C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.305.950.0_x64__2p2nqsd0c76g0\\app\\Codex.exe",
        ),
        "text",
    ));
}

#[test]
fn app_cleanup_policy_match_accepts_windows_app_id_variant() {
    let policy = AppCleanupPolicy {
        id: "1".to_string(),
        enabled: true,
        app_name: "Codex".to_string(),
        app_path: "OpenAI.Codex_2p2nqsd0c76g0!App".to_string(),
        action: "clean".to_string(),
        content_types: vec!["text".to_string()],
        cleanup_rules: String::new(),
    };

    assert!(app_cleanup_policy_matches(
        &policy,
        "Codex.exe",
        Some(
            "C:\\Program Files\\WindowsApps\\OpenAI.Codex_26.305.950.0_x64__2p2nqsd0c76g0\\app\\Codex.exe",
        ),
        "text",
    ));
}
