use super::*;
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

const TOKEN: &str = "local_only_streaming_webhook_token_56789";
const ID: &str = "102345678910234567";
const CHANNEL: &str = "202345678910234567";
const GUILD: &str = "302345678910234567";
fn incoming() -> Incoming {
    Incoming::parse(&format!(" https://discord.com/api/webhooks/{ID}/{TOKEN} ")).unwrap()
}
fn response() -> Value {
    json!({"type":1,"id":ID,"channel_id":CHANNEL,"guild_id":GUILD,"name":"Studio","token":TOKEN,"url":incoming().secret_url(),"user":{"name":"invisible"}})
}

#[test]
fn accept_only_incoming_credential_urls() {
    let url = incoming().secret_url();
    assert_eq!(url, format!("{API}/webhooks/{ID}/{TOKEN}"));
    assert_eq!(Incoming::parse(&url).unwrap().id(), ID);
    for bad in [
        url.replace("https:", "http:"),
        url.replace("discord.com", "example.test"),
        url.replace("discord.com", "discord.com@example.test"),
        url.replace("discord.com", "user@discord.com"),
        url.replace("discord.com", "discord.com:8443"),
        url.replace("/api/", "/api/x/../"),
        url.replace("/v10", "/v8"),
        url.replace(ID, "123"),
        url.replace(TOKEN, "short"),
        url.replace(TOKEN, &"x".repeat(201)),
        url.replace(TOKEN, "../not-a-token"),
        url.replace("discord.com", "discord.com\\evil"),
        url.replace("webhooks", "web\nhooks"),
        format!("{url}/messages/1"),
        format!("{url}?wait=true"),
        format!("{url}#x"),
        format!("{url}%2F"),
    ] {
        assert!(matches!(Incoming::parse(&bad), Err(Error::InvalidUrl)));
    }
}

#[test]
fn response_must_prove_the_incoming_webhook_and_channel() {
    let hook = incoming();
    for (key, value) in [
        ("type", json!(2)),
        ("type", json!("1")),
        ("id", json!(CHANNEL)),
        ("channel_id", json!(null)),
        ("channel_id", json!("../channels")),
        ("guild_id", json!(32)),
        ("token", json!("other")),
        ("name", json!("someone else /webhooks/id/credential")),
        ("name", json!(TOKEN)),
        ("name", json!(hook.secret_url())),
    ] {
        let mut row = response();
        row[key] = value;
        assert!(hook.identity(&row).is_err());
    }
    let mut row = response();
    row["avatar"] = json!("a_0123456789abcdef0123456789abcdef");
    let view = hook.identity(&row).unwrap();
    assert_eq!(
        view.avatar_url,
        Some(format!(
            "https://cdn.discordapp.com/avatars/{ID}/a_0123456789abcdef0123456789abcdef.gif?size=64"
        ))
    );
    assert!(!format!("{view:?}").contains(TOKEN));
    row.as_object_mut().unwrap().remove("token");
    row["avatar"] = json!("../custom");
    row["name"] = Value::Null;
    let view = hook.identity(&row).unwrap();
    assert!(view.avatar_url.is_none() && view.name.is_none());
}

fn forum() -> Value {
    json!({"type":15,"id":CHANNEL,"guild_id":GUILD,"name":"media","flags":16,
     "available_tags":[{"id":ID,"name":"News","extra":"private"}]})
}
#[test]
fn channels_cannot_redirect_or_inject_tags() {
    let view = incoming().identity(&response()).unwrap();
    for (key, value) in [
        ("id", json!(GUILD)),
        ("guild_id", json!(CHANNEL)),
        ("type", json!(-1)),
        ("name", json!(TOKEN)),
        ("flags", json!("16")),
        (
            "available_tags",
            json!([{"id":ID,"name":"One"},{"id":ID,"name":"Two"}]),
        ),
        ("available_tags", json!([{"id":"no","name":"News"}])),
        ("available_tags", json!([{"id":ID,"name":TOKEN}])),
    ] {
        let mut row = forum();
        row[key] = value;
        assert!(Channel::project(&row, &view, TOKEN).is_err());
    }
}

#[test]
fn isolated_gets_reject_redirects_invalid_responses_and_oversized_bodies() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _entered = rt.enter();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut client = Inspector::new().unwrap();
    client.base = format!("http://{}/api/v10", listener.local_addr().unwrap());
    let redirect = format!("Location: {}/unexpected\r\n", client.base);
    let server = std::thread::spawn(move || {
        for (i, (status, header, body)) in [
            ("200 OK", "", response().to_string()),
            ("200 OK", "", forum().to_string()),
            ("302 Found", redirect.as_str(), String::new()),
            ("401 Unauthorized", "", TOKEN.into()),
            ("429 Slow", "Retry-After: 2.5\r\n", String::new()),
            ("200 OK", "", "x".repeat(MAX_BYTES + 1)),
            ("200 OK", "", TOKEN.into()),
        ]
        .into_iter()
        .enumerate()
        {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            while !raw.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                stream.read_exact(&mut b).unwrap();
                raw.push(b[0]);
                assert!(raw.len() < 4096);
            }
            let raw = String::from_utf8(raw).unwrap().to_lowercase();
            if i == 1 {
                assert!(raw.starts_with(&format!("get /api/v10/channels/{CHANNEL} http/1.1")));
                assert!(raw.contains("\r\nauthorization: bot localbot\r\n"));
                assert!(!raw.contains(TOKEN));
            } else {
                assert!(raw.starts_with(&format!("get /api/v10/webhooks/{ID}/{TOKEN} http/1.1")));
                assert!(!raw.contains("authorization:"));
            }
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{header}Connection: close\r\nContent-Length: {}\r\n\r\n",
                body.len()
            )
            .unwrap();
            // A client can close early after checking the declared size.
            let _ = stream.write_all(body.as_bytes());
        }
    });
    rt.block_on(async {
        let hook = incoming();
        let view = client.inspect(&hook).await.unwrap();
        let info = client.channel(&view, "localbot").await.unwrap();
        assert!(info.requires_tag);
        assert_eq!(info.kind, 15);
        assert_eq!(info.tags[0].name, "News");
        for err in [
            Error::Unavailable,
            Error::InvalidCredential,
            Error::RateLimited {
                retry_after_seconds: 3,
            },
            Error::InvalidResponse,
            Error::InvalidResponse,
        ] {
            assert_eq!(client.inspect(&hook).await, Err(err));
        }
    });
    server.join().unwrap();
}
