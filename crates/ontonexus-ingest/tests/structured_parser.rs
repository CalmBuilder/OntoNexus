//! Phase 1 parser/discovery/validation tests, including the real Kangyang dataset.

use ontonexus_ingest::structured::*;
use serde_json::Value;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/structured")
}

fn upload(position: i32, filename: &str, bytes: Vec<u8>) -> UploadFile {
    UploadFile {
        position,
        filename: filename.to_string(),
        bytes,
    }
}

fn discover_all(files: &[UploadFile]) -> (Vec<ResourceConfig>, Vec<Issue>) {
    let mut configs = Vec::new();
    let mut issues = Vec::new();
    for f in files {
        let d = discover_file(f);
        issues.extend(d.issues);
        for r in d.resources {
            configs.push(ResourceConfig {
                filename: f.filename.clone(),
                format: d.format.clone(),
                resource_key: r.resource_key,
                source_path: r.source_path,
                role: r.role,
                ignored: r.ignored,
                header_rows: r.header_rows,
                dialect: r.dialect,
                schema: r.schema,
                mapping: r.mapping,
                sheet_name: r.sheet_name,
                sheet_index: r.sheet_index,
                sheet_state: r.sheet_state,
                file_position: Some(f.position),
            });
        }
    }
    (configs, issues)
}

fn set_field_schema(schema: &Value, extra: Value) -> Value {
    let mut s = schema.clone();
    let fields = s["fields"].as_array_mut().unwrap();
    fields.push(extra);
    s
}

#[test]
fn kangyang_standard_bundle_discovers_and_validates_real_files() {
    let dataset = root().join("examples/kangyang/dataset");
    let files: Vec<UploadFile> = [
        "ontology.json",
        "entities.json",
        "knowledge_atoms.jsonl",
        "entity_attributes.jsonl",
        "business_rules.json",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| upload(i as i32, name, std::fs::read(dataset.join(name)).unwrap()))
    .collect();
    let (configs, discovery_issues) = discover_all(&files);
    assert!(!configs
        .iter()
        .any(|c| discovery_issues
            .iter()
            .any(|i| i.severity == Severity::Error
                && i.filename.as_deref() == Some(c.filename.as_str()))));
    assert_eq!(
        configs.len(),
        8,
        "ontology 3 + entities 1 + atoms 1 + attrs 1 + rules 2"
    );
    let roles: Vec<_> = configs.iter().map(|c| c.role.unwrap()).collect();
    assert_eq!(
        roles
            .iter()
            .filter(|r| **r == Role::OntologyClasses)
            .count(),
        1
    );
    assert_eq!(
        roles
            .iter()
            .filter(|r| **r == Role::OntologyRelations)
            .count(),
        1
    );
    assert_eq!(
        roles
            .iter()
            .filter(|r| **r == Role::OntologyAttributes)
            .count(),
        2
    );
    assert_eq!(roles.iter().filter(|r| **r == Role::Entities).count(), 1);
    assert_eq!(
        roles.iter().filter(|r| **r == Role::RelationFacts).count(),
        1
    );
    assert_eq!(
        roles.iter().filter(|r| **r == Role::AttributeFacts).count(),
        1
    );
    assert_eq!(
        roles.iter().filter(|r| **r == Role::BusinessRules).count(),
        1
    );

    let validation = validate_run(&files, &configs, PreviewLimits::default());
    assert!(!validation.limit_exceeded);
    let errors: Vec<_> = validation
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "unexpected errors: {errors:#?}");

    let count_role = |role: Role| -> usize {
        validation
            .resources
            .iter()
            .filter(|r| r.role == Some(role))
            .flat_map(|r| r.records.iter())
            .count()
    };
    assert_eq!(count_role(Role::OntologyClasses), 14);
    assert_eq!(count_role(Role::OntologyRelations), 24);
    assert_eq!(
        count_role(Role::OntologyAttributes),
        16,
        "9 ontology + 7 attribute_defs"
    );
    assert_eq!(count_role(Role::Entities), 1378);
    assert_eq!(count_role(Role::RelationFacts), 14079);
    assert_eq!(count_role(Role::AttributeFacts), 983);
    assert_eq!(count_role(Role::BusinessRules), 5);
    let rule_counts: Vec<u64> = validation
        .resources
        .iter()
        .filter(|r| r.role == Some(Role::BusinessRules))
        .flat_map(|r| r.records.iter())
        .filter_map(|r| r.expected_matches)
        .collect();
    let map: std::collections::BTreeMap<String, u64> = validation
        .resources
        .iter()
        .filter(|r| r.role == Some(Role::BusinessRules))
        .flat_map(|r| r.records.iter())
        .map(|r| {
            (
                r.record["rule_key"].as_str().unwrap().to_string(),
                r.expected_matches.unwrap_or(0),
            )
        })
        .collect();
    assert_eq!(map.get("high_potassium_advice"), Some(&86));
    assert_eq!(map.get("high_sodium_advice"), Some(&16));
    assert_eq!(map.get("high_protein_tag"), Some(&89));
    assert_eq!(map.get("high_fiber_tag"), Some(&60));
    assert_eq!(map.get("high_calcium_tag"), Some(&29));
    assert_eq!(rule_counts.len(), 5);
    // field_not_persisted aggregated warnings exist for source metadata columns.
    assert!(validation
        .issues
        .iter()
        .any(|i| i.code == "field_not_persisted" && i.severity == Severity::Warning));
    // canonical entity names normalize fullwidth punctuation.
    let norm_entity = validation
        .resources
        .iter()
        .find(|r| r.role == Some(Role::Entities))
        .unwrap()
        .records
        .iter()
        .find(|r| r.record["name"] == "低脂牛奶(1%)");
    assert!(norm_entity.is_some());
}

