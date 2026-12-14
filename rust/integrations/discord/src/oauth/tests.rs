use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

#[test]
fn exchange_and_validate_guild() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _entered = rt.enter();
    let mut client = Client::new("12", "secret", "https://local.test/d", "30", "bot").unwrap();
    client.bot.base = format!("http://{}/api/v10", listener.local_addr().unwrap());
    let links = client.urls("a.b", true);
    assert_eq!(
        links["authorizationUrl"],
        "https://discord.com/oauth2/authorize?client_id=12&redirect_uri=https%3A%2F%2Flocal.test%2Fd&response_type=code&scope=identify+guilds&state=a.b"
    );
    assert_eq!(
        links["installUrl"],
        "https://discord.com/oauth2/authorize?client_id=12&scope=bot&permissions=268435456"
    );
    let server = std::thread::spawn(move || {
        let check = |path: &str, authorization: &str, body: Value| {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut raw = Vec::new();
            while !raw.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                stream.read_exact(&mut b).unwrap();
                raw.push(b[0]);
            }
            let headers = String::from_utf8(raw).unwrap();
            let method = if path == "oauth2/token" {
                "POST"
            } else {
                "GET"
            };
            assert!(headers.starts_with(&format!("{method} /api/v10/{path} HTTP/1.1")));
            assert!(headers.contains(&format!("authorization: {authorization}\r\n")));
            if method == "POST" {
                let expected=b"grant_type=authorization_code&code=a%26b&redirect_uri=https%3A%2F%2Flocal.test%2Fd";
                let mut payload = vec![0; expected.len()];
                stream.read_exact(&mut payload).unwrap();
                assert_eq!(payload, expected);
            }
            let data = body.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{data}",
                data.len()
            )
            .unwrap();
        };
        check(
            "oauth2/token",
            "Basic MTI6c2VjcmV0",
            json!({"access_token":"session","token_type":"Bearer"}),
        );
        check("users/@me", "Bearer session", json!({"id":"111"}));
        let page: Vec<_> = (1..=200)
            .map(|i| json!({"id":i.to_string(),"name":"hidden","permissions":"0"}))
            .collect();
        check("users/@me/guilds?limit=200", "Bearer session", json!(page));
        let allowed = json!([{"id":"201","name":"Server","permissions":"32"}]);
        check(
            "users/@me/guilds?limit=200&after=200",
            "Bearer session",
            allowed.clone(),
        );
        check(
            "users/@me/guilds?limit=200",
            "Bearer session",
            json!([{"id":"201","permissions":"0"}]),
        );
        for id in ["202", "201"] {
            check(
                "users/@me/guilds?limit=200",
                "Bearer session",
                allowed.clone(),
            );
            check(
                "guilds/201/roles",
                "Bot bot",
                json!([{"id":"20","position":1,"managed":false,"name":"Reader"},{"id":"30","position":2,"managed":true,"permissions":"8"}]),
            );
            check("guilds/201/members/30", "Bot bot", json!({"roles":["30"]}));
            check("invites/abc", "Bot bot", json!({"guild":{"id":id}}));
        }
    });
    rt.block_on(async {
        let identity = client.exchange("a&b").await.unwrap();
        assert_eq!(identity.user_id, "111");
        let access = &identity.access_token;
        assert_eq!(
            client.guilds(access).await.unwrap(),
            vec![json!({"id":"201","name":"Server"})]
        );
        assert_eq!(
            client.roles(access, "201").await,
            Err((403, "discord_server_management_required"))
        );
        let guild = Guild::parse(
            &json!({"guildId":"201","roleIds":["20"],"inviteUrl":"https://discord.com/invite/abc"}),
        )
        .unwrap();
        assert_eq!(
            client.validate(access, &guild).await,
            Err((400, "discord_invite_server_mismatch"))
        );
        assert_eq!(
            client.validate(access, &guild).await.unwrap(),
            vec![json!({"id":"20","name":"Reader"})]
        );
    });
    server.join().unwrap();
}
