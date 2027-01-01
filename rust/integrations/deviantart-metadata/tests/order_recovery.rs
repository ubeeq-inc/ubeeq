use serde_json::{Value, json};
use ubeeq_deviantart_metadata::order::{Checkpoint, Kind, Next, ordered_gallery};

fn strings(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|s| s.to_string()).collect()
}
fn resume(state: &Checkpoint, ids: &[String]) -> Checkpoint {
    Checkpoint::resume(&json!(state), ids).unwrap()
}
fn simulate(current: Vec<String>, ids: &[String], width: usize) -> (Vec<String>, usize) {
    let mut actual = current;
    let mut cp = Checkpoint::start(ids.to_owned()).unwrap();
    let mut issued = 0;
    for _ in 0..200 {
        cp = resume(&cp, ids);
        match cp.next_action().unwrap() {
            Next::Read { cursor } => {
                let start = cursor.map(|c| c.parse::<usize>().unwrap()).unwrap_or(0);
                let end = (start + width).min(actual.len());
                cp = cp
                    .page(
                        &actual[start..end],
                        (end < actual.len()).then(|| end.to_string()),
                    )
                    .unwrap();
            }
            Next::Move {
                deviation,
                position,
            } => {
                let attempt = cp.begin_move().unwrap();
                assert_eq!(attempt.movement().unwrap(), (deviation.as_str(), position));
                assert_eq!(json!(&attempt)["safe"], false);
                let from = actual
                    .iter()
                    .position(|v| v.eq_ignore_ascii_case(&deviation))
                    .unwrap();
                let item = actual.remove(from);
                actual.insert(position, item);
                issued += 1;
                cp = attempt.accepted().unwrap();
            }
            Next::Verified { moves } => {
                assert_eq!(moves, issued);
                return (actual, issued);
            }
        }
    }
    panic!("gallery did not converge");
}

fn permutations(values: &mut [String], start: usize, run: &mut impl FnMut(&[String])) {
    if start == values.len() {
        run(values);
        return;
    }
    for i in start..values.len() {
        values.swap(i, start);
        permutations(values, start + 1, run);
        values.swap(i, start);
    }
}

#[test]
fn every_permutation_keeps_unselected_slots_and_survives_restarts() {
    let mut count = 0;
    let mut requested = strings(&["a", "b", "c", "d"]);
    for mask in 0u32..(1 << 7) {
        if mask.count_ones() != 4 {
            continue;
        }
        let mut next = 0;
        let current: Vec<_> = (0..7)
            .map(|j| {
                if mask & (1 << j) == 0 {
                    format!("fixed-{j}")
                } else {
                    let v = requested[next].to_uppercase();
                    next += 1;
                    v
                }
            })
            .collect();
        permutations(&mut requested, 0, &mut |order| {
            let expected = ordered_gallery(&current, order).unwrap();
            let (actual, moves) = simulate(current.clone(), order, count % 7 + 1);
            assert_eq!(actual, expected);
            for (i, original) in current.iter().enumerate() {
                if original.starts_with("fixed") {
                    assert_eq!(&actual[i], original)
                }
            }
            assert!(moves <= 2 * order.len());
            count += 1;
        });
    }
    assert_eq!(count, 840);
}

#[test]
fn dense_prefixes_cross_unselected_members_without_cycling() {
    // The last two orders previously exhausted three moves per member.
    for (len, width, request) in [
        (5, 2, vec![3, 4, 0, 1]),
        (
            30,
            12,
            vec![
                8, 16, 4, 24, 17, 19, 13, 18, 14, 23, 21, 15, 7, 5, 2, 20, 6, 0, 1, 22, 27, 3, 11,
                9, 28, 25, 10,
            ],
        ),
        (
            37,
            8,
            vec![
                27, 2, 26, 30, 4, 23, 32, 0, 28, 35, 14, 31, 21, 36, 29, 10, 34, 17, 6, 9, 19, 33,
                24, 8, 20, 5, 1, 15, 13, 11, 18, 12, 3, 7, 16,
            ],
        ),
    ] {
        let current = (0..len).map(|x| x.to_string()).collect::<Vec<_>>();
        let ids = request.iter().map(ToString::to_string).collect::<Vec<_>>();
        let expected = ordered_gallery(&current, &ids).unwrap();
        let (actual, moves) = simulate(current, &ids, width);
        assert_eq!(actual, expected);
        assert!(moves <= ids.len() * 2);
    }
}

