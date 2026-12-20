/** 有明确目标时，图谱、顶栏和写入动作必须使用同一个已获准的库。 */
export function resolveKb<T extends { id: string }>({
  routeId, rememberedId, listed, first, detail, failed,
}: {
  routeId?: string;
  rememberedId: string | null;
  listed?: T;
  first?: T;
  detail?: T;
  failed: boolean;
}): T | null {
  if (routeId) return !failed && detail?.id === routeId ? detail : null;
  if (listed) return listed;
  // 无库路径（首页）允许在上次的库已不可访问时回到默认库。
  if (!rememberedId || failed) return first ?? null;
  return detail?.id === rememberedId ? detail : null;
}

/** 仅恢复本页跳转登录前的站内知识库地址，保留查询参数和片段。 */
export function kbReturnHref(value: unknown): string | undefined {
  if (typeof value !== "string" || !value.startsWith("/kb/")) return;
  const url = new URL(value, "https://app.invalid");
  if (/^\/kb\/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\//i.test(url.pathname)) {
    return url.pathname + url.search + url.hash;
  }
}
