import { useEffect, useSyncExternalStore } from "react";
import { useQueries } from "@tanstack/react-query";
import { api, type Kb, type Workspace } from "../api";
import { sharedKbStore } from "../wsStore";
import { switcherOptions } from "./switcherOptions";

/** 只扩展顶栏可选的目标，不改当前工作区的设置、建库或聊天范围。 */
export function useSwitcherKbs(open: boolean, kb: Kb | null | undefined, kbs: Kb[], workspaces: Workspace[]) {
  // 通过链接打开的库可能不在任何成员工作区里。只记最近一个这样的库的 ID，
  // 切回自己的库后，每次展开菜单都重新向服务端确认访问权。
  const recent = useSyncExternalStore(sharedKbStore.subscribe, sharedKbStore.get);
  useEffect(() => {
    if (kb && workspaces.length && !workspaces.some(w => w.id === kb.workspace_id)) {
      sharedKbStore.set(kb.id);
    }
  }, [kb, workspaces]);

  const others = workspaces.filter(w => !kbs.some(k => k.workspace_id === w.id));
  // 独立缓存键，避免触发 useKb 在空工作区里自动创建 General 的逻辑。
  const queries = others.map(w => ({
    queryKey: ["switcherKbs", w.id],
    queryFn: () => api.kbs(w.id),
  }));
  if (recent && !kbs.some(k => k.id === recent)) {
    queries.push({
      queryKey: ["switcherSharedKb", recent],
      queryFn: async () => [await api.kbDetail(recent)],
    });
  }
  const lists = useQueries({
    queries: open ? queries.map(q => ({ ...q, staleTime: 0, gcTime: 0, retry: false })) : [],
  });
  return switcherOptions(kbs, lists);
}
