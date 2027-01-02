use super::*;
use crate::server::edit::{DeliveryError, Kind, ReviewError, Visibility};
use wire::{Step, exchange};

fn root() -> String {
    format!("/guilds/{G}")
}
fn path() -> String {
    format!("/channels/{CH}")
}
fn check(v: &Value) -> Channel {
    Channel::read(v, G, CH, TOKEN).unwrap()
}
fn server(rows: Vec<Step>) -> (Transport<'static>, std::thread::JoinHandle<()>) {
    let mut steps: Vec<_> = ready()
        .into_iter()
        .map(|(path, reply)| Step::read(path, reply))
        .collect();
    steps.extend(rows);
    exchange(steps)
}
fn guild_read() -> Step {
    Step::read(root(), ok(guild(G)))
}
fn roles_read() -> Step {
    Step::read(
        format!("{}/roles", root()),
        ok(json!([role(G, 0), role(A, 0), role(B, 8)])),
    )
}
fn create(reply: String) -> Step {
    Step {
        method: "POST",
        path: format!("{}/channels", root()),
        body: Some(json!({"name":"Forum","type":15,"permission_overwrites":[]})),
        reply,
    }
}
fn observe() -> Step {
    Step::read(path(), ok(channel()))
}

#[test]
fn writes_restricted_channels_and_keeps_unrelated_permission_bits() {
    run(async {
        let access = json!([
            bits(G, 0, 1024, 0),
            bits(A, 0, 0, 1024),
            bits(BOT, 1, 0, 1024)
        ]);
        let mut forum = channel();
        forum["permission_overwrites"] = access.clone();
        forum["topic"] = json!("Keep critique here");
        let mut add = create(ok(forum.clone()));
        add.body = Some(
            json!({"name":"Forum","type":15,"topic":"Keep critique here","permission_overwrites":access}),
        );
        let mut prior = channel();
        prior["permission_overwrites"] = json!([
            bits(B, 0, 0, 3072),
            bits(A, 0, 1024, 0),
            bits(T, 1, 4096, 1024)
        ]);
        let mut expected = prior.clone();
        let saved = json!([
            bits(B, 0, 0, 2048),
            bits(A, 0, 0, 1024),
            bits(T, 1, 4096, 0),
            bits(G, 0, 1024, 0),
            bits(BOT, 1, 0, 1024)
        ]);
        expected["permission_overwrites"] = saved.clone();
        expected["permission_overwrites"]
            .as_array_mut()
            .unwrap()
            .reverse();
        let update = Step {
            method: "PATCH",
            path: path(),
            body: Some(json!({"permission_overwrites":saved})),
            reply: ok(expected.clone()),
        };
        let mut default = prior.clone();
        // Discord returned the previous list in reverse order. Preserve the
        // order of the current observation and every non-view bit.
        let public = json!([bits(T, 1, 4096, 0), bits(B, 0, 0, 2048)]);
        default["permission_overwrites"] = public.clone();
        let reset = Step {
            method: "PATCH",
            path: path(),
            body: Some(json!({"permission_overwrites":public})),
            reply: ok(default.clone()),
        };
        let (transport, listener) = server(vec![
            guild_read(),
            roles_read(),
            add,
            Step::read(path(), ok(prior.clone())),
            roles_read(),
            update,
            Step::read(path(), ok(expected.clone())),
            reset,
        ]);
        let client = Directory::authenticate(transport).await.unwrap();
        let roles = vec![A.to_owned()];
        let selected = Visibility::Restricted(&roles);
        let new = client
            .prepare_create(
                G,
                "Forum",
                Kind::Forum,
                Some("Keep critique here"),
                selected,
            )
            .await
            .unwrap();
        assert_eq!(new.execute().await.unwrap(), check(&forum));
        let edit = client
            .prepare_update(&check(&prior), None, Some(selected))
            .await
            .unwrap();
        assert_eq!(edit.execute().await.unwrap(), check(&expected));
        let reset = client
            .prepare_update(&check(&expected), None, Some(Visibility::ServerDefault))
            .await
            .unwrap();
        assert_eq!(reset.execute().await.unwrap(), check(&default));
        listener.join().unwrap();
    });
}
#[test]
fn name_only_and_removal_are_bound_to_the_exact_observation() {
    run(async {
        let mut next = channel();
        next["name"] = json!("New name");
        let edit = Step {
            method: "PATCH",
            path: path(),
            body: Some(json!({"name":"New name"})),
            reply: ok(next.clone()),
        };
        let remove = Step {
            method: "DELETE",
            path: path(),
            body: None,
            reply: ok(next.clone()),
        };
        let (transport, listener) = server(vec![
            observe(),
            edit,
            Step::read(path(), ok(next.clone())),
            Step::read(path(), ok(next.clone())),
            remove,
        ]);
        let client = Directory::authenticate(transport).await.unwrap();
        let old = check(&channel());
        let result = client
            .prepare_update(&old, Some("New name"), None)
            .await
            .unwrap()
            .execute()
            .await
            .unwrap();
        assert_eq!(result, check(&next));
        assert!(matches!(
            client.prepare_delete(&old).await,
            Err(ReviewError::Changed)
        ));
        assert_eq!(
            client
                .prepare_delete(&result)
                .await
                .unwrap()
                .execute()
                .await
                .unwrap(),
            result
        );
        listener.join().unwrap();
    });
}
#[test]
fn refuses_to_confirm_a_rename_that_changed_visibility_or_a_different_removal() {
    run(async {
        let mut renamed = channel();
        renamed["name"] = json!("New");
        renamed["permission_overwrites"] = json!([bits(A, 0, 0, 1024)]);
        let mut different = channel();
        different["id"] = json!(T);
        let (transport, listener) = server(vec![
            observe(),
            Step {
                method: "PATCH",
                path: path(),
                body: Some(json!({"name":"New"})),
                reply: ok(renamed),
            },
            observe(),
            Step {
                method: "DELETE",
                path: path(),
                body: None,
                reply: ok(different),
            },
        ]);
        let client = Directory::authenticate(transport).await.unwrap();
        let old = check(&channel());
        assert_eq!(
            client
                .prepare_update(&old, Some("New"), None)
                .await
                .unwrap()
                .execute()
                .await,
            Err(DeliveryError::Unconfirmed {
                channel_id: Some(CH.into())
            })
        );
        assert_eq!(
            client.prepare_delete(&old).await.unwrap().execute().await,
            Err(DeliveryError::Unconfirmed { channel_id: None })
        );
        listener.join().unwrap();
    });
}
#[test]
fn malformed_or_unverified_input_never_reaches_a_mutation() {
    run(async {
        let mut missing = channel();
        missing
            .as_object_mut()
            .unwrap()
            .remove("permission_overwrites");
        let mut managed = role(A, 0);
        managed["managed"] = json!(true);
        let (transport, listener) = server(vec![
            guild_read(),
            roles_read(),
            guild_read(),
            Step::read(format!("{}/roles", root()), ok(json!([managed]))),
            guild_read(),
            observe(),
            Step::read(path(), ok(missing.clone())),
        ]);
        let client = Directory::authenticate(transport).await.unwrap();
        for name in ["", TOKEN, "bot\rname", "/webhooks/secret", &"a".repeat(101)] {
            assert!(matches!(
                client
                    .prepare_create(G, name, Kind::Text, None, Visibility::ServerDefault)
                    .await,
                Err(ReviewError::Invalid)
            ));
        }
        assert!(matches!(
            client
                .prepare_create(
                    G,
                    "Voice",
                    Kind::Voice,
                    Some("Private"),
                    Visibility::ServerDefault
                )
                .await,
            Err(ReviewError::Invalid)
        ));
        assert!(matches!(
            client
                .prepare_create("../", "Voice", Kind::Voice, None, Visibility::ServerDefault)
                .await,
            Err(ReviewError::Invalid)
        ));
        for roles in [vec![B.into()], vec![A.into()], vec![A.into(), A.into()]] {
            assert!(matches!(
                client
                    .prepare_create(G, "Plan", Kind::Text, None, Visibility::Restricted(&roles))
                    .await,
                Err(ReviewError::Invalid)
            ));
        }
        let mut stale = check(&channel());
        stale.overwrites.push(Overwrite {
            id: A.into(),
            member: false,
            allow: 1024,
            deny: 0,
        });
        assert!(matches!(
            client.prepare_update(&stale, Some("Plan"), None).await,
            Err(ReviewError::Changed)
        ));
        assert!(matches!(
            client.prepare_delete(&check(&channel())).await,
            Err(ReviewError::Changed)
        ));
        assert!(matches!(
            client.prepare_delete(&check(&missing)).await,
            Err(ReviewError::Invalid)
        ));
        listener.join().unwrap();
    });
}
fn response(status: &str, body: &str, headers: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Connection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}
#[test]
fn unconfirmed_create_is_never_retried_or_redirected() {
    run(async {
        let mut wrong = channel();
        wrong["guild_id"] = json!(H);
        let mut changed = channel();
        changed["name"] = json!("Different");
        let mut leak = channel();
        leak["unknown"] = json!(TOKEN);
        for (reply, id) in [
            (String::new(), None),
            (response("503 Service Unavailable", "", ""), None),
            (response("200 OK", "{", ""), None),
            (response("200 OK", &"x".repeat(OBJECT + 1), ""), None),
            (
                response(
                    "307 Temporary Redirect",
                    "",
                    "Location: /should-never-run\r\n",
                ),
                None,
            ),
            (ok(wrong), None),
            (ok(leak), None),
            (ok(changed), Some(CH.to_owned())),
        ] {
            let (transport, listener) = server(vec![guild_read(), create(reply), guild_read()]);
            let client = Directory::authenticate(transport).await.unwrap();
            let cmd = client
                .prepare_create(G, "Forum", Kind::Forum, None, Visibility::ServerDefault)
                .await
                .unwrap();
            assert_eq!(
                cmd.execute().await,
                Err(DeliveryError::Unconfirmed { channel_id: id })
            );
            client.guild(G).await.unwrap();
            listener.join().unwrap();
        }
    });
}
#[test]
fn distinguishes_explicit_rejection_and_rate_limits_from_missing_receipts() {
    run(async {
        for (status, want) in [
            ("400 Bad Request", DeliveryError::Rejected),
            ("401 Unauthorized", DeliveryError::InvalidCredential),
            ("403 Forbidden", DeliveryError::Denied),
            ("404 Not Found", DeliveryError::NotFound),
            (
                "429 Too Many Requests",
                DeliveryError::RateLimited {
                    retry_after_seconds: Some(8),
                },
            ),
        ] {
            let reply = response(status, r#"{"retry_after":7.25}"#, "Retry-After: 5\r\n");
            let (transport, listener) = server(vec![guild_read(), create(reply)]);
            let client = Directory::authenticate(transport).await.unwrap();
            let cmd = client
                .prepare_create(G, "Forum", Kind::Forum, None, Visibility::ServerDefault)
                .await
                .unwrap();
            assert_eq!(cmd.execute().await, Err(want));
            listener.join().unwrap();
        }
    });
}
