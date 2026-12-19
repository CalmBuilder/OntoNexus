import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { api } from "../api";
import { S } from "../i18n";
import { Button, Checkbox, Input, localDateTime } from "../ui";
import { Field } from "../ui/field";

const w = S.virtual;
export type ReviewMeta = {
  rule: { id: string; text: string; action: string; window: string };
  version: string;
  url: string;
  locator: string;
  pack_sha256: string;
  from: string;
  until: string;
};
type Mapping = {
  source: string;
  target: string;
  sample: string;
  kind: string;
  unit: string;
  target_unit: string;
};
type Prepared = { meta: ReviewMeta; additional_meta?: ReviewMeta[]; fields: Mapping[]; bundle: object };

// The approval screen also accepts manually uploaded bundles.
export function ReviewDefinition({ value }: { value: unknown }) {
  const prefix = "review-only.v1:";
  if (typeof value !== "string" || !value.startsWith(prefix)) return null;
  try {
    const m = JSON.parse(value.slice(prefix.length));
    if ([m.version, m.url, m.locator, m.pack_sha256, m.rule.id, m.rule.text, m.rule.window,
         m.from, m.until].every(x => typeof x === "string") &&
        Date.parse(m.from) < Date.parse(m.until))
      return <ReviewSource meta={m} />;
  } catch {
    // Fail closed on malformed markers, just as the server does.
  }
  return <p role="alert" className="text-danger">{w.invalidPackage}</p>;
}

export function ReviewSource({ meta }: { meta: ReviewMeta }) {
  return (
    <div className="space-y-1 break-words text-small text-ink-2">
      <p>{w.reviewOnly} · {meta.rule.id} · {meta.version}</p>
      <p>{meta.rule.text}</p>
      <p>{meta.rule.window} · {localDateTime(meta.from)} — {localDateTime(meta.until)}</p>
      <p className="break-all">{meta.url} · {meta.locator}</p>
      <p className="break-all">SHA-256 · {meta.pack_sha256}</p>
    </div>
  );
}

export function ReviewPackage({ kb, apply }: { kb: string; apply: (fields: Mapping[]) => void }) {
  const client = useQueryClient();
  const [pack, setPack] = useState<{ rules: { id: string }[] }>();
  const [ids, select] = useState<string[]>([]);
  const [from, start] = useState("");
  const [until, end] = useState("");
  const [ready, prepare] = useState<Prepared>();
  const [draft, created] = useState("");
  const [busy, lock] = useState(false);
  const [error, fail] = useState("");
  async function run(task: () => Promise<void>) {
    lock(true);
    fail("");
    try {
      await task();
    } catch (e) {
      fail(e instanceof Error ? e.message : w.invalidPackage);
    } finally {
      lock(false);
    }
  }
  return (
    <details className="space-y-2 border-b border-line pb-3">
      <summary className="cursor-pointer">{w.reviewPackage}</summary>
      <p className="text-small text-ink-2">{w.packageNote}</p>
      {!draft && <>
        <Input type="file" accept=".json" disabled={busy} onChange={(e) => {
          const file = e.target.files?.[0];
          prepare(undefined);
          setPack(undefined);
          select([]);
          if (!file) return;
          void run(async () => {
            if (file.size > 512 * 1024) throw new Error(w.invalidPackage);
            const value = JSON.parse(await file.text());
            if (!Array.isArray(value?.rules) || !value.rules.length ||
                new Set(value.rules.map((r: { id?: string }) => r?.id)).size !== value.rules.length ||
                !value.rules.every((r: { id?: string }) => typeof r?.id === "string"))
              throw new Error(w.invalidPackage);
            setPack(value);
            select([value.rules[0].id]);
          });
        }} />
        {pack && <>
          <div className="grid max-h-48 gap-2 overflow-auto sm:grid-cols-2">
            {pack.rules.map(({ id }) => (
              <Checkbox key={id} label={id} checked={ids.includes(id)} disabled={busy}
                onChange={yes => {
                  select(yes ? [...ids, id] : ids.filter(key => key !== id));
                  prepare(undefined);
                }} />
            ))}
          </div>
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label={w.packageFrom}>
              <Input type="datetime-local" disabled={busy} value={from} onChange={e => { start(e.target.value); prepare(undefined); }} />
            </Field>
            <Field label={w.packageUntil}>
              <Input type="datetime-local" disabled={busy} value={until} onChange={e => { end(e.target.value); prepare(undefined); }} />
            </Field>
          </div>
          <Button size="sm" disabled={busy || !ids.length || !from || !until || from >= until}
            onClick={() => run(async () => {
              prepare(await api.virtualCommand<Prepared>(kb, "", {
                command: "prepare_review", pack, rule_id: ids[0], additional_rule_ids: ids.slice(1),
                from: new Date(from).toISOString(), until: new Date(until).toISOString(),
              }));
            })}>{w.packagePreview}</Button>
        </>}
      </>}
      {ready && <>
        <ReviewSource meta={ready.meta} />
        {ready.additional_meta?.map(meta => <ReviewSource key={meta.rule.id} meta={meta} />)}
        <p className="text-small text-ink-2">{w.reviewFields}</p>
        {!draft && <Button size="sm" disabled={busy} onClick={() => run(async () => {
          const form = new FormData();
          form.append("name", ids.join(" + ") + " · " + ready.meta.version);
          form.append("mode", "mapped");
          form.append("files", new Blob([JSON.stringify(ready.bundle)], { type: "application/json" }), "bundle.json");
          const res = await api.createDatasetImport(kb, form);
          created(res.import.id);
          apply(ready.fields);
          void client.invalidateQueries({ queryKey: ["dataset-imports", kb] });
        })}>{w.packageDraft}</Button>}
      </>}
      {draft && <p role="status" className="break-all">{w.packageCreated} · {draft}</p>}
      {error && <p className="text-danger" role="alert">{error}</p>}
    </details>
  );
}
