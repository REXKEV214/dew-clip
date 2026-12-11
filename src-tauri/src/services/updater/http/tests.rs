use super::*;

const SAMPLE: &str = r#"{"tag_name":"v1.2.0","html_url":"https://github.com/REXKEV214/dew-clip/releases/tag/v1.2.0","draft":false,"prerelease":false,"body":"\n\t\n### Fixed  \n- One\n  - Two\u0000\n\n \n\t- Three\t\nFour\nFive\nSix\n\n"}"#;

#[test]
fn release_accepts_only_one_matching_safe_dmg_with_a_valid_size_and_digest() {
    use serde_json::{json, Value};
    let asset = json!({
        "name": "DewClip_1.2.0.dmg",
        "size": 4683663,
        "digest": format!("sha256:{}", "AB".repeat(32)),
        "browser_download_url": format!("{DOWNLOADS}v1.2.0/DewClip_1.2.0.dmg"),
    });
    let parse = |assets: Value, base: &str| {
        let mut release: Value = serde_json::from_str(SAMPLE).unwrap();
        if !assets.is_null() {
            release["assets"] = assets;
        }
        release_from_body(&serde_json::to_vec(&release).unwrap(), base)
            .unwrap()
            .unwrap()
            .asset
    };
    let accepted = parse(json!([asset, {"name": "notes.txt"}]), RELEASES).unwrap();
    assert_eq!(accepted.sha256, "ab".repeat(32));
    assert_eq!(accepted.size, 4683663);
    assert!(parse(Value::Null, RELEASES).is_none());
    assert!(parse(json!([asset, asset]), RELEASES).is_none());
    for (key, invalid) in [
        ("name", json!("DewClip_1.1.0.dmg")),
        ("name", json!("../DewClip_1.2.0.dmg")),
        ("size", json!(0)),
        ("size", json!(MAX_ASSET_SIZE + 1)),
        ("digest", Value::Null),
        ("digest", json!(format!("sha256:{}", "g".repeat(64)))),
        ("digest", json!(format!("sha512:{}", "a".repeat(64)))),
        ("digest", json!("sha256:abcd")),
        (
            "browser_download_url",
            json!("https://github.com/other/repo/releases/download/v1/file.dmg"),
        ),
        (
            "browser_download_url",
            json!(DOWNLOADS.replace("https:", "http:") + "file.dmg"),
        ),
        (
            "browser_download_url",
            json!(DOWNLOADS.replace("github.com", "github.com:443") + "file.dmg"),
        ),
        (
            "browser_download_url",
            json!(DOWNLOADS.replace("github.com", "user@github.com") + "file.dmg"),
        ),
        (
            "browser_download_url",
            json!(format!("{DOWNLOADS}%2e%2e/file.dmg")),
        ),
        (
            "browser_download_url",
            json!(format!("{DOWNLOADS}a\\file.dmg")),
        ),
        (
            "browser_download_url",
            json!(format!("{DOWNLOADS}a\nfile.dmg")),
        ),
        (
            "browser_download_url",
            json!(format!("{DOWNLOADS}{}", "a".repeat(512))),
        ),
    ] {
        let mut rejected = asset.clone();
        rejected[key] = invalid;
        assert!(parse(json!([rejected]), RELEASES).is_none(), "{key}");
    }
    let mut local = asset;
    local["browser_download_url"] =
        json!("http://127.0.0.1:12345/releases/download/v1/file.dmg");
    assert!(parse(json!([local]), "http://127.0.0.1:12345/releases/").is_some());
}

#[test]
fn semantic_versions_ignore_build_metadata_and_filter_unstable_releases() {
    assert_eq!(parse_version(" v1.1.0 ").unwrap(), Version::new(1, 1, 0));
    assert_eq!(parse_version("V1.2.0").unwrap(), Version::new(1, 2, 0));
    assert!(!newer_than(
        &parse_version("1.2.0+rebuilt").unwrap(),
        &Version::new(1, 2, 0)
    ));
    assert!(newer_than(&Version::new(1, 10, 0), &Version::new(1, 2, 0)));
    assert!(newer_than(
        &Version::new(1, 2, 0),
        &parse_version("1.2.0-beta.1").unwrap()
    ));
    for body in [
        SAMPLE.replace("\"draft\":false", "\"draft\":true"),
        SAMPLE.replace("\"prerelease\":false", "\"prerelease\":true"),
        SAMPLE.replace("v1.2.0", "v1.2.0-rc.1"),
        SAMPLE.replace("v1.2.0", "v1.2.0-beta"),
        SAMPLE.replace("v1.2.0", "vv1.2.0"),
    ] {
        assert!(release_from_body(body.as_bytes(), RELEASES)
            .unwrap()
            .is_none());
    }
}

