# Case studies

Pick a question and follow the evidence in OntoNexus 2.0. Check the original records, trace a rule and review its use. Neither exercise needs a language model. Search the Chinese names exactly as shown in the sample files.

[![Part of the care graph](/import-templates/care-graph.png) **Care data ↘** Why did ground flaxseed get two tags?](#care-data)
[![Five fans and their work orders](/import-templates/fan-graph.png) **Fan inspection ↘** Why inspect A01? Which team is responsible?](#fan-inspection)

**Already have a graph?** Search for the entities below. **Starting from scratch?** Create a separate restricted base for each sample. Click the base name at the top left, choose **New knowledge base**, leave the ontology and scenario presets empty and verify the new name. Ask an administrator for help if you cannot create a base.

## Care data

**Why does ground flaxseed get two tags while low-fat buttermilk gets none?** Use the small workbook to check two rules. Then explore nutrient links in the full graph. The sample thresholds illustrate software behavior only. Do not use them for personal dietary decisions.

### Check the rules against three foods

[Download kangyang_tables.xlsx](/import-templates/kangyang_tables.xlsx)

1. In an empty base named `Care workbook`, open **Import → Structured import → New import run**. Name the run `Care sample` and keep automatic detection. Choose the workbook, then click **Upload and discover resources → Preview**.
2. Expect **16 entities, 12 relation facts, 13 attribute facts and 2 rules**, with zero errors and warnings. Click **Commit** and then **Open graph**.
3. Search for `亚麻籽粉` in **Graph** and check the values per 100 g in **Relations**. In **Derived**, expand the conclusion below `高蛋白食物标识`. Verify the value **18** and the source in step 1. Compare the other two foods.

| Food | Protein (g) | Potassium (mg) | Matches in the workbook |
|---|---:|---:|---|
| 亚麻籽粉 | 18 | 793 | Protein and potassium |
| 低脂茅屋奶酪 | 11 | 120 | Protein |
| 低脂酪乳 | 3.46 | 158 | Neither |

Open **Ontology → Business rules**. The sample uses separate thresholds of 10 g protein and 300 mg potassium per 100 g, both inclusive. Expect **three matches**. The workbook's 12 edges link conditions and symptoms. Food quantities are attributes. The full graph adds links to nutrients.

### Save one record and one rule in a draft

1. As an owner or admin, open **Review → Overview → Review knowledge by purpose**. Choose `Care sample`, enter purpose `SIMULATION:food` and scope `康养数据演示`, then click **Load items**. Expect 27 items.
2. Select record `A4` (亚麻籽粉, `protein_g`, 18 g/100g) and rule `高蛋白食物标识` in turn. Inspect each source and version, record your rationale and click **Approve** after verification.
3. Click **Save snapshot draft**. With only those two approvals you should see two supported objects and a draft ID. A `SIMULATION:` purpose allows drafts only. The remaining items still need review.

### Trace a nutrient in the full graph

[Download the full care example](/import-templates/kangyang-import-template.zip) · [View the graph at full size](/import-templates/care-graph.png)

Create another empty base named `Care graph`. Unzip the archive and select only the five files in `bundle/` together for one run. They are `ontology.json`, `entities.json`, `knowledge_atoms.jsonl`, `entity_attributes.jsonl` and `business_rules.json`. Keep the ZIP and the small sample in `tables/` out of the selection.

- **Before committing**, check for 1,378 entities, 14,079 relation facts, 983 attribute facts and 5 rules. This sample has zero errors and 25 warnings, including 18 about fields that will not be saved and 7 about duplicate ontology definitions. Review their impact before committing.
- **After completion**, expect 280 rule matches. The graph initially draws only a subset. Look for the total of 1,378 entities at the top right in a fresh base. Merges in existing bases can change that number.
- **In Graph**, search for `亚麻籽粉`. Under **Relations**, compare `含有 → 蛋白质` (a link to a nutrient) with `蛋白质含量（g/100g）→ 18` (the value used by the rule). Under **Derived**, expand the protein conclusion and check the source `FDC 2262075`.

## Fan inspection

**Who owns the work order, and which readings need review?** The ventilation system connects three sites and five fans with inspection records, work orders and teams. If the graph exists, [trace a work order to its readings](#trace-a-work-order-to-its-readings). All equipment, readings and thresholds are synthetic.

[Download fan-inspection.json](/import-templates/fan-inspection.json) · [View the graph at full size](/import-templates/fan-graph.png)

### Build the inspection graph

Create a restricted empty base named `Fan inspection`. Verify its name at the top left. Keep the files for [virtual profiles and decisions](#virtual-profiles-and-decisions) in a separate exercise.

1. In **Import → Structured import**, name the run `Inspection log 1`. Keep **Auto-detect**, click **Choose files**, select `fan-inspection.json` and click **Upload & discover**.
2. Click **Preview**. In an empty base, expect **7 resources and 287 records**, with zero errors and warnings. If you see existing entities or skipped duplicates, check the selected base and its import history.
3. The committed-record count in preview describes the planned write. Click **Commit** to write data, then **Open graph** when the job finishes. Use **Import history** to reopen a run. Check for **67 nodes and 115 edges** in the graph. Open **Ontology** to see the 15 classes.

| Data | Expected in an empty base | What it tells you |
|---|---|---|
| Ontology | 15 classes, 24 relation types, 16 attributes | How equipment, parts and orders connect |
| Entities and facts | 67 entities, 115 relation facts, 43 attribute facts | Where a fan is, what it measured and who owns the work |
| Business rules | 7 rules with 8 expected matches | Which records need review |

### Trace a work order to its readings

1. In **Graph**, search for `演示风机 A01`. Follow its relations to `巡检单 A01` and `振动偏高` (high vibration). Open `工单 WX-101`. The mechanical team is reviewing this order. The imported log supplies the order and its assignment.
2. Return to A01. Under **Derived**, expand `时长与振动联合复核`. Runtime reached 150 minutes against a threshold of 120, and vibration reached 7.2 mm/s against 6. Check the source rows for both readings. Open **Ontology → Business rules** to inspect the conditions and matches.
3. Search for `演示风机 C01`. The log records one missing measurement. The missing vibration reading stays unknown. A suggested cause, such as dust on an impeller, still needs verification.

| Fan | Inspection data | Expected findings |
|---|---|---|
| A01 | 150 minutes, 7.2 mm/s | Inspection due, vibration review, combined review |
| A02 | Bearing temperature 82 °C | Check the temperature record |
| B01 | 235 minutes, airflow at 67% of target | Inspection due, check airflow |
| B02 | 42 minutes, all readings present and within baseline | Reference sample ready to archive |
| C01 | Vibration missing | Supply the missing reading |

A01 and B01 both match the runtime rule. This accounts for eight matches across seven rules.

### Review by purpose and save a draft

As a knowledge base admin or owner, open **Review → Overview → Review knowledge by purpose**.

1. Select the completed `Inspection log 1` run. For an existing two-part demo, select the original A01 log and add the equipment and work orders batch. Enter `SIMULATION:fan` for purpose and `风机巡检教学` for scope. Click **Load items**.
2. Find `FAN-A01-150` and `累计运行满 120 分钟触发点检`. Search covers the current page, so check the next page if needed. Inspect each source and version, check the 150-minute reading and 120-minute threshold, record your rationale and click **Approve** for each verified item.
3. Click **Save snapshot draft**. With only those two approvals, expect two supported objects and a draft ID. The `SIMULATION:` purpose prevents publication. Other items remain pending, and this draft cannot drive decisions.

## Virtual profiles and decisions

**Why can a locked fan be inspected but not lubricated?** This exercise uses a separate virtual fan with a missing vibration reading. A01's 7.2 mm/s reading belongs to the first exercise.

Create another empty restricted base named `Fan decisions` in an **isolated test environment**. An administrator must enable `ONTONEXUS_DECISION_PREVIEW` and `ONTONEXUS_VIRTUAL_PROFILES` and set up an issuer, a submitter and a separate reviewer. Each account needs the admin or owner role in this base. The issuer also needs issuer access for this base. Virtual profiles are off by default. If the panel is missing, check the settings and knowledge base roles. The first exercise works with profiles off.

### 1. Prepare the decision data and fields

- **[Download fan-decision.json](/import-templates/fan-decision.json)**. Import this file alone into the new base as `Fan decision rules`. Expect **1 mapping entity, 3 attribute facts and 4 rules**. One node called `mapping` and zero matches are correct.
- **[Download equipment.v1.json](/import-templates/equipment.v1.json)** as a reference for the field form. Keep it out of both Structured import and the rule package uploader.

As the issuer, open **Review → Overview → Virtual profiles and decisions → Configure fields**. Set scenario version to `fan_v1`, domain to `equipment` and purpose to `maintenance`. Use “Fan inspection” and “Preventive maintenance” as display names. Use **Add field** to complete the three rows.

| Profile field → Rule field | Type and unit | Sample and conversion |
|---|---|---|
| `cycles` → `elapsed` | Integer, `block` | Select 5, set the multiplier to 30 and the rule unit to `min` |
| `mode` → `operating_mode` | Enum, custom enum, `enum_mode` | Enter `ready,locked,standby` and select `locked` |
| `vibration` → `velocity` | Integer, `mm_s` | Leave missing |

Check spelling and units before saving. Templates are immutable. If the version exists, verify its fields before reusing it.

### 2. Release the snapshot and check the rules

1. Under **Review → Overview → Review knowledge by purpose**, select `Fan decision rules`, enter `maintenance` for purpose and `virtual:fan_v1` for scope, then click **Load items**. Verify the three mapping examples (`0 min`, `ready`, `1 mm_s`) and the four rules below. Check each version and record the review rationale.
2. A system administrator opens **Configure candidate rules**, assigns **Support** to the first three rules and **Prohibition** to `Lock`, and checks only `Lubricate` under that restriction. Leave **All candidates** unchecked. Enter the approved test's business signoff reference and click **Save candidate policy**. Without a valid reference, stop at a draft. Simulated reviews do not establish business approval.
3. Check all seven **Required objects** for valid approvals. Click **Save snapshot draft**. Resolve any missing items, conflicts or warnings before clicking **Publish within knowledge base**. Record the snapshot ID for the submitter.

| Rule | Condition | Effect |
|---|---|---|
| `Inspect` | Runtime ≥ 120 minutes | Support inspection |
| `Lubricate` | Runtime ≥ 150 minutes | Support lubrication |
| `Measure` | Vibration ≥ 4 mm/s | Support measurement |
| `Lock` | State is `locked` | Block lubrication only |

Select this snapshot in **Recent releases** and click **Check numeric rules and categories**. With the mapping examples, expect all three candidates to **need review**. Expand each check to compare the input, unit, threshold and source. Use **View saved checks** for comparison. Releases with revisions support **Look up by date**.

**Replay history** shows the evidence at release time. **Check current validity** verifies whether you can still use it. Review and publish a valid version after a required approval is withdrawn, evidence expires or the policy changes.

### 3. Run and review with separate accounts

1. The **issuer** creates a profile for `fan_v1` in **Profiles and grants**. Under **Manage grants**, issue time-limited permissions for the same profile, version and purpose. Grant the submitter read, execute, publish and history access. Grant the reviewer read and review access.
2. The **submitter** opens **View profile**, confirms the purpose and reads the values in the dialog. Select the released knowledge version and click **Submit decision**. Open the decision task, click **Execute** and expand **Rules and evidence**.
3. The **reviewer** signs in separately and opens the review task. Check both the report and delivery content. If verified, choose **Approve · Verified** and **Confirm simulated review**. Return or reject an unsupported result.
4. The **submitter** refreshes the task and opens **View report → Register publication**. Click **View delivery**. Only `Inspect` should appear in the delivery content. Replay the history to compare the report and review. Registration stays inside the base and sends no messages or device commands.

| Candidate | Result | Explanation |
|---|---|---|
| Inspect | Allowed | 5 cycles × 30 minutes = 150 minutes, above the 120-minute threshold |
| Lubricate | Excluded | The 150-minute threshold is met, but the lock blocks this action alone |
| Measure | More data needed | The virtual profile has no reading. The mapping example of 1 cannot fill the gap |

[![Three candidate outcomes and the conversion from cycles to minutes](/import-templates/fan-report.png)](/import-templates/fan-report.png)

For an **optional check on a disposable test profile**, leave the delivery open as the submitter. Have the issuer revoke the reviewer’s read access. The submitter’s delivery view should close and subsequent requests should be denied. A new grant cannot revive an invalidated task.

## Use your own data

Structured import accepts JSON, JSONL, CSV, TSV, XLSX, XLS and ODS. Upload up to 20 files per run, each up to 64 MiB. For spreadsheet headers, choose **Download template data** on the import page and look in `tables/`. The archive contains a separate care example. Use only its table layouts for your own equipment data.

- **Define the vocabulary.** Use `classes` for fans, orders and teams, `relations` for the connections, and `attributes` for runtime and its unit.
- **Record objects and readings.** List each fan and order in `entities`. Link WX-101 to A01 in `relation_facts` and record 150 minutes for A01 in `attribute_facts`. Give facts stable `record_id` values and traceable source locations.
- **Specify conditions.** Put subject types, thresholds and conclusions in `business_rules`. Test normal, unusual and missing readings. For custom headers, use **Map resources** to assign roles and fields, then preview again.

Use the knowledge base name in the top left to return to your original base.