#[test]
fn lost_move_only_allows_verification_and_never_reissues_a_write() {
    let ids = strings(&["a", "b"]);
    let before = strings(&["b", "a", "fixed"]);
    let attempt = Checkpoint::start(ids.clone())
        .unwrap()
        .page(&before, None)
        .unwrap()
        .begin_move()
        .unwrap();
    let stored = json!(&attempt);
    assert_eq!(attempt.movement().unwrap(), ("a", 0));
    let recover = || Checkpoint::resume(&stored, &ids).unwrap();
    assert_eq!(recover().next_action(), Ok(Next::Read { cursor: None }));
    assert_eq!(
        recover().begin_move().unwrap_err().code,
        Kind::ReconciliationRequired
    );
    assert_eq!(
        recover().page(&before, None).unwrap_err().code,
        Kind::ReconciliationRequired
    );
    let page = recover().page(&strings(&["a"]), Some("1".into())).unwrap();
    let final_page = resume(&page, &ids)
        .page(&strings(&["b", "fixed"]), None)
        .unwrap();
    // Receipt remains unknown. Only the observed order can be confirmed.
    assert_eq!(
        resume(&final_page, &ids).next_action(),
        Ok(Next::Verified { moves: 0 })
    );
}

#[test]
fn five_hundred_selected_items_fit_the_order_and_checkpoint_limits() {
    let current: Vec<_> = (0..525).map(|x| format!("id{x}")).collect();
    let request: Vec<_> = current
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 21 != 0)
        .map(|(_, x)| x.to_owned())
        .rev()
        .collect();
    assert_eq!(request.len(), 500);
    let mut state = Checkpoint::start(request.clone())
        .unwrap()
        .page(&current, None)
        .unwrap();
    let mut out = current.clone();
    let mut moves = 0;
    while let Next::Move {
        deviation,
        position,
    } = state.next_action().unwrap()
    {
        moves += 1;
        assert!(moves <= 1000);
        let from = out.iter().position(|x| *x == deviation).unwrap();
        let moved = out.remove(from);
        out.insert(position, moved);
        state = state.begin_move().unwrap().accepted().unwrap();
        if moves % 4 == 0 {
            state = resume(&state, &request);
        }
    }
    assert_eq!(out, ordered_gallery(&current, &request).unwrap());
    let state = state.page(&out, None).unwrap();
    assert_eq!(state.next_action().unwrap(), Next::Verified { moves });
}

#[test]
fn changed_unselected_prefix_or_missing_members_do_not_verify() {
    let ids = strings(&["a", "b"]);
    let init = || Checkpoint::start(ids.clone()).unwrap();
    assert_eq!(
        init()
            .page(&strings(&["a", "other"]), None)
            .unwrap_err()
            .code,
        Kind::TemporarilyUnavailable
    );
    let page = init()
        .page(&strings(&["a", "still", "b"]), Some("later".into()))
        .unwrap();
    assert_eq!(page.next_action(), Ok(Next::Read { cursor: None }));
    assert_eq!(
        page.page(&strings(&["a", "changed", "b"]), None)
            .unwrap_err()
            .code,
        Kind::TemporarilyUnavailable
    );
    assert!(ordered_gallery(&strings(&["a", "A", "b"]), &ids).is_err());
    assert!(ordered_gallery(&strings(&["a", "c"]), &ids).is_err());
}

#[test]
fn invalid_and_cross_order_checkpoints_fail_closed() {
    let ids = strings(&["a", "b"]);
    let state = Checkpoint::start(ids.clone())
        .unwrap()
        .page(&strings(&["b", "x", "a"]), None)
        .unwrap();
    let saved = json!(state);
    for (key, v) in [
        ("version", json!(3)),
        ("positions", json!([1, 1])),
        ("positions", json!([-1, 0])),
        ("targetPositions", json!([0, 1])),
        ("targetPositions", json!([0, 3])),
        ("expectedHash", json!("")),
        ("total", json!(50001)),
        ("total", json!(-1)),
        ("scanPosition", json!(3)),
        ("moves", json!(900)),
        ("phase", json!("verifying")),
        ("seenCursors", json!(["loop"])),
        ("other", Value::Null),
    ] {
        let mut corrupt = saved.clone();
        corrupt[key] = v;
        assert_eq!(
            Checkpoint::resume(&corrupt, &ids).unwrap_err().code,
            Kind::ReconciliationRequired,
            "{key}"
        );
    }
    assert!(Checkpoint::resume(&saved, &strings(&["a", "c"])).is_err());
}

#[test]
fn malformed_pages_loops_and_oversize_inputs_are_rejected() {
    let init = || Checkpoint::start(strings(&["a", "b"])).unwrap();
    assert!(Checkpoint::start(strings(&["a", "A"])).is_err());
    assert!(Checkpoint::start(strings(&["a"])).is_err());
    assert!(Checkpoint::start((0..501).map(|i| i.to_string()).collect()).is_err());
    assert!(init().page(&strings(&["a", "A"]), None).is_err());
    assert!(init().page(&strings(&["a", ""]), None).is_err());
    assert!(
        init()
            .page(&strings(&["a"]), Some("loop".into()))
            .unwrap()
            .page(&[], Some("loop".into()))
            .is_err()
    );
    assert!(
        init()
            .page(&vec!["other".to_owned(); 50_001], None)
            .is_err()
    );
}
