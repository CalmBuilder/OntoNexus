use super::*;

#[test]
fn two_new_reports_then_check_references() {
    let p = pack();
    let rows: Vec<Value> = serde_json::from_str(include_str!("new_cases.json")).unwrap();
    let mut results = Vec::new();
    for row in &rows {
        let r = p["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == row["target"])
            .unwrap();
        let x = &row["evidence"];
        let result = assess(&p, r, x, 0);
        let missing: Vec<_> = r["unless"]
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| x.get(k.as_str()).is_none())
            .cloned()
            .collect();
        println!(
            "{} {} observed-input={result:?} gaps={missing:?}",
            row["case"], row["target"]
        );
        results.push((result, missing, r, x));
    }
    // Only compare after every row has been evaluated. Never borrow the observed
    // treatment as a feature or infer negative restrictions from silence.
    let reference: Vec<Value> = serde_json::from_str(include_str!("new_reference.json")).unwrap();
    assert_eq!(reference.len(), 3);
    assert_eq!(results.len(), reference.len());
    for ((row, (state, gaps, r, x)), gold) in rows.iter().zip(results).zip(reference) {
        assert_eq!(row["case"], gold["case"]);
        assert_eq!(row["target"], gold["target"]);
        assert_eq!(json!(gaps), gold["not_supplied"]);
        assert_eq!(state, Missing);
        // Sensitivity controls only, not additional cases.
        let mut control = x.clone();
        for k in &gaps {
            control[k] = json!("no");
        }
        assert_eq!(assess(&p, r, &control, 0), Review);
        control[&gaps[0]] = json!("yes");
        assert_eq!(assess(&p, r, &control, 0), Exception);
        assert_eq!(assess(&p, r, &control, 1), Outside);
    }
}
