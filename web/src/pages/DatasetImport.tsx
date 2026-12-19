import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import {
  BookOpen,
  Download,
  FileSpreadsheet,
  RefreshCw,
  Save,
  Search,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  api,
  type DatasetImportDetail,
  type FactCorrection,
  type DatasetImportFile,
  type DatasetImportIssue,
  type DatasetImportResource,
  type DatasetImportRole,
  type DatasetImportSummaryRow,
  type DatasetImportTemplate,
  type DatasetImportStatus,
} from "../api";
import { S } from "../i18n";
import { useKbId } from "../kb";
import { toast } from "../toast";
import {
  Button,
  Checkbox,
  cn,
  Chip,
  DangerConfirm,
  Dialog,
  Dropdown,
  Field,
  IconButton,
  Input,
  Loading,
  PageHeader,
  Pager,
  Panel,
  Row,
  Segmented,
  SettingsCard,
  Status,
  Table,
  TBody,
  Td,
  Textarea,
  Th,
  THead,
  Tr,
  buttonLike,
  localDateTime,
} from "../ui";
import {
  DatasetImportHelp,
  KANGYANG_TEMPLATE_FILENAME,
  KANGYANG_TEMPLATE_URL,
} from "./DatasetImportHelp";

const ROLES: DatasetImportRole[] = [
  "ontology.classes",
  "ontology.relations",
  "ontology.attributes",
  "entities",
  "relation_facts",
  "attribute_facts",
  "business_rules",
];

function statusWord(status: DatasetImportStatus | string): string {
  switch (status) {
    case "draft":
      return S.datasetImport.statusDraft;
    case "validated":
      return S.datasetImport.statusValidated;
    case "queued":
      return S.datasetImport.statusQueued;
    case "running":
      return S.datasetImport.statusRunning;
    case "completed":
      return S.datasetImport.statusCompleted;
    case "failed":
      return S.datasetImport.statusFailed;
    case "canceled":
      return S.datasetImport.statusCanceled;
    default:
      return status;
  }
}

function statusTone(status: string): "neutral" | "info" | "warn" | "success" | "danger" {
  switch (status) {
    case "completed":
      return "success";
    case "failed":
      return "danger";
    case "queued":
    case "running":
      return "warn";
    case "validated":
      return "info";
    default:
      return "neutral";
  }
}

function modeWord(mode: string): string {
  switch (mode) {
    case "bundle":
      return S.datasetImport.modeBundle;
    case "mapped":
      return S.datasetImport.modeMapped;
    default:
      return mode;
  }
}

function resourceStatusWord(status: string): string {
  switch (status) {
    case "discovered":
      return S.datasetImport.resourceStatusDiscovered;
    case "previewed":
      return S.datasetImport.resourceStatusPreviewed;
    case "running":
      return S.datasetImport.resourceStatusRunning;
    case "done":
      return S.datasetImport.resourceStatusDone;
    case "failed":
      return S.datasetImport.resourceStatusFailed;
    case "skipped":
      return S.datasetImport.resourceStatusSkipped;
    default:
      return status;
  }
}

function resourceStatusTone(
  status: string,
): "neutral" | "info" | "warn" | "success" | "danger" {
  switch (status) {
    case "done":
      return "success";
    case "failed":
      return "danger";
    case "running":
      return "warn";
    case "previewed":
      return "info";
    default:
      return "neutral";
  }
}

function fileStatusTone(
  status: string,
): "neutral" | "info" | "warn" | "success" | "danger" {
  switch (status) {
    case "failed":
      return "danger";
    case "duplicate":
      return "warn";
    case "discovered":
      return "info";
    default:
      return "neutral";
  }
}

function sheetStateWord(state: string): string {
  switch (state) {
    case "visible":
      return S.datasetImport.sheetVisible;
    case "hidden":
      return S.datasetImport.sheetHidden;
    case "very_hidden":
      return S.datasetImport.sheetVeryHidden;
    default:
      return state;
  }
}

function stageWord(stage: string | null): string {
  switch (stage) {
    case "plan_check":
      return S.datasetImport.stagePlanCheck;
    case "ontology":
      return S.datasetImport.stageOntology;
    case "type_bindings":
      return S.datasetImport.stageTypeBindings;
    case "statements":
      return S.datasetImport.stageStatements;
    case "materialize":
      return S.datasetImport.stageMaterialize;
    case "rules":
      return S.datasetImport.stageRules;
    case "reasoning":
      return S.datasetImport.stageReasoning;
    case "done":
      return S.datasetImport.stageDone;
    default:
      return stage ?? "";
  }
}

function actionLabel(action: string): string {
  switch (action) {
    case "create":
      return S.datasetImport.new;
    case "update":
      return S.datasetImport.updateAction;
    case "duplicate":
      return S.datasetImport.existing;
    case "reuse":
      return S.datasetImport.existing;
    case "retype":
      return S.datasetImport.retyped;
    case "conflict":
      return S.datasetImport.invalid;
    default:
      return action;
  }
}

function cellText(v: unknown): string {
  if (v === null || v === undefined) return "";
  if (typeof v === "string") return v;
  if (typeof v === "number" || typeof v === "boolean") return String(v);
  return JSON.stringify(v);
}

function pretty(value: unknown): string {
  try {
    return JSON.stringify(value ?? {}, null, 2);
  } catch {
    return "{}";
  }
}

function parseJsonObject(text: string, label: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(text || "{}");
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      throw new Error("not an object");
    }
    return parsed as Record<string, unknown>;
  } catch {
    throw new Error(S.datasetImport.invalidJson(label));
  }
}

function resourceEditorState(resource: DatasetImportResource) {
  return {
    role: resource.role ?? "",
    ignored: resource.ignored,
    headerStart: String(
      (resource.dialect?.header_start_row as number | undefined) ?? 1,
    ),
    dialectText: pretty(resource.dialect),
    schemaText: pretty(resource.schema),
    mappingText: pretty(resource.mapping),
  };
}

function onErrorToast(e: unknown) {
  toast.error(e instanceof Error ? e.message : String(e));
}

