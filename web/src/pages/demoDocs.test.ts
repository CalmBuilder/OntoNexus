import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import zh from "../docs/demos.zh.md?raw";
import en from "../docs/demos.md?raw";
import ingestZh from "../docs/ingest.zh.md?raw";
import ingestEn from "../docs/ingest.md?raw";

const file = (name: string) => readFileSync(resolve("public/import-templates", name));
const example = (name: string) => readFileSync(resolve("../examples", name));

describe("case studies", () => {
  it("keeps the integration reference independent of the demos", () => {
    for (const reference of [ingestZh, ingestEn]) {
      expect(reference).not.toMatch(/fan-inspection|kangyang_tables|SIMULATION:|WX-101/);
    }
  });

  it("serves the same log and field definitions as the reusable examples", () => {
    expect(file("fan-inspection.json").equals(example("fan-inspection/bundle.json"))).toBe(true);
    expect(file("fan-decision.json").equals(example("fan-inspection/fan-decision.json"))).toBe(true);
    expect(file("equipment.v1.json").equals(example("virtual-profiles/equipment.v1.json"))).toBe(true);
  });

  it("pairs every decision input with its own profile field and unit", () => {
    const { fields } = JSON.parse(file("equipment.v1.json").toString());
    const { attributes, attribute_facts, business_rules } = JSON.parse(file("fan-decision.json").toString());
    expect(attribute_facts).toHaveLength(fields.length);
    for (const { target, target_unit, unit } of fields) {
      expect(attributes).toContainEqual(expect.objectContaining({ key: target, unit: target_unit ?? unit }));
      expect(attribute_facts).toContainEqual(expect.objectContaining({ attribute: target, subject: "mapping" }));
    }
    expect(business_rules.map((rule: { name: string }) => rule.name)).toEqual([
      "Inspect", "Lubricate", "Measure", "Lock",
    ]);
  });

  it.each([zh, en])("links both cases to their sections, downloads and screenshots", (article) => {
    // The server indexes the paragraph before the first h2 separately.
    const [intro, care, fan] = article.split("\n## ");
    expect(care).toContain("SIMULATION:food");
    expect(fan).toContain("SIMULATION:fan");
    const links = Array.from(intro.matchAll(/\]\(#([^)]+)\)/g), m => m[1]);
    expect(links).toEqual(article === zh ? ["康养数据案例", "风机巡检案例"] : ["care-data", "fan-inspection"]);
    const assets = Array.from(article.matchAll(/\]\(\/import-templates\/([\w.-]+)\)/g), m => m[1]);
    expect([...new Set(assets)].sort()).toEqual([
      "care-graph.png", "equipment.v1.json", "fan-decision.json", "fan-graph.png",
      "fan-inspection.json", "fan-report.png", "kangyang-import-template.zip", "kangyang_tables.xlsx",
    ]);
    for (const path of new Set(assets)) expect(file(path).byteLength).toBeGreaterThan(0);
    expect(article).toContain("virtual:fan_v1");
  });
});
