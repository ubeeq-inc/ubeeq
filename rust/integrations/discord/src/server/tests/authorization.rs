use super::wire::{Auth, Step};
use super::*;
use crate::server::authorization::{Installed, Registration};
const CALLBACK: &str = "https://studio.invalid/return";
const SECRET: &str = "loopback_client_secret_00";
const CODE: &str = "loopback_code_01+2";
const ACCESS: &str = "loopback_access_value_00";
const STATE: &str = "loopback_state_01+2";
const HEADER: &str = "MTAwMDAwMDAwMDAwMDAwMDA0Omxvb3BiYWNrX2NsaWVudF9zZWNyZXRfMDA=";
const FORM: &str = "grant_type=authorization_code&code=loopback_code_01%2B2&redirect_uri=https%3A%2F%2Fstudio.invalid%2Freturn";
fn grant() -> Value {
    json!({"token_type":"Bearer","scope":"identify guilds bot applications.commands","access_token":ACCESS,"guild":{"id":G}})
}
fn user() -> Value {
    json!({"id":A,"bot":false})
}
fn managed() -> Value {
    json!([{"id":G,"permissions":"32"}])
}
async fn finish(
    responses: Vec<String>,
    expected: Option<&str>,
    hint: Option<&str>,
) -> Result<Installed, Error> {
    let mut rows = ready()
        .into_iter()
        .map(|(path, reply)| (Step::read(path, reply), Auth::Bot))
        .collect::<Vec<_>>();
    for (index, reply) in responses.into_iter().enumerate() {
        rows.push(match index {
            0 => (
                Step {
                    method: "POST",
                    path: "/oauth2/token".into(),
                    body: None,
                    reply,
                },
                Auth::Grant {
                    header: HEADER,
                    form: FORM,
                },
            ),
            1 => (Step::read("/users/@me".into(), reply), Auth::Bearer(ACCESS)),
            2 => (
                Step::read("/users/@me/guilds?limit=200".into(), reply),
                Auth::Bearer(ACCESS),
            ),
            3 => (Step::read(format!("/guilds/{G}"), reply), Auth::Bot),
            _ => unreachable!(),
        })
    }
    let (t, handle) = wire::authorized(rows);
    let dir = Directory::authenticate(t).await.unwrap();
    let result = Registration::new(APP, CALLBACK)
        .unwrap()
        .complete(&dir, SECRET, CODE, expected, hint)
        .await;
    handle.join().unwrap();
    result
}
#[test]
fn explicit_scopes_callback_and_repair_guild() {
    for uri in [
        "http://test.invalid/",
        "https://user:pass@studio.invalid/",
        "https://studio.invalid/x?q=x",
        "https://studio.invalid/#",
        "https://studio.invalid/a/../b",
    ] {
        assert!(Registration::new(APP, uri).is_err());
    }
    let app = Registration::new(APP, CALLBACK).unwrap();
    assert!(app.authorize(" ", None, 0, false).is_err());
    assert!(app.authorize(STATE, Some("../"), 0, false).is_err());
    for commands in [true, false] {
        let url = app
            .authorize(STATE, commands.then_some(G), 16, commands)
            .unwrap();
        let u = url::Url::parse(&url).unwrap();
        assert_eq!(u.host_str(), Some("discord.com"));
        let params = u
            .query_pairs()
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(params["client_id"], APP);
        assert_eq!(params["redirect_uri"], CALLBACK);
        assert_eq!(params["permissions"], "16");
        assert_eq!(params["state"], STATE);
        assert_eq!(params["integration_type"], "0");
        assert_eq!(params["response_type"], "code");
        assert_eq!(
            params["scope"],
            if commands {
                "identify guilds bot applications.commands"
            } else {
                "identify guilds bot"
            }
        );
        assert_eq!(params.contains_key("disable_guild_select"), commands);
        assert_eq!(
            params.get("guild_id").map(|s| s.as_ref()),
            commands.then_some(G)
        );
        assert!(!url.contains(SECRET));
    }
}
#[test]
fn separates_oauth_and_bot_credentials_and_requires_guild_administration() {
    run(async {
        for member in [
            managed(),
            json!([{"id":G,"owner":true}]),
            json!([{"id":G,"permissions":"8"}]),
        ] {
            let installed = finish(
                vec![ok(grant()), ok(user()), ok(member), ok(guild(G))],
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(installed.user_id, A);
            assert_eq!(installed.bot_user_id, BOT);
            assert_eq!(installed.guild.id, G);
            let text = format!("{installed:?}");
            for secret in [ACCESS, TOKEN, SECRET, CODE] {
                assert!(!text.contains(secret));
            }
        }
        for denied in [
            json!([]),
            json!([{"id":G,"permissions":"16"}]),
            json!([{"id":H,"owner":true}]),
            json!([{"id":G,"owner":true},{"id":G,"owner":false}]),
        ] {
            assert!(
                finish(vec![ok(grant()), ok(user()), ok(denied)], Some(G), Some(G))
                    .await
                    .is_err()
            )
        }
    });
}
#[test]
fn redirect_hints_cannot_select_an_unverified_guild() {
    run(async {
        assert_eq!(
            finish(vec![], Some(G), Some(H)).await,
            Err(Error::WrongDestination)
        );
        for pair in [(Some(H), None), (None, Some(H))] {
            assert_eq!(
                finish(vec![ok(grant())], pair.0, pair.1).await,
                Err(Error::WrongDestination)
            )
        }
        for change in [
            json!({"scope":"identify"}),
            json!({"token_type":"other"}),
            json!({"guild_id":H}),
            json!({"access_token":""}),
            json!({"guild":null}),
        ] {
            let mut response = grant();
            response
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(finish(vec![ok(response)], None, Some(G)).await.is_err());
        }
        let mut missing = grant();
        missing.as_object_mut().unwrap().remove("guild");
        assert!(finish(vec![ok(missing)], None, Some(G)).await.is_err());
        assert_eq!(
            finish(
                vec![ok(grant()), ok(user()), ok(managed()), ok(guild(H))],
                None,
                Some(G)
            )
            .await,
            Err(Error::WrongDestination)
        );
    });
}
#[test]
fn rejects_partial_and_ambiguous_replies_without_redeeming_a_code_again() {
    run(async {
        for reply in [
            "HTTP/1.1 302 Found\r\nLocation: https://wrong.invalid/\r\nContent-Length: 0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{",
            "HTTP/1.1 429 Busy\r\nRetry-After: 15\r\nContent-Length: 0\r\n\r\n",
        ] {
            assert!(finish(vec![reply.into()], None, None).await.is_err())
        }
        for account in [
            json!({"id":BOT,"bot":true}),
            json!({"id":A,"system":true}),
            json!({"id":A,"extra":ACCESS}),
        ] {
            assert!(
                finish(vec![ok(grant()), ok(account)], None, None)
                    .await
                    .is_err()
            );
        }
        for secret in [ACCESS, CODE, SECRET, TOKEN] {
            let mut row = guild(G);
            row["name"] = json!(format!("leak-{secret}"));
            assert!(
                finish(
                    vec![ok(grant()), ok(user()), ok(managed()), ok(row)],
                    None,
                    None
                )
                .await
                .is_err()
            );
        }
    });
}
