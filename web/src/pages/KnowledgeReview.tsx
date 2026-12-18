import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { api, type KnowledgeContext, type KnowledgeItem } from "../api";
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
      {open && <Scope kb={kbId} />}
    </details>
  );
}

function Scope({ kb }: { kb: string }) {
  const [page, setPage] = useState(0);
  const [batch, setBatch] = useState("");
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
      <SearchSelect placeholder={word.batch} value={batch}
        onChange={v => { setBatch(v); setContext(undefined); }}
        options={(imports.data?.imports ?? []).filter(i => i.status === "completed")
          .map(i => ({ value: i.id, label: i.name, hint: i.id }))} />
      <Pager total={imports.data?.total ?? 0} pageSize={50} page={page}
        onPage={p => { setPage(p); setBatch(""); setContext(undefined); }} />
      <div className="flex flex-wrap gap-2">
        <Input className="flex-1" placeholder={word.purpose} value={purpose} maxLength={128}
          onChange={e => { setPurpose(e.target.value); setContext(undefined); }} />
        <Input className="flex-1" placeholder={word.scope} value={scope} maxLength={256}
          onChange={e => { setScope(e.target.value); setContext(undefined); }} />
        <Button disabled={!batch || !scope.trim() || !purpose.trim()}
          onClick={() => setContext({ import_id: batch, purpose: purpose.trim(), scope: scope.trim() })}>
          {word.open}
        </Button>
      </div>
      {context && <Items kb={kb} context={context} />}
    </div>
  );
}

function Items({ kb, context }: { kb: string; context: KnowledgeContext }) {
  const [page, setPage] = useState(0);
  const [key, setKey] = useState("");
  const [reason, setReason] = useState("");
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
  const review = useMutation({
    mutationFn: (decision: "approved" | "rejected" | "revoked") =>
      api.reviewKnowledge(kb, context, item!, decision, reason.trim()),
    onSuccess: () => { setReason(""); draft.reset(); },
    onError: () => { setKey(""); setReason(""); },
    onSettled: async () => { await list.refetch(); },
  });
  const busy = review.isPending || draft.isPending || list.isFetching;
  const reset = (id: string) => { setKey(id); setReason(""); review.reset(); };
  const error = list.error ?? review.error ?? draft.error;
  return (
    <div className="space-y-3">
      {error && <p role="alert" className="text-danger">{error.message}</p>}
      {list.isPending && <p>{S.nav.loading}</p>}
      {list.data && !list.isError && <>
        <SearchSelect value={key} placeholder={word.pick}
          onChange={v => { if (!busy) reset(v); }}
          options={list.data.items.map(i => ({ value: i.target_sha256, label: label(i),
            hint: [word[i.state], i.target.key, i.target_sha256.slice(0, 10)].join(" · ") }))} />
        <Pager page={page} total={list.data.total} pageSize={100}
          onPage={p => { if (!busy) { setPage(p); reset(""); } }} />
        {item && <div className="space-y-2">
          <p>{word[item.state]} · {item.target.key ?? item.target.name} · {item.review?.reason}</p>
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
        <Button disabled={busy} onClick={() => draft.mutate()}>{word.draft}</Button>
        {draft.data && <p role="status" className="break-all">
          {word.support} {draft.data.supported_objects} · {word.excluded} {draft.data.excluded_sources} · {draft.data.id}
        </p>}
      </>}
    </div>
  );
}
