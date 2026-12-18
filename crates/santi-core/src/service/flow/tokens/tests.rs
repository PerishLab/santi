#[path = "excess.rs"]
mod excess;

use super::*;
use crate::thinking::{Round, Usage};
use serde_json::json;

fn window() -> Window {
    Window {
        provider: "gateway".into(),
        access: "direct".into(),
        model: "model".into(),
        mode: budget::Mode::Enforce,
        capacity: 200_000,
        output: 12_000,
        safety: 4_000,
        remind: 150_000,
        prepare: 170_000,
        maintain: 180_000,
    }
}

#[test]
fn thresholds() {
    let mut w = window();
    for (input, expected) in [
        (149_999, Stage::Continue),
        (150_000, Stage::Remind),
        (169_999, Stage::Remind),
        (170_000, Stage::Prepare),
        (179_999, Stage::Prepare),
        (180_000, Stage::Maintain),
        (184_000, Stage::Maintain),
        (184_001, Stage::Refuse),
    ] {
        assert_eq!(stage(&w, input), expected);
    }
    w.capacity = 32_000;
    assert_eq!(stage(&w, 16_000), Stage::Maintain);
    assert_eq!(stage(&w, 16_001), Stage::Refuse);
}

fn report(input: u64, cached: u64) -> Round {
    Round {
        usage: Some(Usage {
            input: Some(input),
            cached: Some(cached),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[test]
fn calibration() {
    let w = window();
    let body = json!({"instructions":"revision A","tools":[{"schema":"工具".repeat(2000)}],
        "messages":[{"content":"fn main() {} 中文"},{"content":"budget 000"}]});
    let mut first = measure(
        ("source", &w, b"route"),
        Some(body.clone()),
        None,
        (true, Offer::Other, None),
    );
    assert_eq!(first.tokens.basis, "cold");
    assert_eq!(
        first.tokens.estimate,
        serde_json::to_vec(&body).unwrap().len() as u64
    );
    first.sample.input = observed(&first.tokens, &report(4924, 4400));
    let probe = |body, key| {
        measure(
            ("source", &w, key),
            Some(body),
            Some(&first.sample),
            (true, Offer::Other, None),
        )
        .tokens
    };
    let mut next = body.clone();
    next["messages"] =
        json!([{"content":"fn main() {} 中文"},{"output":"新消息"},{"content":"budget 001"}]);
    let t = probe(next.clone(), b"route");
    assert_eq!(t.estimate, 4924 + t.bytes - first.tokens.bytes);
    assert_eq!(t.previous, Some(4924));
    assert_eq!(observed(&t, &report(8925, 0)), Err("usage_jump"));
    assert_eq!(
        observed(
            &Tokens {
                previous: Some(9480),
                ..t.clone()
            },
            &report(5902, 0)
        ),
        Err("usage_jump")
    );
    assert_eq!(
        observed(&t, &report(4930, 4930)),
        Ok(Report {
            input: 4930,
            excess: None
        })
    );
    for (field, value) in [
        ("instructions", json!("revision B")),
        ("tools", json!([])),
        (
            "messages",
            json!([{"content":"compact"},{"content":"budget 003"}]),
        ),
    ] {
        let mut changed = next.clone();
        changed[field] = value;
        assert_eq!(probe(changed, b"route").basis, "projection_changed");
    }
    assert_eq!(
        probe(next.clone(), b"alternate").basis,
        "projection_changed"
    );
    next["messages"][1]["output"] = json!("x".repeat(178_000));
    assert_eq!(probe(next, b"route").stage, Stage::Maintain);
}

#[test]
fn fallback() {
    let w = window();
    let body = json!({"input":["x".repeat(10000)]});
    let mut first = measure(
        ("source", &w, b"route"),
        Some(body.clone()),
        None,
        (false, Offer::Other, None),
    );
    for round in [
        Round::default(),
        report(0, 0),
        report(1, 0),
        report(2500, 2501),
        report(14000, 14001),
        Round {
            incomplete: Some("length".into()),
            ..report(14000, 0)
        },
        Round {
            code: Some(500),
            ..report(14000, 0)
        },
        Round {
            model: Some("another".into()),
            ..report(14000, 0)
        },
        Round {
            usage: Some(serde_json::from_value(json!({"cached":400})).unwrap()),
            ..Default::default()
        },
    ] {
        first.sample.input = observed(&first.tokens, &round);
        assert!(first.sample.input.is_err());
        let t = measure(
            ("source", &w, b"route"),
            Some(body.clone()),
            Some(&first.sample),
            (false, Offer::Other, None),
        )
        .tokens;
        assert_eq!(t.estimate, t.bytes);
        assert_eq!(t.previous, None);
    }
    assert_eq!(
        measure(
            ("source", &w, b"route"),
            None,
            None,
            (false, Offer::Other, None)
        )
        .tokens
        .stage,
        Stage::Refuse
    );
}

#[test]
fn transition() {
    let w = window();
    let base = json!({"model":"wire","instructions":"material A","input":[{"content":"中".repeat(1500)}],"effort":"medium"});
    let mut ordinary = base.clone();
    ordinary["tools"] = json!([{"name":"shell","schema":"x".repeat(5000)}]);
    ordinary["input"]
        .as_array_mut()
        .unwrap()
        .push(json!("budget 001"));
    let mut prior = measure(
        ("source", &w, b"route"),
        Some(ordinary),
        None,
        (true, Offer::Ordinary, None),
    );
    prior.sample.input = observed(&prior.tokens, &report(3100, 1000));

    let mut current = base.clone();
    current["input"].as_array_mut().unwrap().extend([
        json!({"output":"y".repeat(500)}),
        json!("compact now"),
        json!("budget 002"),
    ]);
    current["tools"] = json!([{"name":"compact","schema":"z".repeat(300)}]);
    let probe = |body, key, offer| {
        measure(
            ("source", &w, key),
            Some(body),
            Some(&prior.sample),
            (true, offer, None),
        )
        .tokens
    };
    let tokens = probe(current.clone(), b"route", Offer::Maintenance);
    let delta =
        serde_json::to_vec(&current).unwrap().len() - serde_json::to_vec(&base).unwrap().len();
    assert!(tokens.bytes < prior.tokens.bytes);
    assert_eq!(tokens.basis, "reported_input_plus_maintenance");
    assert_eq!(tokens.delta, Some(delta as u64));
    assert_eq!(tokens.estimate, 3100 + delta as u64);

    for t in [
        probe(current.clone(), b"other", Offer::Maintenance),
        probe(current.clone(), b"route", Offer::Other),
        probe(current.clone(), b"route", Offer::Ordinary),
    ] {
        assert_eq!(t.basis, "projection_changed");
        assert_eq!(t.estimate, t.bytes);
    }
    for (field, change) in [
        ("instructions", json!("material B")),
        ("effort", json!("high")),
        ("input", json!(["rewritten", "budget 003"])),
        ("tools", json!([])),
    ] {
        let mut changed = current.clone();
        changed[field] = change;
        let t = probe(changed, b"route", Offer::Maintenance);
        assert_eq!(t.basis, "projection_changed");
        assert_eq!(t.estimate, t.bytes);
    }
    prior.sample.input = Err("missing_input");
    let t = measure(
        ("source", &w, b"route"),
        Some(current),
        Some(&prior.sample),
        (true, Offer::Maintenance, None),
    )
    .tokens;
    assert_eq!(t.estimate, t.bytes);
    assert_eq!(t.basis, "missing_input");
}

#[test]
fn settlement() {
    let w = window();
    let detail = json!({"role":"system","content":"compact"});
    let base = json!({"model":"wire","messages":[{"role":"system","content":"material".repeat(500)}],"tools":[{"name":"compact"}]});
    let mut first = base.clone();
    first["messages"]
        .as_array_mut()
        .unwrap()
        .extend([detail.clone(), json!("budget")]);
    let mut prior = measure(
        ("source", &w, b"route"),
        Some(first),
        None,
        (true, Offer::Maintenance, Some(("turn", "compact"))),
    );
    prior.sample.input = observed(&prior.tokens, &report(1500, 0));
    let mut current = base.clone();
    current["messages"].as_array_mut().unwrap().extend([
        json!({"role":"assistant","content":"ok"}),
        detail,
        json!("budget"),
    ]);
    let probe = |body, tail| {
        measure(
            ("source", &w, b"route"),
            Some(body),
            Some(&prior.sample),
            (true, Offer::Maintenance, tail),
        )
        .tokens
    };
    let tail = Some(("turn", "compact"));
    let t = probe(current.clone(), tail);
    let delta = t.bytes - serde_json::to_vec(&base).unwrap().len() as u64;
    assert_eq!(t.estimate, 1500 + delta);
    let mut changed = current.clone();
    changed["messages"][0]["content"] = json!("changed material");
    let mut tools = current.clone();
    tools["tools"][0]["schema"] = json!("changed");
    for t in [
        probe(changed, tail),
        probe(tools, tail),
        probe(current.clone(), None),
        probe(current.clone(), Some(("next", "compact"))),
        probe(current, Some(("turn", "different"))),
    ] {
        assert_eq!(t.basis, "projection_changed");
        assert_eq!(t.estimate, t.bytes);
    }
}
