use super::*;
use serde_json::json;
mod authorization;
mod edit;
mod wire;
use wire::{ok, ready, run, start};

const TOKEN: &str = "synthetic_credential_for_loopback_00";
const APP: &str = "100000000000000004";
const BOT: &str = "100000000000000001";
const G: &str = "200000000000000001";
const H: &str = "200000000000000002";
const CH: &str = "300000000000000001";
const A: &str = "400000000000000001";
const B: &str = "400000000000000002";
const T: &str = "500000000000000001";

fn me() -> Value {
    json!({"id":BOT,"username":"bot","bot":true,"avatar":"a_00","email":"discard"})
}
fn app() -> Value {
    json!({"id":APP,"bot":{"id":BOT,"bot":true},"owner":{"id":A}})
}
fn guild(id: &str) -> Value {
    json!({"id":id,"name":"Local","icon":"a_01","token":"discard"})
}
fn channel() -> Value {
    json!({"id":CH,"guild_id":G,"name":"Forum","type":15,"flags":16,"available_tags":[{"id":T,"name":"subject"}],"permission_overwrites":[]})
}
fn role(id: &str, bits: u128) -> Value {
    json!({"id":id,"name":"Role","managed":false,"permissions":bits.to_string()})
}
fn member() -> Value {
    json!({"user":{"id":BOT,"bot":true},"roles":[A,B]})
}
fn bits(id: &str, kind: u8, deny: u32, allow: u32) -> Value {
    json!({"id":id,"type":kind,"allow":allow.to_string(),"deny":deny.to_string()})
}

#[test]
fn verifies_identity_and_binds_every_inventory_read() {
    run(async {
        let mut pages = ready();
        let mut partial = channel();
        partial.as_object_mut().unwrap().remove("guild_id");
        pages.extend([
            ("/users/@me/guilds?limit=200".into(), ok(json!([guild(G)]))),
            (
                format!("/users/@me/guilds?limit=200&after={G}"),
                ok(json!([guild(H)])),
            ),
            (format!("/guilds/{G}"), ok(guild(G))),
            (
                format!("/guilds/{G}/channels"),
                ok(json!([partial,{"id":T,"type":4}])),
            ),
            (format!("/channels/{CH}"), ok(channel())),
            (format!("/guilds/{G}/members/{BOT}"), ok(member())),
            (
                format!("/guilds/{G}/roles"),
                ok(json!([role(G, 1024), role(A, 2048), role(B, 1 << 70)])),
            ),
            (format!("/guilds/{H}"), ok(guild(G))),
            (format!("/channels/{CH}"), ok(channel())),
        ]);
        let (transport, task) = start(pages);
        let dir = Directory::authenticate(transport).await.unwrap();
        assert_eq!(dir.identity().username, "bot");
        assert_eq!(
            dir.identity().avatar_url,
            Some(format!("https://cdn.discordapp.com/avatars/{BOT}/a_00.png"))
        );
        assert!(!format!("{:?}", dir.identity()).contains("discard"));
        assert!(dir.matches(APP, BOT));
        assert!(!dir.matches(BOT, BOT));
        assert!(!dir.matches(APP, APP));
        let page = dir.guild_page(None).await.unwrap();
        assert_eq!(dir.guild_page(Some(G)).await.unwrap()[0].id, H);
        assert_eq!(page, [dir.guild(G).await.unwrap()]);
        assert_eq!(page[0].icon.as_deref(), Some("a_01"));
        let channels = dir.channels(G).await.unwrap();
        assert_eq!(channels, [dir.channel(G, CH).await.unwrap()]);
        assert!(channels[0].channel.requires_tag);
        assert_eq!(channels[0].channel.tags[0].id, T);
        let permissions = dir.permissions(G).await.unwrap();
        assert_eq!(permissions.server(), 3072 | (1 << 70));
        assert_eq!(
            permissions.effective(&channels[0]),
            Ok(permissions.server())
        );
        assert_eq!(dir.guild(H).await, Err(Error::WrongDestination));
        assert_eq!(dir.channel(H, CH).await, Err(Error::WrongDestination));
        task.join().unwrap();
        for bad in ["", "not-an-id", "../@me", "200000000000000001?limit=500"] {
            assert_eq!(dir.guild(bad).await, Err(Error::WrongDestination));
            assert_eq!(dir.channels(bad).await, Err(Error::WrongDestination));
            assert_eq!(dir.channel(G, bad).await, Err(Error::WrongDestination));
            assert_eq!(dir.roles(bad).await, Err(Error::WrongDestination));
            assert_eq!(
                dir.guild_page(Some(bad)).await,
                Err(Error::WrongDestination)
            );
        }
    })
}

