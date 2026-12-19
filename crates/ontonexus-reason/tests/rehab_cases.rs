//! Manual, source-scoped transcription. See rehab/README.md for questions and limits.
//! No HTTP route, real profile, approval or clinical release.
use chrono::NaiveDate;
use ontonexus_reason::{
    decision::{as_of, decide, Check, Decision, Finding, Revision, Verdict},
    rules::RuleReport,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use Finding::*;

fn check(id: &str, version: &str, finding: Finding) -> Check {
    Check {
        id: id.into(),
        version: version.into(),
        finding,
    }
}

// Relative sequence positions, not calendar dates or guessed clinical timestamps.
fn slot(n: u32) -> NaiveDate {
    NaiveDate::from_yo_opt(2000, n + 1).unwrap()
}
fn select(key: &str, at: u32, events: &[(u32, &str, &str)]) -> Decision {
    let ids: Vec<_> = events.iter().map(|(_, id, _)| *id).collect();
    let revisions = events
        .iter()
        .rev()
        .map(|&(n, id, raw)| Revision {
            candidate: key.into(),
            effective: slot(n),
            check: check(id, key, Support(raw.into())),
        })
        .collect();
    as_of(key, slot(at), &ids, revisions).unwrap()
}

// The version resolver selects a fact, never an authorization. For example,
// successful retrieval of NWB must not be confused with permission to load.
fn interpret(question: &str, fact: &Decision) -> Decision {
    let f = match (question, fact.effect.as_deref()) {
        ("order", Some("WBAT")) => Support("as_tolerated".into()),
        ("order", Some("NWB")) | ("exercise", Some("NWB-gait")) => Prohibit,
        ("exercise", Some("progressive-loading")) => Support("gradual".into()),
        _ => Missing(question.into()),
    };
    decide(
        question,
        &["evidence"],
        vec![check("evidence", &fact.candidate, f)],
        &RuleReport::default(),
    )
    .unwrap()
}

const R4: &[(u32, &str, &str)] = &[
    (1, "initial", "FWB"),
    (16, "MRI", "NWB"),
    (18, "after-fixation", "WBAT"),
];
const R6: &[(u32, &str, &str)] = &[(1, "day7", "NWB-gait"), (2, "later", "progressive-loading")];

#[test]
fn published_record_checks() {
    let mut expected: BTreeMap<String, Value> =
        serde_json::from_str(include_str!("rehab/expected.json")).unwrap();
    let cases = [
        (
            "R1-next-day",
            "order",
            select("R1/order", 1, &[(1, "procedure", "WBAT")]),
        ),
        (
            "R1-month4",
            "independence",
            select(
                "R1/function",
                4,
                &[
                    (4, "month4", "wheelchair-stands"),
                    (7, "month7", "walker"),
                    (15, "month15", "unable"),
                ],
            ),
        ),
        (
            "R2-discharge",
            "order",
            select(
                "R2/function",
                2,
                &[
                    (1, "before", "unable"),
                    (2, "discharge", "aided"),
                    (3, "followup", "ambulatory"),
                ],
            ),
        ),
        (
            "R3-supervised",
            "independence",
            select(
                "R3/test",
                2,
                &[(1, "pre", "walker"), (2, "post", "supervised")],
            ),
        ),
        (
            "R4-day13",
            "order",
            select("R4/session", 13, &[(13, "visit4", "session-stopped")]),
        ),
        ("R4-day16", "order", select("R4/left-hip", 16, R4)),
        ("R4-postop", "order", select("R4/left-hip", 18, R4)),
        ("R6-day7", "exercise", select("R6/training", 1, R6)),
        ("R6-later", "exercise", select("R6/training", 2, R6)),
    ];
    for (id, question, fact) in cases {
        let result = interpret(question, &fact);
        let label = match result.verdict {
            Verdict::Exclude => "exclude",
            Verdict::Allow => "allow",
            Verdict::NeedsData => "needs_data",
            Verdict::NeedsReview => "needs_review",
        };
        let got = json!([label, result.effect]);
        assert_eq!(got, expected.remove(id).unwrap(), "{id}");
        println!("{id} {got}");
    }
    assert!(expected.is_empty());
}

#[test]
fn changing_status_cannot_rewrite_earlier_observations() {
    // No exact postoperative start date is inferred. 18 denotes the next observed phase.
    let after = select("R4/left-hip", 18, R4);
    assert_eq!(after.effect.as_deref(), Some("WBAT"));
    assert!(after
        .trace
        .iter()
        .any(|c| c.id == "MRI" && c.finding == Superseded));
    let during = select("R4/left-hip", 16, R4);
    assert!(during
        .trace
        .iter()
        .any(|c| c.id == "after-fixation" && c.finding == NotYetEffective));
    assert_eq!(during.effect.as_deref(), Some("NWB"));
    // Day 13 cessation is a session event, not a replacement of the standing order.
    assert_eq!(select("R4/left-hip", 14, R4).effect.as_deref(), Some("FWB"));
    assert_eq!(select("R4/left-hip", 0, R4).effect, None);
    for (key, at, observations, value) in [
        (
            "R1/function",
            4,
            &[(4, "month4", "wheelchair-stands"), (7, "month7", "walker")][..],
            "wheelchair-stands",
        ),
        (
            "R2/function",
            2,
            &[(2, "discharge", "aided"), (3, "later", "ambulatory")][..],
            "aided",
        ),
        (
            "R3/test",
            2,
            &[(1, "pre", "walker"), (2, "post", "supervised")][..],
            "supervised",
        ),
    ] {
        assert_eq!(select(key, at, observations).effect.as_deref(), Some(value));
    }
    assert_eq!(
        interpret("order", &select("R6/training", 1, R6)).verdict,
        Verdict::NeedsData
    );
}

#[test]
fn knowledge_only_no_orders_or_expected_answers() {
    let mut atoms = BTreeMap::new();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/dataset/knowledge_atoms.jsonl"
    );
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let id = row["knowledge_id"].as_str().unwrap();
        let subject = row["subject"]["name"].as_str().unwrap();
        if !(matches!(subject, "步行" | "助行器步行训练")
            && row["predicate"] == "HAS_CONTRAINDICATION"
            || id == "KY-EXERCISE-000252")
        {
            continue;
        }
        assert_eq!(row["review_status"], "pending");
        if id == "KY-EXERCISE-000252" {
            assert_eq!(row["object"]["name"], "糖尿病老年人");
        }
        assert!(atoms
            .insert(
                id.to_string(),
                (
                    subject.to_owned(),
                    check(id, row["created_date"].as_str().unwrap(), Pending)
                )
            )
            .is_none());
    }
    let walk = [
        "KY-CONTRA-000009",
        "KY-CONTRA-000063",
        "KY-CONTRA-000065",
        "KY-CONTRA-000155",
    ];
    let walker = ["KY-CONTRA-000296", "KY-CONTRA-000299", "KY-CONTRA-000328"];
    assert_eq!(atoms.len(), walk.len() + walker.len() + 1);
    for (group, device, diabetes) in [
        ("R1", false, false),
        ("R2", false, true),
        ("R3", true, false),
        ("R6", false, false),
    ] {
        let mut ids = walk.to_vec();
        if device {
            ids.extend(walker);
        }
        if diabetes {
            ids.push("KY-EXERCISE-000252");
        }
        let checks = ids
            .iter()
            .map(|id| {
                let (subject, c) = &atoms[*id];
                assert_eq!(
                    subject,
                    if walker.contains(id) {
                        "助行器步行训练"
                    } else {
                        "步行"
                    }
                );
                c.clone()
            })
            .collect();
        let d = decide(group, &ids, checks, &RuleReport::default()).unwrap();
        assert_eq!(d.verdict, Verdict::NeedsReview);
        assert_eq!(d.effect, None);
        println!(
            "{group} knowledge only: {} pending, no decision released",
            d.trace.len()
        );
    }
}
