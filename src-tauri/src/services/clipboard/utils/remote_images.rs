use super::html_images::{html_image_sources, image_ext_from_bytes, image_mime_by_ext, local_image_url};
use crate::database::{stable_bytes_hash, PendingAttachments};
use base64::{engine::general_purpose, Engine as _};
use std::io::Read;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

const REMOTE_IMAGE_TIMEOUT_SECS: u64 = 4;
const REMOTE_IMAGE_REDIRECTS: usize = 8;

fn normalize_remote_img_url(src: &str) -> Option<reqwest::Url> {
    let src = html_escape::decode_html_entities(src);
    if src.chars().any(char::is_control) {
        return None;
    }
    let trimmed = src.trim();
    let url = if trimmed.starts_with("//") {
        reqwest::Url::parse(&format!("https:{trimmed}")).ok()?
    } else if trimmed.get(..8).is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://")) {
        reqwest::Url::parse(trimmed).ok()?
    } else {
        return None;
    };
    valid_remote_url(&url).then_some(url)
}

fn valid_remote_url(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() {
        return false;
    }
    url.host_str().is_some_and(|host| {
        let host = host.trim_end_matches('.');
        !host.is_empty()
            && host != "localhost"
            && ![".localhost", ".local", ".internal"].iter().any(|suffix| host.ends_with(suffix))
    })
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [first, second, third, _] = ip.octets();
            ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || first == 0
                || first >= 224
                || (first == 100 && (64..128).contains(&second))
                || matches!((first, second, third), (192, 0, 0) | (192, 88, 99))
        }
        IpAddr::V6(ip) => {
            if let Some(mapped) = ip.to_ipv4_mapped() {
                return is_forbidden_ip(mapped.into());
            }
            let [first, second, ..] = ip.segments();
            // Public unicast only, excluding special-purpose, transition and documentation blocks.
            first & 0xe000 != 0x2000
                || (first == 0x2001 && (second < 0x0200 || second == 0x0db8))
                || first == 0x2002
                || (first == 0x3fff && second < 0x1000)
        }
    }
}

fn validate_remote_url_and_resolve(url: &reqwest::Url) -> Option<ValidatedImageAddresses> {
    if !valid_remote_url(url) {
        return None;
    }
    let host = url.host_str()?;
    let port = url.port_or_known_default()?;
    let addresses = if let Ok(ip) = host.trim_matches(['[', ']']).parse::<IpAddr>() {
        vec![SocketAddr::new(ip, port)]
    } else {
        (host, port).to_socket_addrs().ok()?.collect()
    };
    ValidatedImageAddresses::new(addresses)
}

fn remote_image_redirect(url: &reqwest::Url, location: &str) -> Option<reqwest::Url> {
    if location.chars().any(char::is_control) {
        return None;
    }
    let next = url.join(location).ok()?;
    valid_remote_url(&next).then_some(next)
}

struct ValidatedImageAddresses(Vec<SocketAddr>);

impl ValidatedImageAddresses {
    fn new(addresses: Vec<SocketAddr>) -> Option<Self> {
        (!addresses.is_empty() && !addresses.iter().any(|addr| is_forbidden_ip(addr.ip())))
            .then_some(Self(addresses))
    }
}

#[derive(Default)]
struct ImageResolver(std::sync::Mutex<Option<(String, ValidatedImageAddresses)>>);

