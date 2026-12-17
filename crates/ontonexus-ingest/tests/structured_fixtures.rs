//! Phase 0 freeze gate: locked calamine 0.37 API behaviour and the checked-in
//! structured-import fixtures.  These tests never invoke Python/LibreOffice and do
//! not exercise the new importer implementation yet; they pin the dependency surface
//! and fixture expectations before parser/store/server code is written.

use calamine::{Data, DataRef, Reader, SheetVisible, Sheets};
use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/structured")
}

fn open(name: &str) -> Sheets<Cursor<Vec<u8>>> {
    let path = fixtures().join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).expect("open workbook")
}

fn sheet_rows(name: &str, sheet: &str) -> Vec<Vec<Data>> {
    let mut wb = open(name);
    wb.worksheet_range(sheet)
        .unwrap_or_else(|e| panic!("sheet {sheet} of {name}: {e:?}"))
        .rows()
        .map(|r| r.to_vec())
        .collect()
}

#[test]
fn structured_fixtures_fixture_schemas_and_manifest_are_checked_in_and_parse() {
    let schemas = fixtures().join("schemas");
    let schema: serde_json::Value = serde_json::from_slice(
        &std::fs::read(schemas.join("dataset-import-v1.schema.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        schema["$schema"],
        "https://json-schema.org/draft/2020-12/schema"
    );
    assert_eq!(
        schema["properties"]["schema_version"]["const"],
        "dataset-import/v1"
    );
    assert!(schema["$defs"]["role"]["enum"].is_array());

    let template: serde_json::Value = serde_json::from_slice(
        &std::fs::read(schemas.join("dataset-import-template-v1.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(template["version"], 1);
    assert_eq!(template["header_rows"], 1);
    assert!(template["schema"]["fields"].is_array());

    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(schemas.join("dataset-manifest.example.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["schema_version"], "dataset-import/v1");
    assert!(manifest["files"].as_array().is_some_and(|f| !f.is_empty()));
}

#[test]
fn structured_fixtures_sheet_visibility_preserves_workbook_order_and_visibility() {
    let wb = open("sheet_visibility.xlsx");
    assert_eq!(wb.sheet_names(), vec!["First", "Hidden", "VeryHidden"]);
    let meta = wb.sheets_metadata();
    assert_eq!(meta.len(), 3);
    assert_eq!(meta[0].name, "First");
    assert_eq!(meta[0].visible, SheetVisible::Visible);
    assert_eq!(meta[1].visible, SheetVisible::Hidden);
    assert_eq!(meta[2].visible, SheetVisible::VeryHidden);
    assert_eq!(
        sheet_rows("sheet_visibility.xlsx", "First")[0][0],
        Data::String("key".into())
    );
}

#[test]
fn structured_fixtures_formula_cache_exposes_cached_values_and_formula_metadata() {
    let mut wb = open("formula_cache.xlsx");
    let Sheets::Xlsx(book) = &mut wb else {
        panic!("formula_cache must be xlsx");
    };
    let mut seen = Vec::new();
    {
        let mut values = book.worksheet_cells_reader("Data").unwrap();
        while let Some(cell) = values.next_cell().unwrap() {
            seen.push((cell.get_position(), cell.get_value().clone()));
        }
    }
    assert!(seen.iter().any(|(p, v)| *p == (1, 0)
        && (matches!(v, DataRef::Float(f) if *f == 2.0) || matches!(v, DataRef::Int(2)))));
    assert!(seen
        .iter()
        .any(|(p, v)| *p == (2, 0) && matches!(v, DataRef::Empty)));

    let mut formulas = Vec::new();
    {
        let mut with_formula = book.worksheet_cells_reader("Data").unwrap();
        while let Some(cell) = with_formula.next_cell_with_formula().unwrap() {
            formulas.push((cell.pos, cell.formula, cell.value));
        }
    }
    assert!(formulas.iter().any(|(p, f, _)| *p == (1, 0) && f.is_some()));
    assert!(formulas.iter().any(|(p, f, _)| *p == (2, 0) && f.is_some()));

    let mut metadata = Vec::new();
    {
        let mut with_meta = book.worksheet_cells_reader("Data").unwrap();
        while let Some(cell) = with_meta.next_cell_with_formula_metadata().unwrap() {
            metadata.push((cell.pos, cell.formula.is_some(), cell.value));
        }
    }
    assert!(metadata.iter().any(|(p, has, _)| *p == (1, 0) && *has));
    assert!(metadata.iter().any(|(p, has, _)| *p == (2, 0) && *has));

    let formulas_range = book.worksheet_formula("Data").unwrap();
    assert!(formulas_range.height() > 0);
}

#[test]
fn structured_fixtures_merged_xlsx_and_xls_expose_the_same_merge_range() {
    let mut xlsx = open("merged.xlsx");
    let Sheets::Xlsx(book) = &mut xlsx else {
        panic!("expected xlsx")
    };
    let by_name = book.merge_cells_by_sheet_name("Data").unwrap();
    let by_id = book.merge_cells_by_sheet_id(0).unwrap();
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name, by_id);
    assert_eq!((by_name[0].start, by_name[0].end), ((1, 0), (2, 0)));
    let rows = sheet_rows("merged.xlsx", "Data");
    assert_eq!(rows[1][0], Data::String("anchor".into()));
    assert_eq!(rows[2][0], Data::Empty);
    assert_eq!(rows[2][1], Data::String("v3".into()));

    let mut xls = open("merged.xls");
    let Sheets::Xls(book) = &mut xls else {
        panic!("expected xls")
    };
    let by_name = book.merge_cells_by_sheet_name("Data").unwrap();
    let by_id = book.merge_cells_by_sheet_id(0).unwrap();
    assert_eq!(by_name.len(), 1);
    assert_eq!(by_name, by_id);
    assert_eq!((by_name[0].start, by_name[0].end), ((1, 0), (2, 0)));
    assert!(book.worksheet_formula("Data").is_ok());
    let rows = sheet_rows("merged.xls", "Data");
    assert_eq!(rows[1][0], Data::String("anchor".into()));
    assert_eq!(rows[2][1], Data::String("v3".into()));
}

#[test]
fn structured_fixtures_ods_formula_and_merge_markup_are_present_and_ods_has_no_calamine_merge_api()
{
    let mut wb = open("merged.ods");
    assert_eq!(wb.sheet_names(), vec!["Data"]);
    let rows = sheet_rows("merged.ods", "Data");
    assert_eq!(rows[0][0], Data::String("label".into()));
    assert_eq!(rows[1][0], Data::String("anchor".into()));
    assert_eq!(rows[2][1], Data::String("v3".into()));
    let Sheets::Ods(book) = &mut wb else {
        panic!("expected ods")
    };
    assert!(book.worksheet_formula("Data").is_ok());

    let bytes = std::fs::read(fixtures().join("merged.ods")).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut content = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("content.xml").unwrap(), &mut content).unwrap();
    assert!(content.contains("number-rows-spanned"));
    assert!(content.contains("covered-table-cell"));
    assert!(content.contains("table:formula"));

    let bad = std::fs::read(fixtures().join("merged_unverified.ods")).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(bad)).unwrap();
    let mut bad_content = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("content.xml").unwrap(), &mut bad_content)
        .unwrap();
    assert!(!bad_content.contains("<table:table"));
}

#[test]
fn structured_fixtures_many_sheets_and_multi_sheet_order_match_the_workbook_not_the_archive() {
    let wb = open("many_sheets.xlsx");
    let names = wb.sheet_names();
    assert_eq!(names.len(), 105);
    assert_eq!(names.first().unwrap(), "s001");
    assert_eq!(names.last().unwrap(), "s105");
    assert_eq!(
        sheet_rows("many_sheets.xlsx", "s105")[1][0],
        Data::String("k105".into())
    );

    let wb = open("multi_sheet.xlsx");
    assert_eq!(
        wb.sheet_names(),
        vec![
            "classes",
            "relations",
            "attributes",
            "entities",
            "facts",
            "attribute_facts",
            "rules",
            "hidden_extra"
        ]
    );
    assert_eq!(wb.sheets_metadata()[7].visible, SheetVisible::Hidden);
    let mut wb = wb;
    let Sheets::Xlsx(book) = &mut wb else {
        panic!("expected xlsx")
    };
    let merges = book.merge_cells_by_sheet_name("facts").unwrap();
    assert_eq!(merges.len(), 1);
    assert_eq!((merges[0].start, merges[0].end), ((1, 10), (2, 10)));
    let facts = sheet_rows("multi_sheet.xlsx", "facts");
    assert_eq!(facts[1][0], Data::String("F1".into()));
    assert_eq!(facts[2][0], Data::String("F2".into()));

    let wb = open("multi_sheet_same_role.xlsx");
    assert_eq!(wb.sheet_names(), vec!["entities_a", "entities_b"]);
    assert_eq!(
        sheet_rows("multi_sheet_same_role.xlsx", "entities_a")[0][0],
        Data::String("record_key".into())
    );
    let bad = open("multi_sheet_same_role_bad.xlsx");
    assert_eq!(bad.sheet_names(), vec!["entities_a", "entities_bad"]);
    assert_eq!(
        sheet_rows("multi_sheet_same_role_bad.xlsx", "entities_bad")[0].len(),
        2
    );
}

#[test]
fn structured_fixtures_kangyang_derived_fixture_manifest_matches_workbook_and_checksums() {
    let dir = fixtures().join("kangyang_derived");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("manifest.json")).unwrap()).unwrap();
    let expected = &manifest["expected"];
    let wb = open("kangyang_derived/kangyang_bundle.xlsx");
    let names = wb.sheet_names();
    assert_eq!(
        names,
        vec![
            "classes",
            "relations",
            "attributes",
            "entities",
            "facts",
            "attribute_facts",
            "rules",
            "hidden_extra"
        ]
    );
    for (sheet, key) in [
        ("classes", "classes"),
        ("relations", "relations"),
        ("attributes", "attributes"),
        ("entities", "entities"),
        ("facts", "relation_facts"),
        ("attribute_facts", "attribute_facts"),
        ("rules", "rules"),
    ] {
        let rows = sheet_rows("kangyang_derived/kangyang_bundle.xlsx", sheet);
        let data_rows = rows.len() - 1;
        assert_eq!(
            data_rows,
            expected[key].as_u64().unwrap() as usize,
            "manifest count for {sheet}"
        );
    }
    assert_eq!(wb.sheets_metadata()[7].visible, SheetVisible::Hidden);

    let sums = std::fs::read_to_string(dir.join("SHA256SUMS")).unwrap();
    let listed: BTreeSet<String> = sums
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.split_whitespace().nth(1).unwrap().to_string())
        .collect();
    assert!(listed.contains("kangyang_derived/kangyang_bundle.xlsx"));
    assert!(listed.contains("negative/macro_inside.xlsx"));
    assert!(listed.contains("multi_sheet.xlsx"));
    let mut count = 0usize;
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let mut parts = line.split_whitespace();
        let digest = parts.next().unwrap();
        let rel = parts.next().unwrap();
        assert!(
            digest.len() == 64 && digest.chars().all(|c| c.is_ascii_hexdigit()),
            "SHA256SUMS digest shape for {rel}"
        );
        let path = fixtures().join(rel);
        assert!(path.is_file(), "listed fixture missing: {rel}");
        assert!(
            std::fs::metadata(path).unwrap().len() > 0,
            "empty fixture {rel}"
        );
        count += 1;
    }
    assert!(count >= 20, "expected manifest to cover generated fixtures");
}

