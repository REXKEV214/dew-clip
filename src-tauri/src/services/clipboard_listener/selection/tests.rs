use super::*;

fn text(value: &str) -> Content {
    Content::fingerprint(None, Some(value), None, None, None)
}

fn copy(at: Instant, mouse_ms: Option<u64>, delta: isize, content: Content) -> Change<Instant> {
    Change::Copy(ObservedCopy {
        content,
        captured_at: at,
        since_mouse_up: mouse_ms.map(Duration::from_millis),
        change_count_delta: delta,
        payload: at,
    })
}

#[test]
fn doubao_restores_four_text_selections_and_a_file_selection_over_a_screenshot() {
    let rich_text = || Content::fingerprint(None, Some("网页"), Some("<b>网页</b>"), None, None);
    let image = (
        include_bytes!("../../../../icons/32x32.png").to_vec(),
        "png",
    );
    let screenshot = || Content::fingerprint(None, None, None, None, Some(&image));
    let paths = [concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml").to_string()];
    let file = || Content::fingerprint(Some(&paths), None, None, None, None);
    for (selected_ms, restore_us, original, selected, restored) in [
        (40, 28_400, rich_text(), text("选中的词"), rich_text()),
        (31, 30_200, rich_text(), text("划词"), rich_text()),
        (38, 37_100, rich_text(), text("文字"), rich_text()),
        (39, 37_900, text("原文"), text("选中的词"), text("原文")),
        (39, 33_500, screenshot(), file(), screenshot()),
    ] {
        let mut filter = SelectionFilter::new();
        let start = Instant::now();
        let selected_at = start + Duration::from_millis(1000 + selected_ms);
        let restored_at = selected_at + Duration::from_micros(restore_us);
        assert_eq!(filter.observe(copy(start, None, 1, original)), [start]);
        assert!(filter
            .observe(copy(selected_at, Some(selected_ms), 1, selected))
            .is_empty());
        let restored_ms = selected_ms + restore_us / 1000;
        assert!(filter
            .observe(copy(restored_at, Some(restored_ms), 1, restored))
            .is_empty());
        assert!(filter.flush_due(restored_at + RESTORE_WINDOW).is_none());
    }
}

#[test]
fn command_c_repeats_at_170_ms_keep_both_observations() {
    let first = Instant::now();
    let next = first + Duration::from_millis(170);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("原文")));
    assert!(filter
        .observe(copy(first, Some(222), 1, text("重复复制")))
        .is_empty());
    assert_eq!(
        filter.observe(copy(next, Some(392), 1, text("重复复制"))),
        [first, next]
    );
}

#[test]
fn two_command_c_copies_of_the_original_within_300_ms_leave_it_unchanged() {
    let first = Instant::now();
    let next = first + Duration::from_millis(170);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("机器学习")));
    assert!(filter
        .observe(copy(first, Some(80), 1, text("机器学习")))
        .is_empty());
    assert!(filter
        .observe(copy(next, Some(250), 1, text("机器学习")))
        .is_empty());
    assert!(filter.deadline().is_none());
    assert!(filter.current.matches_known(&text("机器学习")));
}

#[test]
fn two_command_c_copies_of_new_text_within_300_ms_keep_only_the_first() {
    let first = Instant::now();
    let next = first + Duration::from_millis(170);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("原文")));
    assert!(filter
        .observe(copy(first, Some(80), 1, text("新内容")))
        .is_empty());
    assert!(filter
        .observe(copy(next, Some(250), 1, text("新内容")))
        .is_empty());
    assert_eq!(filter.flush_due(first + RESTORE_WINDOW), Some(first));
    assert!(filter.flush_due(next + RESTORE_WINDOW).is_none());
}

