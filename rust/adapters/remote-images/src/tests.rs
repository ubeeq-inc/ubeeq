use super::*;

const ORIGIN: &str = "images.example.org";

#[tokio::test]
async fn unsuitable_sources_fail_before_resolution() {
    for bad in [
        "http://images.example.org/a",
        "https:images.example.org/a",
        "https:///images.example.org/a",
        "https://images.example.org:80",
        "https://user:password@images.example.org",
        "https://@images.example.org",
        "https://images.example.org\\@example.com",
        "https://127.0.0.1/a",
        "https://0x7f000001",
        "https://[2606:4700::1]",
        "https://example.localhost/a",
        "https://mDNS.local",
        "https://bucket",
        "https://a..org",
        "https://images.example.org./",
        " https://images.example.org",
        "https://images.example.org/a\n",
        "file:///x",
        "https://foo-bar_.example.org",
    ] {
        assert_eq!(parse(bad).unwrap_err(), Error::InvalidSource);
    }
    assert_eq!(
        fetch("https://localhost", 100).await.unwrap_err(),
        Error::InvalidSource
    );
    assert_eq!(
        fetch("https://images.example.org/a", 0).await.unwrap_err(),
        Error::TooLarge
    );
    let long = format!("https://images.example.org/{}", "😀".repeat(1000));
    assert_eq!(parse(&long).unwrap_err(), Error::InvalidSource);
    let url = parse("HTTPS://IMAGES.example.org:443/a+b?quality=1#ignored").unwrap();
    assert_eq!(url.as_str(), "https://images.example.org/a+b?quality=1");
}

fn addr(ip: &str) -> SocketAddr {
    SocketAddr::new(ip.parse().unwrap(), 443)
}

#[test]
fn rejects_mixed_or_missing_answers_in_any_order() {
    let public = addr("8.8.8.8");
    for blocked in [
        "0.0.0.0",
        "10.1.2.3",
        "100.64.0.1",
        "100.127.255.255",
        "127.20.30.40",
        "169.254.169.254",
        "172.16.0.1",
        "172.31.255.255",
        "192.0.0.5",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.0.1",
        "198.18.1.5",
        "198.19.1.255",
        "198.51.100.15",
        "203.0.113.45",
        "224.0.0.1",
        "239.0.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:8.8.8.8",
        "fe80::5",
        "fc00::1",
        "ff02::1",
        "64:ff9b::1",
        "2001:db8::3",
        "2002::1",
        "3fff::1",
    ] {
        let bad = addr(blocked);
        for set in [[bad, public], [public, bad]] {
            assert!(
                matches!(Pinned::new(ORIGIN, set.into_iter()), Err(Error::Address)),
                "{blocked}"
            );
        }
    }
    assert!(Pinned::new(ORIGIN, std::iter::empty()).is_err());
    assert!(Pinned::new(ORIGIN, std::iter::once(SocketAddr::new(public.ip(), 80))).is_err());
}

#[tokio::test]
async fn resolver_cannot_switch_address_or_origin() {
    let v6 = addr("2606:4700:4700::1111");
    let v4 = addr("8.8.4.4");
    for set in [[v6, v4], [v4, v6]] {
        let resolver = Pinned::new(ORIGIN, set.into_iter()).unwrap();
        for _ in 0..2 {
            let a = resolver.resolve(ORIGIN.parse().unwrap()).await.unwrap();
            assert_eq!(a.collect::<Vec<_>>(), [set[0]]);
        }
        assert!(
            resolver
                .resolve("different.example.org".parse().unwrap())
                .await
                .is_err()
        );
    }
}

fn reply(status: u16, headers: &[(&str, &str)], data: &[u8]) -> Response {
    let mut build = http::Response::builder().status(status);
    for &(k, v) in headers {
        build = build.header(k, v);
    }
    build.body(data.to_vec()).unwrap().into()
}

#[tokio::test]
async fn bounded_signature_and_normalized_mime_are_both_required() {
    for (kind, data) in [
        ("image/gif", b"GIF87a".as_slice()),
        ("image/gif", b"GIF89a"),
        ("image/jpeg", &[255, 216, 255]),
        ("image/png", b"\x89PNG\r\n\x1a\n"),
        ("image/webp", b"RIFFabcdWEBP"),
    ] {
        let mime = format!("{}; charset=binary", kind.to_uppercase());
        let length = data.len().to_string();
        let headers = [
            ("content-type", mime.as_str()),
            ("content-length", length.as_str()),
        ];
        let image = collect(reply(200, &headers, data), data.len())
            .await
            .unwrap();
        assert_eq!(image.mime, kind);
        assert_eq!(image.bytes, data);
        assert_eq!(
            format!("{image:?}"),
            format!("Image {{ mime: {kind:?}, size: {length} }}")
        );
        assert!(
            collect(reply(200, &headers, data), data.len() - 1)
                .await
                .is_err()
        );
        let mime_only = &headers[..1];
        assert_eq!(
            collect(reply(200, mime_only, data), data.len() - 1)
                .await
                .unwrap_err(),
            Error::TooLarge
        );
        assert_eq!(
            collect(reply(200, mime_only, &data[..data.len() - 1]), 100)
                .await
                .unwrap_err(),
            Error::Mismatch
        );
        assert_eq!(
            collect(reply(200, mime_only, &[]), 100).await.unwrap_err(),
            Error::Empty
        );
    }
}

#[tokio::test]
async fn accepts_only_complete_unencoded_successes_with_unambiguous_metadata() {
    let data = b"GIF89a";
    let header = ("content-type", "image/gif");
    for code in [204, 206, 301, 302, 307, 308, 400, 404, 429, 503] {
        assert_eq!(
            collect(reply(code, &[header], data), 100)
                .await
                .unwrap_err(),
            Error::Unavailable
        );
    }
    for h in [
        vec![],
        vec![header, header],
        vec![("content-type", "image/svg+xml")],
        vec![header, ("content-encoding", "gzip")],
        vec![header, ("content-length", "6"), ("content-length", "6")],
        vec![header, ("content-length", "-1")],
        vec![header, ("content-length", "7")],
        vec![header, ("content-length", "5")],
    ] {
        assert_eq!(
            collect(reply(200, &h, data), 100).await.unwrap_err(),
            Error::Unavailable
        );
    }
}