#[test]
fn restricts_invitation_to_the_reviewed_server() {
    let url = invite(APP, Some(G), 1 << 80).unwrap();
    let target = url::Url::parse(&url).unwrap();
    assert_eq!(target.origin().ascii_serialization(), "https://discord.com");
    assert_eq!(target.path(), "/oauth2/authorize");
    let pairs: std::collections::BTreeMap<_, _> = target.query_pairs().collect();
    assert_eq!(pairs["guild_id"], G);
    assert_eq!(pairs["disable_guild_select"], "true");
    assert_eq!(pairs["client_id"], APP);
    assert_eq!(pairs["scope"], "bot applications.commands");
    assert_eq!(pairs["integration_type"], "0");
    assert_eq!(pairs["permissions"], (1u128 << 80).to_string());
    assert!(!invite(APP, None, 0).unwrap().contains("guild"));
    assert_eq!(invite(APP, Some("/?"), 0), Err(Error::WrongDestination));
    assert_eq!(invite("", None, 0), Err(Error::WrongDestination));
}

#[test]
fn rejects_unverified_bot_or_application_and_echoed_credentials() {
    run(async {
        for invalid in [
            "",
            "short",
            "synthetic_credential_for_loopback_00\nnext",
            &"a".repeat(501),
        ] {
            assert!(matches!(
                Transport::new(invalid),
                Err(Error::InvalidCredential)
            ));
        }
        let mut stale = app();
        stale["bot"]["id"] = json!(A);
        let mut other = me();
        other["bot"] = json!(false);
        let mut echo = me();
        echo["username"] = json!(format!("name {TOKEN}"));
        for (rows, error) in [
            (
                vec![("/users/@me".into(), ok(other))],
                Error::InvalidCredential,
            ),
            (
                vec![("/users/@me".into(), ok(echo))],
                Error::InvalidResponse,
            ),
            (
                vec![
                    ("/users/@me".into(), ok(me())),
                    ("/applications/@me".into(), ok(stale)),
                ],
                Error::WrongDestination,
            ),
        ] {
            let (transport, task) = start(rows);
            assert_eq!(Directory::authenticate(transport).await.err(), Some(error));
            task.join().unwrap()
        }
    })
}

#[test]
fn handles_rate_limits_redirects_and_truncated_or_oversized_responses() {
    run(async {
        let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n";
        let large = "X".repeat(OBJECT + 1);
        for (reply, error) in [
            (
                format!(
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\n\r\n{TOKEN}",
                    TOKEN.len()
                ),
                Error::InvalidCredential,
            ),
            (
                "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n".into(),
                Error::InvalidCredential,
            ),
            (
                "HTTP/1.1 429 Slow\r\nRetry-After: 1.2\r\nContent-Length: 0\r\n\r\n".into(),
                Error::RateLimited {
                    retry_after_seconds: 2,
                },
            ),
            (
                "HTTP/1.1 302 Found\r\nLocation: /other\r\nContent-Length: 0\r\n\r\n".into(),
                Error::Unavailable,
            ),
            (
                format!("{head}Content-Length: {}\r\n\r\n", large.len()),
                Error::InvalidResponse,
            ),
            (
                format!(
                    "{head}Transfer-Encoding: chunked\r\n\r\n{:X}\r\n{large}\r\n0\r\n\r\n",
                    large.len()
                ),
                Error::InvalidResponse,
            ),
            (
                format!("{head}Content-Length: 1\r\n\r\n["),
                Error::InvalidResponse,
            ),
        ] {
            let (transport, task) = start(vec![("/users/@me".into(), reply)]);
            let observed = Directory::authenticate(transport).await.err().unwrap();
            assert_eq!(observed, error);
            assert!(!format!("{observed:?}").contains(TOKEN));
            task.join().unwrap()
        }
    })
}

