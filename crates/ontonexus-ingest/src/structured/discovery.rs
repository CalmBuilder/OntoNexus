//! Resource discovery for uploads: format identity, standard bundle split, headers,
//! auto schema/mapping and bounded samples.

use super::limits::*;
use super::model::*;
use super::parser::*;
use super::schema::*;
use serde_json::{json, Map, Value};

fn default_dialect_json(format: FormatKind) -> Value {
    match format {
        FormatKind::Tsv => json!({"delimiter": "\t"}),
        _ => json!({}),
    }
}

fn schema_value(fields: Vec<Field>) -> Value {
    serde_json::to_value(Schema {
        fields,
        ..Default::default()
    })
    .unwrap_or_else(|_| json!({"fields": []}))
}

fn sample_for_cells(headers: &[String], rows: &[RawRow], header_row: i64) -> Value {
    let raw_rows: Vec<Value> = rows
        .iter()
        .take(MAX_SAMPLE_ROWS)
        .map(|r| r.value.clone())
        .collect();
    json!({
        "header_row": header_row,
        "headers": headers,
        "raw_rows": raw_rows,
    })
}

fn sample_for_objects(fields: &[Field], rows: &[RawRow], header_row: i64) -> Value {
    let headers: Vec<String> = fields.iter().map(|f| f.source_name.clone()).collect();
    let raw_rows: Vec<Value> = rows
        .iter()
        .take(MAX_SAMPLE_ROWS)
        .map(|r| {
            Value::Array(
                fields
                    .iter()
                    .map(|f| {
                        json_pointer_get(&r.value, &f.source_name)
                            .cloned()
                            .unwrap_or(Value::Null)
                    })
                    .collect(),
            )
        })
        .collect();
    json!({
        "header_row": header_row,
        "headers": headers,
        "raw_rows": raw_rows,
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "Keep source coordinates and parser options explicit when discovering a resource"
)]
fn resource_from_parsed(
    filename: &str,
    format: FormatKind,
    resource_key: &str,
    source_path: Option<String>,
    role: Option<Role>,
    ignored: bool,
    header_rows: i32,
    parsed: &ParsedResource,
    issues: &mut Vec<Issue>,
    standard_table: Option<&str>,
) -> DiscoveredResource {
    let dialect = default_dialect_json(format);
    let standard_table = standard_table.filter(|t| !t.is_empty());
    let auto = if standard_table.is_none() {
        role.map(|r| auto_schema(r, &parsed.headers))
    } else {
        None
    };
    let fields = if let Some(table) = standard_table {
        role.map(|r| standard_schema(r, table)).unwrap_or_default()
    } else if let Some(s) = &auto {
        s.fields.clone()
    } else {
        Vec::new()
    };
    let schema = if let Some(s) = &auto {
        if s.fields.is_empty() {
            json!({"fields": []})
        } else {
            serde_json::to_value(s).unwrap_or_else(|_| json!({"fields": []}))
        }
    } else if fields.is_empty() {
        json!({"fields": []})
    } else {
        schema_value(fields.clone())
    };
    let mapping = standard_mapping();
    let headers: Vec<String> = if parsed.is_objects && !fields.is_empty() {
        fields.iter().map(|f| f.source_name.clone()).collect()
    } else {
        parsed.headers.clone()
    };
    let sample = if parsed.is_objects && !fields.is_empty() {
        sample_for_objects(&fields, &parsed.rows, parsed.header_row_number)
    } else {
        sample_for_cells(&headers, &parsed.rows, parsed.header_row_number)
    };
    let current_header = if parsed.is_objects && !fields.is_empty() {
        headers
    } else {
        parsed.headers.clone()
    };
    for i in parsed.issues.iter() {
        let mut i = i.clone();
        if i.filename.is_none() {
            i.filename = Some(filename.to_string());
        }
        if i.resource_key.is_none() {
            i.resource_key = Some(resource_key.to_string());
        }
        issues.push(i);
    }
    DiscoveredResource {
        resource_key: resource_key.to_string(),
        source_path,
        sheet_name: None,
        sheet_index: None,
        sheet_state: None,
        role,
        ignored,
        header_rows,
        dialect,
        schema,
        mapping,
        row_count: Some(parsed.rows.len() as i64),
        header_guess: json!({
            "headers": current_header,
            "confidence": if standard_table.is_some() { "standard_bundle" } else if parsed.is_objects { "json_keys" } else { "first_row" }
        }),
        sample,
    }
}

fn discover_json(file: &UploadFile, format: FormatKind, mut issues: Vec<Issue>) -> DiscoveredFile {
    let filename = &file.filename;
    let lower = filename.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or(&lower);
    if format == FormatKind::Jsonl {
        // Bounded JSONL discovery: count non-empty lines, parse first rows.
        let text = match std::str::from_utf8(
            file.bytes
                .strip_prefix(&[0xEF, 0xBB, 0xBF])
                .unwrap_or(&file.bytes),
        ) {
            Ok(t) => t,
            Err(_) => {
                issues.push(Issue::error("json_parse_error", "JSONL must be UTF-8"));
                return DiscoveredFile {
                    format: format.as_str().into(),
                    resources: Vec::new(),
                    issues,
                };
            }
        };
        let mut rows = Vec::new();
        let mut total = 0usize;
        let mut first_headers: Vec<String> = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            total += 1;
            if rows.len() < 50 {
                match serde_json::from_str::<Value>(line.trim()) {
                    Ok(Value::Object(obj)) => {
                        for key in obj.keys() {
                            if !first_headers.contains(key) {
                                first_headers.push(key.clone());
                            }
                        }
                        rows.push(RawRow {
                            row_number: (idx + 1) as i64,
                            value: Value::Object(obj),
                        });
                    }
                    Ok(_) => issues.push(Issue::error(
                        "json_unsupported_shape",
                        "JSONL row must be a JSON object",
                    )),
                    Err(e) => issues.push(Issue::error(
                        "json_parse_error",
                        format!("invalid JSONL line: {e}"),
                    )),
                }
            } else if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(line.trim()) {
                // Auto-schema keys union across all rows, not only the 50-row sample.
                for key in obj.keys() {
                    if !first_headers.contains(key) {
                        first_headers.push(key.clone());
                    }
                }
            }
        }
        let (role, table) = if stem == "knowledge_atoms" {
            (Some(Role::RelationFacts), Some("knowledge_atoms"))
        } else if stem == "entity_attributes" {
            (Some(Role::AttributeFacts), Some("entity_attributes"))
        } else {
            (
                infer_role_from_name(filename).or_else(|| infer_role_from_headers(&first_headers)),
                None,
            )
        };
        let auto = if table.is_none() {
            role.map(|r| auto_schema(r, &first_headers))
        } else {
            None
        };
        let fields = if let Some(t) = table {
            role.map(|r| standard_schema(r, t)).unwrap_or_default()
        } else if let Some(s) = &auto {
            s.fields.clone()
        } else {
            Vec::new()
        };
        let schema = if let Some(s) = &auto {
            if s.fields.is_empty() {
                json!({"fields": []})
            } else {
                serde_json::to_value(s).unwrap_or_else(|_| json!({"fields": []}))
            }
        } else if fields.is_empty() {
            json!({"fields": []})
        } else {
            schema_value(fields.clone())
        };
        let sample = if table.is_some() && !fields.is_empty() {
            sample_for_objects(&fields, &rows, 1)
        } else {
            let headers = if columns_empty(&first_headers) {
                fields.iter().map(|f| f.source_name.clone()).collect()
            } else {
                first_headers.clone()
            };
            json!({
                "header_row": 1,
                "headers": headers,
                "raw_rows": rows.iter().take(MAX_SAMPLE_ROWS).map(|r| r.value.clone()).collect::<Vec<_>>(),
            })
        };
        let headers_for_guess = if table.is_some() && !fields.is_empty() {
            fields
                .iter()
                .map(|f| f.source_name.clone())
                .collect::<Vec<_>>()
        } else {
            first_headers
        };
        let resource = DiscoveredResource {
            resource_key: "table:0".into(),
            source_path: None,
            sheet_name: None,
            sheet_index: None,
            sheet_state: None,
            role,
            ignored: false,
            header_rows: 1,
            dialect: json!({}),
            schema,
            mapping: standard_mapping(),
            row_count: Some(total as i64),
            header_guess: json!({
                "headers": headers_for_guess,
                "confidence": if table.is_some() { "standard_bundle" } else { "json_keys" }
            }),
            sample,
        };
        return DiscoveredFile {
            format: format.as_str().into(),
            resources: vec![resource],
            issues,
        };
    }

    // .json: parse top-level value to detect standard bundle arrays.
    let text = match std::str::from_utf8(
        file.bytes
            .strip_prefix(&[0xEF, 0xBB, 0xBF])
            .unwrap_or(&file.bytes),
    ) {
        Ok(t) => t,
        Err(_) => {
            issues.push(Issue::error("json_parse_error", "JSON must be UTF-8"));
            return DiscoveredFile {
                format: "json".into(),
                resources: Vec::new(),
                issues,
            };
        }
    };
    let value: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            issues.push(Issue::error(
                "json_parse_error",
                format!("invalid JSON: {e}"),
            ));
            return DiscoveredFile {
                format: "json".into(),
                resources: Vec::new(),
                issues,
            };
        }
    };
    let mut resources = Vec::new();
    if let Value::Object(map) = &value {
        let bundle_order = [
            ("classes", Role::OntologyClasses, "classes"),
            ("relations", Role::OntologyRelations, "relations"),
            ("attributes", Role::OntologyAttributes, "attributes"),
            ("entities", Role::Entities, "entities"),
            ("attribute_defs", Role::OntologyAttributes, "attribute_defs"),
            ("rule_defs", Role::BusinessRules, "rule_defs"),
            ("relation_facts", Role::RelationFacts, ""),
            ("attribute_facts", Role::AttributeFacts, ""),
            ("business_rules", Role::BusinessRules, ""),
        ];
        let recognized = bundle_order
            .iter()
            .any(|(key, _, _)| map.get(*key).is_some_and(Value::is_array));
        if recognized {
            let mut idx = 0usize;
            for (key, role, table) in bundle_order {
                if map.get(key).is_some_and(Value::is_array) {
                    let source_path = format!("/{key}");
                    let resource_key = format!("table:{idx}");
                    idx += 1;
                    match read_json_resource(
                        &file.bytes,
                        FormatKind::Json,
                        filename,
                        file.position,
                        &resource_key,
                        Some(&source_path),
                    ) {
                        Ok(parsed) => {
                            resources.push(resource_from_parsed(
                                filename,
                                FormatKind::Json,
                                &resource_key,
                                Some(source_path),
                                Some(role),
                                false,
                                1,
                                &parsed,
                                &mut issues,
                                Some(table),
                            ));
                        }
                        Err(mut i) => {
                            i.file_position = Some(file.position);
                            i.filename = Some(filename.clone());
                            issues.push(i);
                        }
                    }
                }
            }
            return DiscoveredFile {
                format: "json".into(),
                resources,
                issues,
            };
        }
    }
    let allowed_standard = match (stem, &value) {
        ("entities", Value::Array(_)) => Some((Role::Entities, "entities")),
        ("ontology", Value::Object(_)) => None,
        _ => None,
    };
    let resource_key = "table:0";
    match read_json_resource(
        &file.bytes,
        FormatKind::Json,
        filename,
        file.position,
        resource_key,
        None,
    ) {
        Ok(parsed) => {
            let (role, table) = if let Some((r, t)) = allowed_standard {
                (Some(r), Some(t))
            } else {
                (
                    infer_role_from_name(filename).or_else(|| {
                        infer_role_from_headers(&parsed.headers).or_else(|| {
                            parsed.rows.first().and_then(|r| {
                                r.value
                                    .as_object()
                                    .map(|o| o.keys().cloned().collect::<Vec<_>>())
                                    .and_then(|keys| infer_role_from_headers(&keys))
                            })
                        })
                    }),
                    None,
                )
            };
            resources.push(resource_from_parsed(
                filename,
                FormatKind::Json,
                resource_key,
                None,
                role,
                false,
                1,
                &parsed,
                &mut issues,
                table,
            ));
        }
        Err(mut i) => {
            i.file_position = Some(file.position);
            i.filename = Some(filename.clone());
            issues.push(i);
        }
    }
    DiscoveredFile {
        format: "json".into(),
        resources,
        issues,
    }
}

