import { ReviewPackage } from "./ReviewPackage";
import { useState } from "react";
import { S } from "../i18n";
import { Button, Dropdown, Input } from "../ui";
import { Dialog } from "../ui/dialog";
import { Field } from "../ui/field";
import type { Workspace } from "../virtualProfiles";

const w = S.virtual;
const blank = {
  label: "",
  choices: "",
  factor: "",
  source: "",
  target: "",
  unit: "",
  target_unit: "",
  kind: "integer",
  sample: "missing",
};
const kinds = [
  { value: "integer", label: w.integer },
  { value: "decimal", label: w.decimal },
  { value: "boolean", label: w.boolean },
  { value: "enum", label: w.enum },
];
const samples: Record<string, [string, string][]> = {
  integer: [
    ["zero", "0"],
    ["low", "5"],
    ["high", "30"],
  ],
  decimal: [
    ["zero", "0"],
    ["tenth", "0.1"],
    ["half", "0.5"],
    ["fraction", "2.75"],
  ],
  boolean: [
    ["yes", w.boolTrue],
    ["no", w.boolFalse],
  ],
  enum: [
    ["idle", w.idle],
    ["running", w.running],
    ["fault", w.fault],
  ],
};
const conversions = new Map([
  ["h", "min"],
  ["min", "s"],
  ["kg", "g"],
  ["g", "mg"],
  ["l", "ml"],
  ["m", "cm"],
]);
const keyPattern = /^[a-z][a-z0-9_]{0,63}$/;

