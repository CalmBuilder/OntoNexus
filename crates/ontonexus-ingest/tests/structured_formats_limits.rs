//! Parser/validation regression for remaining formats, ODS merge paths, transforms,
//! constraints and hard limits (contract §7.1/§7.4/§8.3).

use ontonexus_ingest::structured::parser::{read_tabular, read_workbook_sheet, validate_filename};
use ontonexus_ingest::structured::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::io::{Cursor, Write};
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/structured")
}
fn upload(filename: &str, bytes: Vec<u8>) -> UploadFile {
    UploadFile {
        position: 0,
        filename: filename.to_string(),
        bytes,
    }
}
fn discover_all(files: &[UploadFile]) -> Vec<ResourceConfig> {
    let mut configs = Vec::new();
    for f in files {
        let d = discover_file(f);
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
    configs
}
fn codes(v: &RunValidation) -> BTreeSet<String> {
    v.issues.iter().map(|i| i.code.clone()).collect()
}

#[test]
fn xls_xlsx_ods_merged_cells_and_formula_paths() {
    let dialect = Dialect::from_value(&json!({})).unwrap();
    for (file, format) in [
        ("merged.xlsx", parser::FormatKind::Xlsx),
        ("merged.xls", parser::FormatKind::Xls),
        ("merged.ods", parser::FormatKind::Ods),
    ] {
        let bytes = std::fs::read(fixtures().join(file)).unwrap();
        let parsed = read_workbook_sheet(&bytes, format, "Data", &dialect, file, 0, "sheet:0:Data")
            .unwrap_or_else(|e| panic!("{file}: {e:?}"));
        assert_eq!(parsed.headers[0], "label", "{file}");
        assert_eq!(parsed.headers[1], "value", "{file}");
        assert_eq!(parsed.rows.len(), 2, "{file}");
        assert_eq!(parsed.merges.len(), 1, "{file}");
        assert_eq!(parsed.merges[0].a1(), "A2:A3", "{file}");
        if format == parser::FormatKind::Ods {
            assert!(
                parsed
                    .issues
                    .iter()
                    .any(|i| i.code == "formula_cached_value"),
                "{:?}",
                parsed.issues
            );
        }
    }
    let unverified = std::fs::read(fixtures().join("merged_unverified.ods")).unwrap();
    let d = discover_file(&upload("merged_unverified.ods", unverified));
    assert!(
        d.issues.iter().any(|i| i.code == "merged_cells_unverified"),
        "{:?}",
        d.issues
    );
}

#[test]
fn formula_cache_sheet_visibility_and_many_sheets_fixtures() {
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let bytes = std::fs::read(fixtures().join("formula_cache.xlsx")).unwrap();
    let parsed = read_workbook_sheet(
        &bytes,
        parser::FormatKind::Xlsx,
        "Data",
        &dialect,
        "formula_cache.xlsx",
        0,
        "sheet:0:Data",
    )
    .unwrap();
    let issue_codes: Vec<String> = parsed.issues.iter().map(|i| i.code.clone()).collect();
    assert!(
        issue_codes.iter().any(|c| c == "formula_cached_value"),
        "{issue_codes:?}"
    );
    assert!(
        issue_codes
            .iter()
            .any(|c| c == "formula_without_cached_value"),
        "{issue_codes:?}"
    );
    assert_eq!(parsed.rows.len(), 1);
    assert_eq!(parsed.rows[0].value[0], serde_json::json!(2.0));

    let vis = std::fs::read(fixtures().join("sheet_visibility.xlsx")).unwrap();
    let d = discover_file(&upload("sheet_visibility.xlsx", vis));
    assert_eq!(d.resources.len(), 3);
    assert_eq!(
        d.resources
            .iter()
            .map(|r| r.sheet_name.clone().unwrap())
            .collect::<Vec<_>>(),
        vec!["First", "Hidden", "VeryHidden"]
    );
    assert!(!d.resources[0].ignored);
    assert!(d.resources[1].ignored);
    assert_eq!(d.resources[1].sheet_state.as_deref(), Some("hidden"));
    assert!(d.resources[2].ignored);
    assert_eq!(d.resources[2].sheet_state.as_deref(), Some("very_hidden"));
    let v = validate_run(
        &[upload(
            "sheet_visibility.xlsx",
            std::fs::read(fixtures().join("sheet_visibility.xlsx")).unwrap(),
        )],
        &discover_all(&[upload(
            "sheet_visibility.xlsx",
            std::fs::read(fixtures().join("sheet_visibility.xlsx")).unwrap(),
        )]),
        PreviewLimits::default(),
    );
    assert_eq!(
        v.issues
            .iter()
            .filter(|i| i.code == "sheet_hidden_ignored")
            .count(),
        2
    );

    let many = std::fs::read(fixtures().join("many_sheets.xlsx")).unwrap();
    let d = discover_file(&upload("many_sheets.xlsx", many));
    assert_eq!(d.resources.len(), 105);
    assert_eq!(d.resources[0].sheet_name.as_deref(), Some("s001"));
    assert_eq!(d.resources[104].sheet_name.as_deref(), Some("s105"));
    assert_eq!(d.resources[104].row_count, Some(1));
}

#[test]
fn tsv_csv_dialects_jsonl_and_json_shapes() {
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let tsv = b"record_id\tname\ttype_key\r\nE1\t\xe8\x8b\xb9\xe6\x9e\x9c\tfood\r\n";
    let parsed = read_tabular(
        tsv,
        parser::FormatKind::Tsv,
        &dialect,
        "entities.tsv",
        0,
        "table:0",
    )
    .unwrap();
    assert_eq!(parsed.headers, vec!["record_id", "name", "type_key"]);
    assert_eq!(parsed.rows.len(), 1);
    assert_eq!(parsed.rows[0].value[1], "苹果");
    // entity_attributes.tsv is an attribute-facts table, not an entities table.
    let attr_tsv = b"record_id\tsubject\tsubject_type\tattribute\tvalue\nA1\t\xe8\x8b\xb9\xe6\x9e\x9c\tfood\tnote\tx\n";
    let d_attr = discover_file(&upload("entity_attributes.tsv", attr_tsv.to_vec()));
    assert_eq!(d_attr.resources[0].role, Some(Role::AttributeFacts));

    // Custom delimiter + quote + embedded newline/comma.
    let csv = "name;type_key;note\n\"苹果\";food;\"line1\nline2, comma\"\n";
    let custom =
        Dialect::from_value(&json!({"delimiter":";","quote_char":"\"","header_start_row":1}))
            .unwrap();
    let parsed = read_tabular(
        csv.as_bytes(),
        parser::FormatKind::Csv,
        &custom,
        "entities.csv",
        0,
        "table:0",
    )
    .unwrap();
    assert_eq!(parsed.headers, vec!["name", "type_key", "note"]);
    assert_eq!(parsed.rows.len(), 1);
    assert_eq!(parsed.rows[0].value[2], "line1\nline2, comma");

    // Delimiter guessing fallback emits delimiter_guessed info.
    let parsed = read_tabular(
        b"name\n\xe8\x8b\xb9\xe6\x9e\x9c\n",
        parser::FormatKind::Csv,
        &dialect,
        "entities.csv",
        0,
        "table:0",
    )
    .unwrap();
    assert!(parsed.issues.iter().any(|i| i.code == "delimiter_guessed"));
    assert_eq!(parsed.headers.len(), 1);

    // NDJSON vs JSON array/object resource shapes; malformed rows surface issues.
    let ndjson = b"{\"record_id\":\"E1\",\"name\":\"A\",\"type_key\":\"food\"}\n\n{\"record_id\":\"E2\",\"name\":\"B\",\"type_key\":\"food\"}\n";
    let d = discover_file(&upload("entities.jsonl", ndjson.to_vec()));
    assert_eq!(d.resources.len(), 1);
    assert_eq!(d.resources[0].role, Some(Role::Entities));
    assert_eq!(d.resources[0].row_count, Some(2));

    let bad_jsonl = b"{\"name\":\"A\"}\nnot-json\n";
    let d = discover_file(&upload("entities.jsonl", bad_jsonl.to_vec()));
    assert!(d.issues.iter().any(|i| i.code == "json_parse_error"));

    let arr = br#"[{"key":"food","label":"Food"}]"#;
    let d = discover_file(&upload("classes.json", arr.to_vec()));
    assert_eq!(d.resources.len(), 1);
    assert_eq!(d.resources[0].role, Some(Role::OntologyClasses));
    let v = validate_run(
        &[upload("classes.json", arr.to_vec())],
        &discover_all(&[upload("classes.json", arr.to_vec())]),
        PreviewLimits::default(),
    );
    assert!(
        !v.issues.iter().any(|i| i.severity == Severity::Error),
        "{:?}",
        v.issues
    );
}

#[test]
fn transforms_and_constraints_apply_and_validate() {
    let csv = b"record_id,name,type_key,aliases\nE1,  Apple ,food,red;green\nE2,Apple,food,red\n";
    let files = vec![upload("entities.csv", csv.to_vec())];
    let mut configs = discover_all(&files);
    assert_eq!(configs[0].role, Some(Role::Entities));
    let mut schema: Schema = serde_json::from_value(configs[0].schema.clone()).unwrap();
    // Trim name, split aliases, unique constraint on name.
    for f in schema.fields.iter_mut() {
        if f.target == "name" {
            f.transform = serde_json::from_value(json!({"kind":"trim"})).unwrap();
            f.constraints.unique = true;
        }
        if f.target == "aliases" {
            f.field_type = FieldType::StringArray;
            f.transform = serde_json::from_value(json!({
                "kind":"split","delimiter":";","trim_items":true,"drop_empty":true
            }))
            .unwrap();
        }
        if f.target == "type_key" {
            f.transform = serde_json::from_value(json!({
                "kind":"value_map","map":{"food":"food"},"on_unmapped":"keep"
            }))
            .unwrap();
            f.constraints.enum_values = Some(vec![json!("food")]);
        }
    }
    schema.fields.push(Field {
        source_index: 1,
        source_name: "name".into(),
        target: "description".into(),
        field_type: FieldType::String,
        required: false,
        missing_values: vec!["".into()],
        transform: serde_json::from_value(json!({"kind":"constant","value":"from-constant"}))
            .unwrap(),
        constraints: Constraints::default(),
    });
    configs[0].schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    let issue_codes = codes(&v);
    assert!(
        issue_codes.contains("constraint_unique_violation")
            || issue_codes.contains("field_not_applicable"),
        "{issue_codes:?} issues={:#?}",
        v.issues
    );
    // Entities have no description target; constant target is rejected as unknown field target.
    assert!(
        issue_codes.contains("unknown_field_target"),
        "{issue_codes:?}"
    );

    // Valid transforms/constraints with ontology.classes JSON parse and string_array.
    let files = vec![upload(
        "classes.csv",
        b"key,label,parents\nfood,Food,\"[\"\"base\"\"]\"\n".to_vec(),
    )];
    let mut configs = discover_all(&files);
    configs[0].role = Some(Role::OntologyClasses);
    let mut schema: Schema = serde_json::from_value(configs[0].schema.clone()).unwrap();
    for f in schema.fields.iter_mut() {
        if f.target == "key" {
            f.transform = serde_json::from_value(json!({"kind":"trim"})).unwrap();
        }
        if f.target == "parents" {
            f.transform = serde_json::from_value(json!({"kind":"json_parse"})).unwrap();
        }
    }
    configs[0].schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        !v.issues.iter().any(|i| i.severity == Severity::Error),
        "{:#?}",
        v.issues
    );
    assert_eq!(v.resources[0].records[0].record["key"], "food");
    assert_eq!(v.resources[0].records[0].record["parents"], json!(["base"]));

    // Constraints range/enum violations on a numeric attribute fact.
    let bundle = json!({
        "classes": [{"key":"food","label":"Food"}],
        "attributes": [{"key":"score","label":"Score","datatype":"number","domains":["food"]}],
        "entities": [{"record_id":"E1","name":"Apple","type_key":"food"}],
        "attribute_facts": [{"record_id":"A1","subject":"Apple","subject_type":"food","attribute":"score","value":"5"}]
    });
    let bytes = serde_json::to_vec(&bundle).unwrap();
    let files = vec![upload("bundle.json", bytes)];
    let mut configs = discover_all(&files);
    let attr = configs
        .iter_mut()
        .find(|c| c.role == Some(Role::AttributeFacts))
        .unwrap();
    let mut schema: Schema = serde_json::from_value(attr.schema.clone()).unwrap();
    for f in schema.fields.iter_mut() {
        if f.target == "value" {
            f.field_type = FieldType::Number;
            f.constraints.min = Some(10.0);
            f.constraints.max = Some(20.0);
        }
        if f.target == "attribute" {
            f.constraints.enum_values = Some(vec![json!("score")]);
        }
    }
    attr.schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("constraint_range_violation"),
        "schema={:?} issues={:#?}",
        configs
            .iter()
            .find(|c| c.role == Some(Role::AttributeFacts))
            .map(|c| c.schema.clone()),
        v.issues
    );
    // Enum violation
    let attr = configs
        .iter_mut()
        .find(|c| c.role == Some(Role::AttributeFacts))
        .unwrap();
    let mut schema: Schema = serde_json::from_value(attr.schema.clone()).unwrap();
    for f in schema.fields.iter_mut() {
        if f.target == "value" {
            f.constraints.min = None;
            f.constraints.max = None;
        }
        if f.target == "attribute" {
            f.constraints.enum_values = Some(vec![json!("other")]);
        }
    }
    attr.schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("constraint_enum_violation"),
        "{:#?}",
        v.issues
    );
}