#[test]
fn wechat_writes_of_the_same_value_are_not_a_restore() {
    let first = Instant::now();
    let next = first + Duration::from_micros(18_800);
    let mut filter = SelectionFilter::new();
    assert_eq!(
        filter.observe(copy(first, Some(502), 1, text("微信"))),
        [first]
    );
    assert_eq!(
        filter.observe(copy(next, Some(521), 1, text("微信"))),
        [next]
    );
    assert_eq!(
        filter.observe(copy(next, Some(521), 2, text("微信"))),
        [next]
    );
}

#[test]
fn wechat_menu_copy_keeps_the_first_time_count_and_deadline() {
    let first = Instant::now();
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("原文")));
    for (elapsed, delta) in [(0, 2), (19, 1)] {
        let at = first + Duration::from_millis(elapsed);
        let change = Change::Copy(ObservedCopy {
            content: text("微信"),
            captured_at: at,
            since_mouse_up: Some(Duration::from_millis(40 + elapsed)),
            change_count_delta: delta,
            payload: (at, delta),
        });
        assert!(filter.observe(change).is_empty());
    }
    assert_eq!(filter.deadline(), Some(first + RESTORE_WINDOW));
    assert_eq!(filter.flush_due(first + RESTORE_WINDOW), Some((first, 2)));
    assert!(filter.flush().is_none());
}

#[test]
fn returning_to_the_original_after_repeated_new_text_keeps_both_copies() {
    let first = Instant::now();
    let repeated = first + Duration::from_millis(88);
    let original = first + Duration::from_millis(176);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("姓名")));
    assert!(filter
        .observe(copy(first, Some(50), 1, text("地址")))
        .is_empty());
    assert!(filter
        .observe(copy(repeated, Some(138), 1, text("地址")))
        .is_empty());
    assert_eq!(
        filter.observe(copy(original, Some(226), 1, text("姓名"))),
        [first]
    );
    assert!(filter.current.matches_known(&text("地址")));
    assert_eq!(filter.flush_due(original + RESTORE_WINDOW), Some(original));
    assert!(filter.current.matches_known(&text("姓名")));
}

#[test]
fn identical_observations_need_a_known_original_and_complete_content() {
    let first = Instant::now();
    let next = first + Duration::from_millis(88);
    for (baseline, initial, repeated) in [
        (Content::Unknown, text("新内容"), text("新内容")),
        (Content::Private, text("新内容"), text("新内容")),
        (text("原文"), Content::Unknown, Content::Unknown),
    ] {
        let mut filter = SelectionFilter::new();
        filter.observe(Change::Baseline(baseline));
        assert!(filter.observe(copy(first, Some(40), 1, initial)).is_empty());
        assert_eq!(filter.observe(copy(next, Some(128), 1, repeated)), [first]);
        assert_eq!(filter.flush_due(next + RESTORE_WINDOW), Some(next));
    }
}

#[test]
fn a_restore_seen_alone_needs_a_recent_mouse_up_and_multiple_changes() {
    let now = Instant::now();
    let mut filter = SelectionFilter::new();
    assert_eq!(filter.observe(copy(now, None, 1, text("原文"))), [now]);
    for delta in [2, 3] {
        assert!(filter
            .observe(copy(now, Some(300), delta, text("原文")))
            .is_empty());
        assert!(filter.deadline().is_none());
    }
    for age in [None, Some(301)] {
        assert_eq!(filter.observe(copy(now, age, 2, text("原文"))), [now]);
    }
    assert!(filter
        .observe(copy(now, Some(45), 1, text("原文")))
        .is_empty());
    assert_eq!(filter.flush_due(now + RESTORE_WINDOW), Some(now));
}

