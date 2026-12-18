use super::*;

fn append(body: &mut serde_json::Value, bytes: usize) {
    let items = body["input"].as_array_mut().unwrap();
    items.push(json!(""));
    let used = serde_json::to_vec(body).unwrap().len();
    *body["input"].as_array_mut().unwrap().last_mut().unwrap() = json!("6".repeat(bytes - used));
}

#[test]
fn replay() {
    let w = Window {
        capacity: 206_000,
        ..window()
    };
    for (initial, input, next) in [(101_061, 134_392, 195_965), (122_326, 141_015, 183_113)] {
        let mut body = json!({"input":[], "tools":[{"name":"shell"}]});
        append(&mut body, initial);
        let mut prior = measure(
            ("source", &w, b"route"),
            Some(body.clone()),
            None,
            (false, Offer::Ordinary, None),
        );
        assert_eq!(prior.tokens.estimate, initial as u64);
        prior.sample.input = observed(&prior.tokens, &report(input, input));
        append(&mut body, next);
        let probe = |body, key, offer| {
            measure(
                ("source", &w, key),
                Some(body),
                Some(&prior.sample),
                (false, offer, None),
            )
            .tokens
        };
        let t = probe(body.clone(), b"route", Offer::Ordinary);
        assert_eq!(t.bytes, next as u64);
        assert_eq!(t.estimate, input + (next - initial) as u64);
        assert_eq!(t.previous, Some(input));
        assert_eq!(t.basis, "reported_input_exceeds_bytes");
        assert_eq!(t.stage, Stage::Refuse);
        body["tools"] = json!([{"name":"compact"}]);
        let t = probe(body.clone(), b"route", Offer::Maintenance);
        assert_eq!(t.basis, "reported_input_exceeds_bytes");
        assert_eq!(t.stage, Stage::Refuse);
        assert_eq!(t.estimate, input + t.bytes - prior.sample.retained);
        assert!(t.estimate > input + t.bytes - initial as u64);
        for t in [
            probe(body.clone(), b"other", Offer::Maintenance),
            probe(json!({"input":["summary"]}), b"route", Offer::Other),
        ] {
            assert_eq!(t.basis, "projection_changed");
            assert_eq!(t.estimate, t.bytes);
            assert_eq!(t.previous, None);
        }
    }
}

#[test]
fn jump() {
    let w = window();
    let mut prior = measure(
        ("source", &w, b"route"),
        Some(json!({"input":["before"]})),
        None,
        (false, Offer::Other, None),
    );
    prior.tokens.previous = Some(12);
    prior.tokens.delta = Some(4);
    for (input, basis) in [
        (100, "reported_input_exceeds_bytes"),
        (u64::MAX, "reported_input_exceeds_capacity"),
    ] {
        prior.sample.input = observed(&prior.tokens, &report(input, 0));
        let t = measure(
            ("source", &w, b"route"),
            Some(json!({"input":["before","after"]})),
            Some(&prior.sample),
            (false, Offer::Other, None),
        )
        .tokens;
        assert_eq!(t.basis, basis);
        assert_eq!(t.estimate, input.saturating_add(8));
        assert_eq!(t.pressed(), input == u64::MAX);
    }
}
