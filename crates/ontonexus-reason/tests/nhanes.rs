//! Statistical analysis only. No respondent records, profile storage or delivery.
use ontonexus_reason::{
    decision::{decide, Check, Finding, Verdict},
    rules::RuleReport,
};
use serde_json::Value;
use std::collections::BTreeMap;

fn answer(field: &str, code: u64) -> Finding {
    use Finding::*;
    match (field, code) {
        ("DIQ010" | "PAQ635", 1) | ("PFQ061B" | "PFQ061L", 2..=4) => Support("yes".into()),
        ("DIQ010" | "PAQ635", 2) | ("PFQ061B" | "PFQ061L", 1) => Prohibit,
        (_, 0 | 7 | 9) | ("DIQ010", 3) | ("PFQ061B" | "PFQ061L", 5) => Missing(field.into()),
        _ => panic!("unexpected category"),
    }
}
fn check(id: &str, finding: Finding) -> Check {
    Check {
        id: id.into(),
        version: "NHANES-2017-18".into(),
        finding,
    }
}
fn resolve(checks: Vec<Check>) -> Verdict {
    let ids: Vec<_> = checks.iter().map(|v| v.id.as_str()).collect();
    let result = decide(
        "statistical-cell",
        &ids,
        checks.clone(),
        &RuleReport::default(),
    )
    .unwrap();
    assert_eq!(result.trace.len(), checks.len());
    assert_eq!(result.effect.is_some(), result.verdict == Verdict::Allow);
    result.verdict
}
fn walking() -> Vec<Check> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/kangyang/dataset/knowledge_atoms.jsonl"
    );
    let mut atoms = BTreeMap::new();
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let row: Value = serde_json::from_str(line).unwrap();
        let id = row["knowledge_id"].as_str().unwrap();
        if row["subject"]["name"] != "步行"
            || (row["predicate"] != "HAS_CONTRAINDICATION" && id != "KY-EXERCISE-000252")
        {
            continue;
        }
        if id == "KY-EXERCISE-000252" {
            assert_eq!(row["predicate"], "RECOMMENDED_FOR");
            assert_eq!(row["object"]["name"], "糖尿病老年人");
        }
        assert_eq!(row["review_status"], "pending");
        let item = Check {
            id: id.into(),
            version: row["created_date"].as_str().unwrap().into(),
            finding: Finding::Pending,
        };
        assert!(atoms.insert(id.to_owned(), item).is_none());
    }
    assert!(atoms.keys().map(String::as_str).eq([
        "KY-CONTRA-000009",
        "KY-CONTRA-000063",
        "KY-CONTRA-000065",
        "KY-CONTRA-000155",
        "KY-EXERCISE-000252"
    ]));
    atoms.into_values().collect()
}

#[test]
fn survey_skips_and_nonparticipation_do_not_imply_absence() {
    for (field, code) in [
        ("PFQ061B", 0),
        ("PFQ061L", 5),
        ("DIQ010", 3),
        ("PAQ635", 7),
        ("PAQ635", 9),
    ] {
        assert_eq!(
            resolve(vec![check(field, answer(field, code))]),
            Verdict::NeedsData
        );
    }
}

#[test]
#[ignore = "requires local aggregate NHANES tables"]
fn older_activity_statistics() {
    let data: Value =
        serde_json::from_slice(&std::fs::read(std::env::var("NHANES_STATS").unwrap()).unwrap())
            .unwrap();
    assert_eq!(data["total"], 1500);
    for (field, expected) in [
        ("DIQ010", [453, 986, 61]),
        ("PAQ635", [265, 1235, 0]),
        ("PFQ061B", [278, 754, 468]),
        ("PFQ061L", [320, 1174, 6]),
    ] {
        let row = &data["fields"][field];
        let mut bins = [0u64; 3];
        for (key, count) in row["counts"].as_object().unwrap() {
            // Only membership in the affirmative statistical category is tested.
            let i = match resolve(vec![check(field, answer(field, key.parse().unwrap()))]) {
                Verdict::Allow => 0,
                Verdict::Exclude => 1,
                Verdict::NeedsData => 2,
                _ => panic!("unexpected review"),
            };
            bins[i] += count.as_u64().unwrap();
        }
        assert_eq!(bins, expected);
        assert_eq!(row["expected"], serde_json::json!(bins));
        println!("{field} {bins:?}");
    }
    let atoms = walking();
    let mut complete = 0;
    let mut total = 0;
    for group in data["joint"].as_array().unwrap() {
        let n = group[3].as_u64().unwrap();
        let mut checks = atoms.clone();
        for (i, key) in ["PAQ635", "PFQ061B", "PFQ061L"].into_iter().enumerate() {
            // Here we test completeness, never interpret a survey answer as medical clearance.
            let finding = match answer(key, group[i].as_u64().unwrap()) {
                missing @ Finding::Missing(_) => missing,
                _ => Finding::NotTriggered,
            };
            checks.push(check(key, finding));
        }
        match resolve(checks.clone()) {
            Verdict::NeedsReview => complete += n,
            Verdict::NeedsData => (),
            _ => panic!("pending sources cannot authorize a recommendation"),
        }
        for item in &atoms {
            if item.id.starts_with("KY-CONTRA-") {
                checks.push(check(
                    &format!("coverage-{}", item.id),
                    Finding::Missing(item.id.clone()),
                ));
            }
        }
        assert_eq!(resolve(checks), Verdict::NeedsData);
        total += n;
    }
    assert_eq!((total, complete), (453, 268));
    assert_eq!(data["complete"], complete);
    println!(
        "pending-only review={complete} incomplete={} with missing precautions needs_data={total}",
        total - complete
    );
}
