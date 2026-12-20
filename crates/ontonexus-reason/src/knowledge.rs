//! 审核前逐行核对事实来源，再按事实汇总当前用途可用的证据。
//! 存储层负责从一致性视图读取清单、验证端点和时效、解析最新审批。
//! 输出只用于构建快照，不能单独授权发布。

use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FactKey {
    Relation(String),
    Attribute(String),
}

/// 批次和物理行只定位导入记录，不参与证据去重。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Origin {
    pub kb: Uuid,
    pub batch: Uuid,
    pub resource: Uuid,
    pub row: u64,
    pub key: FactKey,
    pub content_sha256: [u8; 32],
    pub source_version: Uuid,
}

/// 审批绑定业务对象及证据版本，复用时仍须核验完整映射。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Evidence {
    pub kb: Uuid,
    pub key: FactKey,
    pub content_sha256: [u8; 32],
    pub source_version: Uuid,
    pub statement: Uuid,
    pub fact: Uuid,
    pub document_version: Uuid,
    pub evidence_sha256: [u8; 32],
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    IncompleteBatch,
    InvalidOrigin,
    DuplicateRow,
    MissingOrUnexpectedRow,
    MappingMismatch,
    KeyConflict,
    InvalidScope,
}

/// 只有核对完成的批次可以传给汇总函数。
#[derive(Debug)]
pub struct VerifiedBatch {
    kb: Uuid,
    rows: BTreeSet<Evidence>,
}

impl VerifiedBatch {
    /// Count unique evidence identities, not duplicate rows in the physical upload.
    pub fn evidence_count(&self) -> usize {
        self.rows.len()
    }
}

pub fn reconcile(
    kb: Uuid,
    batch: Uuid,
    succeeded: bool,
    expected: &[Origin],
    mapped: &[(Origin, Evidence)],
) -> Result<VerifiedBatch, Problem> {
    if !succeeded || expected.is_empty() {
        return Err(Problem::IncompleteBatch);
    }
    let mut remaining = BTreeMap::new();
    for row in expected {
        let key = match &row.key {
            FactKey::Relation(k) | FactKey::Attribute(k) => k,
        };
        if row.kb != kb
            || row.batch != batch
            || row.row == 0
            || key.trim().is_empty()
            || [kb, batch, row.resource, row.source_version]
                .iter()
                .any(Uuid::is_nil)
        {
            return Err(Problem::InvalidOrigin);
        }
        if remaining
            .insert((row.resource, row.row, &row.key), row)
            .is_some()
        {
            return Err(Problem::DuplicateRow);
        }
    }
    let mut rows = BTreeSet::new();
    for (row, e) in mapped {
        if remaining.remove(&(row.resource, row.row, &row.key)) != Some(row) {
            return Err(Problem::MissingOrUnexpectedRow);
        }
        if e.kb != kb
            || e.key != row.key
            || e.source_version != row.source_version
            || e.content_sha256 != row.content_sha256
            || [e.statement, e.fact, e.document_version]
                .iter()
                .any(Uuid::is_nil)
        {
            return Err(Problem::MappingMismatch);
        }
        rows.insert(e.clone());
    }
    if !remaining.is_empty() {
        return Err(Problem::MissingOrUnexpectedRow);
    }
    Ok(VerifiedBatch { kb, rows })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Approved,
    Pending,
    Revoked,
    Rejected,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub support: BTreeMap<Uuid, BTreeSet<Evidence>>,
    pub excluded: BTreeMap<Evidence, Review>,
}