#[test]
fn structured_fixtures_kangyang_source_counts_are_the_real_oracle_and_are_not_copied() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dataset = root.join("examples/kangyang/dataset");
    assert!(dataset.join("ontology.json").is_file());
    assert!(
        !fixtures().join("kangyang").exists(),
        "do not copy Kangyang JSON/JSONL sources"
    );
    let jsonl_count = |name: &str| -> usize {
        std::fs::read_to_string(dataset.join(name))
            .unwrap()
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count()
    };
    assert_eq!(jsonl_count("knowledge_atoms.jsonl"), 14079);
    assert_eq!(jsonl_count("entity_attributes.jsonl"), 983);
    assert_eq!(jsonl_count("business_rule_conclusions.jsonl"), 280);
    let entities: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dataset.join("entities.json")).unwrap()).unwrap();
    assert_eq!(entities.as_array().unwrap().len(), 1378);
}

#[test]
fn structured_fixtures_negative_fixtures_have_expected_magic_and_encoding_shapes() {
    let dir = fixtures().join("negative");
    let xlsx = std::fs::read(dir.join("binary_as.xlsx")).unwrap();
    assert!(!xlsx.starts_with(b"PK"));
    let macro_zip = std::fs::read(dir.join("macro_inside.xlsx")).unwrap();
    assert!(macro_zip.starts_with(b"PK"));
    let mut archive = zip::ZipArchive::new(Cursor::new(macro_zip)).unwrap();
    assert!(archive.by_name("xl/vbaProject.bin").is_ok());
    let gb = std::fs::read(dir.join("gb18030.csv")).unwrap();
    let decoded = encoding_rs::GB18030.decode(&gb).0;
    assert!(decoded.contains("名称") && decoded.contains("苹果"));
    for name in [
        "truncated.xlsx",
        "duplicate_headers.csv",
        "blank_header.csv",
        "bad_types.csv",
        "duplicate_pk.csv",
        "record_conflict_a.csv",
        "record_conflict_b.csv",
        "state_missing_marks.json",
        "parent_cycle.json",
        "bad_rule.csv",
        "unknown_keys.json",
        "conflict_ontology.json",
        "preview_over_limit.csv",
    ] {
        assert!(dir.join(name).is_file(), "missing negative fixture {name}");
    }
    let over = std::fs::read_to_string(dir.join("preview_over_limit.csv")).unwrap();
    assert_eq!(over.lines().count(), 7, "header + 6 data rows");
    for (base, files) in [
        (
            fixtures().join("multi_file"),
            vec!["ontology.json", "entities.csv", "facts.csv"],
        ),
        (fixtures().join("multi_file_bad_fk"), vec!["facts.csv"]),
    ] {
        for f in files {
            assert!(base.join(f).is_file());
        }
    }
}
