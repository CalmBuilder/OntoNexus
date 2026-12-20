import type { EntityFact, ProofStep } from "../api";
import { fmtObjectValue } from "../objectValue";

/** 证明可能引用旧读数。只按事实 ID 对照台账，不能用同名属性的现值补历史。 */
export function proofDisplay(
  step: Pick<ProofStep, "fact_id" | "object" | "object_id">,
  facts: Pick<EntityFact, "id" | "object_value" | "statement_qualifiers">[],
) {
  const fact = facts.find(f => f.id === step.fact_id);
  const value = fact && !step.object_id ? fmtObjectValue(fact.object_value) : null;
  return {
    object: step.object ?? value,
    // 台账行号属于特定的文档块。它是定位信息，不能加引号当原文。
    locator(chunkId: string) {
      return fact?.statement_qualifiers?.flatMap(q =>
        q.role === "evidence.locator" && typeof q.value === "string" && q.chunk_ids.includes(chunkId)
          ? [q.value] : [],
      ).join(" · ") || null;
    },
  };
}
