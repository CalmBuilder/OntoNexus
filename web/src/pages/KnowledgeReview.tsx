import { ReviewDefinition } from "./ReviewPackage";
import { CandidatePolicy } from "./CandidatePolicy";
import { Link } from "@tanstack/react-router";
import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, ApiError, type KnowledgeContext, type KnowledgeItem, type KnowledgeRelease, type KnowledgeTrace } from "../api";
import { S } from "../i18n";
import { Button, Input, Pager, SearchSelect } from "../ui";

const word = S.review.knowledge;

function label({ target: t }: KnowledgeItem) {
  if (t.kind === "rule") return t.name ?? "";
  return [t.subject_name, t.predicate_key, t.object_name ?? t.value?.value, t.unit].join(" ");
}

export function KnowledgeReview({ kbId }: { kbId: string }) {
  const { data } = useQuery({ queryKey: ["kbOne", kbId], queryFn: () => api.kbDetail(kbId) });
  const [open, setOpen] = useState(false);
  if (!["admin", "owner"].includes(data?.my_role ?? "")) return null;
  return (
    <details className="glass rounded-panel p-4 mb-4" onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary className="cursor-pointer text-body font-medium">{word.title}</summary>
      {open && <Scope key={kbId} kb={kbId} owner={data?.my_role === "owner"} />}
    </details>
  );
}

function Scope({ kb, owner }: { kb: string; owner: boolean }) {
  const [page, setPage] = useState(0);
  const [docPage, setDocPage] = useState(0);
  const [documents, setDocuments] = useState<{ id: string; name: string }[]>([]);
  const [showDocs, setShowDocs] = useState(false);
  const docs = useQuery({
    queryKey: ["knowledgeDocuments", kb, docPage],
    queryFn: () => api.knowledgeDocuments(kb, docPage),
    enabled: showDocs,
    gcTime: 0,
  });
  const [batches, setBatches] = useState<{ id: string; name: string }[]>([]);
  const [purpose, setPurpose] = useState("");
  const [scope, setScope] = useState("");
  const [context, setContext] = useState<KnowledgeContext>();
  const imports = useQuery({
    queryKey: ["knowledgeImports", kb, page],
    queryFn: () => api.datasetImports(kb, { limit: 50, offset: page * 50 }),
    gcTime: 0,
  });
  return (
    <div className="space-y-3 mt-3 text-small">
      <p className="text-ink-2">{word.note}</p>
      {imports.error && <p className="text-danger">{imports.error.message}</p>}
      <SearchSelect placeholder={batches.length ? word.addBatch : word.batch} value=""
        onChange={id => {
          const entry = imports.data?.imports.find(i => i.id === id);
          if (!entry || batches.some(b => b.id === id)) return;
          setBatches([...batches, { id, name: entry.name }]);
          setContext(undefined);
        }}
        options={(imports.data?.imports ?? []).filter(i => i.status === "completed" && !batches.some(b => b.id === i.id))
          .map(i => ({ value: i.id, label: i.name, hint: i.id }))} />
      <Pager total={imports.data?.total ?? 0} pageSize={50} page={page} onPage={setPage} />
      <details onToggle={e => setShowDocs(e.currentTarget.open)}>
        <summary className="cursor-pointer">{word.documents}</summary>
        {docs.error && <p className="text-danger">{docs.error.message}</p>}
        {docs.data && !docs.data.total && <p>{word.noDocuments}</p>}
        <SearchSelect placeholder={word.documents} value=""
          onChange={id => {
            const doc = docs.data?.documents.find(d => d.id === id);
            if (!doc || documents.some(d => d.id === id)) return;
            setDocuments([...documents, { id, name: `${doc.filename} · ${doc.kind} · v${doc.version}` }]);
            setContext(undefined);
          }}
          options={(docs.data?.documents ?? []).filter(d => !documents.some(i => i.id === d.id))
            .map(d => ({ value: d.id, label: d.filename, hint: `${d.kind} · v${d.version} · ${d.id}` }))} />
        <Pager total={docs.data?.total ?? 0} pageSize={50} page={docPage} onPage={setDocPage} />
      </details>
      {[...batches, ...documents].map(b => (
        <div key={b.id} className="flex items-center justify-between gap-2">
          <span className="break-all">{b.name} · {b.id}</span>
          <Button onClick={() => {
            setBatches(batches.filter(i => i.id !== b.id));
            setDocuments(documents.filter(i => i.id !== b.id));
            setContext(undefined);
          }}>
            {word.removeBatch}
          </Button>
        </div>
      ))}
      <div className="flex flex-wrap gap-2">
        <Input className="flex-1" placeholder={word.purpose} value={purpose} maxLength={128}
          onChange={e => { setPurpose(e.target.value); setContext(undefined); }} />
        <Input className="flex-1" placeholder={word.scope} value={scope} maxLength={256}
          onChange={e => { setScope(e.target.value); setContext(undefined); }} />
        <Button disabled={(!batches.length && !documents.length) || !scope.trim() || !purpose.trim()}
          onClick={() => {
            const [import_id, ...additional_import_ids] = batches.map(b => b.id).sort();
            setContext({ import_id, additional_import_ids, document_ids: documents.map(d => d.id).sort(), purpose: purpose.trim(), scope: scope.trim() });
          }}>
          {word.open}
        </Button>
      </div>
      {context && <Items kb={kb} owner={owner} context={context} />}
    </div>
  );
}

