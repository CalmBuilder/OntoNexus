//! Collect all checks before resolving one candidate. Callers verify the snapshot
//! and supply the complete check list. A verdict never authorizes delivery.
use crate::rules::RuleReport;
use chrono::NaiveDate;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    Support(String),
    Prohibit,
    Missing(String),
    Pending,
    Uncertain,
    NotTriggered,
    NotYetEffective,
    Superseded,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub id: String,
    pub version: String,
    pub finding: Finding,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Exclude,
    NeedsData,
    NeedsReview,
    Allow,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Decision {
    pub candidate: String,
    pub verdict: Verdict,
    pub effect: Option<String>,
    pub trace: Vec<Check>,
    pub capped: usize,
    pub conflicting_values: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InvalidInput {
    Identity,
    Coverage,
    AmbiguousRevision,
}

pub fn decide(
    candidate: &str,
    required: &[&str],
    mut checks: Vec<Check>,
    report: &RuleReport,
) -> Result<Decision, InvalidInput> {
    let valid = |s: &str| !s.is_empty() && s == s.trim();
    if !valid(candidate)
        || checks.iter().any(|c| {
            !valid(&c.id)
                || !valid(&c.version)
                || matches!(&c.finding, Finding::Support(v) | Finding::Missing(v) if !valid(v))
        })
    {
        return Err(InvalidInput::Identity);
    }
    checks.sort_by(|a, b| a.id.cmp(&b.id));
    let expected: BTreeSet<_> = required.iter().copied().collect();
    if expected.is_empty()
        || expected.len() != required.len()
        || expected
            .into_iter()
            .ne(checks.iter().map(|c| c.id.as_str()))
    {
        return Err(InvalidInput::Coverage);
    }
    let mut values = BTreeSet::new();
    let (mut prohibit, mut missing, mut review) = (false, false, report.capped != 0);
    for check in &checks {
        match &check.finding {
            Finding::Support(v) => {
                values.insert(v);
            }
            Finding::Prohibit => prohibit = true,
            Finding::Missing(_) => missing = true,
            Finding::Pending | Finding::Uncertain => review = true,
            Finding::NotTriggered | Finding::NotYetEffective | Finding::Superseded => {}
        }
    }
    let verdict = if prohibit {
        Verdict::Exclude
    } else if missing {
        Verdict::NeedsData
    } else if review || values.len() != 1 {
        Verdict::NeedsReview
    } else {
        Verdict::Allow
    };
    Ok(Decision {
        candidate: candidate.into(),
        effect: (verdict == Verdict::Allow).then(|| (*values.first().unwrap()).clone()),
        verdict,
        capped: report.capped,
        conflicting_values: values.len() > 1,
        trace: checks,
    })
}

/// A complete replacement chain for a single field. Pending revisions still
/// close the previous interval. Only use within the supplied corpus horizon.
pub struct Revision {
    pub candidate: String,
    pub effective: NaiveDate,
    pub check: Check,
}

pub fn as_of(
    candidate: &str,
    day: NaiveDate,
    required: &[&str],
    mut chain: Vec<Revision>,
) -> Result<Decision, InvalidInput> {
    if chain.iter().any(|r| {
        r.candidate != candidate
            || !matches!(&r.check.finding, Finding::Support(v) if !v.trim().is_empty())
                && !matches!(r.check.finding, Finding::Pending | Finding::Uncertain)
    }) {
        return Err(InvalidInput::Identity);
    }
    chain.sort_by_key(|r| r.effective);
    if chain.windows(2).any(|w| w[0].effective == w[1].effective) {
        return Err(InvalidInput::AmbiguousRevision);
    }
    let active = chain.partition_point(|r| r.effective <= day);
    let checks = chain
        .into_iter()
        .enumerate()
        .map(|(index, mut r)| {
            if index >= active {
                r.check.finding = Finding::NotYetEffective;
            } else if index + 1 < active {
                r.check.finding = Finding::Superseded;
            }
            r.check
        })
        .collect();
    decide(candidate, required, checks, &RuleReport::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Finding::*;
    use Verdict::*;

    fn check(id: &str, finding: Finding) -> Check {
        Check {
            id: id.into(),
            version: "test-v1".into(),
            finding,
        }
    }

    #[test]
    fn c01_pending_kangyang_sources_never_allow() {
        use std::io::{BufRead, BufReader};
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/kangyang/dataset/knowledge_atoms.jsonl"
        );
        let ids = ["KY-CONTRA-000001", "KY-EXERCISE-000187"];
        let mut checks = vec![];
        for line in BufReader::new(std::fs::File::open(path).unwrap()).lines() {
            let line = line.unwrap();
            if !ids.iter().any(|id| line.contains(id)) {
                continue;
            }
            let row: serde_json::Value = serde_json::from_str(&line).unwrap();
            let id = row["knowledge_id"].as_str().unwrap();
            if !ids.contains(&id) {
                continue;
            }
            assert_eq!(row["review_status"], "pending");
            assert_eq!(row["subject"]["name"], "有氧运动");
            assert_eq!(
                row["predicate"],
                if id == ids[0] {
                    "HAS_CONTRAINDICATION"
                } else {
                    "RECOMMENDED_FOR"
                }
            );
            checks.push(Check {
                id: id.into(),
                version: row["created_date"].as_str().unwrap().into(),
                finding: Pending,
            });
        }
        let d = decide("SC-01", &ids, checks, &RuleReport::default()).unwrap();
        assert_eq!(
            d.trace.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            ids
        );
        assert_eq!((d.verdict, d.effect), (NeedsReview, None));
    }

    #[test]
    fn c02_to_c05_collect_all_checks_before_deciding() {
        for (restriction, input, capped, expected) in [
            (NotTriggered, NotTriggered, 0, Allow),
            (Prohibit, Missing("unit".into()), 0, Exclude),
            (NotTriggered, Missing("unit".into()), 0, NeedsData),
            (NotTriggered, NotTriggered, 1, NeedsReview),
            (Pending, NotTriggered, 0, NeedsReview),
            (Uncertain, NotTriggered, 0, NeedsReview),
        ] {
            let mut checks = vec![
                check("X2", restriction.clone()),
                check("X1", Support("demo-A".into())),
                check("input", input.clone()),
            ];
            let run = |rows| {
                decide(
                    "A",
                    &["X1", "X2", "input"],
                    rows,
                    &RuleReport {
                        capped,
                        ..Default::default()
                    },
                )
                .unwrap()
            };
            let d = run(checks.clone());
            checks.reverse();
            assert_eq!(d, run(checks));
            assert_eq!(d.verdict, expected);
            assert_eq!(d.effect.as_deref(), (expected == Allow).then_some("demo-A"));
            assert_eq!(d.trace[1], check("X2", restriction));
            assert_eq!(d.trace[2], check("input", input));
        }
    }

    #[test]
    fn incomplete_duplicate_disagreeing_or_absent_support() {
        let run = |rows| decide("A", &["a", "b"], rows, &RuleReport::default());
        let a = check("a", Support("one".into()));
        assert_eq!(run(vec![a.clone()]), Err(InvalidInput::Coverage));
        assert_eq!(run(vec![a.clone(), a.clone()]), Err(InvalidInput::Coverage));
        let d = run(vec![a, check("b", Support("two".into()))]).unwrap();
        assert!(d.conflicting_values);
        assert_eq!((d.verdict, d.effect), (NeedsReview, None));
        assert_eq!(
            run(vec![check("a", NotTriggered), check("b", NotTriggered)])
                .unwrap()
                .verdict,
            NeedsReview
        );
    }

    #[test]
    fn c33_pending_replacement_closes_old_interval() {
        let run = |candidate: &str, day: &str, start: &str| {
            as_of(
                candidate,
                day.parse().unwrap(),
                &["10.4", "10.5"],
                vec![
                    Revision {
                        candidate: "HQ/13.2".into(),
                        effective: start.parse().unwrap(),
                        check: check("10.5", Pending),
                    },
                    Revision {
                        candidate: "HQ/13.2".into(),
                        effective: "2020-05-26".parse().unwrap(),
                        check: check("10.4", Support("2020-06-09".into())),
                    },
                ],
            )
        };
        let d = run("HQ/13.2", "2020-06-15", "2020-06-08").unwrap();
        assert_eq!((d.verdict, d.effect), (NeedsReview, None));
        assert_eq!(
            d.trace,
            vec![check("10.4", Superseded), check("10.5", Pending)]
        );
        assert_eq!(
            run("HQ/13", "2020-06-15", "2020-06-08"),
            Err(InvalidInput::Identity)
        );
        assert_eq!(
            run("HQ/13.2", "2020-06-15", "2020-05-26"),
            Err(InvalidInput::AmbiguousRevision)
        );
        assert_eq!(
            run("HQ/13.2", "2020-05-25", "2020-06-08").unwrap().verdict,
            NeedsReview
        );
    }
}
