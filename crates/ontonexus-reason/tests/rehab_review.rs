//! Isolated simulated review. Context rules identify evidence for human review only.
//! The query key and held-out answers are never arguments to the rule evaluator.
use ontonexus_reason::{
    decision::{decide, Check, Finding, Verdict},
    rules::{evaluate, AttrFact, BusinessRule, Conclusion, Condition, Op, Operand, Side},
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;

const PINS: &str = include_str!("rehab/sources.json");
const RECORDS: &str = include_str!("rehab/blind.json");
const CONTEXT: [&str; 3] = [
    "aaos_discuss_wbat",
    "type2_activity_context",
    "check_tug_protocol",
];
fn uid(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
fn condition(field: u128, op: Op, operand: Operand) -> Condition {
    Condition {
        group: 0,
        side: Side::X,
        predicate: uid(field),
        op,
        operand,
    }
}
fn categorical(field: u128, value: &str) -> Condition {
    condition(field, Op::In, Operand::Set(vec![value.into()]))
}
fn context_rules() -> Vec<BusinessRule> {
    // Narrow benchmark cohort. No extrapolation to revision or pathological fractures.
    let senior = condition(1, Op::Gte, Operand::Num(65.));
    [
        vec![
            senior.clone(),
            categorical(2, "primary_fracture_fixation"),
            categorical(3, "first_postoperative_day"),
        ],
        vec![senior.clone(), categorical(4, "type2")],
        vec![senior, condition(5, Op::Gt, Operand::Num(0.))],
    ]
    .into_iter()
    .enumerate()
    .map(|(i, conditions)| BusinessRule {
        id: uid(100 + i as u128),
        conditions,
        join_predicate: None,
        conclusion: Conclusion::Typing {
            class: CONTEXT[i].into(),
        },
    })
    .collect()
}

fn review_sources() -> BTreeMap<String, Check> {
    let pins: BTreeMap<String, Value> = serde_json::from_str(PINS).unwrap();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/dataset/knowledge_atoms.jsonl"
    );
    let mut out = BTreeMap::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let a: Value = serde_json::from_str(line).unwrap();
        let id = a["knowledge_id"].as_str().unwrap();
        if !pins.contains_key(id) {
            continue;
        }
        let e = &a["evidence"];
        assert_eq!(
            pins[id],
            json!([
                a["knowledge_text"],
                e["source_url"],
                e["locator"],
                e["source_version"],
                a["applicable_population"]
            ])
        );
        assert_eq!(a["review_status"], "pending");
        assert!(out
            .insert(
                id.to_string(),
                Check {
                    id: id.into(),
                    version: e["source_version"].as_str().unwrap().into(),
                    finding: Finding::Pending
                }
            )
            .is_none());
    }
    assert_eq!(out.len(), 8);
    out
}

type Record = (String, u8, String, String, Option<String>, Option<f64>);

fn run(fields: [Value; 5], sources: &BTreeMap<String, Check>) -> (Vec<String>, Verdict) {
    let facts: Vec<_> = fields
        .iter()
        .enumerate()
        .filter(|(_, v)| !v.is_null())
        .map(|(i, v)| AttrFact {
            id: uid(10 + i as u128),
            subject: uid(50),
            predicate: uid(i as u128 + 1),
            value: v.clone(),
        })
        .collect();
    let rules = context_rules();
    // One isolated observation per evaluation. No fact carries over to a later visit.
    let spans = facts.iter().map(|f| (f.id, (Some(0), Some(1)))).collect();
    let (hits, report) = evaluate(&rules, &facts, &spans, &[]);
    assert_eq!(report.capped, 0);
    let mut labels = vec![];
    for hit in hits {
        let rule = rules.iter().find(|r| r.id == hit.rule).unwrap();
        assert_eq!(hit.premises.len(), rule.conditions.len());
        assert!(hit
            .premises
            .iter()
            .all(|p| facts.iter().any(|f| f.id == *p)));
        let Conclusion::Typing { class } = &rule.conclusion else {
            unreachable!()
        };
        labels.push(class.clone());
    }
    // No source passed the review for a personal prescription. Audit the entire
    // release set, not the applicability of eight contraindications to a patient.
    let ids: Vec<_> = sources.keys().map(String::as_str).collect();
    let d = decide(
        "personal-order-policy",
        &ids,
        sources.values().cloned().collect(),
        &report,
    )
    .unwrap();
    assert!(d.effect.is_none());
    (labels, d.verdict)
}

#[test]
fn masked_cases() {
    let sources = review_sources();
    let rows: Vec<Record> = serde_json::from_str(RECORDS).unwrap();
    let mut outputs = BTreeMap::new();
    for (key, age, procedure, phase, diabetes, baseline_tug) in rows {
        let (labels, state) = run(
            [
                json!(age),
                json!(procedure),
                json!(phase),
                json!(diabetes),
                json!(baseline_tug),
            ],
            &sources,
        );
        assert_eq!(state, Verdict::NeedsReview);
        assert!(outputs.insert(key, labels).is_none());
    }
    assert_eq!(outputs.len(), 9);
    println!("BLIND {}", json!(outputs));
    for (id, labels) in outputs {
        let expected = match id.as_str() {
            "R1-next-day" => vec![CONTEXT[0]],
            "R2-discharge" => vec![CONTEXT[1]],
            "R3-followup" => vec![CONTEXT[2]],
            _ => vec![],
        };
        assert_eq!(labels, expected, "{id}");
    }
}

#[test]
fn narrow_context_never_implies_clearance() {
    let sources = review_sources();
    for (age, surgery, day) in [
        (64, "primary_fracture_fixation", "first_postoperative_day"),
        (75, "salvage_arthroplasty", "first_postoperative_day"),
        (66, "pathological_fracture", "first_postoperative_day"),
        (87, "primary_fracture_fixation", "followup"),
    ] {
        let (labels, state) = run(
            [
                json!(age),
                json!(surgery),
                json!(day),
                Value::Null,
                Value::Null,
            ],
            &sources,
        );
        assert_eq!(state, Verdict::NeedsReview);
        assert!(labels.is_empty());
    }
}