function Items({ kb, context, owner }: { kb: string; context: KnowledgeContext; owner: boolean }) {
  const [page, setPage] = useState(0);
  const [key, setKey] = useState("");
  const [reason, setReason] = useState("");
  const [signoff, setSignoff] = useState("");
  const [parent, setParent] = useState<string>();
  const list = useQuery({
    queryKey: ["knowledgeItems", kb, context, page],
    queryFn: () => api.knowledgeItems(kb, context, page),
    gcTime: 0, retry: false, refetchOnWindowFocus: false, refetchOnReconnect: false,
  });
  const item = list.data?.items.find(i => i.target_sha256 === key);
  const draft = useMutation({
    mutationFn: () => api.draftKnowledge(kb, context, parent),
    onSuccess: r => setParent(r.id),
  });
  const target = item && `${item.target.kind}:${item.target.fact ?? item.target.rule}`;
  const publish = useMutation({
    mutationFn: () => api.publishKnowledge(kb, draft.data!),
    onSuccess: async r => { setParent(r.id); draft.reset(); await list.refetch(); },
    onError: () => draft.reset(),
  });
  const previousFact = item?.target.correction?.previous_fact;
  const previousKey = previousFact && item && previousFact !== item.target.fact
    ? `${item.target.kind}:${previousFact}` : undefined;
  const replaceKey = !context.scope.startsWith("virtual:") && previousKey && item?.state === "approved" && list.data?.policy?.required.includes(previousKey)
    ? previousKey : undefined;
  const requirement = useMutation({
    mutationFn: (replace: boolean) => api.addKnowledgeRequirement(kb, context, list.data!.policy, target!, signoff.trim(), replace ? replaceKey : undefined),
    onSuccess: () => { draft.reset(); setSignoff(""); },
    onSettled: async () => { await list.refetch(); },
  });
  const review = useMutation({
    mutationFn: (decision: "approved" | "rejected" | "revoked") =>
      api.reviewKnowledge(kb, context, item!, decision, reason.trim()),
    onSuccess: () => { setReason(""); draft.reset(); },
    onError: () => { setKey(""); setReason(""); },
    onSettled: async () => { await list.refetch(); },
  });
  const busy = requirement.isPending || publish.isPending || review.isPending || draft.isPending || list.isFetching;
  const reset = (id: string) => { setKey(id); setReason(""); setSignoff(""); review.reset(); requirement.reset(); };
  const error = list.error ?? review.error ?? draft.error ?? publish.error ?? requirement.error;
  return (
    <div className="space-y-3">
      {error && <p role="alert" className="text-danger">{error.message}</p>}
      {list.isPending && <p>{S.nav.loading}</p>}
      {list.data && !list.isError && <>
        {list.data.warnings?.map(w => w.code === "simulation_only"
          ? <p role="alert" key={w.code} className="text-danger">{word.simulation_only}</p>
          : <details key={w.key} className="rounded-panel border border-line p-3">
              <summary className="cursor-pointer text-danger">{word.knowledge_conflict} · {w.sources.length} · {w.sources[0].slice(0, 10)}</summary>
              <p className="my-2 text-ink-2">{word.resolveConflict}</p>
              <div className="flex flex-wrap gap-2">
                {w.sources.map((hash, i) => {
                  const offset = w.offsets[i];
                  const entry = list.data.items[offset - page * 100];
                  return <Button key={hash} disabled={busy} onClick={() => {
                    setPage(Math.floor(offset / 100));
                    reset(hash);
                  }}>
                    {entry ? [label(entry), entry.target.key, word[entry.state]].join(" · ") : hash.slice(0, 10)} · #{offset + 1}
                  </Button>;
                })}
              </div>
            </details>)}
        <SearchSelect value={key} placeholder={word.pick}
          onChange={v => { if (!busy) reset(v); }}
          options={list.data.items.map(i => ({ value: i.target_sha256, label: label(i),
            hint: [word[i.state], i.target.key, i.target_sha256.slice(0, 10)].join(" · ") }))} />
        <Pager page={page} total={list.data.total} pageSize={100}
          onPage={p => { if (!busy) { setPage(p); reset(""); } }} />
        {item && <div className="space-y-2">
          <p>{word[item.state]} · {item.target.key ?? item.target.name} · {item.review?.reason}</p>
          <ReviewDefinition value={item.target.definition?.conclude_value} />
          {item.target.origin === "document" && item.target.source_evidence?.map(e =>
            e.chunk && e.seq !== undefined && item.target.document && <Link key={e.chunk} className="u-inline-link block"
              to="/kb/$kbId/doc/$docId" params={{ kbId: kb, docId: item.target.document }}
              search={{ chunk: e.chunk }} target="_blank" rel="noopener noreferrer">
              {word.original} · v{item.target.version} · #{e.seq + 1}
            </Link>)}
          <details>
            <summary className="cursor-pointer text-ink-2">{word.detail}</summary>
            <pre className="text-fine whitespace-pre-wrap break-all">{JSON.stringify(item.target, null, 2)}</pre>
          </details>
          <Input value={reason} placeholder={word.reason} maxLength={2000} disabled={busy}
            onChange={e => setReason(e.target.value)} />
          <div className="flex flex-wrap gap-2">
            <Button variant="primary" disabled={busy || !reason.trim() || item.state === "inactive"}
              onClick={() => review.mutate("approved")}>{word.approve}</Button>
            <Button disabled={busy || !reason.trim()} onClick={() => review.mutate("rejected")}>{word.reject}</Button>
            {item.review?.decision === "approved" &&
              <Button variant="danger" disabled={busy || !reason.trim()}
                onClick={() => review.mutate("revoked")}>{word.revoke}</Button>}
          </div>
          {review.isSuccess && <p role="status">{word.changed}</p>}
        </div>}
        <details>
          <summary className="cursor-pointer">{word.required} · {list.data.policy?.required.length ?? 0}</summary>
          <p className="text-ink-2">{word.policyNote}</p>
          {context.scope.startsWith("virtual:") && <p>{word.keepMandatory}</p>}
          {list.data.policy?.required.map(k => <p key={k} className="break-all">{k}</p>)}
          {owner && target && (replaceKey || !list.data.policy?.required.includes(target)) &&
            <div className="flex flex-wrap gap-2 mt-2">
              <Input className="flex-1" placeholder={word.signoff} value={signoff} maxLength={512}
                onChange={e => setSignoff(e.target.value)} />
              {!list.data.policy?.required.includes(target) &&
                <Button disabled={busy || !signoff.trim()} onClick={() => requirement.mutate(false)}>{word.addRequired}</Button>}
              {replaceKey && <div className="w-full space-y-2 break-all">
                <p>{replaceKey} → {target}</p>
                <Button disabled={busy || !signoff.trim()} onClick={() => requirement.mutate(true)}>{word.replaceRequired}</Button>
              </div>}
            </div>}
        </details>
        {context.scope.startsWith("virtual:") && list.data.decision_preview &&
          <CandidatePolicy key={JSON.stringify([context,list.data.policy?.id,list.data.items.map(i=>i.target_sha256)])}
            kb={kb} context={context} items={list.data.items} total={list.data.total} policy={list.data.policy} busy={busy}
            saved={async()=>{ draft.reset(); publish.reset(); await list.refetch(); }} />}
        <Button disabled={busy} onClick={() => { publish.reset(); draft.mutate(); }}>{word.draft}</Button>
        {draft.data && <p role="status" className="break-all">
          {word.support} {draft.data.supported_objects} · {word.excluded} {draft.data.excluded_sources} · {draft.data.id}
        </p>}
        {draft.data?.warnings.map(w => <p key={w.code + w.key} className="break-all text-danger">
          {word[w.code]} {w.key}
        </p>)}
        {draft.data?.warnings.length === 0 &&
          <Button variant="primary" disabled={busy} onClick={() => publish.mutate()}>{word.publish}</Button>}
        {publish.data && <p role="status">{word.published} · {publish.data.id}</p>}
        {list.data.history.length > 0 && <History key={list.dataUpdatedAt} kb={kb} preview={list.data.decision_preview} releases={list.data.history} />}
      </>}
    </div>
  );
}

