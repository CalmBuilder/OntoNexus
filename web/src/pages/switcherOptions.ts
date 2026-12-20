import type { Kb } from "../api";

type ListResult = {
  isSuccess: boolean;
  fetchStatus: "fetching" | "paused" | "idle";
  data?: Kb[];
};

/** 当前列表优先。其它工作区失联或已撤权时，不能继续展示上回缓存的库。 */
export function switcherOptions(current: Kb[], extra: ListResult[]): Kb[] {
  const byId = new Map(current.map(k => [k.id, k]));
  for (const result of extra) {
    if (!result.isSuccess || result.fetchStatus !== "idle") continue;
    for (const kb of result.data ?? []) {
      if (!byId.has(kb.id)) byId.set(kb.id, kb);
    }
  }
  return [...byId.values()];
}