#[test]
fn release_notes_preserve_indentation_and_paragraphs_across_more_than_five_lines() {
    let release = release_from_body(SAMPLE.as_bytes(), RELEASES)
        .unwrap()
        .unwrap();
    assert_eq!(
        release.notes_preview,
        "### Fixed\n- One\n  - Two\n\n    - Three\nFour\nFive\nSix"
    );
    assert_eq!(preview_notes(" \n\t\n\u{0000}\n"), "");
}

#[test]
fn release_notes_stop_before_a_line_that_would_exceed_the_byte_limit() {
    let first = "a".repeat(1198);
    assert_eq!(
        preview_notes(&format!("{first}\nb\nc")),
        format!("{first}\nb")
    );
    assert_eq!(preview_notes(&format!("{first}\n\nb\nc")), first);
    let first = format!("{}é", "a".repeat(1199));
    assert_eq!(preview_notes(&format!("\n{first}\nb")), "a".repeat(1199));
}

#[test]
fn truncated_release_notes_drop_a_trailing_heading_and_its_separator() {
    let heading = "### Upgrading";
    let preview = format!("### Fixed\n- One\n\n{heading}");
    assert_eq!(preview_notes(&preview), preview);
    assert_eq!(
        preview_notes(&format!("{preview}\n{}", "a".repeat(1200))),
        "### Fixed\n- One"
    );
    assert_eq!(
        preview_notes(&format!("{heading}\n{}", "a".repeat(1200))),
        ""
    );
    assert_eq!(
        preview_notes(&format!("{heading} {}", "a".repeat(1200))),
        ""
    );
}

#[test]
fn maximally_escaped_release_notes_fit_in_the_cache_with_full_length_urls_and_asset() {
    use super::super::cache::RELEASE_LIMIT;
    use serde_json::json;

    let version = format!("1.2.0+{}", "v".repeat(122));
    let url = format!("{RELEASES}{}", "x".repeat(512 - RELEASES.len()));
    let download_url = format!("{DOWNLOADS}{}", "x".repeat(512 - DOWNLOADS.len()));
    for character in ['\\', '"'] {
        let remote = json!({
            "tag_name": format!("v{version}"),
            "html_url": url,
            "draft": false,
            "prerelease": false,
            "body": character.to_string().repeat(4000),
            "assets": [{
                "name": format!("DewClip_{version}.dmg"),
                "size": MAX_ASSET_SIZE,
                "digest": format!("sha256:{}", "a".repeat(64)),
                "browser_download_url": download_url,
            }],
        });
        let release = release_from_body(&serde_json::to_vec(&remote).unwrap(), RELEASES)
            .unwrap()
            .unwrap();
        assert_eq!(release.version.to_string().len(), 128);
        assert_eq!(release.release_url.len(), 512);
        assert_eq!(release.asset.as_ref().unwrap().download_url.len(), 512);
        assert_eq!(release.notes_preview, character.to_string().repeat(1200));
        assert!(serde_json::to_vec(&release).unwrap().len() as u64 <= RELEASE_LIMIT);
    }
}

#[test]
fn release_urls_stay_under_the_repository_release_path() {
    let valid = format!("{RELEASES}tag/v1.2.0");
    assert_eq!(release_url(&valid, RELEASES), valid);
    for invalid in [
        valid.replace("github.com", "github.com.example.com"),
        valid.replace("https://", "http://"),
        valid.replace("https://", "https://user:pass@"),
        format!("{RELEASES}tag/v1.2.0\n"),
        format!("{RELEASES}%2e%2e/issues"),
        format!("{RELEASES}\\../issues"),
    ] {
        assert_eq!(release_url(&invalid, RELEASES), format!("{RELEASES}latest"));
    }
    let local = "http://127.0.0.1:49152/releases/";
    assert_eq!(
        release_url(&format!("{local}tag/v2"), local),
        format!("{local}tag/v2")
    );
}