fn columns_empty(v: &[String]) -> bool {
    v.is_empty()
}

fn infer_role_from_headers(headers: &[String]) -> Option<Role> {
    let norm: std::collections::HashSet<String> = headers
        .iter()
        .filter_map(|h| {
            let h = h.trim().to_ascii_lowercase().replace([' ', '-'], "_");
            if h.is_empty() {
                None
            } else {
                Some(h)
            }
        })
        .collect();
    let has = |name: &str| norm.contains(name);
    if has("conditions") && has("conclusion") && (has("name") || has("rule_name")) {
        return Some(Role::BusinessRules);
    }
    if has("predicate") && (has("subject") || has("subject.name")) {
        return Some(Role::RelationFacts);
    }
    if (has("attribute") || has("attribute_key")) && has("value") && has("subject") {
        return Some(Role::AttributeFacts);
    }
    if (has("name") || has("名称")) && (has("type_key") || has("类型键")) {
        return Some(Role::Entities);
    }
    if has("key") && has("label") {
        if has("datatype") {
            return Some(Role::OntologyAttributes);
        }
        if has("kind") || has("temporal") || has("domains") || has("ranges") {
            return Some(Role::OntologyRelations);
        }
        return Some(Role::OntologyClasses);
    }
    None
}

pub fn discover_file(file: &UploadFile) -> DiscoveredFile {
    let (format, mut file_issues) = match detect_format(&file.filename, &file.bytes) {
        Ok((f, issues)) => (f, issues),
        Err(mut issue) => {
            issue.file_position = Some(file.position);
            issue.filename = Some(file.filename.clone());
            let ext = file
                .filename
                .rsplit('.')
                .next()
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            let fmt = match ext.as_str() {
                "json" => "json",
                "jsonl" | "ndjson" => "jsonl",
                "csv" => "csv",
                "tsv" => "tsv",
                "xlsx" => "xlsx",
                "xls" => "xls",
                "ods" => "ods",
                _ => "",
            };
            return DiscoveredFile {
                format: fmt.into(),
                resources: Vec::new(),
                issues: vec![issue],
            };
        }
    };
    for i in file_issues.iter_mut() {
        i.file_position = Some(file.position);
        i.filename = Some(file.filename.clone());
    }
    if format.is_objects() {
        let mut discovered = discover_json(file, format, file_issues);
        for i in discovered.issues.iter_mut() {
            if i.file_position.is_none() {
                i.file_position = Some(file.position);
            }
            if i.filename.is_none() {
                i.filename = Some(file.filename.clone());
            }
        }
        return discovered;
    }
    if format.is_workbook() {
        if format == FormatKind::Ods && !super::parser::ods_merge_scan_ok(&file.bytes) {
            let mut i = Issue::warning(
                "merged_cells_unverified",
                "ODS merged-cell markup could not be inspected",
            );
            i.file_position = Some(file.position);
            i.filename = Some(file.filename.clone());
            file_issues.push(i);
        }
        let meta = match workbook_meta(&file.bytes, format) {
            Ok(m) => m,
            Err(mut i) => {
                i.file_position = Some(file.position);
                i.filename = Some(file.filename.clone());
                file_issues.push(i);
                return DiscoveredFile {
                    format: format.as_str().into(),
                    resources: Vec::new(),
                    issues: file_issues,
                };
            }
        };
        let mut resources = Vec::new();
        let mut issues = file_issues;
        for sheet in meta.sheets {
            let resource_key = format!("sheet:{}:{}", sheet.index, sheet.name);
            let role = infer_role_from_name(&sheet.name);
            match read_workbook_sheet(
                &file.bytes,
                format,
                &sheet.name,
                &Dialect::from_value(&json!({})).unwrap(),
                &file.filename,
                file.position,
                &resource_key,
            ) {
                Ok(parsed) => {
                    let mut r = resource_from_parsed(
                        &file.filename,
                        format,
                        &resource_key,
                        None,
                        role,
                        sheet.ignored_default,
                        1,
                        &parsed,
                        &mut issues,
                        None,
                    );
                    r.sheet_name = Some(sheet.name.clone());
                    r.sheet_index = Some(sheet.index as i32);
                    r.sheet_state = Some(sheet.visible.clone());
                    r.header_guess["confidence"] = json!("sheet_name");
                    resources.push(r);
                }
                Err(mut i) => {
                    i.file_position = Some(file.position);
                    i.filename = Some(file.filename.clone());
                    i.resource_key = Some(resource_key.clone());
                    issues.push(i);
                    // Keep a placeholder resource so preview re-reads this sheet and
                    // reports the blocker with resource identity instead of silently
                    // dropping the sheet from the run.
                    resources.push(DiscoveredResource {
                        resource_key: resource_key.clone(),
                        source_path: None,
                        sheet_name: Some(sheet.name.clone()),
                        sheet_index: Some(sheet.index as i32),
                        sheet_state: Some(sheet.visible.clone()),
                        role,
                        ignored: sheet.ignored_default,
                        header_rows: 1,
                        dialect: default_dialect_json(format),
                        schema: json!({"fields": []}),
                        mapping: standard_mapping(),
                        row_count: None,
                        header_guess: json!({"headers": [], "confidence": "sheet_name"}),
                        sample: json!({"header_row": 1, "headers": [], "raw_rows": []}),
                    });
                }
            }
        }
        return DiscoveredFile {
            format: format.as_str().into(),
            resources,
            issues,
        };
    }
    // CSV/TSV
    let dialect = Dialect::from_value(&json!({
        "delimiter": if format == FormatKind::Tsv { json!("\t") } else { Value::Null }
    }))
    .unwrap();
    let resource_key = "table:0";
    match read_tabular(
        &file.bytes,
        format,
        &dialect,
        &file.filename,
        file.position,
        resource_key,
    ) {
        Ok(parsed) => {
            let role = infer_role_from_name(&file.filename)
                .or_else(|| infer_role_from_headers(&parsed.headers));
            let mut issues = file_issues;
            let resource = resource_from_parsed(
                &file.filename,
                format,
                resource_key,
                None,
                role,
                false,
                1,
                &parsed,
                &mut issues,
                None,
            );
            DiscoveredFile {
                format: format.as_str().into(),
                resources: vec![resource],
                issues,
            }
        }
        Err(mut i) => {
            i.file_position = Some(file.position);
            i.filename = Some(file.filename.clone());
            file_issues.push(i);
            DiscoveredFile {
                format: format.as_str().into(),
                resources: Vec::new(),
                issues: file_issues,
            }
        }
    }
}

/// Build a table from a manifest (used by tests/UI preview examples).
pub fn manifest_example() -> Value {
    let mut m = Map::new();
    m.insert("schema_version".into(), json!("dataset-import/v1"));
    Value::Object(m)
}
