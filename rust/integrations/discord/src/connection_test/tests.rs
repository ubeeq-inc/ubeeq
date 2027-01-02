use super::*;
const ROOM: &str = "400000000000000000";
const THREAD: &str = "500000000000000000";
const SERVER: &str = "300000000000000000";
fn plan(kind: Format, forum: bool) -> Plan<'static> {
    Plan::new(ROOM, if forum { 15 } else { 0 }, kind, "Editor", "#sample").unwrap()
}
fn received(id: usize, channel: &str) -> Value {
    json!({"id":format!("71000000000000000{id}"),"channel_id":channel})
}

#[test]
fn all_layouts_are_closed_and_disable_mentions() {
    for (name, kind, count, files) in [
        ("text", Format::Text, 1, 0),
        ("rich", Format::Rich, 1, 0),
        ("promotional", Format::Promotion, 1, 2),
        ("four_images", Format::Gallery, 1, 4),
        ("four_works", Format::SeparateWorks, 4, 1),
    ] {
        assert_eq!(Format::parse(name), Some(kind));
        let plan = plan(kind, false);
        let mut saved = vec![];
        for i in 0..count {
            let step = plan.next(&saved).unwrap().unwrap();
            assert!(step.open_forum.is_none() && step.thread.is_none());
            assert_eq!(
                step.payload["allowed_mentions"],
                json!({"parse":[],"users":[],"roles":[],"replied_user":false})
            );
            assert_eq!(step.images.len(), files);
            assert_eq!(step.payload["attachments"].as_array().unwrap().len(), files);
            assert_eq!(
                step.payload["embeds"].is_array(),
                matches!(kind, Format::Promotion | Format::Rich)
            );
            if kind == Format::Promotion {
                assert_eq!(
                    step.payload["components"][0]["components"]
                        .as_array()
                        .unwrap()
                        .len(),
                    2
                );
                assert_eq!(
                    step.payload["embeds"][0]["image"]["url"],
                    "attachment://test-sample-1.png"
                );
            }
            if kind == Format::SeparateWorks {
                assert_eq!(step.images[0].label, format!("TEST WORK {} / 4", i + 1));
                assert_eq!(
                    step.images[0].filename,
                    format!("test-sample-{}.png", i + 1)
                );
            }
            let receipt = plan.observe(&saved, &received(i, ROOM), None).unwrap();
            saved.push(receipt);
        }
        assert!(plan.next(&saved).unwrap().is_none());
        let response = plan.result(&saved, Some(SERVER)).unwrap();
        assert_eq!(response["messageCount"], count);
        assert_eq!(
            response["remoteUrl"],
            format!(
                "https://discord.com/channels/{SERVER}/{ROOM}/{}",
                saved[0].message
            )
        );
        assert_eq!(
            response.get("workCount").is_some(),
            matches!(kind, Format::Gallery | Format::SeparateWorks)
        );
        assert!(
            plan.result(&saved, None)
                .unwrap()
                .get("remoteUrl")
                .is_none()
        );
        assert!(plan.observe(&saved, &received(5, ROOM), None).is_err());
    }
}

#[test]
fn one_thread_survives_restart_and_bad_followup() {
    let mut saved = vec![];
    for n in 0..4 {
        let resumed = plan(Format::SeparateWorks, true);
        let batch = resumed.next(&saved).unwrap().unwrap();
        assert_eq!(batch.open_forum.is_some(), n == 0);
        assert_eq!(batch.thread.as_deref(), (n > 0).then_some(THREAD));
        assert_eq!(resumed.result(&saved, None), Err(Error::InvalidHistory));
        if n == 2 {
            for wrong in [
                received(0, THREAD),
                received(2, ROOM),
                json!({}),
                json!({"id":42,"channel_id":THREAD}),
            ] {
                assert_eq!(
                    resumed.observe(&saved, &wrong, None),
                    Err(Error::Unconfirmed)
                );
            }
            assert_eq!(
                resumed.observe(&saved, &received(2, THREAD), Some(THREAD)),
                Err(Error::Unconfirmed)
            );
        }
        let next = resumed
            .observe(&saved, &received(n, THREAD), (n == 0).then_some(THREAD))
            .unwrap();
        saved.push(next);
    }
    let p = plan(Format::SeparateWorks, true);
    assert_eq!(
        p.result(&saved, Some(SERVER)).unwrap()["remoteUrl"],
        format!("https://discord.com/channels/{SERVER}/{THREAD}")
    );
    saved[1].thread = Some("550000000000000000".into());
    assert!(p.next(&saved).is_err());
}

#[test]
fn unverified_targets_or_inconsistent_history_never_produce_a_step() {
    assert!(Format::parse("other").is_none());
    for (channel, kind, label, tag) in [
        ("x", 0, "Test", "#test"),
        (ROOM, 2, "Test", "#test"),
        (ROOM, 0, "@everyone", "#test"),
        (ROOM, 0, "Test", "<tag>"),
        (ROOM, 0, "Test", "é"),
    ] {
        assert!(Plan::new(channel, kind, Format::Rich, label, tag).is_err());
    }
    let forum = plan(Format::SeparateWorks, true);
    for (target, thread) in [
        (ROOM, None),
        (ROOM, Some(ROOM)),
        (THREAD, Some(ROOM)),
        (ROOM, Some(THREAD)),
    ] {
        assert_eq!(
            forum.observe(&[], &received(1, target), thread),
            Err(Error::Unconfirmed)
        );
    }
    let first = forum
        .observe(&[], &received(1, THREAD), Some(THREAD))
        .unwrap();
    assert!(
        plan(Format::SeparateWorks, false)
            .next(std::slice::from_ref(&first))
            .is_err()
    );
    assert!(forum.next(&[first.clone(), first]).is_err());
}
