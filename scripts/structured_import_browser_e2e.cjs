#!/usr/bin/env node
/*
 * Real-browser regression for structured dataset import (contract §6, plan §9-10).
 *
 * Prerequisites:
 *   - ontonexus-server running against a dedicated validation DB (never a business KB)
 *   - playwright available on NODE_PATH (or installed locally) with a Chromium binary
 *   - optional CHROME_PATH points at the Chromium executable
 *
 * Usage:
 *   E2E_BASE=http://127.0.0.1:18317 \
 *   CHROME_PATH=/path/to/chromium/chrome \
 *   NODE_PATH=/path/to/node_modules node scripts/structured_import_browser_e2e.cjs
 *
 * Env filters:
 *   E2E_ONLY=core,extreme,...          run only scenarios whose name contains one of these
 *   E2E_KNOWLEDGE_RELEASE=1          include publication on a fresh DB with first-user admin
 *   E2E_FULL_KANGYANG=1                include the slow full Kangyang bundle browser run
 */
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { execFileSync } = require("node:child_process");
const { chromium } = require("playwright");

const BASE = (process.env.E2E_BASE || "http://127.0.0.1:18317").replace(/\/$/, "");
const FIXTURES = process.env.E2E_FIXTURES
  ? path.resolve(process.env.E2E_FIXTURES)
  : path.resolve(__dirname, "../crates/ontonexus-ingest/tests/fixtures/structured");
const ONLY = (process.env.E2E_ONLY || "")
  .split(",")
  .map((s) => s.trim())
  .filter(Boolean);
const INCLUDE_FULL = process.env.E2E_FULL_KANGYANG === "1";

function chromiumPath() {
  if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
  const cache = path.join(os.homedir(), ".cache/ms-playwright");
  if (fs.existsSync(cache)) {
    const dirs = fs
      .readdirSync(cache)
      .filter((d) => d.startsWith("chromium-"))
      .sort()
      .reverse();
    for (const d of dirs) {
      for (const sub of ["chrome-linux64", "chrome-linux"]) {
        const p = path.join(cache, d, sub, "chrome");
        if (fs.existsSync(p)) return p;
      }
    }
    const shells = fs
      .readdirSync(cache)
      .filter((d) => d.startsWith("chromium_headless_shell-"))
      .sort()
      .reverse();
    for (const d of shells) {
      const p = path.join(cache, d, "chrome-headless-shell-linux64", "chrome-headless-shell");
      if (fs.existsSync(p)) return p;
    }
  }
  return undefined;
}

let cookie = "";
let failures = [];
let passes = 0;
function check(cond, label, detail = "") {
  if (cond) {
    passes += 1;
    console.log(`PASS: ${label}`);
  } else {
    failures.push(`${label}${detail ? ` :: ${detail}` : ""}`);
    console.log(`FAIL: ${label}${detail ? ` :: ${detail}` : ""}`);
  }
}

async function api(method, p, body, rawResponse = false) {
  const headers = {};
  if (cookie) headers.cookie = cookie;
  let payload;
  if (body instanceof FormData) {
    payload = body;
  } else if (body !== undefined) {
    headers["content-type"] = "application/json";
    payload = JSON.stringify(body);
  }
  const res = await fetch(`${BASE}/api/v1${p}`, { method, headers, body: payload });
  const setCookie = res.headers.getSetCookie
    ? res.headers.getSetCookie()
    : [res.headers.get("set-cookie")].filter(Boolean);
  if (setCookie.length) {
    cookie = setCookie
      .map((c) => c.split(";")[0])
      .filter((c) => c.startsWith("ontonexus_token="))
      .join("; ") || cookie;
  }
  const text = await res.text();
  let data = null;
  try {
    data = text ? JSON.parse(text) : null;
  } catch {
    data = text;
  }
  if (rawResponse) return { ok: res.ok, status: res.status, data };
  if (!res.ok) {
    throw new Error(`${method} ${p} -> ${res.status}: ${text.slice(0, 400)}`);
  }
  return data;
}

async function getImport(kb, id) {
  return (await api("GET", `/kbs/${kb}/dataset-imports/${id}`)).import;
}

async function newWorkspaceKb(label) {
  const kb = await api("POST", `/workspaces/${wsId}/kbs`, { name: `validation-${label}-${Date.now()}-${Math.random().toString(16).slice(2, 8)}`, kind: "knowledge" });
  return kb.id;
}

async function gotoImport(page, kb) {
  await page.goto(`${BASE}/kb/${kb}/import`, { waitUntil: "networkidle" });
  await page.getByRole("heading", { name: "Structured import" }).waitFor({ timeout: 15000 });
}

async function downloadAndExtractTemplate(page, destDir) {
  const link = page
    .getByRole("link", { name: "Download template data", exact: true })
    .first();
  await link.waitFor({ timeout: 10000 });
  const [download] = await Promise.all([
    page.waitForEvent("download", { timeout: 15000 }),
    link.click(),
  ]);
  check(
    download.suggestedFilename() === "kangyang-import-template.zip",
    "template download filename",
    download.suggestedFilename(),
  );
  fs.mkdirSync(destDir, { recursive: true });
  const zipPath = path.join(destDir, "kangyang-import-template.zip");
  await download.saveAs(zipPath);
  const zipSize = fs.statSync(zipPath).size;
  check(zipSize > 500000, "downloaded template zip is non-trivial", `${zipSize} bytes`);
  const extractDir = path.join(destDir, "template");
  fs.rmSync(extractDir, { recursive: true, force: true });
  fs.mkdirSync(extractDir, { recursive: true });
  execFileSync("unzip", ["-q", "-o", zipPath, "-d", extractDir]);
  for (const rel of [
    "README.md",
    "bundle/ontology.json",
    "bundle/entities.json",
    "bundle/knowledge_atoms.jsonl",
    "bundle/entity_attributes.jsonl",
    "bundle/business_rules.json",
    "tables/kangyang_tables.xlsx",
    "tables/csv/relation_facts.csv",
  ]) {
    check(fs.existsSync(path.join(extractDir, rel)), `template contains ${rel}`);
  }
  return extractDir;
}

async function uploadUi(page, kb, files, name, expectOk = true) {
  const selected = page.getByText(/file\(s\) selected/);
  if ((await selected.count()) > 0) {
    await page.getByRole("button", { name: "Clear", exact: true }).first().click();
  }
  await page.getByPlaceholder("Run name (optional)").fill(name);
  await page.locator('input[type="file"]').setInputFiles(files);
  const respP = page.waitForResponse(
    (r) =>
      r.url().endsWith(`/api/v1/kbs/${kb}/dataset-imports`) &&
      r.request().method() === "POST",
    { timeout: 120000 },
  );
  await page.getByRole("button", { name: "Upload & discover" }).click();
  const resp = await respP;
  let body = null;
  try {
    body = await resp.json();
  } catch {}
  if (!expectOk) return { ok: resp.ok(), status: resp.status(), body };
  if (!resp.ok()) throw new Error(`upload failed ${resp.status()}: ${JSON.stringify(body)}`);
  await page.getByRole("heading", { level: 2, name, exact: true }).waitFor({ timeout: 20000 });
  await page.getByText("Map resources", { exact: false }).first().waitFor({ timeout: 10000 });
  return { ok: true, id: body.import.id, import: body.import };
}

async function clickPreview(page, kb, id, expectOk = true) {
  const respP = page.waitForResponse(
    (r) =>
      r.url().includes(`/api/v1/kbs/${kb}/dataset-imports/${id}/preview`) &&
      r.request().method() === "POST",
    { timeout: 180000 },
  );
  await page.locator("button").filter({ hasText: /^Preview$/ }).first().click();
  const resp = await respP;
  let body = null;
  try {
    body = await resp.json();
  } catch {}
  if (!expectOk) return { ok: resp.ok(), status: resp.status(), body };
  if (!resp.ok()) throw new Error(`preview failed ${resp.status()}: ${JSON.stringify(body)}`);
  await page.getByText("Preview report", { exact: true }).waitFor({ timeout: 20000 });
  return { ok: true, body, import: body.import };
}

async function clickCommit(page, kb, id, timeoutMs = 120000, expectReuse = false) {
  const respP = page
    .waitForResponse(
      (r) =>
        r.url().includes(`/api/v1/kbs/${kb}/dataset-imports/${id}/commit`) &&
        r.request().method() === "POST",
      { timeout: 30000 },
    )
    .catch(() => null);
  await page.locator("button").filter({ hasText: /^Commit$/ }).first().click();
  const resp = await respP;
  if (!resp) throw new Error("commit request was not observed");
  const body = await resp.json();
  if (resp.status() !== 202) throw new Error(`commit failed ${resp.status()}: ${JSON.stringify(body)}`);
  await page.getByText("Progress", { exact: true }).waitFor({ timeout: 15000 });
  const deadline = Date.now() + timeoutMs;
  let detail = null;
  while (Date.now() < deadline) {
    detail = await getImport(kb, id);
    if (detail.status === "completed" || detail.status === "failed" || detail.status === "canceled") break;
    await page.waitForTimeout(1000);
  }
  check(!!detail && detail.status === "completed", `commit completes: ${detail?.name}`, detail ? `status=${detail.status} error=${detail.error}` : "no detail");
  const word = detail?.status === "completed" ? "Completed" : detail?.status === "failed" ? "Failed" : "Canceled";
  await page.getByText(word, { exact: true }).first().waitFor({ timeout: 15000 });
  if (detail?.status === "completed") {
    await page.getByRole("link", { name: "Open graph" }).waitFor({ timeout: 10000 });
    const evidence = page.getByRole("link", { name: "Open imported evidence" });
    if (expectReuse) {
      check(detail.source_id == null && await evidence.count() === 0, "reused import has no new source");
    } else {
      await evidence.waitFor({ timeout: 10000 });
    }
  }
  return detail;
}

