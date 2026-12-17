import { afterEach, describe, expect, it, vi } from "vitest";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

async function loadApiWithFetch(handler: (url: string, init?: RequestInit) => unknown) {
  const calls: { url: string; init?: RequestInit }[] = [];
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    calls.push({ url, init });
    return Response.json(handler(url, init));
  }));
  const { api } = await import("../api");
  return { api, calls };
}

describe("structured import API client contract", () => {
  it("uses the contract paths, methods and query parameters", async () => {
    const { api, calls } = await loadApiWithFetch(() => ({ imports: [], total: 0, import: {}, templates: [], id: "t", ok: true }));
    await api.datasetImports("kb", { limit: 10, offset: 20 });
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports?limit=10&offset=20");

    const form = new FormData();
    form.append("name", "run");
    await api.createDatasetImport("kb", form);
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports");
    expect(calls.at(-1)?.init?.method).toBe("POST");

    await api.datasetImport("kb", "imp", { includeSamples: true });
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports/imp?include_samples=true");

    await api.patchDatasetImportMapping("kb", "imp", { options: { update_rules: true } });
    expect(calls.at(-1)?.init?.method).toBe("PATCH");
    expect(JSON.parse(String(calls.at(-1)?.init?.body))).toEqual({ options: { update_rules: true } });

    await api.previewDatasetImport("kb", "imp");
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports/imp/preview");
    expect(calls.at(-1)?.init?.method).toBe("POST");

    await api.commitDatasetImport("kb", "imp");
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports/imp/commit");
    await api.cancelDatasetImport("kb", "imp");
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-imports/imp/cancel");

    await api.datasetImportIssues("kb", "imp", { severity: "warning", code: "x y", resource_id: "rid", page: 2, per: 50 });
    expect(calls.at(-1)?.url).toBe(
      "/api/v1/kbs/kb/dataset-imports/imp/issues?severity=warning&code=x+y&resource_id=rid&page=2&per=50",
    );
    expect(api.datasetImportIssueDownloadUrl("kb", "imp", "csv")).toBe(
      "/api/v1/kbs/kb/dataset-imports/imp/issues/download?format=csv",
    );

    await api.datasetImportTemplates("kb");
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-import-templates");
    await api.createDatasetImportTemplate("kb", { name: "t", mapping: { version: 1 } });
    expect(calls.at(-1)?.init?.method).toBe("POST");
    await api.deleteDatasetImportTemplate("kb", "tid");
    expect(calls.at(-1)?.url).toBe("/api/v1/kbs/kb/dataset-import-templates/tid");
    expect(calls.at(-1)?.init?.method).toBe("DELETE");
  });

  it("uses structured-import limits and name lengths for translated refusals", async () => {
    let code = "file_too_large";
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => Response.json({ error: "server text", code }, { status: 422 })),
    );
    const { api } = await import("../api");
    const { S } = await import("../i18n");
    const form = new FormData();
    await expect(api.createDatasetImport("kb", form)).rejects.toMatchObject({
      code: "file_too_large",
      message: S.datasetImport.fileTooLarge,
    });
    code = "bad_name";
    await expect(api.createDatasetImport("kb", form)).rejects.toMatchObject({
      code: "bad_name",
      message: S.datasetImport.runNameInvalid,
    });
    await expect(
      api.createDatasetImportTemplate("kb", { name: "t", mapping: { version: 1 } }),
    ).rejects.toMatchObject({
      code: "bad_name",
      message: S.datasetImport.templateNameInvalid,
    });
  });
});