#[test]
fn multi_sheet_workbook_validates_expected_counts_and_warnings() {
    let bytes = std::fs::read(fixtures().join("multi_sheet.xlsx")).unwrap();
    let files = vec![upload(0, "multi_sheet.xlsx", bytes)];
    let (mut configs, _) = discover_all(&files);
    assert_eq!(configs.len(), 8);
    let hidden = configs
        .iter()
        .find(|c| c.sheet_name.as_deref() == Some("hidden_extra"))
        .unwrap();
    assert!(hidden.ignored);
    assert_eq!(hidden.sheet_state.as_deref(), Some("hidden"));
    // Map formula_note -> qualifiers.formula explicitly (contract §8.2 mapping).
    let facts = configs
        .iter_mut()
        .find(|c| c.sheet_name.as_deref() == Some("facts"))
        .unwrap();
    facts.schema = set_field_schema(
        &facts.schema,
        serde_json::json!({
            "source_index": 11,
            "source_name": "formula_note",
            "target": "qualifiers.formula",
            "type": "string",
            "required": false
        }),
    );
    let validation = validate_run(&files, &configs, PreviewLimits::default());
    let errors: Vec<_> = validation
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "errors: {errors:#?}");
    let codes: Vec<&str> = validation.issues.iter().map(|i| i.code.as_str()).collect();
    assert!(codes.contains(&"merged_cells_present"), "{codes:?}");
    assert!(codes.contains(&"formula_cached_value"), "{codes:?}");
    assert!(codes.contains(&"formula_without_cached_value"), "{codes:?}");
    assert!(codes.contains(&"sheet_hidden_ignored"), "{codes:?}");
    let count_role = |role: Role| -> usize {
        validation
            .resources
            .iter()
            .filter(|r| r.role == Some(role))
            .flat_map(|r| r.records.iter())
            .count()
    };
    assert_eq!(count_role(Role::OntologyClasses), 2);
    assert_eq!(count_role(Role::OntologyRelations), 2);
    assert_eq!(count_role(Role::OntologyAttributes), 2);
    assert_eq!(count_role(Role::Entities), 3);
    assert_eq!(count_role(Role::RelationFacts), 2);
    assert_eq!(count_role(Role::AttributeFacts), 2);
    assert_eq!(count_role(Role::BusinessRules), 1);
    let facts_res = validation
        .resources
        .iter()
        .find(|r| r.role == Some(Role::RelationFacts))
        .unwrap();
    assert_eq!(facts_res.records[0].record["marks"], "start");
    assert_eq!(
        facts_res.records[0].record["qualifiers"]["note"],
        "merged-note"
    );
    assert_eq!(
        facts_res.records[0].record["qualifiers"]["formula"],
        "cached-note"
    );
    assert!(facts_res.records[1].record["qualifiers"]
        .get("note")
        .is_none());
}

