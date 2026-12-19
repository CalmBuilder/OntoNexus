import { useState } from "react";
import { S } from "../i18n";
import { Button, Dropdown, Input } from "../ui";
import { Dialog } from "../ui/dialog";
import { Field } from "../ui/field";
import type { Workspace } from "../virtualProfiles";

const w = S.virtual;
const blank = { source: "", target: "", unit: "", sample: "missing" };
const samples = [
  { value: "missing", label: w.sampleMissing },
  { value: "zero", label: "0" },
  { value: "low", label: "5" },
  { value: "high", label: "30" },
];
const keyPattern = /^[a-z][a-z0-9_]{0,63}$/;

export function VirtualTemplateDialog({
  catalog,
  busy,
  close,
  save,
}: {
  catalog: Workspace["catalog"];
  busy: boolean;
  close: () => void;
  save: (payload: object) => void;
}) {
  const [scenario, setScenario] = useState("");
  const [domain, setDomain] = useState("");
  const [purpose, setPurpose] = useState("");
  const [fields, setFields] = useState([blank]);
  const existing = catalog.some((c) => c.scenario === scenario);
  const duplicate = (key: "source" | "target") => {
    const keys = fields.map((f) => f[key]).filter(Boolean);
    return new Set(keys).size !== keys.length;
  };
  const repeated = duplicate("source") || duplicate("target");
  const versioned =
    keyPattern.test(scenario) && /_v[1-9][0-9]*$/.test(scenario);
  const ready =
    versioned &&
    !existing &&
    !repeated &&
    keyPattern.test(domain) &&
    keyPattern.test(purpose) &&
    fields.every(
      (f) =>
        [f.source, f.target, f.unit].every((k) => keyPattern.test(k)) &&
        f.unit.length <= 32,
    );
  const update = (index: number, key: keyof typeof blank, value: string) =>
    setFields((rows) =>
      rows.map((r, i) => (index === i ? { ...r, [key]: value } : r)),
    );
  return (
    <Dialog
      open
      width="lg"
      title={w.define}
      description={w.templateNote}
      closeLabel={w.close}
      onOpenChange={close}
      footer={
        <Button
          variant="primary"
          busy={busy}
          disabled={!ready}
          onClick={() =>
            save({ command: "define", scenario, domain, purpose, fields })
          }
        >
          {w.saveTemplate}
        </Button>
      }
    >
      <div className="grid gap-x-3 sm:grid-cols-3">
        <Field
          label={w.scenarioKey}
          error={
            existing
              ? w.versionUsed
              : scenario && !versioned
                ? w.versionHint
                : undefined
          }
        >
          <Input
            maxLength={64}
            value={scenario}
            placeholder="movement_v1"
            onChange={(e) => setScenario(e.target.value)}
          />
        </Field>
        <Field label={w.domainKey}>
          <Input
            maxLength={64}
            value={domain}
            placeholder="care"
            onChange={(e) => setDomain(e.target.value)}
          />
        </Field>
        <Field label={w.purposeKey}>
          <Input
            maxLength={64}
            value={purpose}
            placeholder="activity"
            onChange={(e) => setPurpose(e.target.value)}
          />
        </Field>
      </div>
      {fields.map((row, i) => (
        <div
          key={i}
          className="grid grid-cols-2 sm:grid-cols-4 gap-x-3 border-t border-line pt-3"
        >
          <Field label={w.sourceKey}>
            <Input
              maxLength={64}
              value={row.source}
              placeholder="duration"
              onChange={(e) => update(i, "source", e.target.value)}
            />
          </Field>
          <Field label={w.targetKey}>
            <Input
              maxLength={64}
              value={row.target}
              placeholder="walk_minutes"
              onChange={(e) => update(i, "target", e.target.value)}
            />
          </Field>
          <Field label={w.unitKey}>
            <Input
              maxLength={32}
              value={row.unit}
              placeholder="min"
              onChange={(e) => update(i, "unit", e.target.value)}
            />
          </Field>
          <Field label={w.sample}>
            <Dropdown
              className="w-full"
              options={samples}
              value={row.sample}
              onChange={(value) => update(i, "sample", value)}
            />
          </Field>
          {fields.length > 1 && (
            <div className="col-span-full flex justify-end mb-2">
              <Button
                size="sm"
                onClick={() => setFields(fields.filter((_, j) => i !== j))}
              >
                {w.removeField}
              </Button>
            </div>
          )}
        </div>
      ))}
      {repeated && <p className="text-small text-danger">{w.duplicateKey}</p>}
      <div className="flex items-center gap-3">
        <Button
          size="sm"
          disabled={fields.length >= 16}
          onClick={() => setFields([...fields, blank])}
        >
          {w.addField}
        </Button>
        <span className="text-fine text-ink-2">{fields.length} / 16</span>
      </div>
      {versioned && (
        <p className="mt-3 break-all text-small text-ink-2">
          {w.ruleScope} · virtual:{scenario}
        </p>
      )}
    </Dialog>
  );
}