export function VirtualTemplateDialog({
  kb,
  catalog,
  limit,
  busy,
  close,
  save,
}: {
  kb: string;
  limit: number;
  catalog: Workspace["catalog"];
  busy: boolean;
  close: () => void;
  save: (payload: object) => void;
}) {
  const [scenarioLabel, setScenarioLabel] = useState("");
  const [purposeLabel, setPurposeLabel] = useState("");
  const [linked, setLinked] = useState(false);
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
  const values = (text: string) =>
    text
      .split(",")
      .map((x) => x.trim())
      .filter(Boolean);
  const validChoices = (row: typeof blank) => {
    const options = values(row.choices);
    return (
      /^enum_[a-z][a-z0-9_]{0,26}$/.test(row.unit) &&
      options.length >= 2 &&
      options.length <= 64 &&
      new Set(options).size === options.length &&
      options.every((k) => keyPattern.test(k) && k !== "missing") &&
      (row.sample === "missing" || options.includes(row.sample))
    );
  };
  const ready =
    fields.length <= limit &&
    versioned &&
    !existing &&
    !repeated &&
    keyPattern.test(domain) &&
    keyPattern.test(purpose) &&
    fields.every(
      (f) =>
        [f.source, f.target, f.unit].every((k) => keyPattern.test(k)) &&
        f.unit.length <= 32 &&
        (f.kind !== "enum" ||
          (f.unit === "state_v1"
            ? samples.enum.some(([v]) => v === f.sample) ||
              f.sample === "missing"
            : validChoices(f))) &&
        (!f.factor ||
          (/^[1-9][0-9]{0,5}$/.test(f.factor) &&
            keyPattern.test(f.target_unit) &&
            f.target_unit !== f.unit &&
            conversions.get(f.unit) !== f.target_unit)),
    );
  const update = (index: number, key: keyof typeof blank, value: string) =>
    setFields((rows) =>
      rows.map((r, i) => {
        if (i !== index) return r;
        if (key === "kind")
          return {
            ...r,
            kind: value,
            choices: "",
            factor: "",
            sample: "missing",
            unit:
              value === "boolean" ? "bool" : value === "enum" ? "state_v1" : "",
            target_unit: "",
          };
        if (key === "unit")
          return {
            ...r,
            unit: value,
            target_unit: "",
            factor: "",
            sample: r.kind === "enum" ? "missing" : r.sample,
          };
        if (key === "choices")
          return { ...r, choices: value, sample: "missing" };
        return { ...r, [key]: value };
      }),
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
            save({
              command: "define",
              scenario,
              domain,
              purpose,
              display: {
                scenario: scenarioLabel.trim() || undefined,
                purpose: purposeLabel.trim() || undefined,
              },
              fields: fields.map((f) => ({
                source: f.source,
                target: f.target,
                unit: f.unit,
                kind: f.kind,
                sample: f.sample,
                label: f.label.trim() || undefined,
                choices:
                  f.kind === "enum" && f.unit !== "state_v1"
                    ? values(f.choices)
                    : undefined,
                factor: f.factor ? Number(f.factor) : undefined,
                target_unit: f.target_unit || f.unit,
              })),
            })
          }
        >
          {w.saveTemplate}
        </Button>
      }
    >
      <div className="max-h-[60vh] overflow-y-auto pr-2">
        <ReviewPackage
          kb={kb}
          apply={(rows) => {
            setFields(rows.map((row) => ({ ...blank, ...row })));
            setLinked(true);
          }}
        />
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
        <div className="grid gap-x-3 sm:grid-cols-2">
          <Field label={w.scenarioLabel}>
            <Input
              maxLength={80}
              value={scenarioLabel}
              onChange={(e) => setScenarioLabel(e.target.value)}
            />
          </Field>
          <Field label={w.purposeLabel}>
            <Input
              maxLength={80}
              value={purposeLabel}
              onChange={(e) => setPurposeLabel(e.target.value)}
            />
          </Field>
        </div>
        {fields.map((row, i) => (
          <div
            key={i}
            className="grid grid-cols-2 sm:grid-cols-3 gap-x-3 border-t border-line pt-3"
          >
            <Field label={w.sourceKey}>
              <Input
                maxLength={64}
                readOnly={linked}
                value={row.source}
                placeholder="duration"
                onChange={(e) => update(i, "source", e.target.value)}
              />
            </Field>
            <Field label={w.targetKey}>
              <Input
                maxLength={64}
                readOnly={linked}
                value={row.target}
                placeholder="elapsed"
                onChange={(e) => update(i, "target", e.target.value)}
              />
            </Field>
            <Field label={w.fieldType}>
              <Dropdown
                className="w-full"
                disabled={linked}
                options={kinds}
                value={row.kind}
                onChange={(v) => update(i, "kind", v)}
              />
            </Field>
            <Field label={w.fieldLabel}>
              <Input
                maxLength={80}
                value={row.label}
                onChange={(e) => update(i, "label", e.target.value)}
              />
            </Field>
            <Field label={w.unitKey}>
              <Input
                maxLength={32}
                readOnly={
                  row.kind === "boolean" ||
                  (row.kind === "enum" && row.unit === "state_v1")
                }
                value={row.unit}
                placeholder="min"
                onChange={(e) => update(i, "unit", e.target.value)}
              />
            </Field>
            <Field label={w.ruleUnit}>
              {row.factor ? (
                <Input
                  maxLength={32}
                  value={row.target_unit}
                  onChange={(e) => update(i, "target_unit", e.target.value)}
                />
              ) : conversions.has(row.unit) ? (
                <Dropdown
                  className="w-full"
                  value={row.target_unit || row.unit}
                  options={[
                    { value: row.unit, label: row.unit },
                    {
                      value: conversions.get(row.unit)!,
                      label: conversions.get(row.unit)!,
                    },
                  ]}
                  onChange={(v) => update(i, "target_unit", v)}
                />
              ) : (
                <Input readOnly value={row.unit} placeholder="—" />
              )}
            </Field>
            {row.kind === "enum" && row.unit !== "state_v1" && (
              <Field label={w.choicesLabel}>
                <Input
                  placeholder="ready,locked,standby"
                  value={row.choices}
                  onChange={(e) => update(i, "choices", e.target.value)}
                />
              </Field>
            )}
            {row.kind === "enum" && (
              <Button
                size="sm"
                onClick={() =>
                  setFields(
                    fields.map((f, j) =>
                      i === j
                        ? {
                            ...f,
                            unit:
                              f.unit === "state_v1" ? "enum_mode" : "state_v1",
                            choices: "",
                            sample: "missing",
                          }
                        : f,
                    ),
                  )
                }
              >
                {row.unit === "state_v1" ? w.customEnum : w.defaultEnum}
              </Button>
            )}
            {(row.kind === "decimal" || row.kind === "integer") && (
              <Field label={w.scaleLabel}>
                <Input
                  maxLength={6}
                  inputMode="numeric"
                  value={row.factor}
                  placeholder="×"
                  onChange={(e) =>
                    setFields(
                      fields.map((f, j) =>
                        i === j
                          ? {
                              ...f,
                              factor: e.target.value,
                              target_unit: e.target.value ? f.target_unit : "",
                            }
                          : f,
                      ),
                    )
                  }
                />
              </Field>
            )}
            <Field label={w.sample}>
              <Dropdown
                className="w-full"
                options={[
                  { value: "missing", label: w.sampleMissing },
                  ...(row.kind === "enum" && row.unit !== "state_v1"
                    ? Array.from(new Set(values(row.choices)))
                        .filter((v) => v !== "missing")
                        .map((v) => [v, v])
                    : samples[row.kind]
                  ).map(([value, label]) => ({
                    value,
                    label,
                  })),
                ]}
                value={row.sample}
                onChange={(value) => update(i, "sample", value)}
              />
            </Field>
            {!linked && fields.length > 1 && (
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
            disabled={linked || fields.length >= limit}
            onClick={() => setFields([...fields, blank])}
          >
            {w.addField}
          </Button>
          <span className="text-fine text-ink-2">
            {fields.length} / {limit}
          </span>
        </div>
        {versioned && (
          <p className="mt-3 break-all text-small text-ink-2">
            {w.ruleScope} · virtual:{scenario}
          </p>
        )}
      </div>
    </Dialog>
  );
}