impl reqwest::dns::Resolve for ImageResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let addresses = self.0.lock().unwrap().as_ref()
            .filter(|(host, _)| host.eq_ignore_ascii_case(name.as_str()))
            .map(|(_, addresses)| addresses.0.clone());
        Box::pin(async move {
            let addresses = addresses.ok_or("unvalidated image host")?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

struct ImageDownloader {
    client: reqwest::blocking::Client,
    resolver: Arc<ImageResolver>,
}

impl ImageDownloader {
    fn new() -> reqwest::Result<Self> {
        let resolver = Arc::new(ImageResolver::default());
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(REMOTE_IMAGE_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(resolver.clone())
            .build()?;
        Ok(Self { client, resolver })
    }
}

fn fetch_remote_image(
    downloader: &std::cell::OnceCell<reqwest::Result<ImageDownloader>>,
    mut url: reqwest::Url,
    max_bytes: usize,
    enabled: &AtomicBool,
) -> Option<(Vec<u8>, &'static str)> {
    for hop in 0..=REMOTE_IMAGE_REDIRECTS {
        if !enabled.load(Ordering::Relaxed) {
            return None;
        }
        let addresses = validate_remote_url_and_resolve(&url)?;
        let downloader = downloader.get_or_init(ImageDownloader::new).as_ref().ok()?;
        // All requests in this capture run serially. A new connection may only
        // resolve this hop's hostname to the addresses just validated for it.
        *downloader.resolver.0.lock().unwrap() = Some((url.host_str()?.into(), addresses));
        if !enabled.load(Ordering::Relaxed) {
            return None;
        }
        let response = downloader.client.get(url.clone()).header("Accept", "image/*").send().ok()?;
        match response.status().as_u16() {
            301 | 302 | 303 | 307 | 308 if hop < REMOTE_IMAGE_REDIRECTS => {
                let location = response.headers().get(reqwest::header::LOCATION)?.to_str().ok()?;
                url = remote_image_redirect(&url, location)?;
            }
            200..=299 => return read_remote_image(response.content_length(), response, max_bytes),
            _ => return None,
        }
    }
    None
}

fn read_remote_image(length: Option<u64>, body: impl Read, max_bytes: usize) -> Option<(Vec<u8>, &'static str)> {
    if length.is_some_and(|length| length > max_bytes as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    body.take(max_bytes as u64 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > max_bytes {
        return None;
    }
    let ext = image_ext_from_bytes(&bytes)?;
    Some((bytes, ext))
}

pub(crate) fn has_remote_images(html: &str) -> bool {
    html_image_sources()
        .captures_iter(html)
        .any(|caps| normalize_remote_img_url(&caps[2]).is_some())
}

pub(crate) fn localize_remote_images(
    html: &str,
    data_dir: Option<&Path>,
    pending: &mut PendingAttachments,
    max_bytes: usize,
    enabled: &AtomicBool,
) -> String {
    const MAX_IMAGES: usize = 8;
    let attachments = data_dir.map(|dir| dir.join("attachments"));
    let downloader = std::cell::OnceCell::new();
    let mut images = std::collections::HashMap::new();
    let mut remaining_bytes = super::super::MAX_PIPELINE_HTML_BYTES.saturating_sub(html.len());
    html_image_sources()
        .replace_all(html, |caps: &regex::Captures| {
            let Some(url) = normalize_remote_img_url(&caps[2]) else {
                return caps[0].to_string();
            };
            if images.len() < MAX_IMAGES && !images.contains_key(&url) {
                let source = fetch_remote_image(&downloader, url.clone(), max_bytes, enabled)
                    .and_then(|(bytes, ext)| {
                    if let Some(attachments) = &attachments {
                        let _writer = crate::database::ATTACHMENT_WRITERS.read().unwrap();
                        let target =
                            pending.write(attachments, &bytes, ext, stable_bytes_hash(&bytes))?;
                        return Some(local_image_url(&target));
                    }
                    let estimated_size = bytes.len().div_ceil(3) * 4 + 64;
                    if estimated_size > super::super::MAX_PIPELINE_HTML_BYTES {
                        return None;
                    }
                    let encoded = general_purpose::STANDARD.encode(bytes);
                    Some(format!("data:{};base64,{encoded}", image_mime_by_ext(ext)))
                });
                images.insert(url.clone(), source);
            }
            if let Some(Some(source)) = images.get(&url) {
                let original = general_purpose::STANDARD.encode(&caps[2]);
                let marker = format!("<!--DEWCLIP_REMOTE_SRC:{original}-->");
                let growth = (source.len() + marker.len()).saturating_sub(caps[2].len());
                if growth <= remaining_bytes {
                    remaining_bytes -= growth;
                    return format!("{}{source}{}{marker}", &caps[1], &caps[3]);
                }
            }
            caps[0].to_string()
        })
        .into_owned()
}

pub(crate) fn html_with_original_image_sources(html: &str) -> std::borrow::Cow<'_, str> {
    if !html.contains("<!--DEWCLIP_REMOTE_SRC:") {
        return std::borrow::Cow::Borrowed(html);
    }
    html_image_sources().replace_all(html, |caps: &regex::Captures| {
        let original = caps
            .get(4)
            .and_then(|s| general_purpose::STANDARD.decode(s.as_str()).ok())
            .and_then(|bytes| String::from_utf8(bytes).ok());
        match original {
            Some(src) => format!("{}{src}{}", &caps[1], &caps[3]),
            None => caps[0].to_string(),
        }
    })
}

#[cfg(test)]
mod remote_image_tests {
    use super::*;

    #[test]
    fn signed_url_decodes_html_attribute_entities() {
        let url = normalize_remote_img_url("https://example.com/image?size=20&amp;signature=a%2Bb").unwrap();
        assert_eq!(url.query(), Some("size=20&signature=a%2Bb"));
    }

    #[test]
    fn only_https_image_urls_without_credentials_are_accepted() {
        for invalid in [
            "http://example.com/a.png", "ftp://example.com/a.png", "javascript:alert(1)",
            "https://user:pass@example.com/a.png", "https://exam\nple.com/a.png",
            "https://localhost./a.png", "https://host.localhost/a.png",
            "https://printer.local/a.png", "https://api.internal/a.png",
        ] {
            assert!(normalize_remote_img_url(invalid).is_none(), "{invalid}");
        }
        for valid in ["https://example.com/a.png", "HTTPS://example.com/a.png", "//example.com/a.png"] {
            assert_eq!(normalize_remote_img_url(valid).unwrap().as_str(), "https://example.com/a.png");
        }
    }

    #[test]
    fn private_and_reserved_addresses_are_rejected_including_mapped_addresses() {
        for invalid in [
            "127.0.0.1", "10.0.0.1", "172.16.0.1", "192.168.1.1", "169.254.169.254",
            "0.0.0.0", "0.1.2.3", "100.64.0.1", "100.127.255.255", "192.0.2.1",
            "198.51.100.1", "203.0.113.1", "224.0.0.1", "240.0.0.1", "255.255.255.255",
            "::", "::1", "fe80::1", "fc00::1", "fd00::1", "ff02::1", "2001:db8::1",
            "3fff::1", "2002:7f00:1::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
            "::ffff:100.64.0.1", "::ffff:192.0.2.1",
        ] {
            assert!(is_forbidden_ip(invalid.parse().unwrap()), "{invalid}");
        }
        for valid in [
            "93.184.216.34", "100.63.255.255", "100.128.0.0", "2606:2800:220:1::1",
            "198.18.0.1", "198.19.255.254", "::ffff:93.184.216.34", "::ffff:198.18.0.1",
        ] {
            assert!(!is_forbidden_ip(valid.parse().unwrap()), "{valid}");
        }
    }

    #[test]
    fn redirects_recheck_scheme_and_destination_before_connecting() {
        let url = normalize_remote_img_url("https://93.184.216.34:8443/a.png").unwrap();
        let next = remote_image_redirect(&url, "/b.png").unwrap();
        assert_eq!(next.as_str(), "https://93.184.216.34:8443/b.png");
        assert_eq!(validate_remote_url_and_resolve(&next).unwrap().0, ["93.184.216.34:8443".parse().unwrap()]);
        assert!(remote_image_redirect(&url, "http://93.184.216.34/a.png").is_none());
        for target in ["https://127.0.0.1/a.png", "//[::ffff:127.0.0.1]/a.png", "https://2130706433/a.png"] {
            let next = remote_image_redirect(&url, target).unwrap();
            assert!(validate_remote_url_and_resolve(&next).is_none());
        }
        assert!(fetch_remote_image(
            &std::cell::OnceCell::new(),
            normalize_remote_img_url("https://127.0.0.1/a.png").unwrap(),
            1024,
            &AtomicBool::new(true),
        ).is_none());
    }

    #[test]
    fn dns_rejects_mixed_answers_and_uses_the_checked_addresses_for_connection() {
        use reqwest::dns::Resolve;
        let public = "93.184.216.34:443".parse().unwrap();
        let private = "192.168.0.9:443".parse().unwrap();
        assert!(ValidatedImageAddresses::new(Vec::new()).is_none());
        assert!(ValidatedImageAddresses::new(vec![public, private]).is_none());
        let resolver = ImageResolver::default();
        *resolver.0.lock().unwrap() = Some(("example.com".into(), ValidatedImageAddresses::new(vec![public]).unwrap()));
        assert!(tauri::async_runtime::block_on(resolver.resolve("other.example".parse().unwrap())).is_err());
        let addresses = tauri::async_runtime::block_on(resolver.resolve("example.com".parse().unwrap())).unwrap();
        assert_eq!(addresses.collect::<Vec<_>>(), [public]);
    }

    #[test]
    fn streaming_limit_works_with_or_without_content_length() {
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(1, 1).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        assert_eq!(read_remote_image(None, png.as_slice(), png.len()), Some((png.clone(), "png")));
        assert!(read_remote_image(None, png.as_slice(), png.len() - 1).is_none());
        assert!(read_remote_image(Some(png.len() as u64), png.as_slice(), png.len() - 1).is_none());
        assert!(read_remote_image(None, "not an image".as_bytes(), 100).is_none());
    }

    #[test]
    fn disabled_or_disallowed_downloads_leave_the_original_html() {
        let html = r#"<p>Text<img src="https://example.com/photo.png"><img src="//example.net/image.png"><img src="http://example.org/icon.png"></p>"#;
        assert_eq!(localize_remote_images(html, None, &mut PendingAttachments::default(), 1024, &AtomicBool::new(false)), html);
        let html = r#"<img src="https://127.0.0.1/photo.png"><img src="http://example.org/icon.png">"#;
        assert_eq!(localize_remote_images(html, None, &mut PendingAttachments::default(), 1024, &AtomicBool::new(true)), html);
    }
}