async function resourceCard(page, filename) {
  return page
    .locator("section")
    .filter({ hasText: filename })
    .filter({ has: page.getByRole("button", { name: "Save mapping" }) })
    .first();
}

async function chooseCardRole(page, card, role) {
  const roleLabel = card.locator("label", { hasText: /^Role$/ }).first();
  const trigger = roleLabel.locator("xpath=following-sibling::button[1]");
  await trigger.click();
  await page.getByRole("menuitemradio", { name: role, exact: true }).click();
}

async function mappingRow(card, sourceName) {
  const tables = card.locator("table");
  const count = await tables.count();
  for (let i = 0; i < count; i += 1) {
    const t = tables.nth(i);
    const heads = (await t.locator("thead th").allInnerTexts()).map((x) => x.trim().toLowerCase());
    if (heads.includes("target") && heads.includes("transform")) {
      const rows = t.locator("tbody tr");
      const n = await rows.count();
      for (let r = 0; r < n; r += 1) {
        const row = rows.nth(r);
        const cell = (await row.locator("td").nth(1).innerText()).trim();
        if (cell === sourceName) return row;
      }
    }
  }
  return null;
}

async function configureMergedClasses(page, kb, id, filename) {
  const card = await resourceCard(page, filename);
  await chooseCardRole(page, card, "ontology.classes");
  // Add mapping rows for both columns via UI controls (visibility waits for React).
  const addBtn = card.getByRole("button", { name: "Add column mapping" });
  await addBtn.waitFor({ timeout: 10000 });
  await addBtn.click();
  await page.waitForTimeout(250);
  await addBtn.click();
  await page.waitForTimeout(250);
  let labelRow = null;
  let valueRow = null;
  for (let i = 0; i < 30 && (!labelRow || !valueRow); i += 1) {
    labelRow = await mappingRow(card, "label");
    valueRow = await mappingRow(card, "value");
    if (!labelRow || !valueRow) await page.waitForTimeout(150);
  }
  check(!!labelRow && !!valueRow, `${filename}: mapping rows rendered for label/value`);
  if (!labelRow || !valueRow) throw new Error(`mapping rows missing for ${filename}`);
  await valueRow.locator("td").nth(2).locator("input").fill("key");
  const labelTarget = labelRow.locator("td").nth(2).locator("input");
  await labelTarget.fill("label");
  await labelRow.locator("td").nth(5).locator("input").fill('{"kind":"fill_merged","direction":"down"}');
  await labelRow.locator("td").nth(5).locator("input").blur();
  for (const row of [labelRow, valueRow]) {
    const cb = row.locator("td").nth(4).getByRole("checkbox");
    if ((await cb.getAttribute("aria-checked")) !== "true") await cb.click();
  }
  const respP = page.waitForResponse(
    (r) =>
      r.url().includes(`/api/v1/kbs/${kb}/dataset-imports/${id}/mapping`) &&
      r.request().method() === "PATCH",
    { timeout: 60000 },
  );
  await card.getByRole("button", { name: "Save mapping" }).click();
  const resp = await respP;
  check(resp.ok(), `${filename}: mapping PATCH succeeds`, `status=${resp.status()}`);
  await page.waitForTimeout(700);
  const detail = await getImport(kb, id);
  const res = detail.resources[0];
  const fields = res.schema?.fields || [];
  check(
    fields.some((f) => f.source_name === "label" && f.target === "label" && f.transform?.kind === "fill_merged") &&
      fields.some((f) => f.source_name === "value" && f.target === "key"),
    `${filename}: schema saved from UI controls`,
    JSON.stringify(fields),
  );
  const text = await card.innerText();
  check(text.includes("Mapped sample rows") && text.includes("anchor") && text.includes("v2"), `${filename}: mapped sample preview visible`);
}

async function scenario(name, fn) {
  if (ONLY.length && !ONLY.some((s) => name.includes(s))) return;
  console.log(`\n=== scenario: ${name} ===`);
  try {
    await fn();
  } catch (e) {
    check(false, `${name} executed`, e.stack || e.message);
  }
}

