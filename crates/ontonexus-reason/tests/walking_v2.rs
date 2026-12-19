//! Offline simulation only. The outcome applies to a review prompt, never to a patient.
use ontonexus_reason::rules::{
    evaluate, AttrFact, BusinessRule, Conclusion, Condition, Op, Operand, Side,
};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use uuid::Uuid;
fn pack() -> Value {
    serde_json::from_str(include_str!(
        "../../../examples/kangyang/review/walking-v2.json"
    ))
    .unwrap()
}
#[derive(Debug, PartialEq)]
enum State {
    Outside,
    Missing,
    Exception,
    Hold,
    Review,
}
use State::*;

fn assess(pack: &Value, r: &Value, obs: &Value, at: i64) -> State {
    let Some(start) = obs["from"].as_i64() else {
        return Missing;
    };
    let Some(end) = obs["until"].as_i64() else {
        return Missing;
    };
    if start >= end {
        return Missing;
    }
    if !(start..end).contains(&at) {
        return Outside;
    }
    let Some(window) = obs["window"].as_str() else {
        return Missing;
    };
    if window != r["window"] {
        return Outside;
    }
    let Some(age) = obs["age"].as_u64().filter(|x| *x > 0 && *x <= 120) else {
        return Missing;
    };
    if age < pack["minimum_age"].as_u64().unwrap() {
        return Outside;
    }
    let mut facts = vec![];
    let mut spans = HashMap::new();
    let mut conditions = vec![];
    let mut incomplete = false;
    for (i, (name, expected)) in r["when"].as_object().unwrap().iter().enumerate() {
        let Some(value) = obs[name].as_str().filter(|v| !matches!(*v, "" | "unknown")) else {
            incomplete = true;
            continue;
        };
        let predicate = Uuid::from_u128(100 + i as u128);
        let id = Uuid::from_u128(200 + i as u128);
        conditions.push(Condition {
            group: 0,
            side: Side::X,
            predicate,
            op: Op::In,
            operand: Operand::Set(vec![expected.as_str().unwrap().to_owned()]),
        });
        facts.push(AttrFact {
            id,
            subject: Uuid::from_u128(1),
            predicate,
            value: json!(value),
        });
        spans.insert(id, (Some(start), Some(end)));
    }
    if conditions.is_empty() {
        return Missing;
    }
    let rule = BusinessRule {
        id: Uuid::from_u128(2),
        join_predicate: None,
        conditions,
        conclusion: Conclusion::Typing {
            class: r["action"].as_str().unwrap().into(),
        },
    };
    let (hits, report) = evaluate(&[rule], &facts, &spans, &[]);
    if report.capped != 0 {
        return Missing;
    }
    if hits.is_empty() {
        return Outside;
    }
    assert_eq!(hits[0].premises.len(), facts.len());
    // Explicit exceptions always stop automated handling. Unknown never means absent.
    for (name, blocked) in r["unless"].as_object().unwrap() {
        if obs[name] == *blocked {
            return Exception;
        }
        if obs[name] != "no" {
            incomplete = true;
        }
    }
    if incomplete {
        return Missing;
    }
    if r["action"] == "hold" {
        Hold
    } else {
        Review
    }
}

#[test]
fn review_lineage_and_boundaries() {
    let p = pack();
    assert_eq!(p["scope"], "offline_review_only");
    assert_eq!(p["review"], "simulated");
    let pins: Value = serde_json::from_str(include_str!("rehab/sources.json")).unwrap();
    let mut ids = BTreeSet::new();
    for r in p["rules"].as_array().unwrap() {
        let id = r["id"].as_str().unwrap();
        assert!(ids.insert(id) && pins[id].is_array());
        let source = &p["sources"][r["source"].as_str().unwrap()];
        assert!(
            source[0].as_str().unwrap().starts_with("https://")
                && !source[1].as_str().unwrap().is_empty()
        );
        let mut x = r["when"].clone();
        x["age"] = json!(65);
        x["from"] = json!(3);
        x["until"] = json!(5);
        x["window"] = r["window"].clone();
        let keys = r["unless"].as_object().unwrap();
        assert!(!keys.is_empty());
        for (k, v) in keys {
            assert_eq!(v, "yes");
            x[k] = json!("no");
        }
        let want = match id {
            "KY-CONTRA-000009" | "KY-CONTRA-000063" | "KY-CONTRA-000065" => Hold,
            _ => Review,
        };
        assert_eq!(assess(&p, r, &x, 3), want);
        for t in [2, 5] {
            assert_eq!(assess(&p, r, &x, t), Outside);
        }
        for k in keys.keys() {
            let mut y = x.clone();
            y[k] = json!("yes");
            assert_eq!(assess(&p, r, &y, 3), Exception);
            y[k] = Value::Null;
            assert_eq!(assess(&p, r, &y, 3), Missing);
        }
        for k in r["when"].as_object().unwrap().keys() {
            let mut y = x.clone();
            y[k] = Value::Null;
            assert_eq!(assess(&p, r, &y, 3), Missing);
            y[k] = json!("other");
            assert_eq!(assess(&p, r, &y, 3), Outside);
        }
        x["age"] = json!(64);
        assert_eq!(assess(&p, r, &x, 3), Outside);
        x["age"] = json!(81);
        x["window"] = json!("old");
        assert_eq!(assess(&p, r, &x, 3), Outside);
    }
    assert_eq!(ids.len(), 8);
}

#[path = "rehab/new_cases.rs"]
mod new_cases;