function History({ kb, releases, preview }: { kb: string; preview: boolean; releases: KnowledgeRelease[] }) {
  const [id, setId] = useState(releases[0].id);
  const current = releases.find(r => r.id === id)!;
  const replay = useMutation({ mutationFn: () => api.replayKnowledge(kb, id) });
  const check = useMutation({ mutationFn: () => api.validateKnowledge(kb, current) });
  const busy = check.isPending || replay.isPending;
  return (
    <div className="space-y-2">
      <p className="font-medium">{word.history}</p>
      <SearchSelect value={id} onChange={v => {
        if (!busy) { setId(v); replay.reset(); check.reset(); }
      }} options={releases.map(r => ({ value: r.id, label: new Date(r.recorded_at).toLocaleString(), hint: r.id }))} />
      <div className="flex gap-2">
        <Button disabled={busy} onClick={() => { check.reset(); replay.mutate(); }}>{word.replay}</Button>
        <Button disabled={busy} onClick={() => check.mutate()}>{word.validate}</Button>
      </div>
      {current.revision ? (preview && <RevisionCheck key={id} kb={kb} release={current} />)
        : <RuleChecks key={id} kb={kb} release={current} preview={preview} />}
      {replay.error && <p role="alert" className="text-danger">{replay.error.message}</p>}
      {check.error && <p role="alert" className="text-danger">
        {check.error instanceof ApiError && check.error.status === 409 ? word.stale : check.error.message}
      </p>}
      {check.data?.valid && <p role="status">{word.valid}</p>}
      {replay.data && <>
        <p>{word.historicalOnly}</p>
        <p>{word.support} {Object.keys(replay.data.support).length} · {word.excluded} {Object.keys(replay.data.excluded).length}</p>
        <FrozenItems key={id} kb={kb} id={id} />
      </>}
    </div>
  );
}

