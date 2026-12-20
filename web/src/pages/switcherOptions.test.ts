import { expect, it } from "vitest";
import type { Kb } from "../api";
import { switcherOptions } from "./switcherOptions";

const home = { id: "a", name: "Home", workspace_id: "one" } as Kb;
const other = { id: "b", name: "Shared", workspace_id: "two" } as Kb;
const ready = { isSuccess: true, fetchStatus: "idle" as const, data: [other] };

it("keeps current entries first and lists a shared KB only once", () => {
  expect(switcherOptions([home], [
    { ...ready, data: [other, { ...home, name: "obsolete" }] }, ready,
  ])).toEqual([home, other]);
  expect(switcherOptions([other], [{ ...ready, data: [home] }])).toEqual([other, home]);
});

it("omits cached entries pending revalidation or after permission loss", () => {
  expect(switcherOptions([home], [
    { ...ready, isSuccess: false }, { ...ready, fetchStatus: "fetching" },
    { ...ready, fetchStatus: "paused" },
  ])).toEqual([home]);
});
