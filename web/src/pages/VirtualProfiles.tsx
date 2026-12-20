import builtin from "../virtualLabels.json";
import { ReviewSource } from "./ReviewPackage";
import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Plus, RefreshCw, ShieldCheck } from "lucide-react";
import { api, ApiError } from "../api";
import { S } from "../i18n";
import { toast } from "../toast";
import {
  Button,
  Chip,
  Dropdown,
  IconButton,
  Pager,
  SearchSelect,
  Segmented,
  localDateTime,
} from "../ui";
import { DangerConfirm, Dialog } from "../ui/dialog";
import { VirtualTemplateDialog } from "./VirtualTemplateDialog";
import { Field } from "../ui/field";
import { Table, THead, TBody, Tr, Th, Td } from "../ui/table";
import {
  grants,
  type VirtualValue,
  type Profile,
  type Run,
  type Workspace,
  type Report,
  type Content,
  type Grant,
} from "../virtualProfiles";

const w = S.virtual;
const displayReading = (v: VirtualValue | undefined) =>
  v === true
    ? w.boolTrue
    : v === false
      ? w.boolFalse
      : v === "running"
        ? w.running
        : v === "idle"
          ? w.idle
          : v === "fault"
            ? w.fault
            : (v ?? "—");
const label = (key: string) => {
  const text = w[key as keyof typeof w];
  return Object.hasOwn(w, key) && typeof text === "string" ? text : key;
};
type CatalogItem = Workspace["catalog"][number];
const named = (name: string | undefined, key: string) =>
  name ? name + " (" + key + ")" : key;
const scenarioOption = (item: CatalogItem) => ({
  value: item.scenario,
  label: item.display?.scenario
    ? named(item.display.scenario, item.scenario)
    : label(item.scenario),
});
function names(item?: CatalogItem, source = false) {
  const dictionary = source ? item?.source_labels : item?.labels;
  return {
    fieldName: (key: string) => {
      const custom =
        dictionary && Object.hasOwn(dictionary, key)
          ? dictionary[key]
          : undefined;
      return custom ? named(custom, key) : builtinLabel("fields", key);
    },
    purposeName: (key: string) =>
      item?.display?.purpose
        ? named(item.display.purpose, key)
        : builtinLabel("purposes", key),
  };
}
const builtinLabel = (group: keyof typeof builtin, key: string) =>
  builtin[group].includes(key) ? label(key) : key;
const rule = (key: string) =>
  (S.review.knowledge.ruleStatus as Record<string, string>)[key] ?? key;
const short = (id: string) => id.slice(-8);
const option = (value: string) => ({ value, label: label(value) });
const permission = (key: string) =>
  key === "execute"
    ? w.executeGrant
    : key === "publish"
      ? w.publishGrant
      : label(key);
const entry = (data: Workspace, p: Profile) => {
  const item = data.catalog.find((i) => i.scenario === p.scenario);
  return (
    (item ? scenarioOption(item).label : p.scenario) +
    " · " +
    short(p.subject_id)
  );
};
const message = (e: unknown) =>
  e instanceof ApiError && e.status === 403
    ? w.denied
    : e instanceof ApiError && e.status === 409
      ? w.changed
      : e instanceof Error
        ? e.message
        : w.unavailable;
const decisions = "/decisions",
  reviews = "/decisions/reviews";
type Detail = { reload: (signal: AbortSignal) => Promise<string> } & (
  { run: Run; saved: Report } | { run: Run; body: Content; body_sha256: string }
);
type Tab = "profiles" | "runs" | "inbox";
type Action = (fn: () => Promise<void>) => void;

export function VirtualProfiles({ kb }: { kb: string }) {
  const { data } = useQuery({
    queryKey: ["kbOne", kb],
    queryFn: () => api.kbDetail(kb),
  });
  const [open, setOpen] = useState(false);
  if (
    !data?.virtual_profiles ||
    !["owner", "admin"].includes(data.my_role ?? "")
  )
    return null;
  return (
    <details
      className="glass rounded-panel p-4 mb-4"
      onToggle={(e) => setOpen(e.currentTarget.open)}
    >
      <summary className="cursor-pointer text-body font-medium">
        {w.title} <Chip tone="warn">{w.simulation}</Chip>
      </summary>
      {open && <WorkspaceView kb={kb} />}
    </details>
  );
}