function FrozenItems({ kb, id }: { kb: string; id: string }) {
  const [open, setOpen] = useState(false);
  const [page, setPage] = useState(0);
  const frozen = useQuery({
    queryKey: ["frozenKnowledge", kb, id],
    queryFn: () => api.frozenKnowledge(kb, id),
    enabled: open, gcTime: 0, retry: false,
  });
  const items = frozen.data?.manifest.items ?? [];
  return (
    <details onToggle={e => { if (e.target === e.currentTarget) setOpen(e.currentTarget.open); }}>
      <summary className="cursor-pointer">{word.detail}</summary>
      {frozen.isError ? <p className="text-danger">{frozen.error.message}</p> : open && <>
        {frozen.isPending && <p>{S.nav.loading}</p>}
        {items.slice(page * 20, page * 20 + 20).map(item => (
          <details key={item.target_sha256} className="mt-2">
            <summary className="cursor-pointer break-all">
              {word[item.state]} · {item.target.key ?? item.target.kind} · {label(item)}
            </summary>
            <pre className="text-fine whitespace-pre-wrap break-all">{JSON.stringify(item, null, 2)}</pre>
          </details>
        ))}
        <Pager total={items.length} page={page} pageSize={20} onPage={setPage} />
      </>}
    </details>
  );
}

function RuleChecks({ kb, release, preview }: { kb: string; release: KnowledgeRelease; preview: boolean }) {
  const trace = useMutation({
    mutationFn: (history: boolean) => api.ruleTrace(kb, release, history),
    gcTime: 0, retry: false,
  });
  return (
    <section className="space-y-2">
      <div className="flex flex-wrap gap-2">
        {preview && <Button disabled={trace.isPending} onClick={() => trace.mutate(false)}>{word.runRules}</Button>}
        <Button disabled={trace.isPending} onClick={() => trace.mutate(true)}>{word.savedRules}</Button>
      </div>
      {trace.error && <p role="alert" className="text-danger">
        {trace.error instanceof ApiError && trace.error.status === 409 ? word.stale : trace.error.message}
      </p>}
      {trace.data === null && <p role="status">{word.noChecks}</p>}
      {trace.data && trace.variables && <p>{word.historicalOnly}</p>}
      {trace.data && <TraceDetails key={trace.data.id} trace={trace.data} />}
    </section>
  );
}