#[test]
fn guild_inventory_rejects_ambiguous_pages_and_invalid_ids() {
    assert!(parse::page(&json!([guild(G), guild(G)]), None, TOKEN).is_err());
    assert!(parse::page(&json!([guild(G)]), Some(G), TOKEN).is_err());
    let rows: Vec<_> = (0..PAGE)
        .map(|i| guild(&(780000000000000000u64 + i as u64).to_string()))
        .collect();
    assert_eq!(parse::page(&json!(rows), None, TOKEN).unwrap().len(), PAGE);
    assert!(parse::page(&json!(vec![guild(G); PAGE + 1]), None, TOKEN).is_err());
    for bad in [
        json!({"id":G,"name":"line\nbreak"}),
        json!({"id":G,"name":"/webhooks/secret"}),
        json!({"id":G,"name":"guild","icon":"../../elsewhere"}),
        json!({"id":1,"name":"guild"}),
    ] {
        assert_eq!(
            parse::page(&json!([bad]), None, TOKEN),
            Err(Error::InvalidResponse)
        )
    }
    assert!(parse::echoes(
        &json!({"x":[{"id":"12345678901234567890"}]}),
        "12345678901234567890"
    ));
}

#[test]
fn combines_role_overwrites_before_individual_bot_grants() {
    let roles = guild::roles(
        &json!([role(G, 1), role(A, 2), role(B, 4), role(H, 8)]),
        TOKEN,
    )
    .unwrap();
    let permissions = Permissions::resolve(BOT, G, &member(), &roles).unwrap();
    assert_eq!(permissions.server(), 7);
    let mut row = channel();
    let mut overrides = vec![
        bits(BOT, 1, 4, 16),
        bits(A, 0, 2, 4),
        bits(B, 0, 4, 2),
        bits(G, 0, 1, 32),
        bits(T, 1, 7, 8),
        bits(H, 0, 7, 8),
    ];
    for _ in 0..2 {
        row["permission_overwrites"] = json!(overrides);
        let channels = guild::channels(json!([row]), G, TOKEN).unwrap();
        assert_eq!(permissions.effective(&channels[0]), Ok(32 + 16 + 2));
        overrides.reverse();
    }
    row.as_object_mut().unwrap().remove("permission_overwrites");
    let channels = guild::channels(json!([row]), G, TOKEN).unwrap();
    assert_eq!(
        permissions.effective(&channels[0]),
        Err(Error::InvalidResponse)
    );
    let admin = guild::roles(&json!([role(G, 0), role(A, 8), role(B, 4)]), TOKEN).unwrap();
    let permissions = Permissions::resolve(BOT, G, &member(), &admin).unwrap();
    assert_eq!(permissions.server(), u128::MAX);
    assert_eq!(permissions.effective(&channels[0]), Ok(u128::MAX));
    row["guild_id"] = json!(H);
    let foreign = guild::channels(json!([row]), H, TOKEN).unwrap();
    assert_eq!(
        permissions.effective(&foreign[0]),
        Err(Error::WrongDestination)
    );
}

#[test]
fn refuses_foreign_partial_and_contradictory_authority() {
    let roles = guild::roles(&json!([role(G, 0), role(A, 8)]), TOKEN).unwrap();
    for member in [
        member(),
        json!({"roles":[A,A]}),
        json!({"roles":[],"user":{"id":A}}),
        json!({"roles":[],"guild_id":H}),
    ] {
        assert!(Permissions::resolve(BOT, G, &member, &roles).is_err());
    }
    for invalid in [
        json!(1),
        json!("+2"),
        json!("-1"),
        json!("1.5"),
        json!("340282366920938463463374607431768211456"),
    ] {
        assert_eq!(parse::bits(&invalid), Err(Error::InvalidResponse));
    }
    assert!(guild::roles(&json!([role(A, 8), role(A, 1)]), TOKEN).is_err());
    assert_eq!(
        guild::channels(json!([channel()]), H, TOKEN),
        Err(Error::WrongDestination)
    );
    assert!(guild::channels(json!([channel(), channel()]), G, TOKEN).is_err());
    assert!(guild::channels(json!([null]), G, TOKEN).is_err());
    for bad in [
        json!([bits(A, 1, 1, 1)]),
        json!([bits(A, 0, 1, 0), bits(A, 0, 0, 1)]),
        json!([bits(G, 1, 1, 0)]),
        json!([bits(A, 2, 1, 0)]),
        json!(false),
    ] {
        let mut v = channel();
        v["permission_overwrites"] = bad;
        assert!(guild::channels(json!([v]), G, TOKEN).is_err());
    }
}