#[test]
fn interprets_http_status_and_retry_headers_without_exposing_the_body() {
    let status = |status| Response {
        status,
        ..Default::default()
    };
    assert!(matches!(
        status(304).interpret(RELEASES, 0).unwrap(),
        CheckResult::Unchanged
    ));
    assert!(matches!(
        status(404).interpret(RELEASES, 0).unwrap(),
        CheckResult::Fresh {
            release: None,
            etag: None
        }
    ));
    let response = Response {
        status: 200,
        body: SAMPLE.as_bytes().to_vec(),
        etag: "\"example\"".to_string(),
        ..Default::default()
    };
    let CheckResult::Fresh { release, etag } = response.interpret(RELEASES, 0).unwrap() else {
        panic!("expected release")
    };
    assert_eq!(release.unwrap().version, Version::new(1, 2, 0));
    assert_eq!(etag.as_deref(), Some("\"example\""));
    for (status_code, expected) in [
        (-1, CheckError::Offline),
        (-2, CheckError::Timeout),
        (-4, CheckError::Failed),
        (200, CheckError::Failed),
        (500, CheckError::Failed),
    ] {
        let response = Response {
            status: status_code,
            body: b"unexpected content".to_vec(),
            ..Default::default()
        };
        let Err(failure) = response.interpret(RELEASES, 0) else {
            panic!("expected failure")
        };
        assert_eq!(failure.kind, expected);
        assert!(!format!("{failure:?}").contains("unexpected content"));
    }
    let response = Response {
        status: 429,
        rate_limit_reset: "240".into(),
        retry_after: "Thu, 01 Jan 1970 00:05:00 GMT".into(),
        ..Default::default()
    };
    let Err(failure) = response.interpret(RELEASES, 100_000) else {
        panic!("expected rate limit")
    };
    assert_eq!(failure.kind, CheckError::RateLimited);
    assert_eq!(failure.retry_after, Some(Duration::from_secs(200)));
}

#[test]
fn caps_rate_limit_delays_from_either_header_at_one_day() {
    for (reset, retry) in [
        ("9223372036854775807", ""),
        ("", "18446744073709551615"),
        ("", "Sun, 04 Jan 1970 00:00:00 GMT"),
    ] {
        let response = Response {
            status: 429,
            rate_limit_reset: reset.into(),
            retry_after: retry.into(),
            ..Default::default()
        };
        let Err(failure) = response.interpret(RELEASES, 100_000) else {
            panic!("expected rate limit");
        };
        assert_eq!(failure.retry_after, Some(Duration::from_secs(86_400)));
    }
}

#[cfg(target_os = "macos")]
#[test]
fn native_bridge_reports_an_invalid_endpoint_before_opening_a_connection() {
    assert!(matches!(
        fetch("no network endpoint", None).interpret(RELEASES, 0),
        Err(Failure {
            kind: CheckError::Failed,
            ..
        })
    ));
}