function WorkspaceView({ kb }: { kb: string }) {
  const [tab, setTab] = useState<Tab>("profiles");
  const [page, setPage] = useState(0);
  const [busy, setBusy] = useState(false);
  const [profile, setProfile] = useState<string>();
  const [detail, setDetail] = useState<Detail>();
  const [define, setDefine] = useState(false);
  const [create, setCreate] = useState(false);
  const [scenario, setScenario] = useState("");
  const epoch = useRef(0);
  const pending = useRef<AbortController | null>(null);
  const query = useQuery({
    queryKey: ["virtualWorkspace", kb],
    queryFn: ({ signal }) => api.virtualWorkspace(kb, signal),
    gcTime: 0,
    retry: false,
    refetchInterval: 20000,
    refetchOnWindowFocus: "always",
  });
  const data = query.data;
  function close() {
    epoch.current++;
    pending.current?.abort();
    setDetail(undefined);
    setProfile(undefined);
    setDefine(false);
    setCreate(false);
  }
  useEffect(() => {
    const clear = () => {
      if (document.hidden) close();
    };
    window.addEventListener("pagehide", close);
    document.addEventListener("visibilitychange", clear);
    return () => {
      epoch.current++;
      pending.current?.abort();
      window.removeEventListener("pagehide", close);
      document.removeEventListener("visibilitychange", clear);
    };
  }, []);
  const current = data?.runs.find((r) => r.id === detail?.run.id);
  useEffect(() => {
    if (
      detail &&
      (!current || current.state !== detail.run.state || query.error)
    )
      setDetail(undefined);
  }, [detail, current, query.error]);
  // Workspace metadata may stay unchanged after a reviewer loses access.
  // Repeat only the original read, never execute, sign or publish.
  useEffect(() => {
    if (!detail) return;
    const controller = new AbortController();
    const expected =
      "saved" in detail ? detail.saved.report_sha256 : detail.body_sha256;
    const version = epoch.current;
    let timer: number;
    async function verify() {
      const digest = await detail!.reload(controller.signal).catch(() => null);
      if (controller.signal.aborted || epoch.current !== version) return;
      if (digest !== expected) {
        close();
        toast.error(w.changed);
        return;
      }
      timer = window.setTimeout(verify, 4000);
    }
    timer = window.setTimeout(verify, 4000);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [detail]);
  const perform: Action = async (fn) => {
    if (busy) return;
    setBusy(true);
    try {
      await fn();
    } catch (e) {
      if (e instanceof Error && e.name === "AbortError") return;
      close();
      toast.error(message(e));
      await query.refetch();
    } finally {
      setBusy(false);
    }
  };
  function changed(keep = false) {
    if (!keep) close();
    if (!keep) toast.success(w.success);
    return query.refetch();
  }
  if (query.error)
    return (
      <div className="mt-3 text-small text-danger">
        {message(query.error)}{" "}
        <Button onClick={() => query.refetch()}>{w.refresh}</Button>
      </div>
    );
  if (!data)
    return <p className="mt-3 text-small text-ink-2">{S.nav.loading}</p>;
  const mine = data.runs.filter((r) => r.mine);
  const inbox = data.runs.filter((r) => !r.mine);
  const runs = tab === "runs" ? mine : inbox;
  const p = data.profiles.find((v) => v.subject_id === profile);
  const size = 8;
  const total = tab === "profiles" ? data.profiles.length : runs.length;
  const index = Math.min(page, Math.max(0, Math.ceil(total / size) - 1));
  function canReplay(run: Run) {
    const source = data!.profiles.find((p) => p.subject_id === run.subject_id);
    return (
      run.mine &&
      run.state === "published" &&
      source &&
      grants(data!, source, run.purpose).history
    );
  }
  function openRun(run: Run, history = false) {
    const version = epoch.current;
    const source = data!.profiles.find(
      (item) => item.subject_id === run.subject_id,
    )!;
    const g = grants(data!, source, run.purpose);
    perform(async () => {
      const args = { run_id: run.id };
      if (run.state === "queued") {
        await api.virtualCommand(kb, decisions, {
          command: "execute",
          ...args,
        });
        await query.refetch();
      }
      if (epoch.current !== version) return;
      const controller = new AbortController();
      pending.current = controller;
      if (!history && run.mine && run.state === "published") {
        const read = (signal: AbortSignal) =>
          api.virtualCommand<{ body: Content; body_sha256: string }>(
            kb,
            reviews,
            { command: "delivery", ...args, review_id: run.review_id },
            signal,
          );
        const result = await read(controller.signal);
        if (epoch.current === version)
          setDetail({
            run,
            ...result,
            reload: async (signal) => (await read(signal)).body_sha256,
          });
        return;
      }
      const payload = history
        ? { command: "history", ...args, history_grant: g.history }
        : run.mine
          ? { command: "report", ...args }
          : {
              command: "preview",
              ...args,
              read_grant: g.read,
              review_grant: g.review,
            };
      const read = (signal: AbortSignal) =>
        api.virtualCommand<Report>(
          kb,
          run.mine ? decisions : reviews,
          payload,
          signal,
        );
      const saved = await read(controller.signal);
      if (epoch.current === version)
        setDetail({
          run: run.state === "queued" ? { ...run, state: "pending" } : run,
          saved,
          reload: async (signal) => (await read(signal)).report_sha256,
        });
    });
  }
  return (
    <div className="mt-3 space-y-3 text-small">
      <p className="text-ink-2">{w.note}</p>
      <div className="flex flex-wrap gap-2 items-center justify-between">
        <Segmented<Tab>
          size="sm"
          className="flex-wrap"
          value={tab}
          onChange={(v) => {
            close();
            setTab(v);
            setPage(0);
          }}
          options={[
            {
              value: "profiles",
              label: w.profiles,
              count: data.profiles.length,
            },
            { value: "runs", label: w.runs, count: mine.length },
            { value: "inbox", label: w.inbox, count: inbox.length },
          ]}
        />
        <div className="flex gap-2 items-center">
          <IconButton
            label={w.refresh}
            disabled={busy || query.isFetching}
            onClick={() => {
              close();
              query.refetch();
            }}
          >
            <RefreshCw size={15} />
          </IconButton>
          {data.issuer && tab === "profiles" && (
            <Button size="sm" onClick={() => setDefine(true)}>
              {w.define}
            </Button>
          )}
          {data.issuer && tab === "profiles" && (
            <Button
              variant="primary"
              size="sm"
              icon={<Plus size={14} />}
              onClick={() => {
                setScenario("");
                setCreate(true);
              }}
            >
              {w.create}
            </Button>
          )}
        </div>
      </div>
      {!total ? (
        <div className="py-6 text-center text-ink-2">
          {tab === "profiles" ? (
            <>
              <p className="text-body text-ink font-medium">{w.empty}</p>
              <p className="mt-1">{data.issuer ? w.start : w.ask}</p>
            </>
          ) : tab === "runs" ? (
            w.emptyRuns
          ) : (
            w.emptyInbox
          )}
        </div>
      ) : tab === "profiles" ? (
        <Table>
          <THead>
            <Tr>
              <Th>{w.profile}</Th>
              <Th>{w.version}</Th>
              <Th>{w.operation}</Th>
              <Th className="whitespace-nowrap">{w.purpose}</Th>
              <Th>{w.actions}</Th>
            </Tr>
          </THead>
          <TBody>
            {data.profiles
              .slice(index * size, (index + 1) * size)
              .map((item) => {
                const active = item.grants.filter((g) => g.active);
                return (
                  <Tr key={item.subject_id}>
                    <Td>
                      <span title={item.subject_id}>{entry(data, item)}</span>
                    </Td>
                    <Td>
                      <span title={item.profile_version}>
                        {localDateTime(item.created_at)}
                      </span>
                    </Td>
                    <Td>
                      <div className="flex flex-wrap gap-1">
                        {active.length
                          ? [...new Set(active.map((g) => g.operation))].map(
                              (k) => <Chip key={k}>{permission(k)}</Chip>,
                            )
                          : w.emptyGrants}
                      </div>
                    </Td>
                    <Td>
                      {[
                        ...new Set(
                          active.map((g) =>
                            names(
                              data.catalog.find(
                                (i) => i.scenario === item.scenario,
                              ),
                            ).purposeName(g.purpose),
                          ),
                        ),
                      ].join(" · ") || "—"}
                    </Td>
                    <Td>
                      <Button
                        size="sm"
                        disabled={busy}
                        onClick={() => setProfile(item.subject_id)}
                      >
                        {data.issuer ? w.manage : w.view}
                      </Button>
                    </Td>
                  </Tr>
                );
              })}
          </TBody>
        </Table>
      ) : (
        <Table>
          <THead>
            <Tr>
              <Th>{w.task}</Th>
              <Th>{w.profile}</Th>
              <Th className="whitespace-nowrap">{w.purpose}</Th>
              <Th className="hidden lg:table-cell">{w.time}</Th>
              <Th>{w.state}</Th>
              <Th>{w.actions}</Th>
            </Tr>
          </THead>
          <TBody>
            {runs.slice(index * size, (index + 1) * size).map((r) => (
              <Tr key={r.id}>
                <Td>
                  <span title={r.id}>{short(r.id)}</span>
                  <p className="text-fine text-ink-2 lg:hidden">
                    {localDateTime(r.submitted)}
                  </p>
                </Td>
                <Td>
                  {entry(
                    data,
                    data.profiles.find((i) => i.subject_id === r.subject_id)!,
                  )}
                </Td>
                <Td className="whitespace-nowrap">
                  {names(
                    data.catalog.find(
                      (i) =>
                        i.scenario ===
                        data.profiles.find((v) => v.subject_id === r.subject_id)
                          ?.scenario,
                    ),
                  ).purposeName(r.purpose)}
                </Td>
                <Td className="hidden lg:table-cell">
                  {localDateTime(r.submitted)}
                </Td>
                <Td>
                  <Chip
                    tone={
                      r.state === "rejected"
                        ? "danger"
                        : r.state === "published" || r.state === "approved"
                          ? "success"
                          : "neutral"
                    }
                  >
                    {label(r.state)}
                  </Chip>
                  {r.published && (
                    <p className="text-fine text-ink-2">
                      {localDateTime(r.published)}
                    </p>
                  )}
                </Td>
                <Td>
                  <div className="flex flex-wrap gap-1">
                    {canReplay(r) && (
                      <Button
                        size="sm"
                        disabled={busy}
                        onClick={() => openRun(r, true)}
                      >
                        {w.history}
                      </Button>
                    )}
                    <Button
                      size="sm"
                      disabled={busy}
                      onClick={() => openRun(r)}
                    >
                      {!r.mine
                        ? w.reviewTask
                        : r.state === "queued"
                          ? w.execute
                          : r.state === "published"
                            ? w.delivery
                            : w.report}
                    </Button>
                  </div>
                </Td>
              </Tr>
            ))}
          </TBody>
        </Table>
      )}
      <Pager total={total} pageSize={size} page={index} onPage={setPage} />
      {define && data.issuer && (
        <VirtualTemplateDialog
          kb={kb}
          catalog={data.catalog}
          limit={data.field_limit ?? 16}
          close={close}
          busy={busy}
          save={(payload) =>
            perform(async () => {
              const version = epoch.current;
              const created = await api.virtualCommand<{ scenario: string }>(
                kb,
                "",
                payload,
              );
              await query.refetch();
              if (version === epoch.current) {
                setDefine(false);
                setScenario(created.scenario);
                setCreate(true);
                toast.success(w.success);
              }
            })
          }
        />
      )}
      {create && data.issuer && (
        <Dialog
          open
          closeLabel={w.close}
          title={w.create}
          onOpenChange={close}
          footer={
            <Button
              variant="primary"
              busy={busy}
              disabled={!scenario}
              onClick={() =>
                perform(async () => {
                  await api.virtualCommand(kb, "", {
                    command: "create",
                    scenario,
                  });
                  setPage(0);
                  await changed();
                })
              }
            >
              {w.create}
            </Button>
          }
        >
          <Field label={w.scenario}>
            <Dropdown
              className="w-full"
              options={data.catalog.map(scenarioOption)}
              placeholder={w.choose}
              value={scenario}
              onChange={setScenario}
            />
          </Field>
          {scenario && (
            <MappingSummary key={scenario} kb={kb} scenario={scenario} />
          )}
        </Dialog>
      )}
      {p && (
        <ProfileDialog
          key={p.profile_version}
          p={p}
          data={data}
          kb={kb}
          busy={busy}
          close={close}
          perform={perform}
          changed={async (keep) => {
            await changed(keep);
          }}
          submitted={async () => {
            await changed();
            setTab("runs");
            setPage(0);
          }}
        />
      )}
      {detail && current && (
        <ReportDialog
          detail={detail}
          data={data}
          close={close}
          busy={busy}
          send={(payload) =>
            perform(async () => {
              await api.virtualCommand(kb, reviews, payload);
              await changed();
            })
          }
        />
      )}
    </div>
  );
}

type Props = { data: Workspace; busy: boolean; close: () => void };
function MappingSummary({
  kb,
  scenario,
  purpose,
}: {
  kb: string;
  scenario: string;
  purpose?: string;
}) {
  type Row = {
    purpose: string;
    source: string;
    target: string;
    unit: string;
    target_unit: string;
    kind: string;
    factor?: number;
    label?: string;
  };
  const { data, error } = useQuery({
    queryKey: ["virtualMapping", kb, scenario],
    queryFn: ({ signal }) =>
      api.virtualCommand<Row[]>(
        kb,
        "",
        { command: "describe", scenario },
        signal,
      ),
    retry: false,
    gcTime: 0,
  });
  if (error) return <p className="text-small text-danger">{message(error)}</p>;
  return (
    <div className="space-y-1 text-small text-ink-2 break-all">
      {data
        ?.filter((m) => !purpose || m.purpose === purpose)
        .map((m) => (
          <p key={m.purpose + "." + m.source}>
            {m.purpose} · {m.label && m.label + " · "}
            {m.source} → {m.target} · {label(m.kind)} · {m.unit}
            {m.target_unit !== m.unit &&
              " × " + m.factor + " → " + m.target_unit}
          </p>
        ))}
    </div>
  );
}

function ProfileDialog({
  data,
  p,
  kb,
  busy,
  close,
  perform,
  changed,
  submitted,
}: Props & {
  kb: string;
  p: Profile;
  perform: Action;
  changed: (keep: boolean) => Promise<void>;
  submitted: () => Promise<void>;
}) {
  const item = data.catalog.find((i) => i.scenario === p.scenario)!;
  const { fieldName, purposeName } = names(item, true);
  const [purpose, setPurpose] = useState(item.purposes[0]);
  const [member, setMember] = useState("");
  const [operation, setOperation] = useState("");
  const [ttl, setTtl] = useState("60");
  const [scenario, setScenario] = useState(p.scenario);
  const [confirm, setConfirm] = useState<Grant | "revise">();
  const [values, setValues] = useState<{
    grant: string;
    readings: Record<string, VirtualValue>;
  }>();
  const [selected, setSelected] = useState("");
  const [requestId] = useState(() => {
    // randomUUID may be unavailable on an HTTP intranet.
    const bytes = crypto.getRandomValues(new Uint8Array(16));
    bytes[6] = (bytes[6] & 15) | 64;
    bytes[8] = (bytes[8] & 63) | 128;
    return Array.from(
      bytes,
      (v, i) =>
        ([4, 6, 8, 10].includes(i) ? "-" : "") +
        v.toString(16).padStart(2, "0"),
    ).join("");
  });
  const g = grants(data, p, purpose);
  useEffect(() => {
    if (!values || !g.read || values.grant !== g.read) return;
    const controller = new AbortController();
    let timer: number;
    async function check() {
      try {
        await api.virtualCommand(
          kb,
          "",
          {
            command: "read",
            subject_id: p.subject_id,
            profile_version: p.profile_version,
            purpose,
            grant_version: g.read,
          },
          AbortSignal.any([controller.signal, AbortSignal.timeout(4000)]),
        );
        if (!controller.signal.aborted) timer = window.setTimeout(check, 4000);
      } catch {
        if (!controller.signal.aborted) {
          setValues(undefined);
          toast.error(w.changed);
        }
      }
    }
    timer = window.setTimeout(check, 4000);
    return () => {
      controller.abort();
      window.clearTimeout(timer);
    };
  }, [values, g.read, kb, p.subject_id, p.profile_version, purpose]);
  const scope = {
    subject_id: p.subject_id,
    profile_version: p.profile_version,
  };
  const snapshots = data.snapshots.filter(
    (s) => s.scenario === p.scenario && s.purpose === purpose,
  );
  const snap =
    snapshots.find((s) => s.id === selected) ??
    (snapshots.length === 1 ? snapshots[0] : undefined);
  const operations = ["read", "execute", "review", "publish", "history"].filter(
    (k) =>
      !p.grants.some(
        (gr) =>
          gr.recipient === member &&
          gr.purpose === purpose &&
          gr.operation === k,
      ),
  );
  const memberName = (id: string) =>
    data.members.find((m) => m.id === id)?.name ?? short(id);
  return (
    <>
      <Dialog
        open
        title={entry(data, p)}
        width="lg"
        description={w.version + " · " + short(p.profile_version)}
        onOpenChange={close}
        closeLabel={w.close}
      >
        <div className="space-y-4 text-small">
          <Field label={w.purpose}>
            <Dropdown
              options={item.purposes.map((value) => ({
                value,
                label: purposeName(value),
              }))}
              value={purpose}
              onChange={(v) => {
                setPurpose(v);
                setValues(undefined);
                setOperation("");
                setSelected("");
              }}
            />
          </Field>
          {data.issuer && (
            <MappingSummary kb={kb} scenario={p.scenario} purpose={purpose} />
          )}
          {data.issuer && (
            <>
              <div className="grid gap-3 sm:grid-cols-3">
                <Field label={w.recipient}>
                  <SearchSelect
                    placeholder={w.pick}
                    value={member}
                    options={data.members.map((m) => ({
                      value: m.id,
                      label: m.name,
                      hint: m.email,
                    }))}
                    onChange={(v) => {
                      setMember(v);
                      setOperation("");
                    }}
                  />
                </Field>
                <Field label={w.operation}>
                  <Dropdown
                    className="w-full"
                    placeholder={w.choose}
                    value={operation}
                    options={operations.map((k) => ({
                      value: k,
                      label: permission(k),
                    }))}
                    onChange={setOperation}
                  />
                </Field>
                <Field label={w.duration}>
                  <Dropdown
                    value={ttl}
                    options={[15, 60, 240, 1440].map((n) => ({
                      value: String(n),
                      label: n + " " + w.minutes,
                    }))}
                    onChange={setTtl}
                  />
                </Field>
              </div>
              <Button
                variant="primary"
                busy={busy}
                disabled={!member || !operations.includes(operation)}
                onClick={() =>
                  perform(async () => {
                    await api.virtualCommand(kb, "", {
                      command: "issue",
                      ...scope,
                      purpose,
                      recipient: member,
                      operation,
                      ttl_seconds: Number(ttl) * 60,
                    });
                    setOperation("");
                    await changed(true);
                  })
                }
              >
                {w.issue}
              </Button>
            </>
          )}
          {p.grants.length ? (
            <Table>
              <THead>
                <Tr>
                  {data.issuer && <Th>{w.recipient}</Th>}
                  <Th className="whitespace-nowrap">{w.purpose}</Th>
                  <Th>{w.operation}</Th>
                  <Th>{w.expires}</Th>
                  {data.issuer && <Th>{w.revoke}</Th>}
                </Tr>
              </THead>
              <TBody>
                {p.grants.map((gr) => (
                  <Tr key={gr.id}>
                    {data.issuer && <Td>{memberName(gr.recipient)}</Td>}
                    <Td>{purposeName(gr.purpose)}</Td>
                    <Td>{permission(gr.operation)}</Td>
                    <Td>{gr.active ? localDateTime(gr.expires) : w.expired}</Td>
                    {data.issuer && (
                      <Td>
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={busy}
                          onClick={() => setConfirm(gr)}
                        >
                          {w.revoke}
                        </Button>
                      </Td>
                    )}
                  </Tr>
                ))}
              </TBody>
            </Table>
          ) : (
            <p className="text-ink-2">{w.emptyGrants}</p>
          )}
          {g.read && (
            <Button
              disabled={busy}
              onClick={() =>
                perform(async () =>
                  setValues({
                    grant: g.read,
                    readings: await api.virtualCommand<
                      Record<string, VirtualValue>
                    >(kb, "", {
                      command: "read",
                      ...scope,
                      purpose,
                      grant_version: g.read,
                    }),
                  }),
                )
              }
            >
              {w.view}
            </Button>
          )}
          {values &&
            values.grant === g.read &&
            Object.entries(values.readings).map(([k, v]) => (
              <p key={k}>
                {fieldName(k)} · {displayReading(v)}
              </p>
            ))}
          {g.read &&
            g.execute &&
            (snapshots.length ? (
              <div className="border-t border-line pt-4">
                <Field label={w.snapshot}>
                  <Dropdown
                    className="w-full"
                    placeholder={w.choose}
                    value={snap?.id ?? ""}
                    onChange={setSelected}
                    options={snapshots.map((s) => ({
                      value: s.id,
                      label: localDateTime(s.created_at) + " · " + short(s.id),
                    }))}
                  />
                </Field>
                <Button
                  variant="primary"
                  disabled={!snap}
                  busy={busy}
                  onClick={() =>
                    perform(async () => {
                      await api.virtualCommand(kb, decisions, {
                        command: "submit",
                        request_id: requestId,
                        ...scope,
                        purpose,
                        read_grant: g.read,
                        execute_grant: g.execute,
                        snapshot_id: snap!.id,
                        snapshot_sha256: snap!.sha,
                      });
                      await submitted();
                    })
                  }
                >
                  {w.newRun}
                </Button>
              </div>
            ) : (
              <p className="text-ink-2">{w.noSnapshot}</p>
            ))}
          {data.issuer && (
            <details className="pt-3 border-t border-line">
              <summary className="cursor-pointer">{w.revise}</summary>
              <div className="mt-3 flex gap-2">
                <Dropdown
                  value={scenario}
                  options={data.catalog
                    .filter((i) => i.domain === item.domain)
                    .map(scenarioOption)}
                  onChange={setScenario}
                />
                <Button disabled={busy} onClick={() => setConfirm("revise")}>
                  {w.revise}
                </Button>
              </div>
            </details>
          )}
        </div>
      </Dialog>
      {confirm && (
        <DangerConfirm
          title={confirm === "revise" ? w.revise : w.revoke}
          hint={confirm === "revise" ? w.reviseHint : w.revokeHint}
          confirmLabel={confirm === "revise" ? w.revise : w.revoke}
          cancelLabel={w.cancel}
          busy={busy}
          onCancel={() => setConfirm(undefined)}
          onConfirm={() =>
            perform(async () => {
              await api.virtualCommand(
                kb,
                "",
                confirm === "revise"
                  ? { command: "revise", ...scope, scenario }
                  : { command: "revoke", grant_version: confirm.id },
              );
              setConfirm(undefined);
              await changed(confirm !== "revise");
            })
          }
        >
          {confirm === "revise"
            ? label(scenario)
            : [
                memberName(confirm.recipient),
                purposeName(confirm.purpose),
                permission(confirm.operation),
              ].join(" · ")}
        </DangerConfirm>
      )}
    </>
  );
}

function ContentView({
  content,
  catalogItem,
}: {
  content: Content;
  catalogItem?: CatalogItem;
}) {
  const { fieldName } = names(catalogItem);
  if (content.groups) {
    return (
      <>
        <Table>
          <THead>
            <Tr>
              <Th>{w.candidates}</Th>
              <Th>{w.state}</Th>
              <Th>{w.limits}</Th>
              <Th>{w.missing}</Th>
            </Tr>
          </THead>
          <TBody>
            {content.groups.map((group) => (
              <Tr key={group.subject}>
                <Td>
                  {group.name} · {short(group.subject)}
                </Td>
                <Td>
                  <Chip>{rule(group.verdict)}</Chip>
                </Td>
                <Td>
                  {group.checks
                    .filter(
                      (c) =>
                        c.role !== "support" &&
                        (c.status === "hit" || c.review_only),
                    )
                    .map((c) =>
                      c.review_only
                        ? c.name + " · " + w.reviewReasons[c.review_only.reason]
                        : c.name,
                    )
                    .join(" · ") || w.none}
                </Td>
                <Td>
                  {group.checks
                    .flatMap((c) =>
                      c.readings
                        .filter((r) => r.issue)
                        .map((r) =>
                          [
                            r.field && fieldName(r.field),
                            r.issue && label(r.issue),
                          ]
                            .filter(Boolean)
                            .join(" "),
                        ),
                    )
                    .join(" · ") || w.none}
                </Td>
              </Tr>
            ))}
          </TBody>
        </Table>
        <h3 className="font-medium text-body">{w.proof}</h3>
        {content.groups.map((group) => (
          <details key={group.subject} className="border-t border-line pt-3">
            <summary className="cursor-pointer break-words">
              {group.name} · {short(group.subject)} · {rule(group.verdict)}
            </summary>
            <div className="space-y-3 pt-3">
              <ContentView
                catalogItem={catalogItem}
                content={{
                  items: content.items.filter((i) => i.rule === group.subject),
                  evidence: group.checks,
                }}
              />
            </div>
          </details>
        ))}
      </>
    );
  }
  return (
    <>
      <h3 className="font-medium text-body">{w.candidates}</h3>
      {content.items.length ? (
        content.items.map((i) => (
          <p className="break-words" key={i.rule}>
            {i.name} ·{" "}
            {typeof i.conclusion.value === "string"
              ? i.conclusion.value
              : JSON.stringify(i.conclusion.value)}
          </p>
        ))
      ) : (
        <p className="text-ink-2">{w.none}</p>
      )}
      <h3 className="font-medium text-body">{w.proof}</h3>
      {!content.evidence &&
        content.items.map(
          (i) =>
            i.evidence && (
              <details key={i.rule} className="break-all text-ink-2">
                <summary className="cursor-pointer">
                  {i.name} · {short(i.rule)}
                </summary>
                <p>
                  {w.rule} · {i.rule}
                </p>
                <p>SHA-256 · {i.evidence.rule_sha256}</p>
                {i.evidence.sources.map((source) => (
                  <p key={source}>
                    {w.mapping} · {source}
                  </p>
                ))}
              </details>
            ),
        )}
      {content.evidence?.map((check) => (
        <div key={check.rule} className="space-y-2">
          <div className="flex gap-2 flex-wrap items-center">
            <span className="font-medium">{check.name}</span>
            <Chip>{rule(check.role)}</Chip>
            <Chip>
              {check.review_only?.effect
                ? w.reviewEffects[check.review_only.effect]
                : rule(check.status)}
            </Chip>
          </div>
          {check.review_only && (
            <>
              <p className="text-small">
                {w.reviewReasons[check.review_only.reason]} ·{" "}
                {localDateTime(check.review_only.evaluated_at)}
              </p>
              <ReviewSource meta={check.review_only.meta} />
            </>
          )}
          <Table>
            <THead>
              <Tr>
                <Th>{w.input}</Th>
                <Th>{w.measured}</Th>
                <Th>{w.condition}</Th>
              </Tr>
            </THead>
            <TBody>
              {check.readings.map((r, i) => (
                <Tr key={i}>
                  <Td>
                    {r.source_field && <>{r.source_field} → </>}
                    {r.field ? fieldName(r.field) : "—"}
                  </Td>
                  <Td>
                    {r.source_unit && r.source_unit !== r.unit && (
                      <>
                        {displayReading(r.source_value)} {r.source_unit} →{" "}
                      </>
                    )}
                    {displayReading(r.value)} {r.unit}{" "}
                    {r.issue && label(r.issue)}
                  </Td>
                  <Td>
                    {(
                      {
                        gte: "≥",
                        gt: ">",
                        lt: "<",
                        lte: "≤",
                        eq: "=",
                        in: "∈",
                        not_in: "∉",
                      } as Record<string, string>
                    )[r.condition.op] ?? r.condition.op}{" "}
                    {JSON.stringify(r.condition.operand)} {r.expected_unit}
                  </Td>
                </Tr>
              ))}
            </TBody>
          </Table>
          <details className="break-all text-ink-2">
            <summary className="cursor-pointer">{w.mapping}</summary>
            <p>
              {w.rule} · {check.rule}
            </p>
            <p>SHA-256 · {check.sha256}</p>
            {check.readings.map((r, i) => (
              <p key={i}>
                {r.field} · {r.mapping_sources?.join(" · ") ?? "—"}
              </p>
            ))}
          </details>
        </div>
      ))}
    </>
  );
}

function ReportDialog({
  detail,
  data,
  close,
  busy,
  send,
}: Props & { detail: Detail; send: (payload: object) => void }) {
  const [opinion, setOpinion] = useState("");
  const { run } = detail;
  const p = data.profiles.find((i) => i.subject_id === run.subject_id)!;
  const catalogItem = data.catalog.find((i) => i.scenario === p.scenario);
  const { fieldName, purposeName } = names(catalogItem);
  const g = grants(data, p, run.purpose);
  const saved = "saved" in detail ? detail.saved : undefined;
  const receipt = saved?.review_status;
  const decision =
    opinion === "verified"
      ? "approved"
      : ["check_evidence", "missing_input"].includes(opinion)
        ? "returned"
        : "rejected";
  return (
    <Dialog
      open
      title={
        !saved
          ? w.delivery
          : saved.history
            ? w.history
            : run.mine
              ? w.report
              : w.reviewTask
      }
      width="lg"
      closeLabel={w.close}
      description={[
        w.simulation,
        entry(data, p),
        purposeName(run.purpose),
        short(run.id),
      ].join(" · ")}
      onOpenChange={close}
    >
      <div className="space-y-3 text-small">
        {"body" in detail && (
          <>
            <ContentView catalogItem={catalogItem} content={detail.body} />
            <p className="text-fine text-ink-2 break-all">
              {w.bodyHash} · {detail.body_sha256}
            </p>
          </>
        )}
        {saved && (
          <>
            <div className="flex gap-2">
              {saved.report.decision.verdict && (
                <Chip>{rule(saved.report.decision.verdict)}</Chip>
              )}
              <Chip>{label(receipt?.decision ?? "pending")}</Chip>
            </div>
            <ContentView
              catalogItem={catalogItem}
              content={{
                items: saved.report.candidates,
                evidence: saved.report.decision.checks,
                groups: saved.report.decision.verdict
                  ? undefined
                  : saved.report.decision.items,
              }}
            />
            {saved.body && (
              <section className="border-t border-line pt-3 space-y-2">
                <h3 className="font-medium">{w.body}</h3>
                <ContentView catalogItem={catalogItem} content={saved.body} />
              </section>
            )}
            {saved.report.input_sha256 && (
              <div className="text-fine text-ink-2 break-all">
                <p>
                  {w.input} SHA-256 · {saved.report.input_sha256}
                </p>
                <p>
                  {w.digest} SHA-256 · {saved.report.result_sha256}
                </p>
              </div>
            )}
            {saved.report.decision.verdict && (
              <>
                <p>
                  {w.limits} ·{" "}
                  {saved.report.limits.map((i) => i.name).join(" · ") || w.none}
                </p>
                <p>
                  {w.missing} ·{" "}
                  {saved.report.missing
                    .map((i) =>
                      [i.field && fieldName(i.field), label(i.issue)].join(" "),
                    )
                    .join(" · ") || w.none}
                </p>
              </>
            )}
            <div className="space-y-1 text-fine text-ink-2 break-all">
              {saved.history && (
                <>
                  <p>
                    {w.time} · {localDateTime(saved.history.submitted)}
                  </p>
                  <p>
                    {w.reportCreated} · {localDateTime(saved.history.created)}
                  </p>
                  <p>
                    {w.published} · {localDateTime(saved.history.published)}
                  </p>
                  <p>
                    {w.version} · {saved.report.profile_version}
                  </p>
                  <p>
                    {w.snapshot} SHA-256 · {saved.report.snapshot_sha256}
                  </p>
                </>
              )}
              <p>
                {w.snapshot} · {run.snapshot}
              </p>
              <p>
                {w.digest} · {saved.report_sha256}
              </p>
              {saved.body_sha256 && (
                <p>
                  {w.bodyHash} · {saved.body_sha256}
                </p>
              )}
            </div>
            {receipt && (
              <div className="border-t border-line pt-3">
                <p>
                  {w.opinion} · {label(receipt.opinion)}
                </p>
                <p>
                  {w.reviewer} · {short(receipt.reviewer_id)} ·{" "}
                  {localDateTime(receipt.signed_at)}
                </p>
              </div>
            )}
            {!run.mine && !receipt && (
              <div className="border-t border-line pt-3">
                <Field
                  label={w.opinion}
                  hint={saved.can_approve ? w.final : w.blocked}
                >
                  <Dropdown
                    className="w-full"
                    value={opinion}
                    placeholder={w.choose}
                    options={[
                      ...(saved.can_approve ? ["verified"] : []),
                      "missing_input",
                      "check_evidence",
                      "out_of_scope",
                      "unsupported",
                    ].map(option)}
                    onChange={setOpinion}
                  />
                </Field>
                <Button
                  icon={<ShieldCheck size={15} />}
                  busy={busy}
                  disabled={!opinion || !g.read || !g.review}
                  variant={
                    decision === "rejected" && opinion ? "danger" : "primary"
                  }
                  onClick={() =>
                    send({
                      command: "sign",
                      run_id: run.id,
                      read_grant: g.read,
                      review_grant: g.review,
                      report_sha256: saved.report_sha256,
                      body_sha256: saved.body_sha256,
                      decision,
                      opinion,
                    })
                  }
                >
                  {w.sign}
                </Button>
              </div>
            )}
            {run.mine &&
              !saved.history &&
              receipt?.decision === "approved" &&
              (g.publish ? (
                <Button
                  variant="primary"
                  busy={busy}
                  onClick={() =>
                    send({
                      command: "publish",
                      run_id: run.id,
                      review_id: receipt.review_id,
                      publish_grant: g.publish,
                    })
                  }
                >
                  {w.publish}
                </Button>
              ) : (
                <p>{w.noPublish}</p>
              ))}
          </>
        )}
      </div>
    </Dialog>
  );
}