#[test]
fn same_role_sheets_compatible_vs_incompatible() {
    let good = std::fs::read(fixtures().join("multi_sheet_same_role.xlsx")).unwrap();
    let files = vec![upload(0, "multi_sheet_same_role.xlsx", good)];
    let (configs, _) = discover_all(&files);
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(!v
        .issues
        .iter()
        .any(|i| i.code == "multi_sheet_schema_incompatible"));
    assert_eq!(
        v.resources
            .iter()
            .filter(|r| r.role == Some(Role::Entities))
            .flat_map(|r| r.records.iter())
            .count(),
        3
    );

    let bad = std::fs::read(fixtures().join("multi_sheet_same_role_bad.xlsx")).unwrap();
    let files = vec![upload(0, "multi_sheet_same_role_bad.xlsx", bad)];
    let (configs, _) = discover_all(&files);
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(v
        .issues
        .iter()
        .any(|i| i.code == "multi_sheet_schema_incompatible"));
}

#[test]
fn multi_file_and_foreign_key_validation() {
    let dir = fixtures().join("multi_file");
    let files = vec![
        upload(
            0,
            "ontology.json",
            std::fs::read(dir.join("ontology.json")).unwrap(),
        ),
        upload(
            1,
            "entities.csv",
            std::fs::read(dir.join("entities.csv")).unwrap(),
        ),
        upload(
            2,
            "facts.csv",
            std::fs::read(dir.join("facts.csv")).unwrap(),
        ),
    ];
    let (mut configs, _) = discover_all(&files);
    let facts = configs
        .iter_mut()
        .find(|c| c.filename == "facts.csv")
        .unwrap();
    let mut schema: Schema = serde_json::from_value(facts.schema.clone()).unwrap();
    schema.foreign_keys.push(ForeignKey {
        fields: vec!["subject_ref".into()],
        reference: ForeignRef {
            filename: "entities.csv".into(),
            resource_key: "table:0".into(),
            fields: vec!["record_id".into()],
            scope: "run".into(),
        },
    });
    facts.schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        !v.issues.iter().any(|i| i.severity == Severity::Error),
        "{:#?}",
        v.issues
    );
    assert_eq!(
        v.resources
            .iter()
            .find(|r| r.filename == "facts.csv")
            .unwrap()
            .records
            .len(),
        1
    );

    let bad = fixtures().join("multi_file_bad_fk/facts.csv");
    let files = vec![
        upload(
            0,
            "ontology.json",
            std::fs::read(dir.join("ontology.json")).unwrap(),
        ),
        upload(
            1,
            "entities.csv",
            std::fs::read(dir.join("entities.csv")).unwrap(),
        ),
        upload(2, "facts.csv", std::fs::read(bad).unwrap()),
    ];
    let (mut configs, _) = discover_all(&files);
    let facts = configs
        .iter_mut()
        .find(|c| c.filename == "facts.csv")
        .unwrap();
    let mut schema: Schema = serde_json::from_value(facts.schema.clone()).unwrap();
    schema.foreign_keys.push(ForeignKey {
        fields: vec!["subject_ref".into()],
        reference: ForeignRef {
            filename: "entities.csv".into(),
            resource_key: "table:0".into(),
            fields: vec!["record_id".into()],
            scope: "run".into(),
        },
    });
    facts.schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(v.issues.iter().any(|i| i.code == "foreign_key_missing"));
    // Unknown FK target resource -> foreign_key_reference_invalid.
    let facts = configs
        .iter_mut()
        .find(|c| c.filename == "facts.csv")
        .unwrap();
    let mut schema: Schema = serde_json::from_value(facts.schema.clone()).unwrap();
    schema.foreign_keys[0].reference.filename = "missing.csv".into();
    facts.schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        v.issues
            .iter()
            .any(|i| i.code == "foreign_key_reference_invalid"),
        "{:#?}",
        v.issues
    );
}