#[test]
fn hard_limits_cell_too_long_rows_columns_and_zip_guards() {
    let dialect = Dialect::from_value(&json!({})).unwrap();
    // Too many columns.
    let mut header: Vec<String> = (0..=MAX_SHEET_COLUMNS).map(|i| format!("c{i}")).collect();
    header.push(String::new());
    let head_line = header[..=MAX_SHEET_COLUMNS].join("\t");
    let err = read_tabular(
        head_line.as_bytes(),
        parser::FormatKind::Tsv,
        &dialect,
        "many_cols.tsv",
        0,
        "table:0",
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_columns");

    // Too many rows.
    let mut many_rows = String::from("name\n");
    for _ in 0..=MAX_SHEET_ROWS {
        many_rows.push_str("x\n");
    }
    let err = read_tabular(
        many_rows.as_bytes(),
        parser::FormatKind::Csv,
        &dialect,
        "many_rows.csv",
        0,
        "table:0",
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_rows");

    // Cell too long through validation.
    let long = "x".repeat(MAX_CELL_CHARS + 1);
    let csv = format!("record_id,name,type_key\nE1,{long},food\n");
    let files = vec![upload("entities.csv", csv.into_bytes())];
    let configs = discover_all(&files);
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(codes(&v).contains("cell_too_long"), "{:#?}", v.issues);

    // Duplicate primary key fixture reaches duplicate_primary_key.
    let files = vec![upload(
        "entities.csv",
        std::fs::read(fixtures().join("negative/duplicate_pk.csv")).unwrap(),
    )];
    let mut configs = discover_all(&files);
    configs[0].role = Some(Role::Entities);
    let schema_probe = configs[0].schema.clone();
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("duplicate_primary_key"),
        "schema={} issues={:#?}",
        schema_probe,
        v.issues
    );

    // Empty and bad filenames (preview issue codes per §7.4).
    assert_eq!(detect_format("x.csv", b"").unwrap_err().code, "file_empty");
    assert_eq!(
        detect_format("../x.csv", b"a").unwrap_err().code,
        "bad_filename"
    );
    assert_eq!(
        detect_format("x.exe", b"a").unwrap_err().code,
        "file_unsupported_format"
    );
    let empty_discovery = discover_file(&upload("empty.csv", Vec::new()));
    assert!(empty_discovery
        .issues
        .iter()
        .any(|i| i.code == "file_empty"));
    let bad_discovery = discover_file(&upload("x.exe", b"not allowed".to_vec()));
    assert!(bad_discovery
        .issues
        .iter()
        .any(|i| i.code == "file_unsupported_format"));

    // Zip entry limit: 1025 entries in an xlsx zip.
    use zip::write::SimpleFileOptions;
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(b"<workbook/>").unwrap();
        for i in 0..=MAX_ZIP_ENTRIES {
            zw.start_file(format!("f{i}.txt"), opts).unwrap();
            zw.write_all(b"x").unwrap();
        }
        zw.finish().unwrap();
    }
    let zip_bytes = zip_buf.into_inner();
    let err = detect_format("too_many_entries.xlsx", &zip_bytes).unwrap_err();
    assert_eq!(err.code, "zip_entry_limit_exceeded");

    // Zip ratio limit: 1 MiB of zeros deflated in a tiny workbook entry.
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(&vec![b'0'; 1024 * 1024]).unwrap();
        zw.finish().unwrap();
    }
    let zip_bytes = zip_buf.into_inner();
    let err = detect_format("ratio.xlsx", &zip_bytes).unwrap_err();
    assert_eq!(err.code, "zip_ratio_limit_exceeded");

    // Zip declared uncompressed-size limit: patch central directory size field.
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(b"<workbook/>").unwrap();
        zw.finish().unwrap();
    }
    let mut zip_bytes = zip_buf.into_inner();
    // Patch uncompressed size in both local file header (offset 22) and central directory (offset 24).
    if let Some(pos) = zip_bytes.windows(4).position(|w| w == b"PK\x01\x02") {
        let size = MAX_ZIP_UNCOMPRESSED_BYTES as u32 + 1;
        zip_bytes[pos + 24..pos + 28].copy_from_slice(&size.to_le_bytes());
    }
    if let Some(pos) = zip_bytes.windows(4).position(|w| w == b"PK\x03\x04") {
        let size = MAX_ZIP_UNCOMPRESSED_BYTES as u32 + 1;
        zip_bytes[pos + 22..pos + 26].copy_from_slice(&size.to_le_bytes());
    }
    let err = detect_format("declared_huge.xlsx", &zip_bytes).unwrap_err();
    assert_eq!(err.code, "zip_uncompressed_limit_exceeded");

    // Lying header: declared uncompressed size is tiny while the deflated entry
    // actually inflates to 1 MiB; the bounded reader must catch it before parsing.
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(&vec![b'0'; 1024 * 1024]).unwrap();
        zw.finish().unwrap();
    }
    let mut lying = zip_buf.into_inner();
    for sig in [b"PK\x01\x02".as_slice(), b"PK\x03\x04".as_slice()] {
        if let Some(pos) = lying.windows(4).position(|w| w == sig) {
            let size_off = if sig == b"PK\x01\x02" { 24 } else { 22 };
            let small = 16u32;
            lying[pos + size_off..pos + size_off + 4].copy_from_slice(&small.to_le_bytes());
            // Make compressed_size large enough that declared ratio is innocent.
            let comp_off = if sig == b"PK\x01\x02" { 20 } else { 18 };
            let comp = 1024u32;
            lying[pos + comp_off..pos + comp_off + 4].copy_from_slice(&comp.to_le_bytes());
        }
    }
    let err = detect_format("lying.xlsx", &lying).unwrap_err();
    assert!(
        matches!(
            err.code.as_str(),
            "zip_uncompressed_limit_exceeded" | "zip_ratio_limit_exceeded" | "workbook_corrupt"
        ),
        "unexpected code {}",
        err.code
    );
}