#[cfg(target_os = "macos")]
mod native_http {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn exchange(
        etag: Option<&str>,
        respond: impl FnOnce(&mut TcpStream) + Send + 'static,
    ) -> (Response, String, String) {
        let listener =
            TcpListener::bind("127.0.0.1:0").expect("bind local update test HTTP server");
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut request = String::new();
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            respond(&mut socket);
            request
        });
        let base = format!("http://{address}/releases/");
        let response = fetch(&format!("{base}latest"), etag);
        (response, server.join().unwrap().to_ascii_lowercase(), base)
    }

    fn reply(socket: &mut TcpStream, status: &str, headers: &str, body: &str) {
        write!(socket, "HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len()).unwrap();
    }

    #[test]
    fn native_get_sends_only_the_expected_application_headers_and_revalidates_etags() {
        let (response, request, base) = exchange(None, |socket| {
            reply(
                socket,
                "200 OK",
                "ETag: \"release\"\r\nSet-Cookie: update=sample; Path=/\r\n",
                SAMPLE,
            );
        });
        assert!(request.starts_with("get /releases/latest http/1.1\r\n"));
        for header in [
            "user-agent: dewclip",
            "accept: application/vnd.github+json",
            "x-github-api-version: 2022-11-28",
        ] {
            assert!(request.lines().any(|line| line == header), "{request}");
        }
        assert!(!request
            .lines()
            .any(|line| line.starts_with("if-none-match:")));
        for header in ["cookie:", "authorization:", "accept-language:"] {
            assert!(
                !request.lines().any(|line| line
                    .strip_prefix(header)
                    .is_some_and(|value| !value.trim().is_empty())),
                "{request}"
            );
        }
        let CheckResult::Fresh { release, etag } = response.interpret(&base, 0).unwrap() else {
            panic!("expected release")
        };
        assert_eq!(release.unwrap().version, Version::new(1, 2, 0));
        assert_eq!(etag.as_deref(), Some("\"release\""));
        let (response, request, base) = exchange(etag.as_deref(), |socket| {
            reply(socket, "304 Not Modified", "", "")
        });
        assert!(
            request
                .lines()
                .any(|line| line == "if-none-match: \"release\""),
            "{request}"
        );
        assert!(
            !request.lines().any(|line| line.starts_with("cookie:")),
            "{request}"
        );
        assert!(matches!(
            response.interpret(&base, 10).unwrap(),
            CheckResult::Unchanged
        ));
    }

    #[test]
    fn native_http_treats_no_release_and_rate_limits_explicitly() {
        let (response, _, base) = exchange(None, |socket| {
            reply(socket, "404 Not Found", "", "no releases")
        });
        assert!(matches!(
            response.interpret(&base, 0).unwrap(),
            CheckResult::Fresh {
                release: None,
                etag: None
            }
        ));
        let (response, _, base) = exchange(None, |socket| {
            reply(
                socket,
                "403 Forbidden",
                "X-RateLimit-Reset: 3800\r\n",
                "rate limit",
            );
        });
        let Err(failure) = response.interpret(&base, 100_000) else {
            panic!("expected rate limit")
        };
        assert_eq!(failure.kind, CheckError::RateLimited);
        assert_eq!(failure.retry_after, Some(Duration::from_secs(3700)));
        let (response, _, base) = exchange(None, |socket| {
            reply(
                socket,
                "429 Too Many Requests",
                "X-RateLimit-Reset: 120\r\nRetry-After: 240\r\n",
                "rate limit",
            );
        });
        let Err(failure) = response.interpret(&base, 100_000) else {
            panic!("expected rate limit")
        };
        assert_eq!(failure.kind, CheckError::RateLimited);
        assert_eq!(failure.retry_after, Some(Duration::from_secs(240)));
    }

    #[test]
    fn native_http_rejects_server_errors_malformed_json_and_oversize_streams() {
        for status in ["500 Internal Server Error", "200 OK"] {
            let (response, _, base) = exchange(None, move |socket| {
                reply(socket, status, "", "<html>raw failure</html>")
            });
            let Err(failure) = response.interpret(&base, 0) else {
                panic!("expected failure")
            };
            assert_eq!(failure.kind, CheckError::Failed);
            assert!(!format!("{failure:?}").contains("raw failure"));
        }
        let (response, _, base) = exchange(None, |socket| {
            write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
            // Without a length header the transport must enforce the cap as bytes arrive.
            let _ = socket.write_all(&vec![b'a'; 256 * 1024 + 1]);
        });
        assert!(matches!(
            response.interpret(&base, 0),
            Err(Failure {
                detail: "release response exceeds 256 KB",
                ..
            })
        ));
    }

    #[test]
    fn native_request_times_out_waiting_for_headers() {
        let started = std::time::Instant::now();
        let (response, _, base) = exchange(None, |_| thread::sleep(Duration::from_secs(6)));
        assert!(matches!(
            response.interpret(&base, 0),
            Err(Failure {
                kind: CheckError::Timeout,
                ..
            })
        ));
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
