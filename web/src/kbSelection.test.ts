import { expect, it } from "vitest";
import { kbReturnHref, resolveKb } from "./kbSelection";

const first = { id: "first" };
const linked = { id: "linked" };
const home = { rememberedId: linked.id, first, failed: false };
const route = { ...home, routeId: linked.id, rememberedId: first.id };

it("uses the authorized linked KB even outside the current membership list", () => {
  expect(resolveKb({ ...route, detail: linked })).toBe(linked);
  expect(resolveKb({ ...route, listed: first, detail: linked })).toBe(linked);
});

it("never opens a different KB during a link load, failure or stale response", () => {
  expect(resolveKb(route)).toBeNull();
  expect(resolveKb({ ...route, detail: first })).toBeNull();
  expect(resolveKb({ ...route, listed: linked, detail: linked, failed: true })).toBeNull();
});

it("waits for a remembered cross-workspace KB before redirecting the home page", () => {
  expect(resolveKb(home)).toBeNull();
  expect(resolveKb({ ...home, detail: linked })).toBe(linked);
  expect(resolveKb({ ...home, listed: linked })).toBe(linked);
  expect(resolveKb({ ...home, failed: true })).toBe(first);
  expect(resolveKb({ ...home, rememberedId: null })).toBe(first);
});

it("keeps a KB deep link through login, with its panel, and rejects other destinations", () => {
  const path = "/kb/00000000-0000-4000-8000-000000000001/ontology?panel=rules#section";
  expect(kbReturnHref(path)).toBe(path);
  for (const value of [
    null, "/", "/login", "//outside.test", "https://outside.test", "/kb/../login",
    "/kb/------------------------------------/graph",
    "/kb/00000000-0000-4000-8000-000000000001/../../login",
  ]) {
    expect(kbReturnHref(value)).toBeUndefined();
  }
});