#[test]
fn workbook_sheet_limit_and_cell_limit_on_workbook() {
    use zip::write::SimpleFileOptions;
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("[Content_Types].xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#).unwrap();
        zw.start_file("_rels/.rels", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
        let mut sheets = String::new();
        let mut rels = String::new();
        for i in 1..=201 {
            sheets.push_str(&format!(
                r#"<sheet name="S{i}" sheetId="{i}" r:id="rId{i}"/>"#
            ));
            rels.push_str(&format!(r#"<Relationship Id="rId{i}" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet{i}.xml"/>"#));
        }
        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets>{sheets}</sheets></workbook>"#
        );
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(workbook.as_bytes()).unwrap();
        let rels_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{rels}</Relationships>"#
        );
        zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zw.write_all(rels_xml.as_bytes()).unwrap();
        for i in 1..=201 {
            zw.start_file(format!("xl/worksheets/sheet{i}.xml"), opts)
                .unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#).unwrap();
        }
        zw.finish().unwrap();
    }
    let bytes = zip_buf.into_inner();
    let d = discover_file(&upload("too_many_sheets.xlsx", bytes));
    assert!(
        d.issues
            .iter()
            .any(|i| i.code == "workbook_sheet_limit_exceeded"),
        "{:?}",
        d.issues
    );
}

#[test]
fn sheet_cell_limit_and_filename_and_file_size_boundaries() {
    use zip::write::SimpleFileOptions;
    // Sparse sheet whose bounding range is 500 columns x 4002 rows = 2,001,000 cells.
    let last_col = parser::col_name((MAX_SHEET_COLUMNS - 13) as u32); // col index 499
    assert_eq!(last_col, "SF");
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("[Content_Types].xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#).unwrap();
        zw.start_file("_rels/.rels", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
        zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
        zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        let sheet = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>h</t></is></c></row><row r="4002"><c r="{last_col}4002" t="inlineStr"><is><t>v</t></is></c></row></sheetData></worksheet>"#
        );
        zw.write_all(sheet.as_bytes()).unwrap();
        zw.finish().unwrap();
    }
    let bytes = zip_buf.into_inner();
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let err = read_workbook_sheet(
        &bytes,
        parser::FormatKind::Xlsx,
        "Data",
        &dialect,
        "too_many_cells.xlsx",
        0,
        "sheet:0:Data",
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_cells");
    let long_name = format!("{}.csv", "a".repeat(MAX_FILENAME_BYTES));
    assert_eq!(
        validate_filename(&long_name).unwrap_err().code,
        "bad_filename"
    );
    let too_big = vec![b'a'; MAX_FILE_BYTES + 1];
    assert_eq!(
        detect_format("big.csv", &too_big).unwrap_err().code,
        "file_too_large"
    );
}

#[test]
fn utf16_csv_delimiters_json_limits_and_qualifier_merges() {
    use zip::write::SimpleFileOptions;
    // UTF-16LE/BE CSV with BOM must pass magic checks and decode with encoding_assumed.
    let text = "record_id,name,type_key\nE1,苹果,food\n";
    let mut le = vec![0xFF, 0xFE];
    for unit in text.encode_utf16() {
        le.extend_from_slice(&unit.to_le_bytes());
    }
    let f = upload("entities.csv", le);
    let d = discover_file(&f);
    assert!(
        d.issues.iter().all(|i| i.severity != Severity::Error),
        "{:?}",
        d.issues
    );
    assert_eq!(d.resources.len(), 1);
    assert!(d.issues.iter().any(|i| i.code == "encoding_assumed"));
    let configs = discover_all(&[f]);
    assert_eq!(configs[0].role, Some(Role::Entities));

    let f = upload("entities.tsv", {
        let s: String = text.replace(',', "\t");
        let mut b = vec![0xFE, 0xFF];
        for unit in s.encode_utf16() {
            b.extend_from_slice(&unit.to_be_bytes());
        }
        b
    });
    let d = discover_file(&f);
    assert_eq!(d.resources.len(), 1);
    assert_eq!(
        d.resources[0].header_guess["headers"],
        json!(["record_id", "name", "type_key"])
    );

    // Ambiguous delimiter (both comma and semicolon consistent): fallback to default
    // and emit delimiter_guessed info; a unique non-default delimiter is accepted.
    let ambiguous = b"name,type_key;x\nA,food;y\n";
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let parsed = read_tabular(
        ambiguous,
        parser::FormatKind::Csv,
        &dialect,
        "amb.csv",
        0,
        "table:0",
    )
    .unwrap();
    assert!(parsed.issues.iter().any(|i| i.code == "delimiter_guessed"));
    assert_eq!(parsed.headers[0], "name");
    let unique = b"name;type_key\nA;food\n";
    let parsed = read_tabular(
        unique,
        parser::FormatKind::Csv,
        &dialect,
        "sem.csv",
        0,
        "table:0",
    )
    .unwrap();
    assert!(!parsed.issues.iter().any(|i| i.code == "delimiter_guessed"));
    assert_eq!(parsed.headers, vec!["name", "type_key"]);

    // JSON array row limit, column limit and cell length.
    let mut many_nulls = String::from("[");
    for i in 0..=MAX_SHEET_ROWS {
        if i > 0 {
            many_nulls.push(',');
        }
        many_nulls.push_str("null");
    }
    many_nulls.push(']');
    let err = parser::read_json_resource(
        many_nulls.as_bytes(),
        parser::FormatKind::Json,
        "many.json",
        0,
        "table:0",
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_rows");

    let mut obj = serde_json::Map::new();
    for i in 0..=MAX_SHEET_COLUMNS {
        obj.insert(format!("k{i}"), json!("v"));
    }
    let bytes = serde_json::to_vec(&json!([Value::Object(obj)])).unwrap();
    let err = parser::read_json_resource(
        &bytes,
        parser::FormatKind::Json,
        "wide.json",
        0,
        "table:0",
        None,
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_columns");

    let long = "x".repeat(MAX_CELL_CHARS + 1);
    let bytes =
        serde_json::to_vec(&json!([{"record_id":"E1","name":long,"type_key":"food"}])).unwrap();
    let f = upload("entities.json", bytes);
    let configs = discover_all(&[f]);
    let v = validate_run(
        &[upload(
            "entities.json",
            serde_json::to_vec(&json!([{"record_id":"E1","name":long,"type_key":"food"}])).unwrap(),
        )],
        &configs,
        PreviewLimits::default(),
    );
    assert!(codes(&v).contains("cell_too_long"), "{:#?}", v.issues);

    // CSV cell_too_long even when the column is not mapped.
    let csv = format!("name,unused\nA,{long}\n");
    let f = upload("entities.csv", csv.into_bytes());
    let configs = discover_all(&[f]);
    let v = validate_run(
        &[upload(
            "entities.csv",
            format!("name,unused\nA,{long}\n").into_bytes(),
        )],
        &configs,
        PreviewLimits::default(),
    );
    assert!(codes(&v).contains("cell_too_long"), "{:#?}", v.issues);

    // Empty CSV resource warning vs workbook sheet_empty warning.
    let files = vec![upload("entities.csv", b"name,type_key\n".to_vec())];
    let configs = discover_all(&files);
    let v = validate_run(&files, &configs, PreviewLimits::default());
    assert!(codes(&v).contains("empty_resource"), "{:#?}", v.issues);

    fn tiny_xlsx(sheet_xml: &str) -> Vec<u8> {
        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut zip_buf);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zw.start_file("[Content_Types].xml", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#).unwrap();
            zw.start_file("_rels/.rels", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/workbook.xml", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="classes" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
            zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            zw.write_all(sheet_xml.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        zip_buf.into_inner()
    }
    let header_only = tiny_xlsx(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>key</t></is></c><c r="B1" t="inlineStr"><is><t>label</t></is></c></row></sheetData></worksheet>"#,
    );
    let f = upload("empty.xlsx", header_only);
    let configs = discover_all(std::slice::from_ref(&f));
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(codes(&v).contains("sheet_empty"), "{:#?}", v.issues);

    // A merged down column whose covered row is otherwise empty must survive only
    // when fill_merged is selected, and be skipped otherwise.
    let merged = tiny_xlsx(
        r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>key</t></is></c><c r="B1" t="inlineStr"><is><t>label</t></is></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>anchor</t></is></c><c r="B2" t="inlineStr"><is><t>Anchor</t></is></c></row><row r="4"><c r="A4" t="inlineStr"><is><t>other</t></is></c><c r="B4" t="inlineStr"><is><t>Other</t></is></c></row></sheetData><mergeCells count="1"><mergeCell ref="A2:A3"/></mergeCells></worksheet>"#,
    );
    let f = upload("merged_empty_row.xlsx", merged.clone());
    let mut configs = discover_all(std::slice::from_ref(&f));
    assert_eq!(configs.len(), 1);
    let v = validate_run(std::slice::from_ref(&f), &configs, PreviewLimits::default());
    let sheet = v.resources[0].clone();
    assert_eq!(
        sheet.stats.rows_read, 2,
        "covered empty row skipped by default"
    );
    let mut schema: Schema = serde_json::from_value(configs[0].schema.clone()).unwrap();
    for f in schema.fields.iter_mut() {
        if f.target == "key" {
            f.transform =
                serde_json::from_value(json!({"kind":"fill_merged","direction":"down"})).unwrap();
        }
    }
    configs[0].schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert_eq!(v.resources[0].stats.rows_read, 3);
    assert!(v.issues.iter().any(|i| i.code == "merged_cells_filled"));

    // Qualifier merge: column + JSON object + mapping constant; conflicts block.
    let csv = "record_id,subject,subject_type,predicate,phrase,object,object_type,qualifiers,qualifiers.note\nF1,Apple,food,treats,helps,Banana,food,\"{\"\"a\"\":1,\"\"note\"\":\"\"same\"\"}\",same\n";
    let f = upload("facts.csv", csv.as_bytes().to_vec());
    let mut configs = discover_all(std::slice::from_ref(&f));
    assert_eq!(configs[0].role, Some(Role::RelationFacts));
    let mut schema: Schema = serde_json::from_value(configs[0].schema.clone()).unwrap();
    // Ensure the dotted header maps explicitly.
    if !schema.fields.iter().any(|f| f.target == "qualifiers.note") {
        schema.fields.push(Field {
            source_index: 8,
            source_name: "qualifiers.note".into(),
            target: "qualifiers.note".into(),
            field_type: FieldType::String,
            required: false,
            missing_values: vec!["".into()],
            transform: TransformInput::default(),
            constraints: Constraints::default(),
        });
    }
    configs[0].schema = serde_json::to_value(schema).unwrap();
    configs[0].mapping = json!({
        "version": 1,
        "constants": {"qualifiers.from_const": "c"},
        "qualifiers": {}, "evidence": {}, "options": {}
    });
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(
        !v.issues.iter().any(|i| i.severity == Severity::Error),
        "{:#?}",
        v.issues
    );
    let rec = &v.resources[0].records[0].record;
    assert_eq!(rec["qualifiers"]["a"], 1);
    assert_eq!(rec["qualifiers"]["note"], "same");
    assert_eq!(rec["qualifiers"]["from_const"], "c");

    let conflict_csv = "record_id,subject,subject_type,predicate,phrase,object,object_type,qualifiers,qualifiers.note\nF1,Apple,food,treats,helps,Banana,food,\"{\"\"note\"\":\"\"a\"\"}\",b\n";
    let f = upload("facts.csv", conflict_csv.as_bytes().to_vec());
    let mut configs = discover_all(std::slice::from_ref(&f));
    let mut schema: Schema = serde_json::from_value(configs[0].schema.clone()).unwrap();
    if !schema.fields.iter().any(|f| f.target == "qualifiers.note") {
        schema.fields.push(Field {
            source_index: 8,
            source_name: "qualifiers.note".into(),
            target: "qualifiers.note".into(),
            field_type: FieldType::String,
            required: false,
            missing_values: vec!["".into()],
            transform: TransformInput::default(),
            constraints: Constraints::default(),
        });
    }
    configs[0].schema = serde_json::to_value(schema).unwrap();
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("qualifier_role_conflict"),
        "{:#?}",
        v.issues
    );
}

#[test]
fn coercion_headers_keys_qualifier_errors_and_empty_values() {
    let dialect = Dialect::from_value(&json!({})).unwrap();
    // Missing header row / empty input.
    assert_eq!(
        read_tabular(
            b"",
            parser::FormatKind::Csv,
            &dialect,
            "empty.csv",
            0,
            "table:0"
        )
        .unwrap_err()
        .code,
        "header_missing"
    );
    assert_eq!(
        read_tabular(
            b"a\nb\n",
            parser::FormatKind::Csv,
            &Dialect::from_value(&json!({"header_start_row": 5})).unwrap(),
            "x.csv",
            0,
            "table:0",
        )
        .unwrap_err()
        .code,
        "header_missing"
    );

    // Strict date/datetime/number/bool/integer/json/string_array coercion boundaries.
    let csv = "d1,dt,n,i,b,flag,j,s,unused\n\
2024-1-1,2024-01-01T10:00Z,1,2,abc,true,{bad},bare,x\n\
2024-02-30,2024-01-01T10:00+25:00,abc,1.5,是,1.1,{},a;b,x\n\
2024-02,2024-01-01T10:00+08:00,\"1,234.5\",2,no,2,\"[\"\"x\"\"]\",\"[\"\"a\"\"]\",x\n";
    let files = vec![upload("rows.csv", csv.as_bytes().to_vec())];
    let mut configs = discover_all(&[files[0].clone()]);
    configs[0].role = Some(Role::Entities);
    let schema = json!({
        "fields": [
            {"source_index": 0, "source_name": "d1", "target": "record_id", "type": "date"},
            {"source_index": 1, "source_name": "dt", "target": "external_id", "type": "datetime"},
            {"source_index": 2, "source_name": "n", "target": "name", "type": "number"},
            {"source_index": 3, "source_name": "i", "target": "type_key", "type": "integer"},
            {"source_index": 4, "source_name": "b", "target": "qualifiers.flag", "type": "boolean"},
            {"source_index": 7, "source_name": "s", "target": "aliases", "type": "string_array"}
        ],
        "primary_key": ["record_id"],
        "unique_keys": [],
        "foreign_keys": []
    });
    configs[0].schema = schema;
    let v = validate_run(&files, &configs, PreviewLimits::default());
    let found = codes(&v);
    assert!(found.contains("type_coercion_failed"), "{:#?}", v.issues);
    // Strict date/datetime: rows 2 and 3 fail, while valid row 4
    // (2024-02 date and 2024-01-01T10:00+08:00 datetime) has no coercion error.
    let bad_rows = |column: &str| -> Vec<i64> {
        let mut rows: Vec<i64> = v
            .issues
            .iter()
            .filter(|i| {
                i.code == "type_coercion_failed" && i.column_name.as_deref() == Some(column)
            })
            .filter_map(|i| i.row_number)
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(bad_rows("d1"), vec![2, 3], "{:#?}", v.issues);
    assert_eq!(bad_rows("dt"), vec![3], "{:#?}", v.issues);
    assert_eq!(bad_rows("b"), vec![2], "{:#?}", v.issues);
    // StringArray: bare scalars need JSON array text or explicit split.
    assert_eq!(bad_rows("s"), vec![2, 3], "{:#?}", v.issues);

    // Mapped business_rules.review_status is recognized but not persisted.
    let rule_f = upload(
        "rules.json",
        serde_json::to_vec(&json!([{
            "name": "R1", "subject_type": "food",
            "conditions": [{"predicate": "score", "op": "gte", "operand": 1}],
            "conclusion": {"kind": "attribute", "predicate": "tag", "value": "x"},
            "review_status": "accepted"
        }]))
        .unwrap(),
    );
    let mut rule_configs = discover_all(std::slice::from_ref(&rule_f));
    rule_configs[0].role = Some(Role::BusinessRules);
    rule_configs[0].schema = json!({"fields": [
        {"source_index": 0, "source_name": "name", "target": "name", "type": "string"},
        {"source_index": 0, "source_name": "subject_type", "target": "subject_type", "type": "string"},
        {"source_index": 0, "source_name": "conditions", "target": "conditions", "type": "json"},
        {"source_index": 0, "source_name": "conclusion", "target": "conclusion", "type": "json"},
        {"source_index": 0, "source_name": "review_status", "target": "review_status", "type": "string"}
    ]});
    let v = validate_run(&[rule_f], &rule_configs, PreviewLimits::default());
    let found = codes(&v);
    assert!(found.contains("field_not_applicable"), "{:#?}", v.issues);
    assert!(!found.contains("field_not_persisted"), "{:#?}", v.issues);
    let fna = v
        .issues
        .iter()
        .find(|i| i.code == "field_not_applicable")
        .unwrap();
    assert_eq!(fna.column_name.as_deref(), Some("review_status"));
    assert!(fna.row_number.is_none());

    // Ontology relation qualifiers auto-schema is string_array.
    let rel_f = upload(
        "relations.json",
        serde_json::to_vec(&json!([{
            "key": "rel_a", "label": "Rel A", "qualifiers": ["q1", "q2"]
        }]))
        .unwrap(),
    );
    let rel_configs = discover_all(std::slice::from_ref(&rel_f));
    assert_eq!(rel_configs[0].role, Some(Role::OntologyRelations));
    let v = validate_run(&[rel_f], &rel_configs, PreviewLimits::default());
    assert!(
        !v.issues.iter().any(|i| i.severity == Severity::Error),
        "{:#?}",
        v.issues
    );
    assert_eq!(
        v.resources[0].records[0].record["qualifiers"],
        json!(["q1", "q2"])
    );

    // Header-only and field_not_persisted warnings omit row_number (NULL, not 0).
    let f = upload(
        "entities.json",
        br#"[{"name":"A","type_key":"food","extra":"x"}]"#.to_vec(),
    );
    let configs = discover_all(std::slice::from_ref(&f));
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    let fnp = v
        .issues
        .iter()
        .find(|i| i.code == "field_not_persisted")
        .expect("field_not_persisted");
    assert!(fnp.row_number.is_none(), "{fnp:?}");

    // reserved mood, non-scalar qualifier, field_not_applicable and JSON invalid cell.
    let bad_qual = json!([{
        "record_id": "F1", "subject": "A", "subject_type": "food",
        "predicate": "p", "object": "B", "object_type": "food",
        "value": "ignored", "qualifiers": {"Mood": "x", "arr": [1]}
    }]);
    let f = upload("facts.json", serde_json::to_vec(&bad_qual).unwrap());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::RelationFacts);
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    let found = codes(&v);
    assert!(found.contains("reserved_qualifier"), "{:#?}", v.issues);
    assert!(found.contains("type_coercion_failed"), "{:#?}", v.issues);
    assert!(found.contains("field_not_applicable"), "{:#?}", v.issues);

    // JSON invalid cell for a json-typed field (including domains).
    let f = upload(
        "classes.csv",
        b"key,label,domains\nfood,Food,not-json\n".to_vec(),
    );
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::OntologyClasses);
    configs[0].schema = json!({"fields": [
        {"source_index": 0, "source_name": "key", "target": "key", "type": "string", "required": true},
        {"source_index": 1, "source_name": "label", "target": "label", "type": "string", "required": true},
        {"source_index": 2, "source_name": "domains", "target": "description", "type": "json"}
    ]});
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("type_coercion_failed"),
        "{:#?}",
        v.issues
    );

    // primary_key_missing and composite unique_keys violation.
    let csv = "id,name,type_key,aliases\nE1,A,food,x\nE1,A,food,x2\n,Dup,food,x\n";
    let f = upload("entities.csv", csv.as_bytes().to_vec());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::Entities);
    configs[0].schema = json!({
        "fields": [
            {"source_index": 0, "source_name": "id", "target": "record_id", "type": "string"},
            {"source_index": 1, "source_name": "name", "target": "name", "type": "string", "required": true},
            {"source_index": 2, "source_name": "type_key", "target": "type_key", "type": "string", "required": true},
            {"source_index": 3, "source_name": "aliases", "target": "aliases", "type": "string"}
        ],
        "primary_key": ["record_id"],
        "unique_keys": [["name", "type_key"]]
    });
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    let found = codes(&v);
    assert!(found.contains("primary_key_missing"), "{:#?}", v.issues);
    assert!(found.contains("duplicate_primary_key"), "{:#?}", v.issues);
    assert!(
        found.contains("constraint_unique_violation"),
        "{:#?}",
        v.issues
    );

    // missing_values sentinel and required error.
    let f = upload("entities.csv", b"name,type_key\nNA,food\n".to_vec());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::Entities);
    configs[0].schema = json!({"fields": [
        {"source_index": 0, "source_name": "name", "target": "name", "type": "string", "required": true, "missing_values": ["NA"]},
        {"source_index": 1, "source_name": "type_key", "target": "type_key", "type": "string", "required": true}
    ]});
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("missing_required_field"),
        "{:#?}",
        v.issues
    );

    // JSON array non-object items, unassigned role, invalid dialect/schema/transform.
    let f = upload("bad_shape.json", br#"[1, "x"]"#.to_vec());
    let d = discover_file(&f);
    assert!(
        d.issues.iter().any(|i| i.code == "json_unsupported_shape"),
        "{:?}",
        d.issues
    );

    let f = upload("generic.csv", b"a,b\n1,2\n".to_vec());
    let configs = discover_all(std::slice::from_ref(&f));
    assert!(configs[0].role.is_none());
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("resource_role_required"),
        "{:#?}",
        v.issues
    );

    let f = upload("classes.csv", b"key,label\nfood,Food\n".to_vec());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::OntologyClasses);
    configs[0].dialect = json!({"header_start_row": 0});
    let v = validate_run(std::slice::from_ref(&f), &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("resource_dialect_invalid"),
        "{:#?}",
        v.issues
    );
    configs[0].dialect = json!({});
    configs[0].schema = json!({"fields": [
        {"source_index": 0, "source_name": "key", "target": "key", "type": "bogus"}
    ]});
    let v = validate_run(std::slice::from_ref(&f), &configs, PreviewLimits::default());
    assert!(
        codes(&v).contains("resource_schema_invalid"),
        "{:#?}",
        v.issues
    );

    let body = upload(
        "entities.json",
        br#"[{"name":"A","type_key":"food"}]"#.to_vec(),
    );
    let mut body_configs = discover_all(std::slice::from_ref(&body));
    body_configs[0].role = Some(Role::Entities);
    body_configs[0].schema = json!({"fields": [
        {"source_index": 0, "source_name": "name", "target": "name", "type": "string",
         "transform": {"kind": "fill_merged", "direction": "down"}},
        {"source_index": 1, "source_name": "type_key", "target": "type_key", "type": "string"}
    ]});
    let v = validate_run(&[body], &body_configs, PreviewLimits::default());
    assert!(codes(&v).contains("invalid_transform"), "{:#?}", v.issues);

    // Standard entity_attributes record_id falls back to knowledge_id (also kept as evidence).
    let line = r#"{"knowledge_id":"KY-1","subject_graph":"苹果","subject_type":"food","attribute_key":"score","value":"1"}"#;
    let f = upload("entity_attributes.jsonl", line.as_bytes().to_vec());
    let configs = discover_all(std::slice::from_ref(&f));
    assert_eq!(configs[0].role, Some(Role::AttributeFacts));
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    let rec = &v.resources[0].records[0];
    assert_eq!(rec.record_key, "KY-1");
    assert_eq!(rec.record["record_id"], "KY-1");
    assert_eq!(rec.record["evidence"]["knowledge_id"], "KY-1");

    // JSONL auto-schema unions keys beyond the first 50 sampled rows.
    let mut jsonl = String::new();
    for i in 0..50 {
        jsonl.push_str(&format!(
            "{{\"record_id\":\"E{i}\",\"name\":\"N{i}\",\"type_key\":\"food\"}}\n"
        ));
    }
    jsonl.push_str(
        "{\"record_id\":\"E50\",\"name\":\"N50\",\"type_key\":\"food\",\"external_id\":\"EXT50\"}\n",
    );
    let f = upload("generic_rows.jsonl", jsonl.into_bytes());
    let d = discover_file(&f);
    let headers = d.resources[0].header_guess["headers"].as_array().unwrap();
    assert!(
        headers.iter().any(|h| h == "external_id"),
        "auto-schema headers must include keys from row 51: {headers:?}"
    );
    let configs = discover_all(std::slice::from_ref(&f));
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    assert_eq!(v.resources[0].records.len(), 51);
    assert_eq!(v.resources[0].records[50].record["external_id"], "EXT50");
}