async function main() {
  const stamp = Date.now();
  const email = `browser-e2e-${stamp}@test.local`;
  await api("POST", "/auth/register", {
    email,
    password: "password123",
    display_name: "Browser E2E",
  });
  const token = cookie.split("=")[1];
  const ws = await api("POST", "/workspaces", { name: `Browser E2E WS ${stamp}` });
  wsId = ws.id;
  const browser = await chromium.launch({
    headless: true,
    executablePath: chromiumPath(),
  });
  const context = await browser.newContext({ viewport: { width: 1500, height: 1000 }, acceptDownloads: true });
  await context.addInitScript(() => {
    try {
      localStorage.setItem("ontonexus.lang", "en");
    } catch {}
  });
  await context.addCookies([{ name: "ontonexus_token", value: token, url: BASE }]);
  const page = await context.newPage();
  page.setDefaultTimeout(20000);
  const consoleErrors = [];
  page.on("console", (msg) => {
    if (msg.type() === "error") consoleErrors.push(msg.text());
  });
  page.on("pageerror", (err) => consoleErrors.push(`pageerror: ${err.message}`));

  const tmp = fs.mkdtempSync(path.join(process.env.TMPDIR || "/tmp/opencode", "structured-browser-"));
  // Extreme boundary content files.
  const longName = "极".repeat(100);
  // 52 high entities (one qualifying fact each) + 3 low entities (64/64/21 facts)
  // = 201 nutrient facts, under the rule evaluator's 64-combination per-subject cap.
  const highNames = [longName, ...Array.from({ length: 51 }, (_, i) => `高值实体${String(i + 1).padStart(2, "0")}🍎`)];
  const lowNames = ["低值实体A", "低值实体B", "低值实体C"];
  const entityNames = [...highNames, ...lowNames];
  const entitiesCsv = ["record_id,name,type_key"]
    .concat(entityNames.map((n, i) => `E${String(i + 1).padStart(3, "0")},${n},food`))
    .join("\n") + "\n";
  const nutrientFacts = [];
  let factSeq = 1;
  for (let i = 0; i < highNames.length; i += 1) {
    const fact = {
      record_id: `A${String(factSeq++).padStart(3, "0")}`,
      subject: highNames[i],
      subject_type: "food",
      attribute: "nutrient",
      value: String(150 + i),
    };
    if (i === 0) {
      fact.qualifiers = { memo: "极值" };
      fact.evidence = { quote: "extreme evidence 🍎" };
    }
    nutrientFacts.push(fact);
  }
  let lowVal = 1;
  for (const [name, count] of [[lowNames[0], 64], [lowNames[1], 64], [lowNames[2], 21]]) {
    for (let i = 0; i < count; i += 1) {
      nutrientFacts.push({
        record_id: `A${String(factSeq++).padStart(3, "0")}`,
        subject: name,
        subject_type: "food",
        attribute: "nutrient",
        value: String(lowVal++),
      });
    }
  }
  nutrientFacts.push({
    record_id: "A202",
    subject: longName,
    subject_type: "food",
    attribute: "note",
    value: "x".repeat(32768), // exact cell character-limit boundary (<= 32768)
  });
  const extremeBundle = {
    classes: [{ key: "food", label: "食物 🍎" }],
    attributes: [
      { key: "nutrient", label: "营养值", datatype: "number", domains: ["food"] },
      { key: "note", label: "备注", datatype: "text", domains: ["food"] },
      { key: "tag", label: "标签", datatype: "text", domains: ["food"] },
    ],
    business_rules: [
      {
        rule_key: "R1",
        name: "极值规则",
        subject_type_key: "food",
        conditions: [{ group: 0, predicate: "nutrient", op: "gte", operand: 150 }],
        conclusion: { kind: "attribute", predicate: "tag", value: "高营养" },
      },
    ],
    attribute_facts: nutrientFacts,
  };
  const extremeBundlePath = path.join(tmp, "extreme_bundle.json");
  fs.writeFileSync(extremeBundlePath, JSON.stringify(extremeBundle));
  const extremeEntitiesPath = path.join(tmp, "entities.csv");
  fs.writeFileSync(extremeEntitiesPath, entitiesCsv);
  const emptyCsv = path.join(tmp, "empty.csv");
  fs.writeFileSync(emptyCsv, "");
  const manyCsvFiles = [];
  fs.mkdirSync(path.join(tmp, "many"));
  for (let i = 0; i < 21; i += 1) {
    const f = path.join(tmp, "many", `f${String(i).padStart(2, "0")}.csv`);
    fs.writeFileSync(f, `key,label\nk${i},L${i}\n`);
    manyCsvFiles.push(f);
  }
  const overLimitPath = path.join(tmp, "over_limit_50001.csv");
  {
    const lines = ["record_id,name,type_key"];
    for (let i = 0; i < 50001; i += 1) lines.push(`E${i},名称${i},food`);
    fs.writeFileSync(overLimitPath, lines.join("\n") + "\n");
  }
  const gb18030Path = path.join(FIXTURES, "negative/gb18030.csv");

  const fixture = (rel) => path.join(FIXTURES, rel);

  // ---------------- Scenario: upload errors, drag/drop, boundaries ----------------
  await scenario("drag_drop_upload_errors_and_limits", async () => {
    const kb = await newWorkspaceKb("dragdrop");
    await gotoImport(page, kb);
    // Formats & fields reference dialog: all four sections are wired and close cleanly.
    await page.getByRole("button", { name: "Formats & fields", exact: true }).click();
    const helpDialog = page.getByRole("dialog");
    await helpDialog.getByRole("heading", { name: "Formats & fields", exact: true }).waitFor({ timeout: 10000 });
    let helpText = await helpDialog.innerText();
    check(
      helpText.includes("ontology.json") && helpText.includes("knowledge_atoms.jsonl"),
      "formats & fields dialog lists bundle files",
    );
    check(
      helpText.includes("Download template data"),
      "formats & fields dialog exposes template download",
    );
    await helpDialog.getByRole("tab", { name: "Field mapping", exact: true }).click();
    helpText = await helpDialog.innerText();
    check(
      helpText.includes("ontology.classes") && helpText.includes("value_map"),
      "formats & fields dialog shows role field docs",
    );
    await helpDialog.getByRole("tab", { name: "Formats & limits", exact: true }).click();
    helpText = await helpDialog.innerText();
    check(
      helpText.includes("64 MiB") && helpText.includes("200,000"),
      "formats & limits tab shows limits",
    );
    check(
      helpText.includes("CSV / Excel header rules") &&
        helpText.includes("Arbitrary headers") &&
        helpText.includes("header_start_row"),
      "formats & limits tab documents CSV/Excel header rules",
    );
    await helpDialog.getByRole("tab", { name: "Boundaries & errors", exact: true }).click();
    helpText = await helpDialog.innerText();
    check(
      helpText.includes("record_key_conflict") && helpText.includes("preview_limit_exceeded"),
      "boundaries & errors tab shows error guidance",
    );
    await helpDialog.getByRole("button", { name: "Close", exact: true }).last().click();
    await helpDialog.waitFor({ state: "hidden", timeout: 10000 });
    check(true, "formats & fields dialog closes");
    await page.evaluate(() => {
      const zone = Array.from(document.querySelectorAll("div")).find((el) =>
        el.className.includes("border-dashed"),
      );
      const dt = new DataTransfer();
      dt.items.add(new File(["key,label\nfood,食物\n"], "dragged.csv", { type: "text/csv" }));
      zone.dispatchEvent(new DragEvent("drop", { bubbles: true, cancelable: true, dataTransfer: dt }));
    });
    await page.getByText("1 file(s) selected").waitFor({ timeout: 10000 });
    check(true, "drag/drop adds a selected file");
    await page.getByRole("button", { name: "Clear", exact: true }).first().click();
    await page.getByText("1 file(s) selected").waitFor({ state: "hidden" }).catch(() => {});

    // Empty file rejected by upload API and shown as a toast.
    await page.getByPlaceholder("Run name (optional)").fill("empty upload");
    await page.locator('input[type="file"]').setInputFiles(emptyCsv);
    const emptyRespP = page.waitForResponse(
      (r) => r.url().endsWith(`/api/v1/kbs/${kb}/dataset-imports`) && r.request().method() === "POST",
    );
    await page.getByRole("button", { name: "Upload & discover" }).click();
    const emptyResp = await emptyRespP;
    const emptyBody = await emptyResp.json().catch(() => ({}));
    check(emptyResp.status() === 422 && emptyBody.code === "empty_file", "empty upload returns 422 empty_file", JSON.stringify(emptyBody));
    await page.getByText("That file is empty.").waitFor({ timeout: 10000 });
    check(true, "empty upload error toast visible");
    await page.getByRole("button", { name: "Clear", exact: true }).first().click();

    // More than 20 files rejected.
    await page.locator('input[type="file"]').setInputFiles(manyCsvFiles);
    await page.getByText("21 file(s) selected").waitFor({ timeout: 10000 });
    const manyRespP = page.waitForResponse(
      (r) => r.url().endsWith(`/api/v1/kbs/${kb}/dataset-imports`) && r.request().method() === "POST",
    );
    await page.getByRole("button", { name: "Upload & discover" }).click();
    const manyResp = await manyRespP;
    const manyBody = await manyResp.json().catch(() => ({}));
    check(manyResp.status() === 422 && manyBody.code === "too_many_files", ">20 files returns 422 too_many_files", JSON.stringify(manyBody));
    await page.getByText("Too many files — the limit is 20.").waitFor({ timeout: 10000 });
    check(true, "too-many-files toast visible");

    // Preview over row limit returns 422 preview_limit_exceeded and leaves draft.
    const overUp = await uploadUi(page, kb, [overLimitPath], "over limit browser");
    const overPreviewP = page.waitForResponse(
      (r) => r.url().includes(`/dataset-imports/${overUp.id}/preview`) && r.request().method() === "POST",
    );
    await page.locator("button").filter({ hasText: /^Preview$/ }).first().click();
    const overPreview = await overPreviewP;
    const overBody = await overPreview.json().catch(() => ({}));
    check(
      overPreview.status() === 422 && overBody.code === "preview_limit_exceeded",
      "preview over limit -> 422 preview_limit_exceeded",
      JSON.stringify(overBody),
    );
    await page.getByText(/Preview exceeds/).first().waitFor({ timeout: 10000 });
    const overDetail = await getImport(kb, overUp.id);
    check(overDetail.status === "draft" && overDetail.validated_sha === null, "over-limit preview leaves draft state");
  });

  // ---------------- Scenario: extreme content + 201 boundary + rules ----------------
  await scenario("extreme_boundary_content_and_rule_commit", async () => {
    const kb = await newWorkspaceKb("extreme");
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [extremeBundlePath, extremeEntitiesPath], "extreme boundary");
    const pv = await clickPreview(page, kb, up.id);
    check(pv.import.validation.valid === true, "extreme bundle preview valid", JSON.stringify(pv.import.validation.issue_summary));
    check(pv.import.validation.summary.rows_read === 262, "extreme bundle rows_read=262 (all resources)", String(pv.import.validation.summary.rows_read));
    const expected = pv.import.validation.summary.expected;
    check(expected.typed_statements === 202, "extreme bundle typed_statements=202", JSON.stringify(expected));
    check(expected.rule_matches === 52, "extreme bundle rule_matches=52", JSON.stringify(expected));
    const bodyText = await page.locator("body").innerText();
    check(bodyText.includes("Preview report") && bodyText.includes("极值规则"), "preview report renders rule diff");
    const detail = await clickCommit(page, kb, up.id, 60000);
    check(detail.source_id !== null, "extreme commit creates source");
    const bodyAfter = await page.locator("body").innerText();
    check(bodyAfter.includes("Open graph") && bodyAfter.includes("Open ontology") && bodyAfter.includes("Open imported evidence"), "completion links visible");
    // Click through evidence link and verify library route with src param.
    await page.getByRole("link", { name: "Open imported evidence" }).click();
    await page.waitForURL(/\/library\?src=/, { timeout: 15000 });
    check(page.url().includes(`src=${detail.source_id}`), "evidence link opens library scoped to source");
    await gotoImport(page, kb);
    const reopened = page.locator("section").filter({ hasText: "extreme boundary" }).first();
    await reopened.getByText("Completed", { exact: false }).first().waitFor({ timeout: 10000 });
    check(true, "history shows completed extreme run");
    // GB18030 warning row after ontology exists.
    const gbUp = await uploadUi(page, kb, [gb18030Path], "gb18030 browser");
    const gbPv = await clickPreview(page, kb, gbUp.id);
    check(gbPv.import.validation.valid === true, "gb18030 preview valid with existing classes", JSON.stringify(gbPv.import.validation.issue_summary));
    check((gbPv.import.validation.issue_summary.by_code.encoding_assumed || 0) >= 1, "gb18030 encoding_assumed warning shown");
    await page.getByText("encoding_assumed", { exact: true }).first().waitFor({ timeout: 10000 });
    check((await page.locator("body").innerText()).includes("encoding_assumed"), "gb18030 warning visible in UI issues");
  });

  // ---------------- Scenario: multi-sheet xlsx + downloads + same-role sheets ----------------
  await scenario("explicit_fact_correction", async () => {
    const kb = await newWorkspaceKb("correct");
    const file = path.join(tmp, "bundle.json");
    const submit = async value => {
      fs.writeFileSync(file, JSON.stringify({
        classes: [{ key: "product", label: "Product" }],
        attributes: [{ key: "weight", label: "Weight", datatype: "number", domains: ["product"] }],
        entities: [{ name: "Test product", type_key: "product" }],
        attribute_facts: [{ record_id: "W1", subject: "Test product", subject_type: "product",
          attribute: "weight", value, phrase: "Weight", evidence: { locator: "sheet 1" } }],
      }));
      await gotoImport(page, kb);
      const up = await uploadUi(page, kb, [file], "Weight " + value);
      return (await clickPreview(page, kb, up.id)).import;
    };
    const first = await submit(120);
    await clickCommit(page, kb, first.id);
    const release = process.env.E2E_KNOWLEDGE_RELEASE === "1";
    const origin = await api("GET", `/kbs/${kb}/knowledge-reviews?import_id=${first.id}&purpose=qa&scope=fixture`);
    if (release) {
      await api("POST", `/kbs/${kb}/knowledge-policies`, {
        purpose: "qa", scope: "fixture", required: ["attribute_fact:" + origin.items[0].target.fact],
        signoff: "test only",
      });
    }
    const second = await submit(120.1);
    check(!second.validation.valid && second.validation.issue_summary.by_code.record_key_conflict === 1,
      "silent overwrite blocked");
    await page.getByText("Correct source record", { exact: true }).click();
    const save = page.getByRole("button", { name: "Save correction and preview" });
    check(await save.isDisabled(), "correction requires a reason");
    await page.getByPlaceholder("Reason for correction").fill("Restore precision");
    const response = page.waitForResponse(r => r.url().endsWith(`/${second.id}/preview`) && r.request().method() === "POST");
    await save.click();
    const reviewed = (await (await response).json()).import;
    check(reviewed.validation.valid && reviewed.options.correction.previous_import_id === first.id,
      "fresh preview pins prior source");
    await clickCommit(page, kb, second.id);
    const items = async id => (await api("GET", `/kbs/${kb}/knowledge-reviews?import_id=${id}&purpose=qa&scope=fixture`)).items;
    const [before] = await items(first.id);
    const [after] = await items(second.id);
    check(before.state === "inactive" && after.state === "pending" &&
      after.target.correction.reason === "Restore precision" && after.target.value.value === 120.1,
      "old source inactive and replacement pending");
    if (release) {
      await page.goto(`${BASE}/kb/${kb}/review`);
      await page.getByText("Review knowledge by purpose", { exact: true }).click();
      const panel = page.locator("details").filter({ hasText: "Review knowledge by purpose" }).first();
      await panel.getByRole("combobox").first().click();
      await page.getByRole("option").filter({ hasText: "Weight 120.1" }).click();
      await panel.getByPlaceholder("Purpose", { exact: true }).fill("qa");
      await panel.getByPlaceholder("Scope", { exact: true }).fill("fixture");
      await panel.getByText("Load items").click();
      await panel.getByRole("combobox").nth(1).click();
      await page.getByRole("option").first().click();
      await panel.getByPlaceholder("Review rationale").fill("Isolated fixture review");
      await panel.getByRole("button", { name: "Approve", exact: true }).click();
      await panel.getByText("Revoke approval").waitFor();
      await panel.getByText("Save snapshot draft").click();
      await panel.getByText(/Missing required object/).waitFor();
      check(await panel.getByText("Publish within knowledge base").count() === 0,
        "earlier policy still blocks corrected value");
      await panel.getByText(/Required objects · 1/).click();
      const replace = panel.getByText("Replace previous requirement with new signoff");
      check(await replace.isDisabled(), "replacement requires a new signoff");
      await panel.getByPlaceholder("Business signoff reference").fill("updated fixture");
      const update = page.waitForResponse(r => r.url().endsWith("/knowledge-policies"));
      await replace.click();
      const policy = await (await update).json();
      check(policy.required.length === 1 && policy.required[0] === "attribute_fact:" + after.target.fact,
        "explicit policy replacement uses corrected fact");
      await panel.getByText("Save snapshot draft").click();
      await panel.getByText("Publish within knowledge base").click();
      await panel.getByText("Check current validity").click();
      await panel.getByText("Check passed").waitFor();
      check(true, "corrected source validated after separate review and signoff");
    }
  });

  await scenario("knowledge_conflict", async () => {
    const kb = await newWorkspaceKb("conflict");
    const file = path.join(tmp, "bundle.json");
    await gotoImport(page, kb);
    fs.writeFileSync(file, JSON.stringify({
      classes: [{ key: "product", label: "Product" }],
      attributes: [{ key: "weight", label: "Weight", datatype: "number", domains: ["product"] }],
      entities: [{ name: "Test product", type_key: "product" }],
      attribute_facts: [120, 125].map(value => ({
        record_id: "W" + value, subject: "Test product", subject_type: "product",
        attribute: "weight", value, phrase: "Weight", evidence: { locator: "sheet " + value },
      })),
    }));
    const up = await uploadUi(page, kb, [file], "Conflict fixture");
    await clickPreview(page, kb, up.id);
    await clickCommit(page, kb, up.id);
    const selection = { import_id: up.id, purpose: "qa", scope: "fixture" };
    const base = `/kbs/${kb}/knowledge-`;
    const list = await api("GET", base + "reviews?" + new URLSearchParams(selection));
    check(list.warnings[0].sources.length === 2, "active sources flagged before review");
    for (const item of list.items) {
      await api("POST", base + "reviews", {
        context: selection, target_sha256: item.target_sha256, decision: "approved", reason: "fixture",
      });
    }
    const release = process.env.E2E_KNOWLEDGE_RELEASE === "1";
    if (release) {
      const required = "attribute_fact:" + list.items.find(i => i.target.key === "W120").target.fact;
      await api("POST", base + "policies", { purpose: "qa", scope: "fixture", required: [required], signoff: "fixture" });
    }
    const draft = await api("POST", base + "snapshots", { context: selection });
    const blocked = await api("POST", base + "snapshots/" + draft.id + "/publish",
      { snapshot_sha256: draft.snapshot_sha256 }, true);
    check(blocked.status === 409 && draft.supported_objects === 0 && draft.excluded_sources === 2,
      "conflicting approvals cannot publish");
    await page.goto(`${BASE}/kb/${kb}/review`);
    await page.getByText("Review knowledge by purpose", { exact: true }).click();
    const panel = page.locator("details").filter({ hasText: "Review knowledge by purpose" }).first();
    await panel.getByRole("combobox").first().click();
    await page.getByRole("option").first().click();
    await panel.getByPlaceholder("Purpose", { exact: true }).fill("qa");
    await panel.getByPlaceholder("Scope", { exact: true }).fill("fixture");
    await panel.getByText("Load items").click();
    const conflict = panel.getByText(/Conflicting sources block publication/);
    await conflict.click();
    await panel.getByRole("button", { name: /W125/ }).click();
    await panel.getByPlaceholder("Review rationale").fill("Outside fixture scope");
    await panel.getByRole("button", { name: "Reject", exact: true }).click();
    await conflict.waitFor({ state: "detached" });
    await panel.getByText("Save snapshot draft").click();
    await panel.getByText(/Supported objects 1/).waitFor();
    check(true, "rejecting one alternative restores only the retained value");
    if (release) {
      await panel.getByText("Publish within knowledge base").click();
      await panel.getByText("Check current validity").click();
      await panel.getByText("Check passed").waitFor();
      check(true, "resolved fixture passes live validation");
    }
    await panel.getByPlaceholder("Purpose", { exact: true }).fill("SIMULATION:demo");
    await panel.getByText("Load items").click();
    await panel.getByText(/Simulation only/).waitFor();
    check(true, "simulation is clearly marked");
  });

  if (process.env.E2E_KNOWLEDGE_RELEASE === "1") await scenario("knowledge_rule_trace", async () => {
    const kb = await newWorkspaceKb("rule-trace");
    const file = path.join(tmp, "bundle.json");
    await gotoImport(page, kb);
    fs.writeFileSync(file, JSON.stringify({
      classes: [{ key: "product", label: "Product" }],
      attributes: [
        { key: "weight", label: "Weight", datatype: "number", unit: "kg", domains: ["product"] },
        { key: "tag", label: "Tag", datatype: "text", domains: ["product"] },
      ],
      entities: [{ name: "Test product", type_key: "product" }],
      attribute_facts: [{ record_id: "W120", subject: "Test product", subject_type: "product",
        attribute: "weight", value: 120, phrase: "Weight", evidence: { locator: "sheet 1" } }],
      business_rules: [{ rule_key: "R1", name: "Weight check", subject_type: "product",
        conditions: [{ group: 0, predicate: "weight", op: "gte", operand: 120 },
          { group: 1, predicate: "weight", op: "gt", operand: 119 }],
        conclusion: { kind: "attribute", predicate: "tag", value: "check" } }],
    }));
    const up = await uploadUi(page, kb, [file], "Rule fixture");
    await clickPreview(page, kb, up.id);
    await clickCommit(page, kb, up.id);
    const context = { import_id: up.id, purpose: "qa", scope: "fixture" };
    const base = `/kbs/${kb}/knowledge-`;
    const list = await api("GET", base + "reviews?" + new URLSearchParams(context));
    const required = [];
    let ruleReview;
    for (const { target, target_sha256 } of list.items) {
      const approval = await api("POST", base + "reviews", {
        context, target_sha256, decision: "approved", reason: "isolated browser test",
      });
      required.push(target.kind + ":" + (target.fact || target.rule));
      if (target.rule) ruleReview = approval.id;
    }
    const weight = list.items.find(i => i.target.fact);
    const rule = list.items.find(i => i.target.rule);
    const decision = { schema: "numeric.v1", effects: { [rule.target_sha256]: "support" },
      units: { [weight.target.predicate]: "kg" } };
    await api("POST", base + "policies", { purpose: "qa", scope: "fixture", required, signoff: "fixture", decision });
    const draft = await api("POST", base + "snapshots", { context });
    await api("POST", base + "snapshots/" + draft.id + "/publish", { snapshot_sha256: draft.snapshot_sha256 });
    await page.goto(`${BASE}/kb/${kb}/review`);
    await page.getByText("Review knowledge by purpose", { exact: true }).click();
    const panel = page.locator("details").filter({ hasText: "Review knowledge by purpose" }).first();
    await panel.getByRole("combobox").first().click();
    await page.getByRole("option").first().click();
    await panel.getByPlaceholder("Purpose", { exact: true }).fill("qa");
    await panel.getByPlaceholder("Scope", { exact: true }).fill("fixture");
    await panel.getByText("Load items").click();
    await panel.getByText("View saved checks").click();
    await panel.getByText("No checks saved for this version.").waitFor();
    await panel.getByText("Check numeric rules").click();
    const match = panel.getByText(/Weight check · Matched/);
    await match.click();
    await panel.getByText("Test product · Allowed").waitFor();
    await panel.getByText("sheet 1", { exact: true }).first().waitFor();
    check(await panel.getByText(/Group [01] · Matched/).count() === 2, "both matching groups retained");
    await panel.getByText("Source and version", { exact: true }).last().click();
    const fact = list.items.find(i => i.target.fact);
    check(await panel.locator("pre").filter({ hasText: fact.target_sha256 }).isVisible(), "matched evidence linked");
    await api("POST", base + "reviews/" + ruleReview + "/revoke", { reason: "withdrawal test" });
    await panel.getByText("Check numeric rules").click();
    await panel.getByText("Version changed or expired").waitFor();
    check(await match.count() === 0, "stale rerun hides previous result");
    await panel.getByText("View saved checks").click();
    await match.waitFor();
    await panel.getByText(/This evidence describes the past/).waitFor();
    check(true, "saved rule evidence survives withdrawal");
  });

  if (process.env.E2E_KNOWLEDGE_RELEASE === "1") await scenario("knowledge_revision_dates", async () => {
    const kb = await newWorkspaceKb("revision-dates");
    const file = path.join(tmp, "bundle.json");
    const rows = [
      ["Amendment 8", "2020-05-26", "2020-06-09", "10.4"],
      ["Amendment 9", "2020-06-08", "2020-06-23", "10.5"],
    ];
    await gotoImport(page, kb);
    fs.writeFileSync(file, JSON.stringify({
      classes: [{ key: "amendment", label: "Amendment" }],
      attributes: [{ key: "exercise_deadline", label: "Deadline", datatype: "date", domains: ["amendment"] }],
      entities: rows.map(([name]) => ({ name, type_key: "amendment" })),
      attribute_facts: rows.map(([subject, , value, exhibit]) => ({
        record_id: "0001280058-20-000038-" + exhibit, subject, subject_type: "amendment",
        attribute: "exercise_deadline", phrase: "Deadline", value, evidence: { source_version: exhibit, locator: "Section 13.2" },
      })),
    }));
    const up = await uploadUi(page, kb, [file], "Lease fixture");
    await clickPreview(page, kb, up.id);
    await clickCommit(page, kb, up.id);
    const context = { import_id: up.id, purpose: "qa", scope: "lease" };
    const base = `/kbs/${kb}/knowledge-`;
    const list = await api("GET", base + "reviews?" + new URLSearchParams(context));
    const dates = {};
    const required = [];
    for (const { target, target_sha256 } of list.items) {
      await api("POST", base + "reviews", {
        context, target_sha256, decision: "approved", reason: "isolated browser test",
      });
      required.push("attribute_fact:" + target.fact);
      dates[target_sha256] = rows.find(row => row[0] === target.subject_name)[1];
    }
    const decision = { schema: "revision.v1", candidate: "Blackbaud HQ/13.2", predicate: "exercise_deadline",
      verified_through: "2020-06-15", dates };
    await api("POST", base + "policies", { purpose: "qa", scope: "lease", required, signoff: "fixture", decision });
    const draft = await api("POST", base + "snapshots", { context });
    await api("POST", base + "snapshots/" + draft.id + "/publish", { snapshot_sha256: draft.snapshot_sha256 });
    await page.goto(`${BASE}/kb/${kb}/review`);
    await page.getByText("Review knowledge by purpose", { exact: true }).click();
    const panel = page.locator("details").filter({ hasText: "Review knowledge by purpose" }).first();
    await panel.getByRole("combobox").first().click();
    await page.getByRole("option").first().click();
    await panel.getByPlaceholder("Purpose", { exact: true }).fill("qa");
    await panel.getByPlaceholder("Scope", { exact: true }).fill("lease");
    await panel.getByText("Load items").click();
    const input = panel.getByLabel("Query date");
    const lookup = panel.getByText("Look up by date");
    for (const [day, value] of [["01", "09"], ["08", "23"], ["15", "23"]]) {
      await input.fill("2020-06-" + day);
      await lookup.click();
      await panel.getByText(`2020-06-${day} → 2020-06-${value}`).waitFor();
      check(await panel.getByText(/^Active · /).count() === 1, "single effective lease on June " + day);
    }
    await input.fill("2020-06-16");
    check(await lookup.isDisabled() && await panel.getByText(/→ 2020-06-/).count() === 0,
      "unverified day clears previous deadline and blocks lookup");
  });

  await scenario("knowledge_review_draft", async () => {
    const kb = await newWorkspaceKb("knowledge-review");
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [fixture("multi_sheet.xlsx")], "Review fixture");
    await clickPreview(page, kb, up.id);
    await clickCommit(page, kb, up.id);
    await gotoImport(page, kb);
    const copy = await uploadUi(page, kb, [fixture("multi_sheet.xlsx")], "Repeated review fixture");
    await clickPreview(page, kb, copy.id);
    await clickCommit(page, kb, copy.id, 120000, true);
    await page.goto(`${BASE}/kb/${kb}/review`);
    await page.getByText("Review knowledge by purpose", { exact: true }).click();
    const panel = page.locator("details").filter({ hasText: "Review knowledge by purpose" }).first();
    await panel.getByRole("combobox").first().click();
    await page.getByRole("option").first().click();
    await panel.getByRole("combobox").first().click();
    await page.getByRole("option").first().click();
    const remove = panel.getByRole("button", { name: "Remove from selection" });
    check(await remove.count() === 2, "both batches selected");
    await panel.getByPlaceholder("Purpose", { exact: true }).fill("regression");
    await panel.getByPlaceholder("Scope", { exact: true }).fill("fixture");
    const listing = page.waitForResponse(r => r.url().includes(`/api/v1/kbs/${kb}/knowledge-reviews?`));
    await panel.getByText("Load items").click();
    const selected = await (await listing).json();
    const ids = [selected.context.import_id, ...selected.context.additional_import_ids];
    check(ids.length === 2 && ids.includes(up.id) && ids.includes(copy.id), "review includes both batches");
    const single = await api("GET", `/kbs/${kb}/knowledge-reviews?import_id=${up.id}&purpose=regression&scope=fixture`);
    check(single.total > 0 && selected.total === single.total, "reupload adds no approvals or rules");
    await panel.getByRole("combobox").nth(1).click();
    await page.getByRole("option").first().click();
    await panel.getByPlaceholder("Review rationale").fill("Isolated browser fixture");
    await panel.getByRole("button", { name: "Approve", exact: true }).click();
    await panel.getByText("Revoke approval").waitFor();
    const save = async (count) => {
      const response = page.waitForResponse(r =>
        r.url().endsWith(`/api/v1/kbs/${kb}/knowledge-snapshots`) && r.request().method() === "POST");
      await panel.getByText("Save snapshot draft").click();
      const draft = await (await response).json();
      await panel.getByText(new RegExp(`Supported objects ${count}`)).waitFor();
      check(draft.status === "draft" && draft.supported_objects === count, `draft supports ${count}`);
      return draft;
    };
    const original = await save(1);
    let parent = original.id;
    const release = process.env.E2E_KNOWLEDGE_RELEASE === "1";
    await panel.getByText("No requirements registered").waitFor();
    check(await panel.getByText("Publish within knowledge base").count() === 0, "no release without policy");
    if (release) {
      await panel.getByText(/Required objects · 0/).click();
      await panel.getByPlaceholder("Business signoff reference").fill("test only");
      await panel.getByText("Add required object").click();
      await panel.getByText(/Required objects · 1/).waitFor();
      const reviewed = await save(1);
      const sealed = page.waitForResponse(r => r.url().endsWith(`/${reviewed.id}/publish`));
      await panel.getByText("Publish within knowledge base").click();
      const ready = await (await sealed).json();
      check(ready.status === "ready" && ready.parent_id === reviewed.id, "immutable release points to reviewed draft");
      parent = ready.id;
      await panel.getByText("Check current validity").click();
      await panel.getByText("Check passed").waitFor();
    }
    if (release && process.env.E2E_DECISION_OFF === "1") {
      check(await panel.getByText("Check numeric rules").count() === 0, "disabled preview hides new evaluations");
      await panel.getByText("View saved checks").click();
      await panel.getByText("No checks saved for this version.").waitFor();
      check(true, "saved checks remain accessible with preview disabled");
    }
    await panel.getByPlaceholder("Review rationale").fill("Withdraw test approval");
    await panel.getByText("Revoke approval").click();
    await panel.getByText(/Revoked/).first().waitFor();
    const next = await save(0);
    check(next.parent_id === parent, "new draft links to previous snapshot");
    if (release) {
      await panel.getByText(/Required object lacks valid approval/).waitFor();
      check(await panel.getByText("Publish within knowledge base").count() === 0, "withdrawn requirement blocks release");
      await panel.getByText("Check current validity").click();
      await panel.getByText("Version changed or expired").waitFor();
      await panel.getByText("Replay history").click();
      await panel.getByText(/This evidence describes the past/).waitFor();
      check(await panel.getByText(/Supported objects 1/).isVisible(), "historical support survives withdrawal");
    }
    await panel.getByPlaceholder("Scope", { exact: true }).fill("different");
    check(await panel.getByText("Save snapshot draft").count() === 0, "scope change clears review selection");
    await panel.getByText("Load items").click();
    await panel.getByText("Save snapshot draft").waitFor();
    await remove.first().click();
    check(await remove.count() === 1 && await panel.getByText("Save snapshot draft").count() === 0,
      "removing a batch clears the review selection");
  });

  await scenario("multi_sheet_browser_flow", async () => {
    const kb = await newWorkspaceKb("multisheet");
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [fixture("multi_sheet.xlsx")], "multi sheet browser");
    const pv = await clickPreview(page, kb, up.id);
    check(pv.import.validation.valid === true, "multi_sheet preview valid");
    const summary = pv.import.validation.summary;
    check(summary.ontology.classes.create === 2 && summary.entities.new === 3, "multi_sheet summary classes=2 entities=3", JSON.stringify(summary));
    const codes = pv.import.validation.issue_summary.by_code;
    for (const c of ["formula_cached_value", "formula_without_cached_value", "merged_cells_present", "sheet_hidden_ignored"]) {
      check((codes[c] || 0) >= 1, `multi_sheet issue ${c} reported`);
    }
    await page.getByText("formula_cached_value", { exact: true }).first().waitFor({ timeout: 10000 });
    const text = await page.locator("body").innerText();
    check(text.includes("formula_cached_value") && text.includes("merged_cells_present"), "multi_sheet issue codes visible in UI table");
    // Issue CSV download link uses browser download.
    const downloadPromise = page.waitForEvent("download", { timeout: 15000 });
    await page.getByRole("link", { name: "Download CSV" }).click();
    const download = await downloadPromise;
    const dlPath = await download.path();
    const csv = fs.readFileSync(dlPath, "utf8");
    check(csv.startsWith("id,import_id,file_id,resource_id,filename,resource_key,sheet_name,row_number,column_name,severity,code,message,raw"), "issue CSV header matches contract");
    check(csv.includes("formula_cached_value") && csv.includes("sheet_hidden_ignored"), "issue CSV contains warnings");
    const detail = await clickCommit(page, kb, up.id, 60000);
    check(detail.source_id !== null, "multi_sheet commit source visible");
    // Same-role compatible multi-sheet upload in the populated KB.
    await gotoImport(page, kb);
    const same = await uploadUi(page, kb, [fixture("multi_sheet_same_role.xlsx")], "same role browser");
    const samePv = await clickPreview(page, kb, same.id);
    check(samePv.import.validation.valid === true, "same-role sheets compatible preview valid", JSON.stringify(samePv.import.validation.issue_summary));
    check((await getImport(kb, same.id)).resources.filter((r) => r.role === "entities").length === 2, "same-role sheets both mapped to entities");
    // Incompatible same-role fixture blocks in preview.
    const bad = await uploadUi(page, kb, [fixture("multi_sheet_same_role_bad.xlsx")], "same role bad browser");
    const badRes = await clickPreview(page, kb, bad.id, false);
    check(!badRes.ok || badRes.body?.import?.validation?.valid === false, "same-role incompatible preview invalid");
    const badCodes = badRes.body?.import?.validation?.issue_summary?.by_code || {};
    check((badCodes.multi_sheet_schema_incompatible || 0) >= 1, "same-role incompatible reports multi_sheet_schema_incompatible", JSON.stringify(badCodes));
  });

  // ---------------- Scenario: cancel from UI ----------------
  await scenario("cancel_browser_flow", async () => {
    const kb = await newWorkspaceKb("cancelui");
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [fixture("multi_sheet.xlsx")], "cancel browser");
    await clickPreview(page, kb, up.id);
    await page.getByRole("button", { name: "Cancel run", exact: true }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.waitFor({ timeout: 10000 });
    const cancelP = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/kbs/${kb}/dataset-imports/${up.id}/cancel`) && r.request().method() === "POST",
    );
    await dialog.getByRole("button", { name: "Cancel run", exact: true }).click();
    const cancelResp = await cancelP;
    check(cancelResp.ok(), "cancel via UI dialog succeeds", `status=${cancelResp.status()}`);
    await page.getByText("Canceled", { exact: true }).first().waitFor({ timeout: 10000 });
    const detail = await getImport(kb, up.id);
    check(detail.status === "canceled" && detail.source_id === null, "canceled import has no source");
  });

  // ---------------- Scenario: JSONL + TSV browser flow ----------------
  await scenario("jsonl_and_tsv_browser_flow", async () => {
    const kb = await newWorkspaceKb("jsonltsv");
    const ontologyPath = path.join(tmp, "jt_ontology.json");
    fs.writeFileSync(
      ontologyPath,
      JSON.stringify({
        classes: [{ key: "food", label: "食物" }],
        relations: [],
        attributes: [{ key: "note", label: "备注", datatype: "text", domains: ["food"] }],
      }),
    );
    const jsonlPath = path.join(tmp, "entities.jsonl");
    fs.writeFileSync(
      jsonlPath,
      [
        JSON.stringify({ record_id: "E1", name: "苹果", type_key: "food" }),
        JSON.stringify({ record_id: "E2", name: "米饭", type_key: "food" }),
      ].join("\n") + "\n",
    );
    const tsvPath = path.join(tmp, "entity_attributes.tsv");
    fs.writeFileSync(
      tsvPath,
      "record_id\tsubject\tsubject_type\tattribute\tvalue\nA1\t苹果\tfood\tnote\t脆甜\nA2\t米饭\tfood\tnote\t主食\n",
    );
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [ontologyPath, jsonlPath, tsvPath], "jsonl tsv browser", true);
    const pv = await clickPreview(page, kb, up.id);
    check(pv.import.validation.valid === true, "JSONL+TSV preview valid", JSON.stringify(pv.import.validation.issue_summary));
    const sm = pv.import.validation.summary;
    check(sm.entities.new === 2 && sm.attribute_facts.create === 2, "JSONL+TSV counts entities=2 attributes=2", JSON.stringify(sm));
    const detail = await clickCommit(page, kb, up.id, 60000);
    check(detail.source_id !== null, "JSONL+TSV commit completed");
  });

  // ---------------- Scenario: multi-file JSON+CSV + manual mapping + templates ----------------
  await scenario("multi_file_and_template_browser_flow", async () => {
    const kb = await newWorkspaceKb("multifile");
    await gotoImport(page, kb);
    const mf = path.join(FIXTURES, "multi_file");
    const up = await uploadUi(
      page,
      kb,
      [path.join(mf, "ontology.json"), path.join(mf, "entities.csv"), path.join(mf, "facts.csv")],
      "multi file browser",
    );
    const pv = await clickPreview(page, kb, up.id);
    check(pv.import.validation.valid === true, "multi_file preview valid");
    check(pv.import.validation.summary.ontology.relations.create === 1 && pv.import.validation.summary.entities.new === 2, "multi_file summary relation=1 entities=2", JSON.stringify(pv.import.validation.summary));
    const detail = await clickCommit(page, kb, up.id, 60000);
    check(detail.source_id !== null, "multi_file commit source created");

    // Template UI flow with a small CSV.
    const csvA = path.join(tmp, "classes_tpl.csv");
    fs.writeFileSync(csvA, "key,label,extra\nfood,食物,x\n");
    const tplUp = await uploadUi(page, kb, [csvA], "template source browser");
    const card = await resourceCard(page, "classes_tpl.csv");
    await card.getByRole("button", { name: "Save as template" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.locator("input").fill("browser-template");
    const tplRespP = page.waitForResponse(
      (r) => r.url().endsWith(`/api/v1/kbs/${kb}/dataset-import-templates`) && r.request().method() === "POST",
    );
    await dialog.getByRole("button", { name: "Save", exact: true }).click();
    const tplResp = await tplRespP;
    check(tplResp.ok(), "template saved via UI dialog");
    await page.getByText("browser-template", { exact: false }).first().waitFor({ timeout: 10000 });
    await page.getByText("Template saved").first().waitFor({ timeout: 10000 });
    // Preview the source import, then edit mapping and confirm validation becomes stale/draft.
    await clickPreview(page, kb, tplUp.id);
    await page.getByRole("tab", { name: "Map resources" }).click();
    await page.waitForTimeout(300);
    const card2 = await resourceCard(page, "classes_tpl.csv");
    const schemaArea = card2.locator("textarea").nth(1);
    const schemaJson = JSON.parse(await schemaArea.inputValue());
    schemaJson.fields[0].description = undefined;
    await schemaArea.fill(JSON.stringify(schemaJson, null, 2));
    // Change target of extra field if present; otherwise edit mapping JSON.
    const mapArea = card2.locator("textarea").nth(2);
    await mapArea.fill('{"version":1,"constants":{"description":"template-const"},"qualifiers":{},"evidence":{},"options":{}}');
    const patchP = page.waitForResponse(
      (r) => r.url().includes(`/dataset-imports/${tplUp.id}/mapping`) && r.request().method() === "PATCH",
    );
    await card2.getByRole("button", { name: "Save mapping" }).click();
    const patchResp = await patchP;
    check(patchResp.status() === 200, "mapping edit via UI PATCH succeeds", `status=${patchResp.status()}`);
    await page.waitForTimeout(500);
    const afterPatch = await getImport(kb, tplUp.id);
    check(afterPatch.status === "draft" && afterPatch.validated_sha === null && afterPatch.validation === null, "mapping edit resets validation/hash and status draft");
    // Upload a second CSV with drift and apply the template via UI.
    const csvB = path.join(tmp, "classes_tpl2.csv");
    fs.writeFileSync(csvB, "key,label,extra2\nfood,食物,y\n");
    const driftUp = await uploadUi(page, kb, [csvB], "template drift browser");
    const driftCard = await resourceCard(page, "classes_tpl2.csv");
    const templateLabel = driftCard.locator("label", { hasText: /^Template$/ }).first();
    await templateLabel.locator("xpath=following-sibling::button[1]").click();
    await page.getByRole("menuitemradio", { name: "browser-template", exact: true }).click();
    const applyP = page.waitForResponse(
      (r) => r.url().includes(`/dataset-imports/${driftUp.id}/mapping`) && r.request().method() === "PATCH",
    );
    await driftCard.getByRole("button", { name: "Apply template" }).click();
    const applyResp = await applyP;
    check(applyResp.status() === 200, "apply template via UI succeeds");
    await page.waitForTimeout(600);
    const driftDetail = await getImport(kb, driftUp.id);
    check(!!driftDetail.resources[0].mapping?.options?.schema_drift, "applied template records schema drift");
    const driftPv = await clickPreview(page, kb, driftUp.id);
    check(driftPv.import.validation.valid === false && (driftPv.import.validation.issue_summary.by_code.schema_drift_unconfirmed || 0) >= 1, "schema drift unconfirmed blocker visible");
    // Switch back to mapping: drift banner is visible and template is reselected.
    await page.getByRole("tab", { name: "Map resources" }).click();
    await page.waitForTimeout(300);
    const driftCard2 = await resourceCard(page, "classes_tpl2.csv");
    check((await driftCard2.innerText()).includes("Schema drift"), "schema drift banner visible");
    const driftTemplateLabel = driftCard2.locator("label", { hasText: /^Template$/ }).first();
    await driftTemplateLabel.locator("xpath=following-sibling::button[1]").click();
    await page.getByRole("menuitemradio", { name: "browser-template", exact: true }).click();
    await driftCard2.getByRole("checkbox", { name: "Confirm schema drift" }).click();
    const apply2P = page.waitForResponse(
      (r) => r.url().includes(`/dataset-imports/${driftUp.id}/mapping`) && r.request().method() === "PATCH",
    );
    await driftCard2.getByRole("button", { name: "Apply template" }).click();
    await apply2P;
    await page.waitForTimeout(500);
    const driftPv2 = await clickPreview(page, kb, driftUp.id);
    check(driftPv2.import.validation.valid === true, "confirmed schema drift preview valid", JSON.stringify(driftPv2.import.validation.issue_summary));
    // Delete template via UI chip button (mapping step).
    await page.getByRole("tab", { name: "Map resources" }).click();
    await page.waitForTimeout(300);
    const delP = page.waitForResponse(
      (r) => r.url().includes(`/api/v1/kbs/${kb}/dataset-import-templates/`) && r.request().method() === "DELETE",
    );
    await page.getByRole("button", { name: "Delete template" }).first().click();
    const delDialog = page.getByRole("dialog");
    await delDialog.waitFor({ timeout: 10000 });
    await delDialog.getByRole("button", { name: "Delete", exact: true }).click();
    const delResp = await delP;
    check(delResp.ok(), "template deleted via UI");
  });

  // ---------------- Scenario: XLS and ODS through real mapping controls ----------------
  await scenario("xls_and_ods_mapping_browser_flow", async () => {
    for (const [file, expectedWarnings] of [
      ["merged.xls", ["merged_cells_present"]],
      ["merged.ods", ["merged_cells_present", "formula_cached_value"]],
    ]) {
      const kb = await newWorkspaceKb(file.replace(/\W/g, ""));
      await gotoImport(page, kb);
      const up = await uploadUi(page, kb, [fixture(file)], `${file} browser`, );
      await configureMergedClasses(page, kb, up.id, file);
      const pv = await clickPreview(page, kb, up.id);
      check(pv.import.validation.valid === true, `${file}: preview valid`, JSON.stringify(pv.import.validation.issue_summary));
      check(pv.import.validation.summary.ontology.classes.create === 2, `${file}: creates 2 classes`, JSON.stringify(pv.import.validation.summary.ontology));
      const byCode = pv.import.validation.issue_summary.by_code;
      for (const c of expectedWarnings) check((byCode[c] || 0) >= 1, `${file}: warning ${c}`);
      const detail = await clickCommit(page, kb, up.id, 60000);
      check(detail.source_id !== null, `${file}: commit completed with source`);
      check((await page.locator("body").innerText()).includes("Completed"), `${file}: progress shows Completed`);
    }
  });

  // ---------------- Scenario: warnings / negative matrix ----------------
  await scenario("negative_and_warning_matrix_browser", async () => {
    const kb = await newWorkspaceKb("negatives");
    await gotoImport(page, kb);
    // Seed the shared classes so record-conflict conflicts on record keys, not unknown classes.
    const seed = await uploadUi(page, kb, [fixture("multi_file/ontology.json")], "negative seed ontology");
    const seedPv = await clickPreview(page, kb, seed.id);
    check(seedPv.import.validation.valid === true, "negative matrix seed ontology valid");
    await clickCommit(page, kb, seed.id, 60000);
    await gotoImport(page, kb);
    const cases = [
      { files: [fixture("negative/binary_as.xlsx")], name: "neg binary", codes: ["file_magic_mismatch"] },
      { files: [fixture("negative/truncated.xlsx")], name: "neg truncated", codes: ["workbook_corrupt"] },
      { files: [fixture("negative/macro_inside.xlsx")], name: "neg macro", codes: ["macro_not_allowed"] },
      { files: [fixture("negative/duplicate_headers.csv")], name: "neg dup headers", codes: ["header_duplicate"] },
      { files: [fixture("negative/blank_header.csv")], name: "neg blank header", codes: ["header_blank"] },
      { files: [fixture("negative/bad_rule.csv")], name: "neg bad rule", codes: ["bad_op"] },
      { files: [fixture("negative/state_missing_marks.json")], name: "neg marks", codes: ["state_relation_marks_required"] },
      { files: [fixture("negative/parent_cycle.json")], name: "neg cycle", codes: ["parent_cycle"] },
      { files: [fixture("negative/unknown_keys.json")], name: "neg unknown keys", codes: ["unknown_relation_key", "unknown_attribute_key"] },
      { files: [fixture("negative/duplicate_pk.csv")], name: "neg dup pk", codes: ["duplicate_primary_key"] },
      { files: [fixture("negative/record_conflict_a.csv"), fixture("negative/record_conflict_b.csv")], name: "neg record conflict", codes: ["record_key_conflict"] },
    ];
    for (const c of cases) {
      const up = await uploadUi(page, kb, c.files, c.name);
      const pv = await clickPreview(page, kb, up.id);
      const valid = pv.import.validation.valid;
      const byCode = pv.import.validation.issue_summary.by_code;
      check(valid === false, `${c.name}: preview invalid`);
      for (const code of c.codes) check((byCode[code] || 0) >= 1, `${c.name}: issue ${code}`, JSON.stringify(byCode));
      await page.getByText(c.codes[0], { exact: true }).first().waitFor({ timeout: 10000 });
      const text = await page.locator("body").innerText();
      check(text.includes("Blocking errors present") && text.includes(c.codes[0]), `${c.name}: blocker visible in UI`);
      const commitBtn = page.locator("button").filter({ hasText: /^Commit$/ }).first();
      const disabled = (await commitBtn.count()) === 0 ? true : await commitBtn.isDisabled();
      check(disabled, `${c.name}: commit disabled while blocked`);
    }
    // ODS unverified warning and no-resource preview remains valid.
    const unv = await uploadUi(page, kb, [fixture("merged_unverified.ods")], "neg ods unverified");
    const unvPv = await clickPreview(page, kb, unv.id);
    check(unvPv.import.validation.valid === true && (unvPv.import.validation.issue_summary.by_code.merged_cells_unverified || 0) >= 1, "merged_unverified.ods warning valid", JSON.stringify(unvPv.import.validation.issue_summary));
  });

  // ---------------- Scenario: Kangyang derived workbook (xlsx multi-sheet) ----------------
  await scenario("kangyang_derived_workbook_browser", async () => {
    const manifest = JSON.parse(fs.readFileSync(fixture("kangyang_derived/manifest.json"), "utf8"));
    const exp = manifest.expected;
    const kb = await newWorkspaceKb("derived");
    await gotoImport(page, kb);
    const up = await uploadUi(page, kb, [fixture("kangyang_derived/kangyang_bundle.xlsx")], "derived workbook browser");
    const pv = await clickPreview(page, kb, up.id);
    check(pv.import.validation.valid === true, "derived workbook preview valid", JSON.stringify(pv.import.validation.issue_summary));
    const s = pv.import.validation.summary;
    check(s.ontology.classes.create === exp.classes, "derived workbook classes count", `${s.ontology.classes.create} != ${exp.classes}`);
    check(s.ontology.relations.create === exp.relations, "derived workbook relations count");
    check(s.ontology.attributes.create === exp.attributes, "derived workbook attributes count");
    check(s.entities.new === exp.entities, "derived workbook entities count");
    check(s.relation_facts.create === exp.relation_facts, "derived workbook relation facts count");
    check(s.attribute_facts.create === exp.attribute_facts, "derived workbook attribute facts count");
    check(s.rules.create === exp.rules, "derived workbook rules count");
    check(s.expected.rule_matches === exp.expected_rule_matches_total, "derived workbook rule matches");
    const detail = await clickCommit(page, kb, up.id, 60000);
    check(detail.source_id !== null, "derived workbook commit source created");
  });

  // ---------------- Scenario: downloaded template CSV and XLSX samples through browser ----------------
  await scenario("downloaded_template_tables_browser", async () => {
    const templateKB = await newWorkspaceKb("template-tables");
    await gotoImport(page, templateKB);
    const templateDir = await downloadAndExtractTemplate(
      page,
      path.join(tmp, "template-tables"),
    );
    const csvDir = path.join(templateDir, "tables/csv");
    const csvFiles = [
      "ontology_classes.csv",
      "ontology_relations.csv",
      "ontology_attributes.csv",
      "entities.csv",
      "relation_facts.csv",
      "attribute_facts.csv",
      "business_rules.csv",
    ].map((name) => path.join(csvDir, name));
    const csvUp = await uploadUi(page, templateKB, csvFiles, "template CSV browser");
    const csvPv = await clickPreview(page, templateKB, csvUp.id);
    check(
      csvPv.import.validation.valid === true,
      "template CSV preview valid",
      JSON.stringify(csvPv.import.validation.issue_summary),
    );
    const csvSummary = csvPv.import.validation.summary;
    check(
      csvSummary.ontology.classes.create === 3 &&
        csvSummary.ontology.relations.create === 1 &&
        csvSummary.ontology.attributes.create === 7 &&
        csvSummary.entities.new === 16 &&
        csvSummary.relation_facts.create === 12 &&
        csvSummary.attribute_facts.create === 13 &&
        csvSummary.rules.create === 2 &&
        csvSummary.expected.rule_matches === 3,
      "template CSV counts match Kangyang subset",
      JSON.stringify(csvSummary),
    );
    const csvDetail = await clickCommit(page, templateKB, csvUp.id, 60000);
    check(csvDetail.source_id !== null, "template CSV commit creates source");

    const xlsxKB = await newWorkspaceKb("template-xlsx");
    await gotoImport(page, xlsxKB);
    const xlsxPath = path.join(templateDir, "tables/kangyang_tables.xlsx");
    const xlsxUp = await uploadUi(page, xlsxKB, [xlsxPath], "template XLSX browser");
    const xlsxPv = await clickPreview(page, xlsxKB, xlsxUp.id);
    check(
      xlsxPv.import.validation.valid === true,
      "template XLSX preview valid",
      JSON.stringify(xlsxPv.import.validation.issue_summary),
    );
    const xlsxSummary = xlsxPv.import.validation.summary;
    check(
      xlsxSummary.ontology.classes.create === 3 &&
        xlsxSummary.ontology.relations.create === 1 &&
        xlsxSummary.ontology.attributes.create === 7 &&
        xlsxSummary.entities.new === 16 &&
        xlsxSummary.relation_facts.create === 12 &&
        xlsxSummary.attribute_facts.create === 13 &&
        xlsxSummary.rules.create === 2 &&
        xlsxSummary.expected.rule_matches === 3,
      "template XLSX counts match Kangyang subset",
      JSON.stringify(xlsxSummary),
    );
    const xlsxDetail = await clickCommit(page, xlsxKB, xlsxUp.id, 60000);
    check(xlsxDetail.source_id !== null, "template XLSX commit creates source");
  });

  // ---------------- Scenario: optional slow full Kangyang bundle through browser ----------------
  if (INCLUDE_FULL) {
    await scenario("kangyang_full_standard_bundle_browser", async () => {
      const kb = await newWorkspaceKb("kangyang");
      await gotoImport(page, kb);
      const templateDir = await downloadAndExtractTemplate(
        page,
        path.join(tmp, "template-kangyang-full"),
      );
      const files = [
        path.join(templateDir, "bundle/ontology.json"),
        path.join(templateDir, "bundle/entities.json"),
        path.join(templateDir, "bundle/knowledge_atoms.jsonl"),
        path.join(templateDir, "bundle/entity_attributes.jsonl"),
        path.join(templateDir, "bundle/business_rules.json"),
      ];
      const up = await uploadUi(page, kb, files, "康养轻量级知识图谱 browser");
      const pv = await clickPreview(page, kb, up.id);
      check(pv.import.validation.valid === true, "full Kangyang browser preview valid", JSON.stringify(pv.import.validation.issue_summary));
      const s = pv.import.validation.summary;
      check(s.rows_read === 16499, "full Kangyang rows_read=16499", String(s.rows_read));
      check(s.ontology.classes.create === 14 && s.ontology.relations.create === 24 && s.ontology.attributes.create === 9, "full Kangyang ontology counts");
      check(s.entities.new === 1378 && s.relation_facts.create === 14079 && s.attribute_facts.create === 983, "full Kangyang data counts");
      check(s.rules.create === 5 && s.expected.rule_matches === 280, "full Kangyang rule counts");
      const detail = await clickCommit(page, kb, up.id, 1800000);
      check(detail.source_id !== null, "full Kangyang browser commit source");
    });
  }

  if (consoleErrors.length) {
    // Ignore benign favicon/404 noise if any; fail on real page errors.
    const real = consoleErrors.filter(
      (e) =>
        !e.includes("favicon") &&
        !e.includes("Download the React DevTools") &&
        !e.includes("Failed to load resource: the server responded with a status of 4"),
    );
    check(real.length === 0, "no browser console/page errors", real.slice(0, 5).join(" | "));
  }
  await browser.close();
  try {
    fs.rmSync(tmp, { recursive: true, force: true });
  } catch {}
  console.log(`\nBrowser E2E: ${passes} passed, ${failures.length} failed`);
  if (failures.length) {
    console.error(failures.map((f) => ` - ${f}`).join("\n"));
    process.exit(1);
  }
}

let wsId = "";
main().catch((e) => {
  console.error("E2E fatal:", e);
  process.exit(1);
});
