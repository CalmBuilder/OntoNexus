// Run only on a fresh local seed_virtual_browser fixture.
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
const {
  E2E_BASE,
  BROWSER_KB,
  OTHER_KB,
  VIRTUAL_TEST_PASSWORD,
  E2E_DIR,
  CHROME_PATH,
} = process.env;
assert.match(E2E_BASE, /^http:\/\/127\.0\.0\.1:\d+$/);
const equipment = process.env.VIRTUAL_EQUIPMENT_TEST === "1";
const mixed = process.env.VIRTUAL_MIXED_TEST === "1";
assert(BROWSER_KB && (mixed || OTHER_KB) && VIRTUAL_TEST_PASSWORD);
const mode = process.env.VIRTUAL_CANDIDATE_TEST;
const custom = process.env.VIRTUAL_TEMPLATE_TEST === "1";
const typed = custom && process.env.VIRTUAL_TYPED_TEST === "1";
const route = (id) => "/kb/" + id + "/review";
const btn = (p, name) => p.getByRole("button", { name, exact: true }).first();
const dialog = (p) => p.getByRole("dialog").last();
const area = (p) =>
  p
    .locator("details")
    .filter({ has: p.locator("summary").filter({ hasText: "虚拟档案与决策" }) })
    .first();
async function shot(p, name) {
  if (E2E_DIR)
    await p.screenshot({
      animations: "disabled",
      path: E2E_DIR + "/" + name + ".png",
    });
}
async function choose(p, name) {
  await dialog(p).getByText("请选择", { exact: true }).first().click();
  await p.getByRole("menuitemradio", { name, exact: true }).click();
}
async function open(p) {
  await p.locator("summary").filter({ hasText: "虚拟档案与决策" }).click();
  await area(p)
    .getByText(/仅用于虚拟案例/)
    .waitFor();
}
async function clickPost(p, button, command) {
  const wait = p.waitForResponse(
    (r) =>
      r.request().method() === "POST" &&
      r.url().includes("/virtual-profiles") &&
      (!command || r.request().postDataJSON().command === command),
  );
  await button.click();
  const res = await wait;
  assert.equal(res.status(), 200, res.url() + " " + res.status());
  return await res.json();
}
(async () => {
  const b = await chromium.launch({
    executablePath: CHROME_PATH,
    args: ["--no-sandbox"],
  });
  let page;
  const errors = [];
  async function login(account, theme) {
    const p = await b.newPage({
      baseURL: E2E_BASE,
      viewport: { width: 1440, height: 940 },
    });
    p.setDefaultTimeout(6500);
    // Keep the fixture offline, including optional web fonts.
    await p.route("**/*", (route) =>
      new URL(route.request().url()).origin === E2E_BASE
        ? route.continue()
        : route.abort(),
    );
    p.on("pageerror", (e) => errors.push(e.message));
    await p.addInitScript(
      (t) => localStorage.setItem("ontonexus.theme", t),
      theme,
    );
    const res = await p.request.post("/api/v1/auth/login", {
      data: {
        email: account + "@example.test",
        password: VIRTUAL_TEST_PASSWORD,
      },
    });
    assert.equal(res.status(), 200);
    await p.goto(route(BROWSER_KB));
    page = p;
    await open(p);
    return p;
  }
  try {
    if (mixed) {
      const owner = await login("owner", "light");
      await area(owner)
        .getByRole("tab", { name: /决策任务/ })
        .click();
      const saved = await clickPost(
        owner,
        btn(area(owner), "查看报告"),
        "report",
      );
      assert.deepEqual(
        saved.report.candidates.map((item) => item.name),
        ["B"],
      );
      const d = dialog(owner);
      await d.locator("summary").filter({ hasText: /^A ·/ }).click();
      await d
        .getByText(/执行时已过期/)
        .last()
        .waitFor();
      await d.getByText("待复核", { exact: true }).last().waitFor();
      assert.equal(await d.getByText("未命中", { exact: true }).count(), 0);
      await shot(owner, "mixed-report");
      assert.deepEqual(errors, []);
      console.log(
        "mixed report verified",
        saved.report.run_id,
        saved.report_sha256,
      );
      return;
    }
    const issuer = await login("issuer", "dark");
    if (process.env.VIRTUAL_FORM_TEST === "1") {
      page = issuer;
      await btn(area(issuer), "配置字段").click();
      const d = dialog(issuer);
      const fill = (name, value) =>
        d.getByLabel(name, { exact: true }).last().fill(value);
      async function select(label, choice) {
        await d.getByText(label, { exact: true }).last().click();
        await issuer
          .getByRole("menuitemradio", { name: choice, exact: true })
          .click();
      }
      const scenario = "fan_ui_v" + Date.now();
      for (const [key, value] of Object.entries({
        场景版本: scenario,
        行业代号: "equipment",
        用途代号: "maintenance",
        场景名称: "风机模板",
        用途名称: "机组保养",
        档案字段: "cycles",
        规则字段: "elapsed",
        字段名称: "运行周期",
        单位代号: "block",
        "换算倍数（正整数）": "30",
        规则单位: "min",
      }))
        await fill(key, value);
      await select("缺失", "5");
      await btn(d, "添加字段").click();
      await fill("档案字段", "mode");
      await fill("规则字段", "operating_mode");
      await fill("字段名称", "工作状态");
      await select("整数", "枚举");
      await btn(d, "自定义枚举").click();
      await fill("可选值（英文逗号分隔）", "ready,ready");
      assert(await btn(d, "保存模板").isDisabled());
      await fill("可选值（英文逗号分隔）", "ready,locked,standby");
      await select("缺失", "locked");
      await shot(issuer, "custom-template");
      const saved = await clickPost(issuer, btn(d, "保存模板"), "define");
      assert.equal(saved.scenario, scenario);
      await d.getByText(/cycles → elapsed/).waitFor();
      await shot(issuer, "custom-mapping");
      assert.deepEqual(errors, []);
      console.log(
        "validated duplicate rejection, saved custom enum, factor and labels",
        scenario,
      );
      return;
    }
    if (process.env.VIRTUAL_PACKAGE_TEST === "1") {
      await btn(area(issuer), "配置字段").click();
      const d = dialog(issuer);
      await d
        .locator("summary")
        .filter({ hasText: "从规则包创建导入草稿" })
        .click();
      await d
        .locator("input[type=file]")
        .setInputFiles("examples/kangyang/review/walking-v2.json");
      const dates = d.locator("input[type=datetime-local]");
      await dates.first().fill("2025-01-01T00:00");
      await dates.last().fill("2099-01-01T00:00");
      for (const id of [
        "KY-EXERCISE-000252",
        "KY-CONTRA-000155",
        "KY-CONTRA-000299",
      ]) {
        await d.getByText(id, { exact: true }).click();
      }
      const preview = await clickPost(
        issuer,
        btn(d, "检查规则与依据"),
        "prepare_review",
      );
      assert.equal(preview.meta.rule.id, "KY-CONTRA-000155");
      assert.equal(preview.additional_meta[0].rule.id, "KY-CONTRA-000299");
      assert.equal(preview.fields.length, 11);
      assert.equal(preview.bundle.attribute_facts.length, 13);
      await d
        .getByText(preview.additional_meta[0].rule.text, { exact: true })
        .waitFor();
      assert(preview.fields.every((f) => f.sample === "missing"));
      await d.getByText(preview.meta.rule.text, { exact: true }).waitFor();
      const upload = issuer.waitForResponse(
        (r) =>
          r.request().method() === "POST" &&
          r.url().endsWith("/dataset-imports"),
      );
      await btn(d, "创建导入草稿并填入模板").click();
      const response = await upload;
      assert(response.ok(), String(response.status()));
      const draft = (await response.json()).import;
      await d.getByText(draft.id, { exact: false }).waitFor();
      for (const [key, value] of [
        ["场景版本", "demo_rule_v1"],
        ["行业代号", "care"],
        ["用途代号", "activity"],
      ]) {
        await d.getByLabel(key, { exact: true }).fill(value);
      }
      assert.equal(
        await d.getByLabel("档案字段", { exact: true }).count(),
        preview.fields.length,
      );
      await shot(issuer, "package-draft");
      await clickPost(issuer, btn(d, "保存模板"), "define");
      assert.deepEqual(errors, []);
      console.log("review package draft and template verified", draft.id);
      return;
    }
    if (custom) {
      await btn(area(issuer), "配置字段").click();
      const d = dialog(issuer);
      for (const [key, value] of [
        ["场景版本", "movement_v1"],
        ["行业代号", "care"],
        ["用途代号", "activity"],
        ["档案字段", "duration"],
        ["规则字段", "walk_minutes"],
        ["单位代号", "min"],
      ]) {
        await d.getByLabel(key, { exact: true }).fill(value);
      }
      async function selectLast(label, choice) {
        await d.getByText(label, { exact: true }).last().click();
        await issuer
          .getByRole("menuitemradio", { name: choice, exact: true })
          .click();
      }
      if (typed) {
        await selectLast("整数", "小数");
        await d.getByLabel("单位代号", { exact: true }).fill("h");
        await selectLast("h", "min");
        await selectLast("缺失", "0.5");
      } else {
        await selectLast("缺失", "30");
      }
      await btn(d, "添加字段").click();
      await d.getByLabel("档案字段", { exact: true }).last().fill("duration");
      await d.getByText(/档案字段或规则字段重复/).waitFor();
      assert(await btn(d, "保存模板").isDisabled());
      await d.getByRole("button", { name: "移除此行" }).last().click();
      if (typed) {
        for (const [key, kind, choice] of [
          ["enabled", "布尔值", "否（false）"],
          ["mode", "枚举", "运行（running）"],
        ]) {
          await btn(d, "添加字段").click();
          await d.getByLabel("档案字段", { exact: true }).last().fill(key);
          await d.getByLabel("规则字段", { exact: true }).last().fill(key);
          await selectLast("整数", kind);
          await selectLast("缺失", choice);
        }
      }
      await shot(issuer, "template");
      const version = await clickPost(issuer, btn(d, "保存模板"), "define");
      assert.equal(version.scenario, "movement_v1");
      await d.getByText(/duration → walk_minutes/).waitFor();
      await shot(issuer, "mapping");
    } else {
      await btn(area(issuer), "新建档案").click();
      await choose(issuer, equipment ? "风机巡检 (fan_v1)" : "散步");
    }
    const profile = await clickPost(
      issuer,
      btn(dialog(issuer), "新建档案"),
      "create",
    );
    const row = (p) =>
      area(p)
        .getByRole("row")
        .filter({ hasText: profile.subject_id.slice(-8) });
    await btn(row(issuer), "管理授权").click();
    for (const [name, ops] of [
      ["提交人", ["读取", "执行", "发布", "历史回放"]],
      ["复核人", ["读取", "复核"]],
    ]) {
      await dialog(issuer).getByRole("combobox").click();
      await issuer.getByRole("option").filter({ hasText: name }).click();
      for (const op of ops) {
        await choose(issuer, op);
        await clickPost(issuer, btn(dialog(issuer), "签发授权"));
        await dialog(issuer)
          .getByRole("row")
          .filter({ hasText: name })
          .filter({ hasText: op })
          .first()
          .waitFor();
      }
    }
    await shot(issuer, "grants");
    await issuer.keyboard.press("Escape");
    console.log("created profile and six grants");
    const owner = await login("owner", "light");
    assert.equal(await btn(area(owner), "新建档案").count(), 0);
    assert.equal(await btn(area(owner), "配置字段").count(), 0);
    await btn(row(owner), "查看档案").click();
    await clickPost(owner, btn(dialog(owner), "查看档案"));
    await dialog(owner)
      .getByText(
        equipment
          ? /累计运行时长.*5/
          : typed
            ? /duration.*0\.5/
            : custom
              ? /duration.*30/
              : /散步时长.*30/,
      )
      .waitFor();
    if (typed) {
      await dialog(owner)
        .getByText(/enabled.*否（false）/)
        .waitFor();
      await dialog(owner)
        .getByText(/mode.*运行（running）/)
        .waitFor();
      await shot(owner, "typed-read");
    }
    const run = await clickPost(owner, btn(dialog(owner), "提交决策"));
    const receipt = await clickPost(owner, btn(row(owner), "执行任务"));
    await dialog(owner)
      .getByRole("heading", { name: "规则与证据", exact: true })
      .first()
      .waitFor();
    if (equipment) {
      const table = dialog(owner).getByRole("table").first();
      for (const [name, verdict] of [
        ["Inspect", "允许"],
        ["Lubricate", "排除"],
        ["Measure", "待补资料"],
      ]) {
        await table
          .getByRole("row")
          .filter({ hasText: name + " ·" })
          .getByText(verdict, { exact: true })
          .waitFor();
      }
      await dialog(owner)
        .locator("summary")
        .filter({ hasText: "Inspect ·" })
        .first()
        .click();
      await dialog(owner)
        .getByText(/5 block → 150 min/)
        .first()
        .waitFor();
    }
    if (mode) {
      const table = dialog(owner).getByRole("table").first();
      for (const [name, verdict] of [
        ["A", mode === "mixed" ? "排除" : "允许"],
        ["B", mode === "c35" ? "排除" : "允许"],
        ["C", ["c35", "mixed"].includes(mode) ? "待补资料" : "允许"],
        ...(mode === "c35" ? [["D", "允许"]] : []),
      ]) {
        await table
          .getByRole("row")
          .filter({ hasText: name + " ·" })
          .getByText(verdict, { exact: true })
          .waitFor();
      }
      await dialog(owner)
        .locator("summary")
        .filter({ hasText: "B ·" })
        .first()
        .click();
      await dialog(owner)
        .locator("details[open]")
        .getByText(mode === "c35" ? "B2" : "Shared", { exact: true })
        .waitFor();
      console.log("independent outcomes and B evidence visible", mode);
    }
    if (custom)
      await dialog(owner)
        .getByText(/duration → 散步时长/)
        .waitFor();
    if (typed)
      await dialog(owner)
        .getByText(/0\.5 h → 30 min/)
        .waitFor();
    await shot(owner, "report");
    await owner.keyboard.press("Escape");
    console.log("decision", run.run_id, receipt.report_sha256);
    const reviewer = await login("review", "dark");
    await area(reviewer)
      .getByRole("tab", { name: /复核任务/ })
      .click();
    const preview = await clickPost(reviewer, btn(row(reviewer), "查看复核"));
    assert.equal(preview.report_sha256, receipt.report_sha256);
    if (equipment) {
      const items = preview.report.decision.items;
      assert.deepEqual(
        Object.fromEntries(items.map((i) => [i.name, i.verdict])),
        { Inspect: "allow", Lubricate: "exclude", Measure: "needs_data" },
      );
      const guard = items
        .find((i) => i.name === "Lubricate")
        .checks.find((c) => c.name === "Lock");
      assert.equal(guard.status, "hit");
      assert.equal(guard.readings[0].value, "locked");
      assert.equal(preview.report.missing[0].field, "velocity");
      assert.deepEqual(
        preview.body.items.map((i) => i.name),
        ["Inspect"],
      );
      console.log(
        "fan verified",
        preview.report.run_id,
        preview.report.snapshot_sha256,
        preview.report_sha256,
        preview.body_sha256,
      );
    }
    if (custom) {
      const decision = preview.report.decision;
      const reading = (
        mode ? decision.items.find((row) => row.name === "B") : decision
      ).checks[0].readings[0];
      assert.equal(reading.source_field, "duration");
      assert.equal(reading.field, "walk_minutes");
      assert.equal(reading.value, 30);
      if (typed) {
        assert.equal(reading.kind, "decimal");
        assert.equal(reading.source_unit, "h");
        assert.equal(reading.source_value, 0.5);
        assert.equal(reading.unit, "min");
        console.log("0.5 h -> 30 min, false and running rendered");
      }
      console.log(
        "movement_v1 duration -> walk_minutes, approved mapping and sample verified",
      );
    }
    if (mode) {
      assert.equal(preview.can_approve, true);
      assert.deepEqual(
        preview.body.items.map((i) => i.name),
        mode === "c35"
          ? ["A", "D"]
          : mode === "mixed"
            ? ["B"]
            : ["A", "B", "C"],
      );
      assert(!preview.body.groups && !preview.body.evidence);
      assert(preview.body.items.every((i) => i.evidence.sources.length > 0));
      assert.equal(preview.report.input_sha256.length, 64);
      if (mode === "c35") {
        assert.equal(preview.report.decision.items.length, 4);
        await dialog(reviewer).getByText("交付正文", { exact: true }).waitFor();
        await shot(reviewer, "complete-review");
      }
      console.log(
        "signed subset preview",
        preview.body.items.map((i) => i.name).join(","),
      );
    }
    await choose(reviewer, "通过 · 已核实");
    await shot(reviewer, "sign");
    const signed = await clickPost(
      reviewer,
      btn(dialog(reviewer), "确认模拟签署"),
    );
    assert(signed.simulation);
    await row(reviewer).getByText("已通过", { exact: true }).waitFor();
    console.log("signed", signed.review_id);
    await clickPost(reviewer, btn(row(reviewer), "查看复核"), "preview");
    await dialog(reviewer)
      .getByRole("heading", { name: "规则与证据", exact: true })
      .first()
      .waitFor();
    page = owner;
    await btn(area(owner), "刷新").click();
    await row(owner).getByText("已通过", { exact: true }).waitFor();
    await clickPost(owner, btn(row(owner), "查看报告"), "report");
    await clickPost(owner, btn(dialog(owner), "登记发布"), "publish");
    await dialog(reviewer).waitFor({ state: "hidden", timeout: 12000 });
    await btn(area(reviewer), "刷新").click();
    await row(reviewer).waitFor({ state: "hidden" });
    console.log("publication closed reviewer preview and removed the task");
    const delivery = await clickPost(
      owner,
      btn(row(owner), "查看交付"),
      "delivery",
    );
    assert.deepEqual(delivery.body, preview.body);
    assert(!JSON.stringify(delivery.body).includes(profile.subject_id));
    assert(!JSON.stringify(delivery.body).includes("readings"));
    assert.equal(delivery.body_sha256, preview.body_sha256);
    await dialog(owner)
      .getByRole("heading", { name: "规则与证据", exact: true })
      .first()
      .waitFor();
    await shot(owner, "delivery");
    await owner.keyboard.press("Escape");
    await shot(owner, "published");
    const replay = await clickPost(
      owner,
      btn(row(owner), "历史回放"),
      "history",
    );
    assert.deepEqual(replay.report, preview.report);
    assert.equal(replay.review_status.review_id, signed.review_id);
    assert(!replay.body);
    await dialog(owner)
      .getByText(/生成报告/)
      .waitFor();
    assert.equal(await btn(dialog(owner), "登记发布").count(), 0);
    await shot(owner, "history");
    await owner.keyboard.press("Escape");
    await owner.setViewportSize({ width: 900, height: 780 });
    await shot(owner, "narrow");
    assert(
      await area(owner).evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
    );
    await owner.setViewportSize({ width: 1440, height: 940 });
    await owner.getByText("虚拟档案联调", { exact: true }).first().click();
    await owner.getByText("切库对照", { exact: true }).first().click();
    await owner.waitForURL("**/kb/" + OTHER_KB + "/review");
    await open(owner);
    assert.equal(await area(owner).getByText(run.run_id.slice(-8)).count(), 0);
    assert.equal(
      await area(owner)
        .getByText(/散步|movement_v1|fan_v1|风机巡检/)
        .count(),
      0,
    );
    await owner.evaluate(() => localStorage.setItem("ontonexus.lang", "en"));
    await owner.reload();
    await owner
      .locator("summary")
      .filter({ hasText: "Virtual profiles and decisions" })
      .click();
    await owner.getByText("No profiles available", { exact: true }).waitFor();
    await owner.evaluate(() => localStorage.setItem("ontonexus.lang", "zh"));
    await owner.goto(route(BROWSER_KB));
    await open(owner);
    await area(owner)
      .getByRole("tab", { name: /决策任务/ })
      .click();
    await row(owner).getByText("已登记发布", { exact: true }).waitFor();
    await clickPost(owner, btn(row(owner), "查看交付"), "delivery");
    await dialog(owner)
      .getByRole("heading", { name: "规则与证据", exact: true })
      .first()
      .waitFor();
    page = issuer;
    await btn(row(issuer), "管理授权").click();
    await btn(
      dialog(issuer)
        .getByRole("row")
        .filter({ hasText: "复核人" })
        .filter({ hasText: "读取" }),
      "撤销",
    ).click();
    await clickPost(issuer, btn(dialog(issuer), "撤销"));
    page = owner;
    await dialog(owner).waitFor({ state: "hidden", timeout: 12000 });
    console.log(
      "history matched, open delivery automatically closed after revocation",
    );
    const denied = owner.waitForResponse(
      (r) =>
        r.url().endsWith("/decisions/reviews") &&
        r.request().method() === "POST",
    );
    await btn(row(owner), "查看交付").click();
    assert.equal((await denied).status(), 403);
    await owner.getByText(/当前无权访问/).waitFor();
    assert.equal(await owner.getByRole("dialog").count(), 0);
    if (mode === "c35") {
      await area(owner)
        .getByRole("tab", { name: /档案与授权/ })
        .click();
      await btn(row(owner), "查看档案").click();
      await clickPost(owner, btn(dialog(owner), "查看档案"), "read");
      const reading = dialog(owner).getByText(/散步时长.*30/);
      await reading.waitFor();
      await issuer.keyboard.press("Escape");
      await btn(row(issuer), "管理授权").click();
      await btn(
        dialog(issuer)
          .getByRole("row")
          .filter({ hasText: "提交人" })
          .filter({ hasText: "读取" }),
        "撤销",
      ).click();
      await clickPost(issuer, btn(dialog(issuer), "撤销"), "revoke");
      await reading.waitFor({ state: "hidden", timeout: 11000 });
      console.log("raw reading cleared after revocation");
    }
    assert.deepEqual(errors, []);
    console.log(
      "published, exact content, KB isolation, revoked delivery denied",
    );
  } catch (e) {
    if (page) {
      await shot(page, "failure");
      console.error((await page.locator("body").innerText()).slice(-500));
    }
    throw e;
  } finally {
    await b.close();
  }
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