function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MB`;
}

function fileFormat(name: string): string {
  const idx = name.lastIndexOf(".");
  return idx >= 0 ? name.slice(idx + 1).toLowerCase() : "file";
}

function fileStatusWord(status: string): string {
  switch (status) {
    case "discovered":
      return S.datasetImport.fileStatusDiscovered;
    case "duplicate":
      return S.datasetImport.fileStatusDuplicate;
    case "failed":
      return S.datasetImport.fileStatusFailed;
    case "stored":
      return S.datasetImport.fileStatusStored;
    default:
      return status;
  }
}

function importTitle(d: DatasetImportDetail) {
  return d.name;
}

export function DatasetImport() {
  const kbId = useKbId();
  const queryClient = useQueryClient();
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [step, setStep] = useState<"mapping" | "preview" | "progress">("mapping");
  const [cancelOpen, setCancelOpen] = useState(false);
  const prevStatus = useRef<string | null>(null);

  const kb = useQuery({ queryKey: ["kbOne", kbId], queryFn: () => api.kbDetail(kbId), enabled: !!kbId });
  const canCorrect = ["admin", "owner"].includes(kb.data?.my_role ?? "");
  const listQ = useQuery({
    queryKey: ["dataset-imports", kbId],
    queryFn: () => api.datasetImports(kbId),
    enabled: !!kbId,
  });
  const templatesQ = useQuery({
    queryKey: ["dataset-import-templates", kbId],
    queryFn: () => api.datasetImportTemplates(kbId),
    enabled: !!kbId,
  });
  const detailQ = useQuery({
    queryKey: ["dataset-import", kbId, selectedId],
    queryFn: () =>
      api.datasetImport(kbId, selectedId as string, { includeSamples: true }),
    enabled: !!kbId && !!selectedId,
    refetchInterval: (q) =>
      ["queued", "running"].includes(q.state.data?.import.status ?? "")
        ? 1000
        : false,
  });
  const detail = detailQ.data?.import ?? null;

  useEffect(() => {
    if (!detail) return;
    const status = detail.status;
    if (prevStatus.current !== status) {
      if (["queued", "running", "completed", "failed"].includes(status)) {
        setStep("progress");
      }
      if (
        prevStatus.current !== null &&
        ["completed", "failed", "canceled"].includes(status)
      ) {
        for (const key of [
          ["dataset-imports", kbId],
          ["dataset-import", kbId, selectedId],
          ["rules", kbId],
          ["ontology", kbId],
          ["graph", kbId],
          ["entity", kbId],
          ["documents", kbId],
          ["sources", kbId],
        ]) {
          queryClient.invalidateQueries({ queryKey: key });
        }
      }
      prevStatus.current = status;
    }
  }, [detail, kbId, selectedId, queryClient]);

  const preview = useMutation({
    mutationFn: (id: string) => api.previewDatasetImport(kbId, id),
    onSuccess: (res) => {
      setStep("preview");
      toast.success(S.datasetImport.previewDone);
      queryClient.setQueryData(["dataset-import", kbId, res.import.id], res);
      queryClient.invalidateQueries({ queryKey: ["dataset-import", kbId, res.import.id] });
      queryClient.invalidateQueries({ queryKey: ["dataset-imports", kbId] });
    },
    onError: onErrorToast,
  });
  const correction = useMutation({
    mutationFn: ({ id, value }: { id: string; value: FactCorrection | null }) =>
      api.patchDatasetImportMapping(kbId, id, { options: { correction: value } }),
    onSuccess: (res) => {
      queryClient.setQueryData(["dataset-import", kbId, res.import.id], res);
      queryClient.invalidateQueries({ queryKey: ["dataset-import-issues", kbId, res.import.id] });
      preview.mutate(res.import.id);
    },
    onError: onErrorToast,
  });
  const commit = useMutation({
    mutationFn: (id: string) => api.commitDatasetImport(kbId, id),
    onSuccess: (res) => {
      toast.success(S.datasetImport.commitQueued);
      setStep("progress");
      queryClient.invalidateQueries({ queryKey: ["dataset-import", kbId, res.import_id] });
      queryClient.invalidateQueries({ queryKey: ["dataset-imports", kbId] });
    },
    onError: onErrorToast,
  });
  const cancel = useMutation({
    mutationFn: (id: string) => api.cancelDatasetImport(kbId, id),
    onSuccess: (res) => {
      setCancelOpen(false);
      toast.success(S.datasetImport.canceledToast);
      queryClient.invalidateQueries({ queryKey: ["dataset-import", kbId, res.import_id] });
      queryClient.invalidateQueries({ queryKey: ["dataset-imports", kbId] });
    },
    onError: (e) => {
      setCancelOpen(false);
      onErrorToast(e);
    },
  });

  const pickImport = (id: string | null) => {
    setSelectedId(id);
    prevStatus.current = null;
    setStep("mapping");
  };

  const editable = !!detail && ["draft", "validated"].includes(detail.status);
  const cancellable =
    !!detail && ["draft", "validated", "queued", "running"].includes(detail.status);
  const validation = detail?.validation ?? null;
  const stale =
    !!detail &&
    !!validation &&
    (detail.validated_sha !== detail.mapping_sha ||
      validation.mapping_sha !== detail.mapping_sha);
  const canCommit =
    !!detail &&
    !!validation &&
    ["validated", "failed"].includes(detail.status) &&
    !stale && !correction.isPending && !preview.isPending && (!detail.options.correction || canCorrect) &&
    validation.valid &&
    validation.issue_summary.by_severity.error === 0;

  return (
    <div className="h-full flex">
      <aside className="w-96 shrink-0 glass-strong border-y-0 border-l-0 overflow-y-auto u-scroll px-4 py-6 space-y-4">
        <UploadPanel
          kbId={kbId}
          onCreated={(id) => {
            pickImport(id);
            listQ.refetch();
          }}
        />
        <HistoryPanel
          rows={listQ.data?.imports ?? []}
          loading={listQ.isPending}
          selectedId={selectedId}
          onOpen={pickImport}
        />
      </aside>

      <div className="flex-1 min-w-0 overflow-y-auto u-scroll px-8 py-6 [scrollbar-gutter:stable]">
        <PageHeader
          title={S.datasetImport.title}
          sub={S.datasetImport.subtitle}
          actions={
            <Button
              variant="secondary"
              size="sm"
              icon={<RefreshCw size={13} />}
              onClick={() => {
                listQ.refetch();
                templatesQ.refetch();
                if (selectedId) detailQ.refetch();
              }}
            >
              {S.datasetImport.refresh}
            </Button>
          }
        />

        <div className="min-w-0">
          {!selectedId ? (
            <Panel className="p-8 text-center text-body text-ink-2">
              {S.datasetImport.selectRunHint}
            </Panel>
          ) : detailQ.isPending ? (
            <Loading>{S.nav.loading}</Loading>
          ) : detailQ.isError ? (
            <p className="text-body text-danger">
              {(detailQ.error as Error).message}
            </p>
          ) : detail ? (
            <div className="space-y-6">
              <div className="flex flex-wrap items-start justify-between gap-4">
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <h2 className="text-title text-ink">{importTitle(detail)}</h2>
                    <Status tone={statusTone(detail.status)}>
                      {statusWord(detail.status)}
                    </Status>
                    {detail.stage && (
                      <Chip>{stageWord(detail.stage)}</Chip>
                    )}
                    <Chip>{modeWord(detail.mode)}</Chip>
                  </div>
                  <p className="mt-1 break-all font-mono text-fine text-ink-2">
                    {detail.id} · {detail.mapping_sha.slice(0, 12)}
                    {detail.source_id ? ` · ${S.datasetImport.source}: ${detail.source_id}` : ""}
                  </p>
                </div>
                <div className="flex flex-wrap items-center gap-2">
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => pickImport(null)}
                  >
                    {S.datasetImport.backToHistory}
                  </Button>
                  {editable && (
                    <Button
                      variant="secondary"
                      size="sm"
                      busy={preview.isPending}
                      onClick={() => preview.mutate(detail.id)}
                    >
                      {preview.isPending
                        ? S.datasetImport.previewing
                        : S.datasetImport.preview}
                    </Button>
                  )}
                  {cancellable && (
                    <Button
                      variant="secondary"
                      size="sm"
                      onClick={() => setCancelOpen(true)}
                    >
                      {S.datasetImport.cancel}
                    </Button>
                  )}
                  {["validated", "failed"].includes(detail.status) && (
                    <Button
                      variant="primary"
                      size="sm"
                      busy={commit.isPending}
                      disabled={!canCommit}
                      onClick={() => commit.mutate(detail.id)}
                    >
                      {commit.isPending
                        ? S.datasetImport.committing
                        : detail.status === "failed"
                          ? S.datasetImport.retryCommit
                          : S.datasetImport.commit}
                    </Button>
                  )}
                </div>
              </div>

              {detail.options.correction && (
                <Panel className="space-y-2 break-all p-4 text-small">
                  <p>{S.datasetImport.correctSource} · {detail.options.correction.record_key}</p>
                  <p>{S.datasetImport.previousSource} · {detail.options.correction.previous_import_id}</p>
                  <p>{detail.options.correction.reason}</p>
                  <p className="text-ink-2">{S.datasetImport.correctionHint}</p>
                  {editable && canCorrect && (
                    <Button size="sm" disabled={correction.isPending || preview.isPending}
                      onClick={() => correction.mutate({ id: detail.id, value: null })}>
                      {S.datasetImport.clearCorrection}
                    </Button>
                  )}
                </Panel>
              )}
              {stale && (
                <Panel className="p-4 text-small text-warn">
                  {S.datasetImport.stale}
                </Panel>
              )}
              {detail.error && (
                <Panel className="break-words p-4 text-small text-danger">
                  {S.datasetImport.errorLabel}: {detail.error}
                </Panel>
              )}

              <Segmented
                fill
                value={step}
                onChange={setStep}
                options={[
                  { value: "mapping", label: S.datasetImport.stepMap },
                  {
                    value: "preview",
                    label: S.datasetImport.stepPreview,
                    count: validation?.issue_summary.by_severity.error,
                  },
                  { value: "progress", label: S.datasetImport.stepProgress },
                ]}
              />

              {step === "mapping" && (
                <MappingStep
                  key={detail.id}
                  kbId={kbId}
                  detail={detail}
                  editable={editable}
                  templates={templatesQ.data?.templates ?? []}
                  onChanged={() => {
                    queryClient.invalidateQueries({
                      queryKey: ["dataset-import", kbId, detail.id],
                    });
                    queryClient.invalidateQueries({
                      queryKey: ["dataset-imports", kbId],
                    });
                  }}
                  onTemplatesChanged={() => {
                    templatesQ.refetch();
                  }}
                  templatesLoading={templatesQ.isPending}
                />
              )}
              {step === "preview" && (
                <PreviewStep kbId={kbId} detail={detail}
                  onCorrect={canCorrect && editable && !detail.options.correction && !correction.isPending && !preview.isPending
                    ? value => correction.mutate({ id: detail.id, value }) : undefined} />
              )}
              {step === "progress" && <ProgressStep kbId={kbId} detail={detail} />}
              {cancelOpen && (
                <DangerConfirm
                  title={S.datasetImport.cancelTitle}
                  hint={S.datasetImport.cancelHint}
                  confirmLabel={S.datasetImport.cancelConfirm}
                  cancelLabel={S.datasetImport.dialogCancel}
                  busy={cancel.isPending}
                  onCancel={() => setCancelOpen(false)}
                  onConfirm={() => cancel.mutate(detail.id)}
                />
              )}
              {!canCommit && validation && !stale && !validation.valid && (
                <p className="text-small text-danger">
                  {S.datasetImport.commitBlocked}
                </p>
              )}
            </div>
          ) : null}
        </div>
      </div>
    </div>
  );
}

function UploadPanel({
  kbId,
  onCreated,
}: {
  kbId: string;
  onCreated: (id: string) => void;
}) {
  const queryClient = useQueryClient();
  const pick = useRef<HTMLInputElement>(null);
  const [files, setFiles] = useState<File[]>([]);
  const [name, setName] = useState("");
  const [mode, setMode] = useState("auto");
  const [dragging, setDragging] = useState(false);
  const [helpOpen, setHelpOpen] = useState(false);
  const addPicked = (picked: File[]) => {
    if (!picked.length) return;
    setFiles((prev) => {
      const out = [...prev];
      for (const f of picked) {
        if (!out.some((x) => x.name === f.name && x.size === f.size)) out.push(f);
      }
      return out;
    });
  };
  const upload = useMutation({
    mutationFn: () => {
      const form = new FormData();
      if (name.trim()) form.append("name", name.trim());
      if (mode !== "auto") form.append("mode", mode);
      for (const f of files) form.append("files", f, f.name);
      return api.createDatasetImport(kbId, form);
    },
    onSuccess: (res) => {
      toast.success(S.datasetImport.uploaded);
      setFiles([]);
      setName("");
      queryClient.invalidateQueries({ queryKey: ["dataset-imports", kbId] });
      onCreated(res.import.id);
    },
    onError: onErrorToast,
  });
  return (
    <>
      <SettingsCard
        title={S.datasetImport.uploadTitle}
        hint={S.datasetImport.uploadHint}
        action={
          <Button
            variant="secondary"
            size="sm"
            icon={<Upload size={13} />}
            busy={upload.isPending}
            disabled={files.length === 0}
            onClick={() => upload.mutate()}
          >
            {S.datasetImport.upload}
          </Button>
        }
      >
        <input
          ref={pick}
          type="file"
          multiple
          accept=".json,.jsonl,.ndjson,.csv,.tsv,.xlsx,.xls,.ods"
          className="hidden"
          onChange={(e) => {
            addPicked(Array.from(e.target.files ?? []));
            e.target.value = "";
          }}
        />
        <Field label={S.datasetImport.namePlaceholder}>
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={S.datasetImport.namePlaceholder}
            maxLength={120}
            className="w-full"
          />
        </Field>
        <Field label={S.datasetImport.mode}>
          <Dropdown
            value={mode}
            onChange={setMode}
            options={[
              { value: "auto", label: S.datasetImport.modeAuto },
              { value: "bundle", label: S.datasetImport.modeBundle },
              { value: "mapped", label: S.datasetImport.modeMapped },
            ]}
          />
        </Field>
        <div
          className={cn(
            "mb-4 rounded-panel border border-dashed p-4",
            dragging ? "border-warn bg-surface-2" : "border-line bg-surface",
          )}
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragging(false);
            addPicked(Array.from(e.dataTransfer.files ?? []));
          }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <Button
                variant="secondary"
                size="sm"
                icon={<FileSpreadsheet size={13} />}
                onClick={() => pick.current?.click()}
              >
                {S.datasetImport.chooseFiles}
              </Button>
              {files.length > 0 && (
                <>
                  <span className="text-small text-ink-2">
                    {S.datasetImport.filesChosen(files.length)}
                  </span>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setFiles([])}
                  >
                    {S.datasetImport.clearFiles}
                  </Button>
                </>
              )}
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <a
                className={buttonLike("ghost", "sm")}
                href={KANGYANG_TEMPLATE_URL}
                download={KANGYANG_TEMPLATE_FILENAME}
                title={S.datasetImport.downloadTemplateHint}
              >
                <Download size={13} />
                {S.datasetImport.downloadTemplate}
              </a>
              <Button
                variant="ghost"
                size="sm"
                icon={<BookOpen size={13} />}
                onClick={() => setHelpOpen(true)}
              >
                {S.datasetImport.help.open}
              </Button>
            </div>
          </div>
          <p className="mt-2 text-fine text-ink-2">{S.datasetImport.dropHint}</p>
        </div>
        {files.length > 0 && (
          <div className="mb-4 space-y-1">
            {files.map((f) => (
              <div
                key={`${f.name}:${f.size}`}
                className="flex items-center justify-between gap-2 rounded-cell bg-surface px-3 py-2 text-small"
              >
                <span className="min-w-0 truncate text-ink">{f.name}</span>
                <span className="shrink-0 text-fine text-ink-2">
                  {fileFormat(f.name)} · {formatBytes(f.size)}
                </span>
                <IconButton
                  size="sm"
                  label={S.datasetImport.clearFiles}
                  onClick={() =>
                    setFiles((prev) => prev.filter((x) => x !== f))
                  }
                >
                  <X size={12} />
                </IconButton>
              </div>
            ))}
          </div>
        )}
      </SettingsCard>
      {helpOpen && <DatasetImportHelp onClose={() => setHelpOpen(false)} />}
    </>
  );
}

function HistoryPanel({
  rows,
  loading,
  selectedId,
  onOpen,
}: {
  rows: DatasetImportSummaryRow[];
  loading: boolean;
  selectedId: string | null;
  onOpen: (id: string) => void;
}) {
  return (
    <SettingsCard title={S.datasetImport.historyTitle}>
      {loading ? (
        <Loading>{S.nav.loading}</Loading>
      ) : rows.length === 0 ? (
        <p className="text-small text-ink-2">{S.datasetImport.historyEmpty}</p>
      ) : (
        <div className="space-y-1">
          {rows.map((r) => {
            const fileCount =
              typeof r.summary?.files === "number" ? r.summary.files : 0;
            const recordCount = r.summary?.records_committed ?? 0;
            return (
              <Row
                key={r.id}
                density="list"
                active={selectedId === r.id}
                onClick={() => onOpen(r.id)}
                className="items-start py-2"
              >
                <span className="flex min-w-0 flex-1 flex-col gap-1 whitespace-normal">
                  <span className="flex min-w-0 items-center justify-between gap-2">
                    <span
                      className="min-w-0 truncate text-body text-ink"
                      title={r.name}
                    >
                      {r.name}
                    </span>
                    <Status tone={statusTone(r.status)}>
                      {statusWord(r.status)}
                    </Status>
                  </span>
                  <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-fine text-ink-2">
                    <span className="u-num">{localDateTime(r.created_at)}</span>
                    {r.imported_by_name && <span>{r.imported_by_name}</span>}
                  </span>
                  <span className="u-num truncate text-fine text-ink-2">
                    {S.datasetImport.historyMeta(fileCount, recordCount)}
                  </span>
                </span>
              </Row>
            );
          })}
        </div>
      )}
    </SettingsCard>
  );
}

function MappingStep({
  kbId,
  detail,
  editable,
  templates,
  onChanged,
  onTemplatesChanged,
  templatesLoading,
}: {
  kbId: string;
  detail: DatasetImportDetail;
  editable: boolean;
  templates: DatasetImportTemplate[];
  onChanged: () => void;
  onTemplatesChanged: () => void;
  templatesLoading: boolean;
}) {
  const patchOptions = useMutation({
    mutationFn: (opts: { update_ontology: boolean; update_rules: boolean }) =>
      api.patchDatasetImportMapping(kbId, detail.id, { options: opts }),
    onSuccess: () => {
      toast.success(S.datasetImport.mappingSaved);
      onChanged();
    },
    onError: onErrorToast,
  });
  const [updateOntology, setUpdateOntology] = useState(
    !!detail.options?.update_ontology,
  );
  const [updateRules, setUpdateRules] = useState(
    !!detail.options?.update_rules,
  );
  useEffect(() => {
    setUpdateOntology(!!detail.options?.update_ontology);
    setUpdateRules(!!detail.options?.update_rules);
  }, [detail.options?.update_ontology, detail.options?.update_rules]);
  const optionsDirty =
    updateOntology !== !!detail.options?.update_ontology ||
    updateRules !== !!detail.options?.update_rules;

  return (
    <div className="space-y-6">
      <SettingsCard title={S.datasetImport.filesCount} hint={modeWord(detail.mode)}>
        <div className="space-y-2">
          {detail.files.map((f) => (
            <div
              key={f.id}
              className="flex flex-wrap items-center justify-between gap-2 rounded-cell bg-surface px-3 py-2 text-small"
            >
              <span className="min-w-0 truncate text-ink">{f.filename}</span>
              <span className="flex flex-wrap items-center gap-2">
                <Chip>{f.format}</Chip>
                <span className="text-fine text-ink-2">
                  {formatBytes(f.byte_size)}
                </span>
                <Status tone={fileStatusTone(f.status)}>
                  {fileStatusWord(f.status)}
                </Status>
              </span>
              {f.error && (
                <span className="w-full text-fine text-danger">{f.error}</span>
              )}
            </div>
          ))}
        </div>
      </SettingsCard>
      <SettingsCard
        title={S.datasetImport.optionsTitle}
        action={
          <Button
            size="sm"
            variant="secondary"
            busy={patchOptions.isPending}
            disabled={!editable || !optionsDirty}
            onClick={() =>
              patchOptions.mutate({
                update_ontology: updateOntology,
                update_rules: updateRules,
              })
            }
          >
            {S.datasetImport.saveOptions}
          </Button>
        }
      >
        <div className="space-y-3">
          <Checkbox
            label={S.datasetImport.updateOntology}
            checked={updateOntology}
            disabled={!editable}
            onChange={setUpdateOntology}
          />
          <Checkbox
            label={S.datasetImport.updateRules}
            checked={updateRules}
            disabled={!editable}
            onChange={setUpdateRules}
          />
        </div>
      </SettingsCard>

      <div>
        <h3 className="mb-2 text-title text-ink">{S.datasetImport.resourcesTitle}</h3>
        <div className="space-y-4">
          {detail.resources.map((r) => (
            <ResourceEditor
              key={r.id}
              kbId={kbId}
              importId={detail.id}
              resource={r}
              file={detail.files.find((f) => f.id === r.file_id)}
              editable={editable}
              templates={templates}
              templatesLoading={templatesLoading}
              onChanged={onChanged}
              onTemplatesChanged={onTemplatesChanged}
            />
          ))}
        </div>
      </div>
    </div>
  );
}

function ResourceEditor({
  kbId,
  importId,
  resource,
  file,
  editable,
  templates,
  templatesLoading,
  onChanged,
  onTemplatesChanged,
}: {
  kbId: string;
  importId: string;
  resource: DatasetImportResource;
  file?: DatasetImportFile;
  editable: boolean;
  templates: DatasetImportTemplate[];
  templatesLoading: boolean;
  onChanged: () => void;
  onTemplatesChanged: () => void;
}) {
  const [role, setRole] = useState(resource.role ?? "");
  const [ignored, setIgnored] = useState(resource.ignored);
  const [headerStart, setHeaderStart] = useState(
    String(
      (resource.dialect?.header_start_row as number | undefined) ?? 1,
    ),
  );
  const [dialectText, setDialectText] = useState(pretty(resource.dialect));
  const [schemaText, setSchemaText] = useState(pretty(resource.schema));
  const [mappingText, setMappingText] = useState(pretty(resource.mapping));
  const [templateId, setTemplateId] = useState("");
  const [confirmDrift, setConfirmDrift] = useState(false);
  const [templateDialog, setTemplateDialog] = useState(false);
  const [templateName, setTemplateName] = useState("");
  const [deleteTarget, setDeleteTarget] = useState<DatasetImportTemplate | null>(
    null,
  );
  const syncResource = (next: DatasetImportResource) => {
    const state = resourceEditorState(next);
    setRole(state.role);
    setIgnored(state.ignored);
    setHeaderStart(state.headerStart);
    setDialectText(state.dialectText);
    setSchemaText(state.schemaText);
    setMappingText(state.mappingText);
  };
  const currentState = resourceEditorState(resource);
  const headerStartInvalid =
    !/^\d+$/.test(headerStart.trim()) || Number(headerStart) < 1;
  const dirty =
    role !== currentState.role ||
    ignored !== currentState.ignored ||
    headerStart.trim() !== currentState.headerStart ||
    dialectText !== currentState.dialectText ||
    schemaText !== currentState.schemaText ||
    mappingText !== currentState.mappingText;

  const save = useMutation({
    mutationFn: () => {
      if (headerStartInvalid) throw new Error(S.datasetImport.headerStartInvalid);
      const dialect = parseJsonObject(dialectText, S.datasetImport.dialectJson);
      const schema = parseJsonObject(schemaText, S.datasetImport.schemaJson);
      const mapping = parseJsonObject(mappingText, S.datasetImport.mappingJson);
      dialect.header_start_row = Number(headerStart);
      return api.patchDatasetImportMapping(kbId, importId, {
        resources: [
          {
            resource_id: resource.id,
            ignored,
            role: ignored ? null : role || null,
            header_rows: 1,
            dialect,
            schema,
            mapping,
          },
        ],
      });
    },
    onSuccess: (res) => {
      const updated = res.import.resources.find((r) => r.id === resource.id);
      if (updated) syncResource(updated);
      toast.success(S.datasetImport.mappingSaved);
      onChanged();
    },
    onError: onErrorToast,
  });

  const applyTemplate = useMutation({
    mutationFn: () =>
      api.patchDatasetImportMapping(kbId, importId, {
        resources: [
          {
            resource_id: resource.id,
            template_id: templateId,
            confirm_schema_drift: confirmDrift,
          },
        ],
      }),
    onSuccess: (res) => {
      const updated = res.import.resources.find((r) => r.id === resource.id);
      if (updated) syncResource(updated);
      setConfirmDrift(false);
      toast.success(S.datasetImport.mappingSaved);
      onChanged();
    },
    onError: onErrorToast,
  });

  const saveTemplate = useMutation({
    mutationFn: () => {
      if (headerStartInvalid) throw new Error(S.datasetImport.headerStartInvalid);
      const dialect = parseJsonObject(dialectText, S.datasetImport.dialectJson);
      const schema = parseJsonObject(schemaText, S.datasetImport.schemaJson);
      const mapping = parseJsonObject(mappingText, S.datasetImport.mappingJson);
      dialect.header_start_row = Number(headerStart);
      return api.createDatasetImportTemplate(kbId, {
        name: templateName.trim(),
        mapping: {
          version: 1,
          selector: { role: role || undefined },
          dialect,
          header_rows: 1,
          schema,
          mapping,
        },
      });
    },
    onSuccess: () => {
      toast.success(S.datasetImport.templateSaved);
      setTemplateDialog(false);
      setTemplateName("");
      onTemplatesChanged();
    },
    onError: onErrorToast,
  });

  const deleteTemplate = useMutation({
    mutationFn: (id: string) => api.deleteDatasetImportTemplate(kbId, id),
    onSuccess: (_res, id) => {
      if (templateId === id) setTemplateId("");
      setDeleteTarget(null);
      toast.success(S.datasetImport.templateDeleted);
      onTemplatesChanged();
    },
    onError: (e) => {
      setDeleteTarget(null);
      onErrorToast(e);
    },
  });

  const schemaObject = useMemo(() => {
    try {
      const parsed = JSON.parse(schemaText || "{}");
      return parsed && typeof parsed === "object" && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : null;
    } catch {
      return null;
    }
  }, [schemaText]);
  const fields = useMemo(() => {
    if (schemaObject && Array.isArray(schemaObject.fields)) {
      return schemaObject.fields as Record<string, unknown>[];
    }
    const f = (resource.schema as { fields?: unknown }).fields;
    return Array.isArray(f) ? (f as Record<string, unknown>[]) : [];
  }, [schemaObject, resource.schema]);
  const updateField = (index: number, patch: Record<string, unknown>) => {
    if (!schemaObject) return;
    const current = Array.isArray(schemaObject.fields)
      ? [...(schemaObject.fields as Record<string, unknown>[])]
      : [];
    current[index] = { ...current[index], ...patch };
    setSchemaText(pretty({ ...schemaObject, fields: current }));
  };
  const drift = (resource.mapping?.options as Record<string, unknown> | undefined)
    ?.schema_drift as
    | { headers_sha256?: string; missing?: string[]; new_columns?: string[]; missing_columns?: string[] }
    | undefined;
  const missingCount = drift?.missing?.length ?? drift?.missing_columns?.length ?? 0;
  const newCount = drift?.new_columns?.length ?? 0;
  const sample = resource.sample;
  const headers = sample?.headers ?? [];
  const rows = sample?.raw_rows ?? [];
  const mappedRows = sample?.mapped_rows ?? [];
  const mappedKeys = useMemo(() => {
    const keys: string[] = [];
    for (const row of mappedRows.slice(0, 20)) {
      for (const key of Object.keys(row)) {
        if (!keys.includes(key)) keys.push(key);
      }
    }
    return keys;
  }, [mappedRows]);
  const unmappedHeader = headers
    .map((h, i) => ({ h, i }))
    .find(({ i }) => !fields.some((f) => Number(f.source_index ?? -1) === i));
  const addField = () => {
    if (!schemaObject || !unmappedHeader) return;
    const current = Array.isArray(schemaObject.fields)
      ? [...(schemaObject.fields as Record<string, unknown>[])]
      : [];
    current.push({
      source_index: unmappedHeader.i,
      source_name: unmappedHeader.h,
      target: "",
      type: "string",
      required: false,
      transform: [],
    });
    setSchemaText(pretty({ ...schemaObject, fields: current }));
  };
  const roleOptions = [
    { value: "", label: S.datasetImport.resourceUnassigned },
    ...ROLES.map((r) => ({ value: r, label: r })),
  ];
  const templateOptions = [
    { value: "", label: S.datasetImport.noTemplate },
    ...templates.map((t) => ({ value: t.id, label: t.name })),
  ];

  return (
    <SettingsCard
      title={
        <span className="flex flex-wrap items-center gap-2">
          <span>{file?.filename ?? resource.resource_key}</span>
          {resource.sheet_name && <Chip>{resource.sheet_name}</Chip>}
          {resource.sheet_state && (
            <Status tone={resource.sheet_state === "visible" ? "neutral" : "warn"}>
              {sheetStateWord(resource.sheet_state)}
            </Status>
          )}
          {resource.row_count != null && (
            <Chip>{S.datasetImport.resourceRowsCols(resource.row_count, headers.length)}</Chip>
          )}
          {resource.status && (
            <Status tone={resourceStatusTone(resource.status)}>
              {resourceStatusWord(resource.status)}
            </Status>
          )}
        </span>
      }
      hint={
        <span className="flex flex-wrap items-center gap-1">
          <span className="font-mono">{resource.resource_key}</span>
          {resource.source_path && (
            <span>
              · <span className="font-mono">{resource.source_path}</span>
            </span>
          )}
          {file && (
            <span>
              · {file.format} · {formatBytes(file.byte_size)}
            </span>
          )}
        </span>
      }
      note={
        !ignored && !role ? (
          <span className="text-danger">{S.datasetImport.resourceUnassigned}</span>
        ) : null
      }
      action={
        <Button
          variant="secondary"
          size="sm"
          icon={<Save size={13} />}
          busy={save.isPending}
          disabled={!editable || (!ignored && !role) || !dirty || headerStartInvalid}
          onClick={() => save.mutate()}
        >
          {S.datasetImport.saveMapping}
        </Button>
      }
    >
      <div className="grid gap-4 md:grid-cols-2">
        <Field label={S.datasetImport.role}>
          <Dropdown
            value={role}
            options={roleOptions}
            onChange={setRole}
            placeholder={S.datasetImport.resourceUnassigned}
            disabled={!editable || ignored}
          />
        </Field>
        <div className="flex flex-col gap-3 pt-6">
          <Checkbox
            label={S.datasetImport.ignored}
            checked={ignored}
            disabled={!editable}
            onChange={(checked) => {
              setIgnored(checked);
              if (checked) setRole("");
            }}
          />
          <div className="grid grid-cols-2 gap-2">
            <Field label={S.datasetImport.headerRows}>
              <Input value="1" disabled className="w-full" />
            </Field>
            <Field
              label={S.datasetImport.headerStartRow}
              error={
                headerStartInvalid && editable
                  ? S.datasetImport.headerStartInvalid
                  : undefined
              }
            >
              <Input
                type="number"
                min={1}
                value={headerStart}
                disabled={!editable}
                onChange={(e) => setHeaderStart(e.target.value)}
                className="w-full"
              />
            </Field>
          </div>
        </div>
      </div>

      {drift && (
        <Panel className="mb-4 p-4">
          <div className="mb-1 text-body text-warn">{S.datasetImport.driftTitle}</div>
          <p className="text-small text-ink-2">{S.datasetImport.driftHint}</p>
          <div className="mt-2 flex flex-wrap gap-2">
            {missingCount > 0 && (
              <Chip tone="warn">{S.datasetImport.driftMissing(missingCount)}</Chip>
            )}
            {newCount > 0 && (
              <Chip tone="info">{S.datasetImport.driftNew(newCount)}</Chip>
            )}
            {drift.headers_sha256 && (
              <Chip title={drift.headers_sha256}>
                {drift.headers_sha256.slice(0, 10)}
              </Chip>
            )}
          </div>
        </Panel>
      )}

      <div className="mb-4 grid gap-3 md:grid-cols-[minmax(0,1fr)_auto] md:items-end">
        <Field label={S.datasetImport.template} className="mb-0">
          <Dropdown
            value={templateId}
            options={templateOptions}
            onChange={setTemplateId}
            placeholder={templatesLoading ? S.nav.loading : S.datasetImport.noTemplate}
            disabled={!editable || templatesLoading}
          />
        </Field>
        <div className="flex flex-wrap items-center gap-3">
          <Checkbox
            label={S.datasetImport.confirmDrift}
            checked={confirmDrift}
            disabled={!editable || !templateId}
            onChange={setConfirmDrift}
          />
          <div className="flex items-center gap-2">
            <Button
              size="sm"
              variant="secondary"
              busy={applyTemplate.isPending}
              disabled={!editable || !templateId}
              onClick={() => applyTemplate.mutate()}
            >
              {S.datasetImport.applyTemplate}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              disabled={!editable || headerStartInvalid}
              onClick={() => setTemplateDialog(true)}
            >
              {S.datasetImport.saveTemplate}
            </Button>
          </div>
        </div>
      </div>

      {templates.length > 0 ? (
        <div className="mb-4 flex flex-wrap items-center gap-2">
          {templates.map((t) => (
            <span key={t.id} className="inline-flex items-center gap-1">
              <Chip>{t.name}</Chip>
              <IconButton
                size="sm"
                variant="ghost"
                label={S.datasetImport.deleteTemplate}
                disabled={!editable || deleteTemplate.isPending}
                onClick={() => setDeleteTarget(t)}
              >
                <Trash2 size={14} />
              </IconButton>
            </span>
          ))}
        </div>
      ) : (
        <p className="mb-4 text-fine text-ink-2">{S.datasetImport.templatesEmpty}</p>
      )}

      {(headers.length > 0 || fields.length > 0) && (
        <div className="mb-4">
          <h4 className="mb-2 text-body font-medium text-ink">
            {S.datasetImport.sourceName}
          </h4>
          <Table>
            <THead>
              <Tr>
                <Th>#</Th>
                <Th>{S.datasetImport.sourceName}</Th>
                <Th>{S.datasetImport.target}</Th>
                <Th>{S.datasetImport.type}</Th>
                <Th>{S.datasetImport.required}</Th>
                <Th>{S.datasetImport.transform}</Th>
              </Tr>
            </THead>
            <TBody>
              {fields.length > 0 ? (
                fields.map((f, i) => (
                  <Tr key={i}>
                    <Td className="u-num text-ink-2">{String(f.source_index ?? i)}</Td>
                    <Td>{String(f.source_name ?? "")}</Td>
                    <Td>
                      <Input
                        value={String(f.target ?? "")}
                        disabled={!editable}
                        onChange={(e) => updateField(i, { target: e.target.value })}
                        className="w-full"
                      />
                    </Td>
                    <Td>
                      {editable ? (
                        <Dropdown
                          value={String(f.type ?? "string")}
                          onChange={(v) => updateField(i, { type: v })}
                          options={[
                            "string",
                            "number",
                            "integer",
                            "boolean",
                            "date",
                            "datetime",
                            "json",
                            "string_array",
                          ].map((v) => ({ value: v, label: v }))}
                          size="sm"
                        />
                      ) : (
                        String(f.type ?? "string")
                      )}
                    </Td>
                    <Td>
                      <Checkbox
                        label={<span className="text-fine">{S.datasetImport.required}</span>}
                        checked={!!f.required}
                        disabled={!editable}
                        onChange={(checked) => updateField(i, { required: checked })}
                      />
                    </Td>
                    <Td>
                      <Input
                        key={`${i}:${String(f.source_name ?? "")}:${cellText(f.transform)}`}
                        defaultValue={cellText(f.transform)}
                        disabled={!editable}
                        onBlur={(e) => {
                          const raw = e.target.value.trim();
                          if (!raw) {
                            updateField(i, { transform: [] });
                            return;
                          }
                          try {
                            updateField(i, { transform: JSON.parse(raw) });
                          } catch {
                            toast.error(S.datasetImport.invalidTransform);
                            e.target.value = cellText(f.transform);
                          }
                        }}
                        className="w-full font-mono"
                      />
                    </Td>
                  </Tr>
                ))
              ) : (
                headers.map((h, i) => (
                  <Tr key={i}>
                    <Td className="u-num text-ink-2">{i}</Td>
                    <Td>{h}</Td>
                    <Td />
                    <Td />
                    <Td />
                    <Td />
                  </Tr>
                ))
              )}
            </TBody>
          </Table>
          {editable && unmappedHeader && (
            <div className="mt-2">
              <Button
                size="sm"
                variant="secondary"
                onClick={addField}
              >
                {S.datasetImport.addField}
              </Button>
            </div>
          )}
        </div>
      )}

      {sample && (headers.length > 0 || rows.length > 0) && (
        <div className="mb-4">
          <h4 className="mb-2 text-body font-medium text-ink">
            {S.datasetImport.rawPreviewTitle}
          </h4>
          {rows.length === 0 ? (
            <p className="text-small text-ink-2">{S.datasetImport.sampleEmpty}</p>
          ) : (
            <Table>
              <THead>
                <Tr>
                  {headers.map((h, i) => (
                    <Th key={i}>{h}</Th>
                  ))}
                </Tr>
              </THead>
              <TBody>
                {rows.slice(0, 20).map((row, ri) => (
                  <Tr key={ri}>
                    {(Array.isArray(row) ? row : []).map((cell, ci) => (
                      <Td key={ci} className="max-w-56 truncate">
                        {cellText(cell)}
                      </Td>
                    ))}
                  </Tr>
                ))}
              </TBody>
            </Table>
          )}
        </div>
      )}

      {sample && fields.length > 0 && (
        <div className="mb-4">
          <h4 className="mb-2 text-body font-medium text-ink">
            {S.datasetImport.mappedPreviewTitle}
          </h4>
          {mappedRows.length === 0 || mappedKeys.length === 0 ? (
            <p className="text-small text-ink-2">{S.datasetImport.mappedRowsEmpty}</p>
          ) : (
            <Table>
              <THead>
                <Tr>
                  {mappedKeys.map((key) => (
                    <Th key={key}>{key}</Th>
                  ))}
                </Tr>
              </THead>
              <TBody>
                {mappedRows.slice(0, 20).map((row, ri) => (
                  <Tr key={ri}>
                    {mappedKeys.map((key) => (
                      <Td key={key} className="max-w-56 truncate">
                        {cellText(row[key])}
                      </Td>
                    ))}
                  </Tr>
                ))}
              </TBody>
            </Table>
          )}
        </div>
      )}

      <div className="grid gap-4 lg:grid-cols-3">
        <Field label={S.datasetImport.dialectJson}>
          <Textarea
            rows={4}
            value={dialectText}
            disabled={!editable}
            onChange={(e) => setDialectText(e.target.value)}
            className="w-full font-mono text-small"
          />
        </Field>
        <Field label={S.datasetImport.schemaJson}>
          <Textarea
            rows={4}
            value={schemaText}
            disabled={!editable}
            onChange={(e) => setSchemaText(e.target.value)}
            className="w-full font-mono text-small"
          />
        </Field>
        <Field label={S.datasetImport.mappingJson}>
          <Textarea
            rows={4}
            value={mappingText}
            disabled={!editable}
            onChange={(e) => setMappingText(e.target.value)}
            className="w-full font-mono text-small"
          />
        </Field>
      </div>

      {templateDialog && (
        <Dialog
          open
          onOpenChange={(o) => {
            if (!o) setTemplateDialog(false);
          }}
          title={S.datasetImport.saveTemplate}
          description={S.datasetImport.templateSaveHint}
          closeLabel={S.datasetImport.close}
          width="sm"
          footer={
            <>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => setTemplateDialog(false)}
              >
                {S.datasetImport.dialogCancel}
              </Button>
              <Button
                variant="primary"
                size="sm"
                busy={saveTemplate.isPending}
                disabled={!templateName.trim()}
                onClick={() => saveTemplate.mutate()}
              >
                {saveTemplate.isPending
                  ? S.datasetImport.saving
                  : S.datasetImport.save}
              </Button>
            </>
          }
        >
          <Field label={S.datasetImport.templateName}>
            <Input
              value={templateName}
              onChange={(e) => setTemplateName(e.target.value)}
              maxLength={80}
              className="w-full"
            />
          </Field>
        </Dialog>
      )}
      {deleteTarget && (
        <DangerConfirm
          title={S.datasetImport.deleteTemplate}
          hint={S.datasetImport.deleteTemplateHint(deleteTarget.name)}
          confirmLabel={S.datasetImport.deleteTemplateConfirm}
          cancelLabel={S.datasetImport.dialogCancel}
          busy={deleteTemplate.isPending}
          onConfirm={() => deleteTemplate.mutate(deleteTarget.id)}
          onCancel={() => setDeleteTarget(null)}
        />
      )}
    </SettingsCard>
  );
}

function CorrectionForm({ raw, onCorrect }: {
  raw: unknown;
  onCorrect: (value: FactCorrection) => void;
}) {
  const [reason, setReason] = useState("");
  const source = raw as FactCorrection | null;
  if (!source?.previous_import_id || !source.new_sha256) return null;
  return (
    <details className="mt-2 min-w-64">
      <summary className="cursor-pointer text-ink">{S.datasetImport.correctSource}</summary>
      <div className="mt-2 space-y-2 break-all whitespace-normal">
        <p>{source.record_type} · {source.record_key}</p>
        <p>{S.datasetImport.previousSource} · {source.previous_import_id}</p>
        <p className="font-mono text-fine">{source.previous_sha256} → {source.new_sha256}</p>
        <p>{S.datasetImport.correctionHint}</p>
        <Input placeholder={S.datasetImport.correctionReason} maxLength={2000}
          value={reason} onChange={e => setReason(e.target.value)} />
        <Button size="sm" disabled={!reason.trim()}
          onClick={() => onCorrect({ ...source, reason: reason.trim() })}>
          {S.datasetImport.previewCorrection}
        </Button>
      </div>
    </details>
  );
}

function PreviewStep({
  onCorrect,
  kbId,
  detail,
}: {
  kbId: string;
  detail: DatasetImportDetail;
  onCorrect?: (value: FactCorrection) => void;
}) {
  const validation = detail.validation;
  const [severity, setSeverity] = useState("");
  const [code, setCode] = useState("");
  const [resourceId, setResourceId] = useState("");
  const [page, setPage] = useState(0);
  const per = 20;
  useEffect(() => {
    setPage(0);
  }, [severity, code, resourceId]);
  const issuesQ = useQuery({
    queryKey: [
      "dataset-import-issues",
      kbId,
      detail.id,
      detail.mapping_sha,
      { severity, code, resource_id: resourceId, page, per },
    ],
    queryFn: () =>
      api.datasetImportIssues(kbId, detail.id, {
        severity: severity || undefined,
        code: code || undefined,
        resource_id: resourceId || undefined,
        page,
        per,
      }),
    enabled: !!validation,
  });
  if (!validation) {
    return (
      <Panel className="p-6 text-body text-ink-2">
        {S.datasetImport.previewFailed}
      </Panel>
    );
  }
  const summary = validation.summary as Record<string, unknown>;
  const expected = (summary.expected ?? detail.summary.expected ?? {}) as Record<
    string,
    number
  >;
  const ontology = validation.diff.ontology ?? {};
  const classRows = ontology.classes ?? [];
  const relationRows = ontology.relations ?? [];
  const attributeRows = ontology.attributes ?? [];
  const entityDiff = validation.diff.entities;
  const rules = validation.rules ?? [];
  const resourceOptions = [
    { value: "", label: S.datasetImport.allResources },
    ...detail.resources.map((r) => ({
      value: r.id,
      label: `${detail.files.find((f) => f.id === r.file_id)?.filename ?? ""} · ${r.resource_key}`,
    })),
  ];
  return (
    <div className="space-y-6">
      <SettingsCard
        title={
          <span className="flex flex-wrap items-center gap-2">
            <span>{S.datasetImport.previewTitle}</span>
            <Status tone={validation.valid ? "success" : "danger"}>
              {validation.valid ? S.datasetImport.valid : S.datasetImport.invalid}
            </Status>
          </span>
        }
      >
        <div className="grid grid-cols-2 gap-4 md:grid-cols-4">
          {[
            [S.datasetImport.filesCount, detail.files.length],
            [S.datasetImport.resourcesCount, detail.resources.length],
            [S.datasetImport.ignoredResources, Number(summary.ignored_resources ?? 0)],
            [S.datasetImport.rowsRead, Number(summary.rows_read ?? 0)],
            [S.datasetImport.recordsCommitted, Number(summary.records_committed ?? 0)],
            [S.datasetImport.recordsSkipped, Number(summary.records_duplicate_skipped ?? 0)],
            [
              S.datasetImport.entitiesNew,
              Number((summary.entities as Record<string, unknown> | undefined)?.new ?? 0),
            ],
            [
              S.datasetImport.entitiesExisting,
              Number((summary.entities as Record<string, unknown> | undefined)?.existing ?? 0),
            ],
            [
              S.datasetImport.relationFacts,
              Number((summary.relation_facts as Record<string, unknown> | undefined)?.create ?? 0),
            ],
            [
              S.datasetImport.attributeFacts,
              Number((summary.attribute_facts as Record<string, unknown> | undefined)?.create ?? 0),
            ],
            [
              S.datasetImport.rulesCreate,
              Number((summary.rules as Record<string, unknown> | undefined)?.create ?? 0),
            ],
            [S.datasetImport.typedStatements, expected.typed_statements ?? 0],
            [S.datasetImport.openStatements, expected.open_statements ?? 0],
            [S.datasetImport.ruleMatches, expected.rule_matches ?? 0],
          ].map(([label, value]) => (
            <div key={String(label)}>
              <div className="text-fine text-ink-2">{label}</div>
              <div className="u-num text-title text-ink">{value}</div>
            </div>
          ))}
        </div>
        <div className="mt-4 flex flex-wrap gap-2">
          <Chip tone={validation.issue_summary.by_severity.error ? "danger" : "success"}>
            {S.datasetImport.errorSeverity} {validation.issue_summary.by_severity.error}
          </Chip>
          <Chip tone="warn">
            {S.datasetImport.warningSeverity} {validation.issue_summary.by_severity.warning}
          </Chip>
          <Chip tone="info">
            {S.datasetImport.infoSeverity} {validation.issue_summary.by_severity.info}
          </Chip>
        </div>
      </SettingsCard>

      <SettingsCard title={S.datasetImport.ontologyDiff}>
        <div className="grid gap-4 lg:grid-cols-3">
          {([
            { label: S.datasetImport.classes, rows: classRows },
            { label: S.datasetImport.relations, rows: relationRows },
            { label: S.datasetImport.attributes, rows: attributeRows },
          ] as {
            label: string;
            rows: { key: string; label: string; action: string; existing_id: string | null }[];
          }[]).map(({ label, rows }) => (
            <div key={label} className="min-w-0">
              <h4 className="mb-2 text-body font-medium text-ink">{label}</h4>
              <Table>
                <THead>
                  <Tr>
                    <Th>{S.datasetImport.colName}</Th>
                    <Th>{S.datasetImport.action}</Th>
                  </Tr>
                </THead>
                <TBody>
                  {rows.map((row) => (
                    <Tr key={`${row.key}:${row.action}`}>
                      <Td>
                        <span className="text-ink">{row.label}</span>
                        <span className="ml-1 font-mono text-fine text-ink-2">
                          {row.key}
                        </span>
                      </Td>
                      <Td>{actionLabel(row.action)}</Td>
                    </Tr>
                  ))}
                </TBody>
              </Table>
            </div>
          ))}
        </div>
      </SettingsCard>

      <div className="grid gap-6 lg:grid-cols-2">
        <SettingsCard title={S.datasetImport.entitiesDiff}>
          <div className="mb-3 flex flex-wrap gap-2">
            <Chip tone="success">
              {S.datasetImport.new} {entityDiff?.new ?? 0}
            </Chip>
            <Chip>{S.datasetImport.existing} {entityDiff?.existing ?? 0}</Chip>
            <Chip tone="info">
              {S.datasetImport.retyped} {entityDiff?.retyped ?? 0}
            </Chip>
          </div>
          <Table>
            <THead>
              <Tr>
                <Th>{S.datasetImport.colName}</Th>
                <Th>{S.datasetImport.type}</Th>
                <Th>{S.datasetImport.action}</Th>
              </Tr>
            </THead>
            <TBody>
              {(entityDiff?.samples ?? []).slice(0, 20).map((e, i) => (
                <Tr key={`${e.record_key}:${i}`}>
                  <Td>
                    <span className="text-ink">{e.name}</span>
                    <span className="ml-1 font-mono text-fine text-ink-2">
                      {e.record_key}
                    </span>
                  </Td>
                  <Td>{e.type_key}</Td>
                  <Td>{actionLabel(e.action)}</Td>
                </Tr>
              ))}
            </TBody>
          </Table>
        </SettingsCard>

        <SettingsCard title={S.datasetImport.rulesDiff}>
          <Table>
            <THead>
              <Tr>
                <Th>{S.datasetImport.colName}</Th>
                <Th>{S.datasetImport.action}</Th>
                <Th className="text-right">{S.datasetImport.expectedMatches}</Th>
                <Th className="text-right">{S.datasetImport.capped}</Th>
              </Tr>
            </THead>
            <TBody>
              {rules.map((r, i) => (
                <Tr key={`${r.name}:${i}`}>
                  <Td>
                    <span className="text-ink">{r.name}</span>
                    {r.rule_key && (
                      <span className="ml-1 font-mono text-fine text-ink-2">
                        {r.rule_key}
                      </span>
                    )}
                  </Td>
                  <Td>{actionLabel(r.action)}</Td>
                  <Td className="u-num text-right">{r.expected_matches}</Td>
                  <Td className="u-num text-right">{r.capped}</Td>
                </Tr>
              ))}
            </TBody>
          </Table>
        </SettingsCard>
      </div>

      <SettingsCard
        title={S.datasetImport.issuesTitle}
        action={
          validation.issue_summary.report_sha256 ? (
            <div className="flex items-center gap-2">
              <a
                className={buttonLike("secondary", "sm")}
                href={api.datasetImportIssueDownloadUrl(kbId, detail.id, "jsonl")}
              >
                <Download size={12} />
                {S.datasetImport.downloadJsonl}
              </a>
              <a
                className={buttonLike("secondary", "sm")}
                href={api.datasetImportIssueDownloadUrl(kbId, detail.id, "csv")}
              >
                <Download size={12} />
                {S.datasetImport.downloadCsv}
              </a>
            </div>
          ) : null
        }
      >
        <div className="mb-4 flex flex-wrap items-center gap-2">
          <Input
            icon={<Search size={13} />}
            className="w-64"
            value={code}
            onChange={(e) => setCode(e.target.value)}
            placeholder={S.datasetImport.allCodes}
          />
          <Dropdown
            className="w-40"
            value={severity}
            options={[
              { value: "", label: S.datasetImport.allSeverities },
              { value: "error", label: S.datasetImport.errorSeverity },
              { value: "warning", label: S.datasetImport.warningSeverity },
              { value: "info", label: S.datasetImport.infoSeverity },
            ]}
            onChange={setSeverity}
          />
          <Dropdown
            className="w-64"
            value={resourceId}
            options={resourceOptions}
            onChange={setResourceId}
          />
        </div>
        {issuesQ.isError ? (
          <p className="text-small text-danger">
            {(issuesQ.error as Error).message}
          </p>
        ) : (issuesQ.data?.issues.length ?? 0) === 0 && !issuesQ.isPending ? (
          <p className="text-small text-ink-2">{S.datasetImport.issuesEmpty}</p>
        ) : (
          <>
            <Table>
              <THead>
                <Tr>
                  <Th>{S.datasetImport.severity}</Th>
                  <Th>{S.datasetImport.codeFilter}</Th>
                  <Th>{S.datasetImport.issueSource}</Th>
                  <Th>{S.datasetImport.issueMessage}</Th>
                  <Th>{S.datasetImport.issueRaw}</Th>
                </Tr>
              </THead>
              <TBody>
                {(issuesQ.data?.issues ?? []).map((issue: DatasetImportIssue) => (
                  <Tr key={issue.id}>
                    <Td>
                      <Status
                        tone={
                          issue.severity === "error"
                            ? "danger"
                            : issue.severity === "warning"
                              ? "warn"
                              : "info"
                        }
                      >
                        {issue.severity === "error"
                          ? S.datasetImport.errorSeverity
                          : issue.severity === "warning"
                            ? S.datasetImport.warningSeverity
                            : S.datasetImport.infoSeverity}
                      </Status>
                    </Td>
                    <Td className="font-mono text-fine">{issue.code}</Td>
                    <Td className="text-fine text-ink-2">
                      {issue.filename ?? ""}
                      {issue.resource_key ? ` · ${issue.resource_key}` : ""}
                      {issue.row_number != null ? ` · #${issue.row_number}` : ""}
                      {issue.column_name ? ` · ${issue.column_name}` : ""}
                    </Td>
                    <Td>
                      {issue.message}
                      {onCorrect && issue.code === "record_key_conflict" && (
                        <CorrectionForm raw={issue.raw} onCorrect={onCorrect} />
                      )}
                    </Td>
                    <Td className="max-w-56 truncate font-mono text-fine text-ink-2">
                      {cellText(issue.raw)}
                    </Td>
                  </Tr>
                ))}
              </TBody>
            </Table>
            <Pager
              total={issuesQ.data?.total ?? 0}
              pageSize={per}
              page={page}
              onPage={setPage}
            />
          </>
        )}
      </SettingsCard>
    </div>
  );
}

