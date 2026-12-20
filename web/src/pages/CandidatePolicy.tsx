import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import {
  api,
  type KnowledgeContext,
  type KnowledgeItem,
  type KnowledgePolicy,
} from "../api";
import { fetchMe } from "../authSession";
import { S } from "../i18n";
import { Button, Checkbox, Dropdown, Input } from "../ui";

type Plan = {
  schema: "candidates.v1";
  effects: Record<string, string>;
  constraints: Record<string, string[]>;
  global?: string[];
};
const w = S.review.knowledge;
const roles = ["support", "prohibit", "review"] as const;
const roleOptions = roles.map((value) => ({
  value,
  label: w.ruleStatus[value],
}));

export function CandidatePolicy({
  kb,
  context,
  items,
  total,
  policy,
  busy,
  saved,
}: {
  kb: string;
  context: KnowledgeContext;
  items: KnowledgeItem[];
  total: number;
  policy: KnowledgePolicy | null;
  busy: boolean;
  saved: () => Promise<void>;
}) {
  const me = useQuery({ queryKey: ["me"], queryFn: fetchMe });
  const previous = policy?.decision as Plan | undefined;
  const [effects, setEffects] = useState<Record<string, string>>(
    previous?.effects ?? {},
  );
  const [global, setGlobal] = useState<string[]>(previous?.global ?? []);
  const [links, setLinks] = useState<Record<string, string[]>>(
    previous?.constraints ?? {},
  );
  const [reason, setReason] = useState("");
  const [signoff, setSignoff] = useState("");
  const rules = items.filter((i) => i.target.kind === "rule");
  const facts = items.filter(
    (i) => i.target.kind === "attribute_fact" && i.state === "approved",
  );
  const supports = rules.filter((r) => effects[r.target_sha256] === "support");
  const guards = rules.filter((r) =>
    ["review", "prohibit"].includes(effects[r.target_sha256]),
  );
  const required = [
    ...new Set([
      ...rules.map((i) => "rule:" + i.target.rule),
      ...facts.map((i) => "attribute_fact:" + i.target.fact),
    ]),
  ];
  const units = Object.fromEntries(
    facts.map((i) => [i.target.predicate, i.target.unit]),
  );
  const missingRequired = policy?.required.some((k) => !required.includes(k));
  const shared = guards.map(g => g.target_sha256).filter(g => global.includes(g));
  const constraints = Object.fromEntries(
    supports.map(({ target_sha256: key }) => [
      key, guards.map(g => g.target_sha256).filter(g => shared.includes(g) || links[key]?.includes(g)),
    ]),
  );
  const changesGuard = previous?.schema === "candidates.v1" && (
    Object.entries(previous.effects).some(([key, role]) =>
      !rules.some(r => r.target_sha256 === key) || effects[key] !== role) ||
    previous.global?.some(g => !shared.includes(g)) ||
    Object.entries(previous.constraints).some(([key, ids]) => ids.some(g => !constraints[key]?.includes(g)))
  );
  const valid =
    items.length === total &&
    supports.length > 0 &&
    facts.length > 0 &&
    facts.every((f) => f.target.predicate && f.target.unit) &&
    rules.every((r) => r.state === "approved" && effects[r.target_sha256]) &&
    !missingRequired && (!changesGuard || !!reason.trim()) &&
    guards.every(
      (g) =>
        global.includes(g.target_sha256) ||
        supports.some((s) => links[s.target_sha256]?.includes(g.target_sha256)),
    );
  const save = useMutation({
    mutationFn: () => {
      return api.saveCandidatePolicy(
        kb,
        context,
        policy?.id,
        required,
        signoff.trim(),
        {
          schema: "candidates.v1",
          units,
          constraints,
          effects: Object.fromEntries(
            rules.map(({ target_sha256: h }) => [h, effects[h]]),
          ),
          global: shared,
        },
        changesGuard ? reason.trim() : undefined,
      );
    },
    onSuccess: saved,
  });
  if (!me.data?.is_admin || (previous && previous.schema !== "candidates.v1"))
    return null;
  return (
    <details className="space-y-3">
      <summary className="cursor-pointer">{w.configure}</summary>
      <p className="text-ink-2">{w.configureNote}</p>
      {items.length !== total ? (
        <p className="text-danger">{w.paged}</p>
      ) : (
        <>
          {facts.map((f) => (
            <p key={f.target_sha256}>
              {f.target.predicate_key} · {f.target.unit}
            </p>
          ))}
          {rules.map(({ target_sha256: h, target: t, state }) => (
            <div key={h} className="space-y-2 border-t border-line pt-2">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span>
                  {t.name} · {h.slice(0, 10)} · {w[state]}
                </span>
                <Dropdown
                  options={roleOptions}
                  value={effects[h] ?? ""}
                  placeholder={S.virtual.choose}
                  onChange={(role) => {
                    setEffects({ ...effects, [h]: role });
                    setGlobal(global.filter((id) => id !== h));
                    setLinks(
                      Object.fromEntries(
                        Object.entries(links)
                          .filter(([id]) => id !== h)
                          .map(([id, ids]) => [id, ids.filter((i) => i !== h)]),
                      ),
                    );
                  }}
                />
              </div>
              {["review", "prohibit"].includes(effects[h]) && (
                <div className="flex flex-wrap gap-3">
                  <Checkbox
                    label={w.allCandidates}
                    checked={global.includes(h)}
                    onChange={(yes) =>
                      setGlobal(
                        yes ? [...global, h] : global.filter((i) => i !== h),
                      )
                    }
                  />
                  {supports.map(({ target_sha256: id, target }) => (
                    <Checkbox
                      key={id}
                      label={target.name + " · " + id.slice(0, 10)}
                      disabled={global.includes(h)}
                      checked={global.includes(h) || !!links[id]?.includes(h)}
                      onChange={(yes) =>
                        setLinks({
                          ...links,
                          [id]: yes
                            ? [...(links[id] ?? []), h]
                            : (links[id] ?? []).filter((i) => i !== h),
                        })
                      }
                    />
                  ))}
                </div>
              )}
            </div>
          ))}
          {missingRequired && <p role="alert" className="text-danger">{w.keepMandatory}</p>}
          {changesGuard && <Input aria-label={w.changeReason} placeholder={w.changeReason}
            maxLength={512} value={reason} onChange={e => setReason(e.target.value)} />}
          {!valid && !missingRequired && <p className="text-ink-2">{w.incompletePlan}</p>}
          <Input
            placeholder={w.signoff}
            maxLength={512}
            value={signoff}
            onChange={(e) => setSignoff(e.target.value)}
          />
          <Button
            disabled={!valid || busy || save.isPending || !signoff.trim()}
            onClick={() => save.mutate()}
          >
            {w.savePlan}
          </Button>
          {save.error && (
            <p role="alert" className="text-danger">
              {save.error.message}
            </p>
          )}
        </>
      )}
    </details>
  );
}
