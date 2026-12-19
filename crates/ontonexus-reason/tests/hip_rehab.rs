//! Retrospective research filters only. Never infer authorization to exercise.
use ontonexus_reason::{
    decision::{decide, Check, Finding, Verdict},
    rules::RuleReport,
};
use serde_json::Value;
use std::collections::BTreeMap;
use Finding::*;

fn check(id: &str, finding: Finding) -> Check {
    Check {
        id: id.into(),
        version: "zenodo.4549307".into(),
        finding,
    }
}
fn resolve(name: &str, required: &[&str], checks: Vec<Check>) -> Verdict {
    let d = decide(name, required, checks, &RuleReport::default()).unwrap();
    assert_eq!(d.trace.len(), required.len());
    assert_eq!(d.effect.is_some(), d.verdict == Verdict::Allow);
    d.verdict
}
fn outcome(id: &str, code: u8) -> Check {
    check(
        id,
        match code {
            1 => Support("record".into()),
            2 => Prohibit,
            _ => Missing(id.into()),
        },
    )
}
fn screen(recovered: u8, independent: u8, aid: u8) -> Verdict {
    let consistency = match aid {
        0 => NotTriggered,
        1..=3 if independent == 1 => Uncertain,
        1..=3 => NotTriggered,
        _ => Missing("aid".into()),
    };
    resolve(
        "reported-independent-without-device",
        &["walking", "independent", "consistency"],
        vec![
            outcome("walking", recovered),
            outcome("independent", independent),
            check("consistency", consistency),
        ],
    )
}

#[test]
fn undocumented_zero_does_not_mean_no() {
    assert_eq!(screen(1, 0, 1), Verdict::NeedsData);
    assert_eq!(screen(1, 2, 1), Verdict::Exclude);
    assert_eq!(screen(1, 1, 1), Verdict::NeedsReview);
    assert_eq!(screen(1, 1, 0), Verdict::Allow);
    assert_eq!(screen(1, 1, 9), Verdict::NeedsData);
}

const IDS: [&str; 3] = ["KY-CONTRA-000296", "KY-CONTRA-000299", "KY-CONTRA-000328"];
fn walker_guards() -> Vec<Check> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/dataset/knowledge_atoms.jsonl"
    );
    let mut guards = BTreeMap::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        if row["subject"]["name"] != "助行器步行训练" || row["predicate"] != "HAS_CONTRAINDICATION"
        {
            continue;
        }
        let id = row["knowledge_id"].as_str().unwrap().to_string();
        assert_eq!(row["review_status"], "pending");
        let item = Check {
            id: id.clone(),
            version: row["created_date"].as_str().unwrap().into(),
            finding: Pending,
        };
        assert!(guards.insert(id, item).is_none());
    }
    assert!(guards.keys().map(String::as_str).eq(IDS));
    guards.into_values().collect()
}

#[test]
#[ignore = "requires private study projection"]
fn hip_rehab_records() {
    let input = std::fs::read(std::env::var("HIP_REHAB_INPUT").unwrap()).unwrap();
    let rows: Vec<(u8, u8, u8, bool, String)> = serde_json::from_slice(&input).unwrap();
    assert_eq!(rows.len(), 34);
    let guards = walker_guards();
    let mut totals = [0; 6];
    for (walk, independent, aid, interval, expected) in rows {
        assert_eq!(interval, walk == 1);
        totals[0] += usize::from(interval);
        let device = match aid {
            0 => Support("no-device".into()),
            1..=3 => Prohibit,
            _ => Missing("aid".into()),
        };
        match resolve("no-device-recorded", &["aid"], vec![check("aid", device)]) {
            Verdict::Allow => totals[1] += 1,
            Verdict::Exclude => totals[2] += 1,
            _ => panic!("unexpected equipment result"),
        }
        let (label, index) = match screen(walk, independent, aid) {
            Verdict::Allow => ("include", 3),
            Verdict::NeedsReview => ("review", 4),
            Verdict::NeedsData => ("missing", 5),
            Verdict::Exclude => panic!("no documented negative response in this release"),
        };
        assert_eq!(label, expected);
        totals[index] += 1;
        // Even a positive outcome says nothing about acute weight-bearing permission.
        let mut checks = guards.clone();
        checks.push(outcome("walking", walk));
        checks.push(check("acute-weight-bearing", Missing("clearance".into())));
        assert_eq!(
            resolve(
                "walker-training",
                &[IDS[0], IDS[1], IDS[2], "walking", "acute-weight-bearing"],
                checks
            ),
            Verdict::NeedsData
        );
    }
    assert_eq!(totals, [27, 2, 32, 2, 16, 16]);
    println!("n=34 interval=27 device_filter=2/32 outcome_include/review/missing=2/16/16 walker_needs_data=34");
}