/// 查询函数必须按用途返回在指定快照时点有效的最终状态。缺少审批按待审处理。
pub fn manifest(
    kb: Uuid,
    purpose: &str,
    batches: &[VerifiedBatch],
    review: impl Fn(&str, &Evidence) -> Option<Review>,
) -> Result<Manifest, Problem> {
    if kb.is_nil() || purpose.trim().is_empty() || batches.iter().any(|b| b.kb != kb) {
        return Err(Problem::InvalidScope);
    }
    if batches.is_empty() {
        return Err(Problem::IncompleteBatch);
    }
    let mut out = Manifest::default();
    let mut keys = BTreeMap::new();
    let unique: BTreeSet<_> = batches.iter().flat_map(|b| &b.rows).collect();
    for e in unique {
        let binding = (e.content_sha256, e.fact);
        if keys
            .insert(&e.key, binding)
            .is_some_and(|old| old != binding)
        {
            return Err(Problem::KeyConflict);
        }
        match review(purpose, e).unwrap_or(Review::Pending) {
            Review::Approved => {
                out.support.entry(e.fact).or_default().insert(e.clone());
            }
            state => {
                out.excluded.insert(e.clone(), state);
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }
    fn sample(batch: u128, source: u128) -> (Origin, Evidence) {
        let row = Origin {
            kb: id(1),
            batch: id(batch),
            resource: id(3),
            row: 1,
            key: FactKey::Relation("A".into()),
            content_sha256: [1; 32],
            source_version: id(source),
        };
        let e = Evidence {
            kb: row.kb,
            key: row.key.clone(),
            content_sha256: row.content_sha256,
            source_version: row.source_version,
            statement: id(4),
            fact: id(5),
            document_version: id(source),
            evidence_sha256: [2; 32],
        };
        (row, e)
    }
    fn checked(pair: (Origin, Evidence)) -> VerifiedBatch {
        reconcile(
            id(1),
            pair.0.batch,
            true,
            std::slice::from_ref(&pair.0),
            std::slice::from_ref(&pair),
        )
        .unwrap()
    }
    #[test]
    fn cancelled_missing_duplicate_and_wrong_version_fail_closed() {
        let (r, e) = sample(2, 6);
        let run = |ok, rows: &[(Origin, Evidence)]| {
            reconcile(r.kb, r.batch, ok, std::slice::from_ref(&r), rows).unwrap_err()
        };
        let pair = (r.clone(), e.clone());
        assert_eq!(
            run(false, std::slice::from_ref(&pair)),
            Problem::IncompleteBatch
        );
        assert_eq!(run(true, &[]), Problem::MissingOrUnexpectedRow);
        assert_eq!(
            run(true, &[pair.clone(), pair]),
            Problem::MissingOrUnexpectedRow
        );
        assert_eq!(
            run(true, &[(r.clone(), sample(2, 7).1)]),
            Problem::MappingMismatch
        );
        assert_eq!(
            run(true, &[(r.clone(), Evidence { kb: id(9), ..e })]),
            Problem::MappingMismatch
        );
    }
    #[test]
    fn duplicate_origin_cannot_hide_behind_changed_digest() {
        let (row, _) = sample(2, 6);
        let other = Origin {
            content_sha256: [9; 32],
            ..row.clone()
        };
        assert_eq!(
            reconcile(row.kb, row.batch, true, &[row, other], &[]).unwrap_err(),
            Problem::DuplicateRow
        );
    }
    #[test]
    fn retry_and_another_source_then_revoke() {
        let batches = [
            checked(sample(2, 6)),
            checked(sample(8, 6)),
            checked(sample(9, 7)),
        ];
        let all = manifest(id(1), "test", &batches, |_, _| Some(Review::Approved)).unwrap();
        assert_eq!(all.support.len(), 1);
        assert_eq!(all.support[&id(5)].len(), 2);
        let one = manifest(id(1), "test", &batches, |_, e| {
            Some(if e.source_version == id(6) {
                Review::Revoked
            } else {
                Review::Approved
            })
        })
        .unwrap();
        assert_eq!(one.support[&id(5)], BTreeSet::from([sample(9, 7).1]));
        assert_eq!(one.excluded[&sample(2, 6).1], Review::Revoked);
        let none = manifest(id(1), "other", &batches, |p, _| {
            (p == "test").then_some(Review::Approved)
        })
        .unwrap();
        assert!(none.support.is_empty());
        assert_eq!(none.excluded.len(), 2);
    }
    #[test]
    fn cross_kb_and_changed_key_block_snapshot() {
        let (mut r, mut e) = sample(8, 6);
        r.content_sha256 = [3; 32];
        e.content_sha256 = r.content_sha256;
        let batches = [checked(sample(2, 6)), checked((r, e))];
        assert_eq!(
            manifest(id(9), "test", &batches, |_, _| None),
            Err(Problem::InvalidScope)
        );
        assert_eq!(
            manifest(id(1), "test", &batches, |_, _| None),
            Err(Problem::KeyConflict)
        );
    }
}