#[test]
fn changed_link_format_or_path_order_keeps_the_copy() {
    let paths = ["报告.pdf".to_string(), "备忘录.txt".to_string()];
    let reversed = [paths[1].clone(), paths[0].clone()];
    let image = (
        include_bytes!("../../../../icons/32x32.png").to_vec(),
        "png",
    );
    let other_image = (
        include_bytes!("../../../../icons/64x64.png").to_vec(),
        "png",
    );
    let html = Some("<a href='/docs'>资料</a>");
    let rtf = Some(br"{\rtf1\ansi link}".as_slice());
    let content = |files: &[String], html, rtf, image| {
        Content::fingerprint(Some(files), Some("资料"), html, rtf, image)
    };
    for different in [
        content(&paths, Some("<a href='/news'>资料</a>"), rtf, Some(&image)),
        content(&paths, html, None, Some(&image)),
        content(&paths, html, Some(br"{\rtf1\ansi\b link}"), Some(&image)),
        content(&paths, html, rtf, Some(&other_image)),
        content(&reversed, html, rtf, Some(&image)),
        content(&paths[..1], html, rtf, Some(&image)),
    ] {
        let now = Instant::now();
        let mut filter = SelectionFilter::new();
        filter.observe(Change::Baseline(content(&paths, html, rtf, Some(&image))));
        assert!(filter.observe(copy(now, Some(80), 2, different)).is_empty());
        assert_eq!(filter.flush_due(now + RESTORE_WINDOW), Some(now));
    }
    assert!(text("原文\r\n内容\r").matches_known(&text("原文\n内容\n")));
    assert!(!text("原文 ").matches_known(&text("原文")));
}

#[test]
fn another_mouse_copy_commits_the_previous_one_and_starts_its_own_wait() {
    let first = Instant::now();
    let next = first + Duration::from_millis(120);
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("原文")));
    assert!(filter
        .observe(copy(first, Some(60), 1, text("姓名")))
        .is_empty());
    assert_eq!(
        filter.observe(copy(next, Some(30), 1, text("地址"))),
        [first]
    );
    assert!(filter.flush_due(first + RESTORE_WINDOW).is_none());
    assert!(filter
        .flush_due(next + Duration::from_millis(249))
        .is_none());
    assert_eq!(
        filter.flush_due(next + Duration::from_millis(250)),
        Some(next)
    );
    assert!(filter.flush().is_none());
}

#[test]
fn late_or_unconfirmed_restore_preserves_the_intervening_copy() {
    let first = Instant::now();
    for (elapsed, age, content) in [
        (250, Some(290), text("选中的词")),
        (40, None, text("选中的词")),
        (40, Some(80), Content::Unknown),
    ] {
        let next = first + Duration::from_millis(elapsed);
        let mut filter = SelectionFilter::new();
        filter.observe(Change::Baseline(text("原文")));
        assert!(filter.observe(copy(first, Some(40), 1, content)).is_empty());
        let mut captures = filter.observe(copy(next, age, 1, text("原文")));
        captures.extend(filter.flush_due(next + RESTORE_WINDOW));
        assert_eq!(captures, [first, next]);
    }
}

#[test]
fn startup_and_private_changes_leave_no_comparable_original() {
    let start = Instant::now();
    let mut filter = SelectionFilter::new();
    assert!(filter
        .observe(copy(start, Some(40), 2, text("原文")))
        .is_empty());
    assert_eq!(filter.flush_due(start + RESTORE_WINDOW), Some(start));
    let next = start + Duration::from_secs(1);
    assert!(filter
        .observe(copy(next, Some(40), 1, text("手动复制")))
        .is_empty());
    assert_eq!(filter.observe(Change::Baseline(Content::Private)), [next]);
    let after = next + Duration::from_millis(100);
    assert!(filter
        .observe(copy(after, Some(140), 2, text("手动复制")))
        .is_empty());
    assert_eq!(filter.flush_due(after + RESTORE_WINDOW), Some(after));
}

#[test]
fn own_write_never_discards_an_earlier_user_copy() {
    let now = Instant::now();
    let mut filter = SelectionFilter::new();
    filter.observe(Change::Baseline(text("原文")));
    assert!(filter
        .observe(copy(now, Some(40), 1, text("手动复制")))
        .is_empty());
    assert_eq!(filter.observe(Change::Baseline(text("原文"))), [now]);
    assert!(filter.flush().is_none());
}
