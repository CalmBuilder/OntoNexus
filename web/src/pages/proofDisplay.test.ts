import { expect, it } from "vitest";
import { proofDisplay } from "./proofDisplay";

const reading = {
  id: "reading",
  object_value: { value: 7.2 },
  statement_qualifiers: [
    { role: "evidence.locator", value: "row 6", chunk_ids: ["chunk"], entity_id: null, entity_name: null },
  ],
};
const step = { fact_id: "reading", object: null, object_id: null };

it("uses only the exact premise and source chunk when a structured fact has no quote", () => {
  const result = proofDisplay(step, [reading]);
  expect(result.object).toBe("7.2");
  expect(result.locator("chunk")).toBe("row 6");
  expect(result.locator("other")).toBeNull();
  const old = proofDisplay({ ...step, fact_id: "old" }, [reading]);
  expect(old.object).toBeNull();
  expect(old.locator("chunk")).toBeNull();
});

it("keeps explicit proof values, entity targets and zero readings distinct", () => {
  expect(proofDisplay({ ...step, object: "original" }, [reading]).object).toBe("original");
  expect(proofDisplay({ ...step, object_id: "entity" }, [reading]).object).toBeNull();
  expect(proofDisplay(step, [{ ...reading, object_value: { value: 0 } }]).object).toBe("0");
});