#[test]
fn negative_files_and_limits_have_expected_codes() {
    let dir = fixtures().join("negative");
    for (file, code) in [
        ("binary_as.xlsx", "file_magic_mismatch"),
        ("truncated.xlsx", "workbook_corrupt"),
        ("macro_inside.xlsx", "macro_not_allowed"),
    ] {
        let f = upload(0, file, std::fs::read(dir.join(file)).unwrap());
        let d = discover_file(&f);
        assert!(
            d.issues.iter().any(|i| i.code == code),
            "{file}: {:?}",
            d.issues
        );
    }
    // header errors via direct validation
    for (file, code) in [
        ("duplicate_headers.csv", "header_duplicate"),
        ("blank_header.csv", "header_blank"),
    ] {
        let files = vec![upload(0, file, std::fs::read(dir.join(file)).unwrap())];
        let (mut configs, _) = discover_all(&files);
        configs[0].role = Some(Role::Entities);
        let v = validate_run(&files, &configs, PreviewLimits::default());
        assert!(
            v.issues.iter().any(|i| i.code == code),
            "{file}: {:#?}",
            v.issues
        );
    }
    // type coercion error
    let bytes = std::fs::read(dir.join("bad_types.csv")).unwrap();
    let files = vec![upload(0, "bad_types.csv", bytes)];
    let mut schema: Schema = serde_json::from_value(serde_json::json!({
        "fields": [
            {"source_index": 0, "source_name": "name", "target": "name", "type": "string", "required": true},
            {"source_index": 1, "source_name": "amount", "target": "potassium_mg", "type": "number"}
        ]
    }))
    .unwrap();
    schema.fields[1].target = "type_key".into();
    let cfg = ResourceConfig {
        filename: "bad_types.csv".into(),
        format: "csv".into(),
        resource_key: "table:0".into(),
        source_path: None,
        role: Some(Role::Entities),
        ignored: false,
        header_rows: 1,
        dialect: serde_json::json!({}),
        schema: serde_json::to_value(schema).unwrap(),
        mapping: serde_json::json!({}),
        sheet_name: None,
        sheet_index: None,
        sheet_state: None,
        file_position: Some(0),
    };
    // use an explicit number coercion error field on a known role target via custom
    let mut schema_v: Schema = serde_json::from_value(cfg.schema.clone()).unwrap();
    schema_v.fields[1].field_type = FieldType::Integer;
    schema_v.fields[1].target = "name".into();
    schema_v.fields[0].target = "type_key".into();
    let mut cfg = cfg;
    cfg.schema = serde_json::to_value(schema_v).unwrap();
    let v = validate_run(&files, &[cfg], PreviewLimits::default());
    assert!(
        v.issues.iter().any(|i| i.code == "type_coercion_failed"),
        "{:#?}",
        v.issues
    );

    // Row limit 422 path.
    let bytes = std::fs::read(dir.join("preview_over_limit.csv")).unwrap();
    let files = vec![upload(0, "preview_over_limit.csv", bytes)];
    let (configs, _) = discover_all(&files);
    let v = validate_run(
        &files,
        &configs,
        PreviewLimits {
            max_rows: 5,
            max_bytes: 1024 * 1024,
        },
    );
    assert!(v.limit_exceeded);

    // GB18030 decoding happens during discovery (sample shows Chinese headers).
    let f = upload(
        0,
        "gb18030.csv",
        std::fs::read(dir.join("gb18030.csv")).unwrap(),
    );
    let d = discover_file(&f);
    assert_eq!(d.resources.len(), 1);
    let headers = d.resources[0].header_guess["headers"].as_array().unwrap();
    assert_eq!(headers[0], "名称");
}

#[test]
fn kangyang_derived_workbook_matches_manifest() {
    let dir = fixtures().join("kangyang_derived");
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let bytes = std::fs::read(dir.join("kangyang_bundle.xlsx")).unwrap();
    let files = vec![upload(0, "kangyang_bundle.xlsx", bytes)];
    let (configs, _) = discover_all(&files);
    assert_eq!(configs.len(), 8);
    let v = validate_run(&files, &configs, PreviewLimits::default());
    let errors: Vec<_> = v
        .issues
        .iter()
        .filter(|i| i.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    let expected = &manifest["expected"];
    let count_role = |role: Role| -> usize {
        v.resources
            .iter()
            .filter(|r| r.role == Some(role))
            .flat_map(|r| r.records.iter())
            .count()
    };
    assert_eq!(
        count_role(Role::OntologyClasses) as u64,
        expected["classes"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::OntologyRelations) as u64,
        expected["relations"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::OntologyAttributes) as u64,
        expected["attributes"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::Entities) as u64,
        expected["entities"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::RelationFacts) as u64,
        expected["relation_facts"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::AttributeFacts) as u64,
        expected["attribute_facts"].as_u64().unwrap()
    );
    assert_eq!(
        count_role(Role::BusinessRules) as u64,
        expected["rules"].as_u64().unwrap()
    );
    assert!(expected["expected_rule_matches_total"].as_u64().unwrap() >= 1);
    assert_eq!(
        count_role(Role::BusinessRules),
        expected["rules"].as_u64().unwrap() as usize
    );
}
