use ubeeq_media_attachments::{File, FileError, Provider, Video, VideoError};

#[test]
fn sniff_boundaries_and_declared_mime_agree() {
    for (kind, sample, minimum) in [
        (File::Pdf, b"%PDF-1.7\n%%EOF".as_slice(), 14),
        (File::Pdf, b"%PDF-2.0\n%%EOF", 14),
        (File::Mp4, b"1234ftyp12345678", 16),
        (File::Webm, b"\x1a\x45\xdf\xa3abcd", 8),
    ] {
        assert_eq!(File::inspect(sample, Some(kind.mime()), minimum), Ok(kind));
        assert_eq!(File::inspect(sample, None, minimum), Ok(kind));
        assert_eq!(
            File::inspect(sample, Some("text/html"), minimum),
            Err(FileError::Mismatch)
        );
        assert_eq!(
            File::inspect(&sample[..minimum - 1], None, minimum),
            Err(FileError::Mismatch)
        );
        assert_eq!(
            File::inspect(sample, None, minimum - 1),
            Err(FileError::Size)
        );
    }
    assert_eq!(File::inspect(&[], None, 100), Err(FileError::Size));
    for invalid in [
        b"%PDF-2.1 %%EOF".as_slice(),
        b"prefix %PDF-1.1 %%EOF",
        b"%PDF-1.5",
        b"xxxxftyp",
    ] {
        assert_eq!(File::inspect(invalid, None, 100), Err(FileError::Mismatch));
    }
}

#[test]
fn pdf_marker_must_begin_in_last_two_kibibytes() {
    let mut bytes = b"%PDF-1.0\n%%EOF".to_vec();
    bytes.extend([0; 2048 - 5]);
    assert_eq!(File::inspect(&bytes, None, 3000), Ok(File::Pdf));
    bytes.push(0);
    assert_eq!(File::inspect(&bytes, None, 3000), Err(FileError::Mismatch));
}

#[test]
fn filename_is_an_ascii_label_and_preserves_an_existing_extension() {
    assert_eq!(File::Pdf.filename(""), "attachment.pdf");
    assert_eq!(File::Pdf.filename("Report (1).PDF"), "Report (1).PDF");
    assert_eq!(File::Webm.filename("🌲 Ç/\"A\r\n"), "__ ___A__.webm");
    assert_eq!(
        File::Mp4.filename(&"x".repeat(16384)),
        "x".repeat(145) + ".mp4"
    );
}

#[test]
fn youtube_returns_only_the_id_and_uses_the_privacy_player() {
    for path in [
        "youtu.be/ABCDEFGHI_-?t=123",
        "youtube.com/watch?feature=share&v=ABCDEFGHI_-",
        "m.youtube.com/live/ABCDEFGHI_-",
        "www.youtube-nocookie.com/embed/ABCDEFGHI_-",
        "www.youtube.com/shorts/ABCDEFGHI_-",
    ] {
        let link = Video::parse(&format!("https://{path}")).unwrap();
        assert_eq!(link.provider, Provider::Youtube);
        assert_eq!(link.url, "https://www.youtube.com/watch?v=ABCDEFGHI_-");
        assert_eq!(
            link.embed_url,
            "https://www.youtube-nocookie.com/embed/ABCDEFGHI_-"
        );
    }
}

#[test]
fn vimeo_retains_unlisted_hash_without_logging_it() {
    for input in [
        "vimeo.com/123/aAbBcC",
        "player.vimeo.com/video/123?h=aAbBcC",
        "www.vimeo.com/123/abcdef?h=aAbBcC",
    ] {
        let link = Video::parse(&format!("https://{input}")).unwrap();
        assert_eq!(link.provider.name(), "vimeo");
        assert_eq!(link.url, "https://vimeo.com/123/aAbBcC");
        assert_eq!(
            link.embed_url,
            "https://player.vimeo.com/video/123?h=aAbBcC"
        );
        assert!(!format!("{link:?}").contains("aAbBcC"));
    }
    assert_eq!(
        Video::parse("https://vimeo.com/42?tracking=a").unwrap().url,
        "https://vimeo.com/42"
    );
}

#[test]
fn bunny_requires_non_expiring_links() {
    let video = "123/00000000-0000-aaaa-bbbb-012345678900";
    for host in [
        "player.mediadelivery.net",
        "iframe.mediadelivery.net",
        "video.bunnycdn.com",
    ] {
        let url = format!("https://{host}/play/{video}");
        let link = Video::parse(&url).unwrap();
        assert_eq!(link.provider, Provider::Bunny);
        assert_eq!(
            link.url,
            format!("https://player.mediadelivery.net/embed/{video}")
        );
        assert_eq!(link.embed_url, format!("{}?autoplay=false", link.url));
        for query in [
            "token=synthetic",
            "expires=0",
            "Expires",
            "t%6Fken=",
            "x=3&TOKEN",
        ] {
            assert_eq!(
                Video::parse(&format!("{url}?{query}")),
                Err(VideoError::Expiring)
            );
        }
    }
}

#[test]
fn unsupported_sources_and_invalid_ids_are_rejected() {
    for value in [
        "javascript:1",
        "<iframe></iframe>",
        "http://vimeo.com/1",
        "https://vimeo.com:8443/42",
        "https://name:dummy@vimeo.com/1",
        "https://vimeo.com.invalid/1",
        "https://vimeo.com/abc",
        "https://vimeo.com/1/no-hash",
        "https://vimeo.com/1//",
        "https://vimeo.com/1/abc/2",
        "https://youtu.be/abc",
        "https://youtube.com/watch?v=01234567890%26",
        "https://player.mediadelivery.net/embed/3/----0000-0000-aaaa-bbbb-012345678900",
    ] {
        assert!(Video::parse(value).is_err(), "{value}");
    }
    assert!(Video::parse(&format!("https://vimeo.com/1?{}", "🌲".repeat(1000))).is_err());
}