#[test]
fn preview_byte_accounting_and_workbook_row_boundary() {
    use zip::write::SimpleFileOptions;
    // Non-workbook raw bytes count once per referenced file even with two resources.
    let bytes = b"name,type_key\nA,food\n".to_vec();
    let f = upload("entities.csv", bytes.clone());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::Entities);
    let mut second = configs[0].clone();
    second.resource_key = "table:1".into();
    let v = validate_run(
        std::slice::from_ref(&f),
        &[configs[0].clone(), second],
        PreviewLimits::default(),
    );
    assert_eq!(v.bytes_read, bytes.len());
    let tiny = PreviewLimits {
        max_bytes: bytes.len() - 1,
        ..PreviewLimits::default()
    };
    let v = validate_run(std::slice::from_ref(&f), &configs, tiny);
    assert!(v.limit_exceeded);
    assert!(v.issues.is_empty());

    // A resource referencing an uploaded filename with no bytes yields file_missing.
    let mut absent = configs[0].clone();
    absent.filename = "absent.csv".into();
    let v = validate_run(&[f], &[absent], PreviewLimits::default());
    assert!(codes(&v).contains("file_missing"), "{:#?}", v.issues);

    // Workbook bytes count decompressed selected-sheet XML per resource, not raw file bytes.
    let xlsx = upload(
        "multi_sheet.xlsx",
        std::fs::read(fixtures().join("multi_sheet.xlsx")).unwrap(),
    );
    let configs = discover_all(std::slice::from_ref(&xlsx));
    let expected: u64 = configs
        .iter()
        .filter(|c| !c.ignored)
        .map(|c| {
            let fmt = parser::FormatKind::Xlsx;
            parser::workbook_sheet_bytes(&xlsx.bytes, fmt, c.sheet_name.as_deref().unwrap())
                .unwrap()
        })
        .sum();
    let v = validate_run(
        std::slice::from_ref(&xlsx),
        &configs,
        PreviewLimits::default(),
    );
    assert_eq!(v.bytes_read as u64, expected);
    assert_ne!(v.bytes_read, xlsx.bytes.len());

    // Workbook row limit counts data rows (header excluded): exactly 200,000 passes,
    // 200,001 fails with sheet_too_many_rows.
    let build = |last_row: u32| -> Vec<u8> {
        let mut zip_buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut zip_buf);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
            zw.start_file("[Content_Types].xml", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#).unwrap();
            zw.start_file("_rels/.rels", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/workbook.xml", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
            zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
            zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
            zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
            let sheet = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>name</t></is></c></row><row r="{last_row}"><c r="A{last_row}" t="inlineStr"><is><t>v</t></is></c></row></sheetData></worksheet>"#
            );
            zw.write_all(sheet.as_bytes()).unwrap();
            zw.finish().unwrap();
        }
        zip_buf.into_inner()
    };
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let ok = build(MAX_SHEET_ROWS as u32 + 1);
    let parsed = read_workbook_sheet(
        &ok,
        parser::FormatKind::Xlsx,
        "Data",
        &dialect,
        "boundary.xlsx",
        0,
        "sheet:0:Data",
    )
    .unwrap();
    assert_eq!(parsed.rows.len(), 1);
    assert_eq!(parsed.rows[0].row_number, MAX_SHEET_ROWS as i64 + 1);
    let bad = build(MAX_SHEET_ROWS as u32 + 2);
    let err = read_workbook_sheet(
        &bad,
        parser::FormatKind::Xlsx,
        "Data",
        &dialect,
        "too_many_rows.xlsx",
        0,
        "sheet:0:Data",
    )
    .unwrap_err();
    assert_eq!(err.code, "sheet_too_many_rows");
}