function TraceDetails({ trace }: { trace: KnowledgeTrace }) {
  const [page, setPage] = useState(0);
  const { items, skipped } = trace.result;
  const operators: Record<string, string> = { gte: "≥", gt: ">", lt: "<", lte: "≤", between: "∈", in: "∈", not_in: "∉" };
  return (
    <div className="space-y-2 text-body">
      <p role="status">{word.previewNote}</p>
      <p className="break-all text-fine">{new Date(trace.recorded_at).toLocaleString()} · {trace.result.engine} · {trace.id}</p>
      {items.length === 0 && <p>{word.noRows}</p>}
      {items.slice(page * 10, page * 10 + 10).map(row => (
        <div key={row.subject} className="space-y-1">
          <p className="font-medium">{row.name} · {word.ruleStatus[row.verdict]}</p>
          {row.checks.map(check => (
            <details key={check.rule}>
              <summary className="cursor-pointer break-all">
                {check.name} · {word.ruleStatus[check.status]} · {word.ruleStatus[check.role ?? "review"]}
              </summary>
              <p className="text-fine break-all">{check.version}</p>
              {(check.readings?.length ?? 0) > 1 && <p>{word.groupNote}</p>}
              {(check.readings ?? [check]).map((input, index) => (
                <div className="mt-2 break-all" key={index}>
                  <p>{word.groupLabel} {input.condition.group}
                    {check.proofs?.some(p => p.group === input.condition.group) && " · " + word.ruleStatus.hit}
                    {" · "}{input.field ?? input.condition.predicate_id} {input.value == null ? "—" : String(input.value)} {input.unit}
                    {" · "}{operators[input.condition.op] ?? input.condition.op} {JSON.stringify(input.condition.operand)}
                  </p>
                  {input.valid === false && <p className="text-danger">{word.ruleStatus.missing}
                    {input.expected_unit && " · " + word.expectedUnit + " " + input.expected_unit}</p>}
                  <p className="text-fine">{input.record_key}</p>
                  {input.evidence?.map((ev, n) => (
                    <p className="text-fine" key={n}>
                      {[ev.knowledge_id, ev.locator, ev.source_version].filter(v => typeof v === "string").join(" · ")}
                    </p>
                  ))}
                </div>
              ))}
              <details>
                <summary className="cursor-pointer">{word.detail}</summary>
                <pre className="text-fine whitespace-pre-wrap break-all">{JSON.stringify(check, null, 2)}</pre>
              </details>
            </details>
          ))}
        </div>
      ))}
      <Pager total={items.length} page={page} pageSize={10} onPage={setPage} />
      {skipped.map(r => <p key={r.rule} className="break-all">{word.ruleStatus[r.reason]} · {r.rule}</p>)}
      <details>
        <summary className="cursor-pointer">{word.traceDetails}</summary>
        <p className="text-fine break-all">{trace.result.snapshot_id} · {trace.result.snapshot_sha256} · {trace.result_sha256}</p>
      </details>
    </div>
  );
}

function RevisionCheck({ kb, release }: { kb: string; release: KnowledgeRelease }) {
  const plan = release.revision!;
  const [day, setDay] = useState(plan.verified_through);
  const query = useMutation({
    mutationFn: () => api.revisionAt(kb, release, day),
    gcTime: 0, retry: false,
  });
  return (
    <section className="space-y-2">
      <p>{plan.candidate} · {plan.predicate} · {word.verifiedThrough} {plan.verified_through}</p>
      <div className="flex flex-wrap gap-2">
        <Input type="date" aria-label={word.queryDay} max={plan.verified_through} value={day}
          disabled={query.isPending} onChange={e => { setDay(e.target.value); query.reset(); }} />
        <Button disabled={query.isPending || !day || day > plan.verified_through}
          onClick={() => query.mutate()}>{word.lookupRevision}</Button>
      </div>
      {query.error && <p className="text-danger" role="alert">
        {query.error instanceof ApiError && query.error.status === 409 ? word.stale : query.error.message}
      </p>}
      {query.data && <>
        <p role="status" className="font-medium">{query.data.day} → {query.data.value ?? word.ruleStatus.needs_review}</p>
        {query.data.trace.map(t => <p key={t.target_sha256} className="break-all text-fine">
          {word.revisionStatus[t.status]} · {t.target_sha256}
        </p>)}
      </>}
    </section>
  );
}
