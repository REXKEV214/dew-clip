use super::*;
use crate::services::updater::{cache::TestDirectory, ReleaseAsset};
use semver::Version;
use sha2::{Digest, Sha256};
use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::thread;
use std::time::{Duration, Instant};

const BODY: &[u8] = &[0xa5; 128 * 1024];

struct Server {
    listener: TcpListener,
    requests: Vec<String>,
}

impl Server {
    fn address(&self) -> std::net::SocketAddr {
        self.listener.local_addr().unwrap()
    }

    fn respond(&mut self, reply: impl FnOnce(&mut TcpStream)) {
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut socket = loop {
            match self.listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("accept local download request: {error}"),
            }
        };
        socket.set_nonblocking(false).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut request = String::new();
        let mut reader = BufReader::new(&mut socket);
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            request.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        self.requests.push(request.to_ascii_lowercase());
        reply(&mut socket);
    }

    fn redirect(&mut self, location: &str) {
        self.respond(|socket| {
            write!(socket, "HTTP/1.1 302 Found\r\nLocation: {location}\r\nSet-Cookie: update=value; Path=/\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").unwrap();
        });
    }
}

fn exchange(
    digest: &[u8],
    hosts: &[&str],
    configure: impl FnOnce(&mut Policy<'_>),
    respond: impl FnOnce(&mut Server) + Send + 'static,
) -> (Result<(), Deferred>, Vec<String>, u64, Duration) {
    let listener =
        TcpListener::bind("127.0.0.1:0").expect("bind local download test HTTP server");
    listener.set_nonblocking(true).unwrap();
    let mut server = Server {
        listener,
        requests: Vec::new(),
    };
    let base = format!("http://{}/download/", server.address());
    let worker = thread::spawn(move || {
        respond(&mut server);
        server.requests
    });
    let dirs = TestDirectory::new();
    let cache = dirs.updates();
    let release = Release {
        version: Version::new(1, 2, 0),
        notes_preview: String::new(),
        release_url: format!("{base}latest"),
        asset: Some(ReleaseAsset {
            size: BODY.len() as u64,
            download_url: format!("{base}start"),
            sha256: format!("{:x}", Sha256::digest(digest)),
        }),
    };
    let mut policy = Policy {
        base: &base,
        hosts,
        idle: 1.0,
        total: 2.0,
        ..Policy::production(BODY.len() as u64)
    };
    configure(&mut policy);
    let transfer = Transfer::default();
    let started = Instant::now();
    let result = download(&cache, &release, true, &transfer, &policy, |_| Ok(u64::MAX));
    let elapsed = started.elapsed();
    let result = result.map(|part| {
        assert_eq!(
            part.file.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        cache.commit(release.clone(), part).unwrap();
        assert_eq!(std::fs::read(cache.path(&release.version)).unwrap(), BODY);
    });
    let remaining = std::fs::read_dir(&cache.root).unwrap().count();
    assert_eq!(remaining, if result.is_ok() { 2 } else { 0 });
    (
        result,
        worker.join().unwrap(),
        transfer.received.load(Relaxed),
        elapsed,
    )
}

fn response_headers(socket: &mut TcpStream, length: Option<usize>) {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: application/octet-stream\r\n"
    )
    .unwrap();
    if let Some(length) = length {
        write!(socket, "Content-Length: {length}\r\n").unwrap();
    }
    socket.write_all(b"\r\n").unwrap();
}

fn response(socket: &mut TcpStream, body: &[u8], length: Option<usize>) {
    response_headers(socket, length);
    let _ = socket.write_all(body);
}

#[test]
fn native_download_streams_to_a_verified_file() {
    let (result, requests, ..) = exchange(
        BODY,
        &["127.0.0.1"],
        |_| {},
        |server| {
            server.respond(|socket| response(socket, BODY, Some(BODY.len())));
        },
    );
    assert!(result.is_ok());
    assert!(requests[0].starts_with("get /download/start http/1.1\r\n"));
}

#[test]
fn native_download_follows_an_allowed_redirect_with_only_the_expected_headers() {
    let (result, requests, ..) = exchange(
        BODY,
        &["127.0.0.1", "localhost"],
        |_| {},
        |server| {
            server.redirect(&format!(
                "http://localhost:{}/asset?signed=1",
                server.address().port()
            ));
            server.respond(|socket| response(socket, BODY, Some(BODY.len())));
        },
    );
    assert!(result.is_ok());
    assert!(requests[1].starts_with("get /asset?signed=1 http/1.1\r\n"));
    for request in requests {
        assert!(request.lines().any(|line| line == "user-agent: dewclip"));
        for header in request.lines().skip(1).filter(|line| !line.is_empty()) {
            let (field, value) = header.split_once(':').unwrap();
            match field {
                "user-agent" | "host" | "connection" | "accept-encoding" => {}
                "accept" => assert_eq!(value.trim(), "*/*"),
                "accept-language" => assert!(value.trim().is_empty()),
                _ => panic!("unexpected HTTP header: {field}"),
            }
        }
    }
}

#[test]
fn native_download_rejects_disallowed_destinations_and_a_fourth_redirect() {
    let hosts = &["127.0.0.1"];
    let (result, ..) = exchange(
        BODY,
        hosts,
        |_| {},
        |server| {
            server.redirect(&format!(
                "http://localhost:{}/asset",
                server.address().port()
            ));
        },
    );
    assert_eq!(result, Err(Deferred::Failed));
    let (result, ..) = exchange(
        BODY,
        hosts,
        |_| {},
        |server| {
            server.redirect(&format!("http://user@{}/download/asset", server.address()));
        },
    );
    assert_eq!(result, Err(Deferred::Failed));
    let (result, ..) = exchange(
        BODY,
        hosts,
        |_| {},
        |server| {
            server.redirect(&format!(
                "http://{}/different-repository/asset",
                server.address()
            ));
        },
    );
    assert_eq!(result, Err(Deferred::Failed));
    let (result, requests, ..) = exchange(
        BODY,
        hosts,
        |_| {},
        |server| {
            for redirect in 1..=4 {
                server.redirect(&format!(
                    "http://{}/download/asset-{redirect}",
                    server.address()
                ));
            }
        },
    );
    assert_eq!(result, Err(Deferred::Failed));
    assert_eq!(requests.len(), 4);
}

#[test]
fn native_download_drops_partial_and_final_files_on_hash_size_or_stream_errors() {
    let hosts = &["127.0.0.1"];
    let (result, ..) = exchange(
        b"another image",
        hosts,
        |_| {},
        |server| {
            server.respond(|socket| response(socket, BODY, Some(BODY.len())));
        },
    );
    assert_eq!(result, Err(Deferred::Failed));
    for (body, length) in [
        (BODY, Some(BODY.len() + 1)),
        (&[0xa5; BODY.len() + 1], None),
        (&BODY[..BODY.len() / 2], Some(BODY.len())),
    ] {
        let (result, ..) = exchange(
            BODY,
            hosts,
            |_| {},
            move |server| {
                server.respond(|socket| response(socket, body, length));
            },
        );
        assert_eq!(result, Err(Deferred::Failed));
    }
}

#[test]
fn native_download_cancels_when_headers_do_not_arrive() {
    let (result, ..) = exchange(
        BODY,
        &["127.0.0.1"],
        |policy| policy.idle = 0.35,
        |server| {
            server.respond(|_| thread::sleep(Duration::from_millis(750)));
        },
    );
    assert_eq!(result, Err(Deferred::Slow));
}

#[test]
fn native_download_cancels_a_slow_trickle_after_data_is_delivered() {
    let (result, _, received, elapsed) = exchange(
        BODY,
        &["127.0.0.1"],
        |policy| {
            policy.idle = 2.0;
            policy.total = 8.0;
            policy.grace = 0.2;
            policy.sample = 0.15;
            policy.window = 0.3;
            policy.minimum_rate = 128.0 * 1024.0;
        },
        |server| {
            server.respond(|socket| {
                socket.set_nodelay(true).unwrap();
                response_headers(socket, Some(BODY.len()));
                let (initial, remaining) = BODY.split_at(64 * 1024);
                socket.write_all(initial).unwrap();
                for chunk in remaining.chunks(1024) {
                    thread::sleep(Duration::from_millis(80));
                    if socket.write_all(chunk).is_err() {
                        break;
                    }
                }
            });
        },
    );
    assert_eq!(result, Err(Deferred::Slow));
    assert!(received > 0 && received < BODY.len() as u64);
    assert!(elapsed < Duration::from_secs(2), "elapsed {elapsed:?}");
}

#[test]
fn native_download_cancels_when_headers_are_followed_by_silence() {
    let (result, _, received, _) = exchange(
        BODY,
        &["127.0.0.1"],
        |policy| {
            policy.idle = 0.35;
            policy.grace = 3.0;
        },
        |server| {
            server.respond(|socket| {
                response_headers(socket, Some(BODY.len()));
                thread::sleep(Duration::from_millis(800));
                let _ = socket.write_all(BODY);
            });
        },
    );
    assert_eq!(result, Err(Deferred::Slow));
    assert_eq!(received, 0);
}

#[test]
fn native_download_accepts_delayed_headers_followed_by_a_fast_body() {
    let (result, _, received, _) = exchange(
        BODY,
        &["127.0.0.1"],
        |policy| {
            policy.idle = 2.0;
            policy.total = 4.0;
            policy.grace = 0.15;
            policy.sample = 0.15;
        },
        |server| {
            server.respond(|socket| {
                thread::sleep(Duration::from_millis(650));
                response(socket, BODY, Some(BODY.len()));
            });
        },
    );
    assert_eq!(result, Ok(()));
    assert_eq!(received, BODY.len() as u64);
}