#[test]
fn workbook_error_cells_external_links_and_entity_name_errors() {
    use zip::write::SimpleFileOptions;
    let mut zip_buf = Cursor::new(Vec::new());
    {
        let mut zw = zip::ZipWriter::new(&mut zip_buf);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("[Content_Types].xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#).unwrap();
        zw.start_file("_rels/.rels", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#).unwrap();
        zw.start_file("xl/workbook.xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Data" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
        zw.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
        zw.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>h</t></is></c></row><row r="2"><c r="A2" t="e"><v>#DIV/0!</v></c></row></sheetData></worksheet>"#).unwrap();
        zw.start_file("xl/externalLinks/externalLink1.xml", opts)
            .unwrap();
        zw.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><externalLink xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"/>"#).unwrap();
        zw.finish().unwrap();
    }
    let bytes = zip_buf.into_inner();
    let (_, file_issues) = parser::detect_format("links.xlsx", &bytes).unwrap();
    assert!(
        file_issues
            .iter()
            .any(|i| i.code == "external_links_ignored"),
        "{file_issues:?}"
    );
    let d = discover_file(&upload("links.xlsx", bytes.clone()));
    assert!(
        d.issues.iter().any(|i| i.code == "external_links_ignored"),
        "{:?}",
        d.issues
    );
    let dialect = Dialect::from_value(&json!({})).unwrap();
    let parsed = read_workbook_sheet(
        &bytes,
        parser::FormatKind::Xlsx,
        "Data",
        &dialect,
        "links.xlsx",
        0,
        "sheet:0:Data",
    )
    .unwrap();
    assert!(
        parsed.issues.iter().any(|i| i.code == "cell_error"),
        "{:?}",
        parsed.issues
    );

    // Entity name validation errors (empty and >100 chars).
    let long = "名".repeat(101);
    let entities = json!([
        {"record_id": "E1", "name": "", "type_key": "food"},
        {"record_id": "E2", "name": long, "type_key": "food"}
    ]);
    let f = upload("entities.json", serde_json::to_vec(&entities).unwrap());
    let mut configs = discover_all(std::slice::from_ref(&f));
    configs[0].role = Some(Role::Entities);
    let v = validate_run(&[f], &configs, PreviewLimits::default());
    let found = codes(&v);
    assert!(found.contains("entity_name_required"), "{:#?}", v.issues);
    assert!(found.contains("entity_name_too_long"), "{:#?}", v.issues);
}