function ProgressStep({ kbId, detail }: { kbId: string; detail: DatasetImportDetail }) {
  const files = useMemo(
    () => new Map(detail.files.map((f) => [f.id, f])),
    [detail.files],
  );
  return (
    <div className="space-y-6">
      <SettingsCard title={S.datasetImport.progressTitle}>
        <div className="grid gap-4 md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_minmax(0,1.4fr)]">
          <div>
            <div className="text-fine text-ink-2">{S.datasetImport.colStatus}</div>
            <Status
              tone={statusTone(detail.status)}
              pulse={["queued", "running"].includes(detail.status)}
            >
              {statusWord(detail.status)}
            </Status>
          </div>
          <div>
            <div className="text-fine text-ink-2">{S.datasetImport.stage}</div>
            <div className="text-body text-ink">
              {stageWord(detail.stage) || "—"}
            </div>
          </div>
          <div>
            <div className="text-fine text-ink-2">{S.datasetImport.source}</div>
            <div className="break-all font-mono text-fine text-ink-2">
              {detail.source_id ?? "—"}
            </div>
          </div>
        </div>
        {detail.error && (
          <p className="mt-4 break-words text-small text-danger">
            {S.datasetImport.errorLabel}: {detail.error}
          </p>
        )}
        {detail.status === "completed" && (
          <>
            <div className="mt-4 grid grid-cols-2 gap-4 md:grid-cols-4">
              {[
                [S.datasetImport.recordsCommitted, detail.summary.records_committed ?? 0],
                [S.datasetImport.typedStatements, detail.summary.expected?.typed_statements ?? 0],
                [S.datasetImport.ruleMatches, detail.summary.expected?.rule_matches ?? 0],
                [S.datasetImport.skippedLabel, detail.summary.records_duplicate_skipped ?? 0],
              ].map(([label, value]) => (
                <div key={String(label)}>
                  <div className="text-fine text-ink-2">{label}</div>
                  <div className="u-num text-title text-ink">{value}</div>
                </div>
              ))}
            </div>
            <div className="mt-4 flex flex-wrap gap-2">
              <Link
                to="/kb/$kbId/graph"
                params={{ kbId }}
                className={buttonLike("secondary", "sm")}
              >
                {S.datasetImport.openGraph}
              </Link>
              <Link
                to="/kb/$kbId/ontology"
                params={{ kbId }}
                className={buttonLike("secondary", "sm")}
              >
                {S.datasetImport.openOntology}
              </Link>
              <Link
                to="/kb/$kbId/ontology"
                params={{ kbId }}
                search={{ panel: "rules" }}
                className={buttonLike("secondary", "sm")}
              >
                {S.datasetImport.openRules}
              </Link>
              {detail.source_id && (
                <Link
                  to="/kb/$kbId/library"
                  params={{ kbId }}
                  search={{ src: detail.source_id }}
                  className={buttonLike("secondary", "sm")}
                >
                  {S.datasetImport.openLibrary}
                </Link>
              )}
            </div>
          </>
        )}
      </SettingsCard>

      <SettingsCard title={S.datasetImport.resourcesTitle}>
        <Table>
          <THead>
            <Tr>
              <Th>{S.datasetImport.resourceFilter}</Th>
              <Th>{S.datasetImport.colStatus}</Th>
              <Th>{S.datasetImport.checkpoint}</Th>
              <Th className="text-right">{S.datasetImport.committedLabel}</Th>
              <Th className="text-right">{S.datasetImport.skippedLabel}</Th>
            </Tr>
          </THead>
          <TBody>
            {detail.resources.map((r) => {
              const cp = r.checkpoint ?? {};
              const stats = r.stats ?? {};
              return (
                <Tr key={r.id}>
                  <Td>
                    <div className="text-ink">
                      {files.get(r.file_id)?.filename ?? ""}
                    </div>
                    <div className="font-mono text-fine text-ink-2">
                      {r.resource_key}
                    </div>
                  </Td>
                  <Td>
                    <Status tone={resourceStatusTone(r.status)}>
                      {resourceStatusWord(r.status)}
                    </Status>
                  </Td>
                  <Td className="font-mono text-fine text-ink-2">
                    {cp.batch_index != null
                      ? S.datasetImport.batchLabel(Number(cp.batch_index) + 1)
                      : "—"}
                  </Td>
                  <Td className="u-num text-right">
                    {String(stats.records_committed ?? 0)}
                  </Td>
                  <Td className="u-num text-right">
                    {String(stats.records_duplicate_skipped ?? 0)}
                  </Td>
                </Tr>
              );
            })}
          </TBody>
        </Table>
      </SettingsCard>
    </div>
  );
}
