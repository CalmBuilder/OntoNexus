import { useState } from "react";
import { Copy, Download } from "lucide-react";
import { S } from "../i18n";
import { copyAndSay } from "../clipboard";
import {
  Button,
  Dialog,
  Dropdown,
  Field,
  Segmented,
  Table,
  TBody,
  Td,
  Th,
  THead,
  Tr,
  buttonLike,
} from "../ui";

export const KANGYANG_TEMPLATE_URL =
  "/import-templates/kangyang-import-template.zip";
export const KANGYANG_TEMPLATE_FILENAME = "kangyang-import-template.zip";

type HelpTab = "bundle" | "fields" | "limits" | "unsupported";
type HelpRoleKey =
  | "ontologyClasses"
  | "ontologyRelations"
  | "ontologyAttributes"
  | "entities"
  | "relationFacts"
  | "attributeFacts"
  | "businessRules";
type HelpExampleKey = "ontology" | "entities" | "atoms" | "attributes" | "rules";

const ROLE_KEYS: HelpRoleKey[] = [
  "ontologyClasses",
  "ontologyRelations",
  "ontologyAttributes",
  "entities",
  "relationFacts",
  "attributeFacts",
  "businessRules",
];

const EXAMPLE_KEYS: HelpExampleKey[] = [
  "ontology",
  "entities",
  "atoms",
  "attributes",
  "rules",
];

/** 把说明文字里用反引号包住的字段名/错误码按等宽字显示。 */
function RichText({ text }: { text: string }) {
  const parts = text.split(/`([^`]+)`/g);
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <code key={i} className="font-mono text-ink">
            {part}
          </code>
        ) : (
          <span key={i}>{part}</span>
        ),
      )}
    </>
  );
}

function CodeBlock({ text }: { text: string }) {
  return (
    <pre className="u-scroll max-h-72 overflow-auto rounded-cell bg-surface p-3 font-mono text-small leading-relaxed text-ink whitespace-pre-wrap break-words">
      {text}
    </pre>
  );
}

/** 上传卡里的格式与字段速查弹窗；内容随界面语言切换，不依赖内置英文文档。 */
export function DatasetImportHelp({ onClose }: { onClose: () => void }) {
  const [tab, setTab] = useState<HelpTab>("bundle");
  const [role, setRole] = useState<HelpRoleKey>("ontologyClasses");
  const [example, setExample] = useState<HelpExampleKey>("ontology");
  const h = S.datasetImport.help;
  const tabs: { value: HelpTab; label: string }[] = [
    { value: "bundle", label: h.tabs.bundle },
    { value: "fields", label: h.tabs.fields },
    { value: "limits", label: h.tabs.limits },
    { value: "unsupported", label: h.tabs.unsupported },
  ];

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
      title={h.title}
      description={h.description}
      closeLabel={h.close}
      width="lg"
      footer={
        <Button variant="secondary" size="sm" onClick={onClose}>
          {h.close}
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        <Segmented fill size="sm" value={tab} onChange={setTab} options={tabs} />
        <div
          key={`${tab}:${role}`}
          role="tabpanel"
          className="u-scroll max-h-[60vh] overflow-y-auto pr-1"
        >
          {tab === "bundle" && (
            <div className="space-y-6">
              <section className="flex flex-wrap items-center justify-between gap-4 rounded-panel border border-line bg-surface p-4">
                <div className="min-w-0 max-w-xl">
                  <h3 className="text-body font-medium text-ink">
                    {h.template.title}
                  </h3>
                  <p className="mt-1 text-small leading-relaxed text-ink-2">
                    <RichText text={h.template.description} />
                  </p>
                </div>
                <a
                  className={buttonLike("secondary", "sm")}
                  href={KANGYANG_TEMPLATE_URL}
                  download={KANGYANG_TEMPLATE_FILENAME}
                >
                  <Download size={13} />
                  {h.template.button}
                </a>
              </section>
              <p className="text-small leading-relaxed text-ink-2">
                <RichText text={h.bundle.intro} />
              </p>
              <Table>
                <THead>
                  <Tr>
                    <Th>{h.bundle.colFile}</Th>
                    <Th>{h.bundle.colRole}</Th>
                    <Th>{h.bundle.colFields}</Th>
                  </Tr>
                </THead>
                <TBody>
                  {h.bundle.files.map((file) => (
                    <Tr key={file.file}>
                      <Td className="text-small">
                        <code className="font-mono text-ink">{file.file}</code>
                      </Td>
                      <Td className="text-small">
                        <RichText text={file.role} />
                      </Td>
                      <Td className="text-small leading-relaxed text-ink-2">
                        <RichText text={file.fields} />
                      </Td>
                    </Tr>
                  ))}
                </TBody>
              </Table>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">{h.bundle.notesTitle}</h3>
                <ul className="list-disc space-y-1 pl-4 text-small leading-relaxed text-ink-2">
                  {h.bundle.notes.map((note, i) => (
                    <li key={i}>
                      <RichText text={note} />
                    </li>
                  ))}
                </ul>
              </section>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.bundle.examplesTitle}
                </h3>
                <Field label={h.bundle.exampleLabel} className="mb-2">
                  <Dropdown
                    value={example}
                    onChange={(v) => setExample(v as HelpExampleKey)}
                    options={EXAMPLE_KEYS.map((k) => ({
                      value: k,
                      label: h.bundle.examples[k].label,
                    }))}
                  />
                </Field>
                <div className="overflow-hidden rounded-cell border border-line">
                  <div className="flex items-center justify-between gap-2 border-b border-line bg-surface px-3 py-2">
                    <code className="font-mono text-small text-ink">
                      {h.bundle.examples[example].label}
                    </code>
                    <Button
                      variant="ghost"
                      size="sm"
                      icon={<Copy size={12} />}
                      onClick={() =>
                        copyAndSay(h.bundle.examples[example].code, h.copied)
                      }
                    >
                      {h.copy}
                    </Button>
                  </div>
                  <CodeBlock text={h.bundle.examples[example].code} />
                </div>
              </section>
            </div>
          )}

          {tab === "fields" && (
            <div className="space-y-6">
              <p className="text-small leading-relaxed text-ink-2">
                <RichText text={h.fields.intro} />
              </p>
              <section className="space-y-2">
                <Field label={h.fields.roleLabel} className="mb-0">
                  <Dropdown
                    value={role}
                    onChange={(v) => setRole(v as HelpRoleKey)}
                    options={ROLE_KEYS.map((k) => ({
                      value: k,
                      label: h.fields.roles[k].label,
                    }))}
                  />
                </Field>
                <p className="text-small leading-relaxed text-ink-2">
                  <RichText text={h.fields.roles[role].description} />
                </p>
                <Table>
                  <THead>
                    <Tr>
                      <Th className="whitespace-nowrap">{h.fields.colTarget}</Th>
                      <Th className="whitespace-nowrap">{h.fields.colType}</Th>
                      <Th className="whitespace-nowrap">{h.fields.colRequired}</Th>
                      <Th>{h.fields.colNote}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.fields.roles[role].fields.map((field) => (
                      <Tr key={field.target}>
                        <Td className="whitespace-nowrap">
                          <code className="font-mono text-small text-ink">
                            {field.target}
                          </code>
                        </Td>
                        <Td className="whitespace-nowrap text-small text-ink-2">
                          {field.type}
                        </Td>
                        <Td className="whitespace-nowrap text-small text-ink-2">
                          {field.required
                            ? h.fields.requiredYes
                            : h.fields.requiredNo}
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={field.note} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
              </section>

              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">{h.fields.typesTitle}</h3>
                <Table>
                  <THead>
                    <Tr>
                      <Th>{h.fields.colTypeName}</Th>
                      <Th>{h.fields.colNote}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.fields.types.map((row) => (
                      <Tr key={row.name}>
                        <Td>
                          <code className="font-mono text-small text-ink">{row.name}</code>
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.note} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
              </section>

              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.fields.transformsTitle}
                </h3>
                <Table>
                  <THead>
                    <Tr>
                      <Th>{h.fields.colTransform}</Th>
                      <Th>{h.fields.colNote}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.fields.transforms.map((row) => (
                      <Tr key={row.name}>
                        <Td>
                          <code className="font-mono text-small text-ink">{row.name}</code>
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.note} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
                <h4 className="pt-2 text-small font-medium text-ink">
                  {h.fields.transformExampleTitle}
                </h4>
                <CodeBlock text={h.fields.transformExample} />
              </section>

              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.fields.mappingTitle}
                </h3>
                <ul className="list-disc space-y-1 pl-4 text-small leading-relaxed text-ink-2">
                  {h.fields.mappingNotes.map((note, i) => (
                    <li key={i}>
                      <RichText text={note} />
                    </li>
                  ))}
                </ul>
              </section>
            </div>
          )}

          {tab === "limits" && (
            <div className="space-y-6">
              <p className="text-small leading-relaxed text-ink-2">
                <RichText text={h.limits.intro} />
              </p>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.limits.headersTitle}
                </h3>
                <p className="text-small leading-relaxed text-ink-2">
                  <RichText text={h.limits.headersIntro} />
                </p>
                <ul className="list-disc space-y-1 pl-4 text-small leading-relaxed text-ink-2">
                  {h.limits.headers.map((item, i) => (
                    <li key={i}>
                      <RichText text={item} />
                    </li>
                  ))}
                </ul>
              </section>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.limits.formatsTitle}
                </h3>
                <Table>
                  <THead>
                    <Tr>
                      <Th>{h.limits.colFormat}</Th>
                      <Th>{h.limits.colBehavior}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.limits.formats.map((row) => (
                      <Tr key={row.format}>
                        <Td className="text-small text-ink">
                          <RichText text={row.format} />
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.note} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
              </section>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.limits.limitsTitle}
                </h3>
                <Table>
                  <THead>
                    <Tr>
                      <Th>{h.limits.colLimit}</Th>
                      <Th>{h.limits.colValue}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.limits.limitRows.map((row) => (
                      <Tr key={row.name}>
                        <Td className="text-small text-ink">{row.name}</Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.value} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
              </section>
              <section className="space-y-3">
                <h3 className="text-body font-medium text-ink">
                  {h.limits.rulesTitle}
                </h3>
                {h.limits.rules.map((rule) => (
                  <div key={rule.title}>
                    <h4 className="text-small font-medium text-ink">{rule.title}</h4>
                    <p className="mt-1 text-small leading-relaxed text-ink-2">
                      <RichText text={rule.body} />
                    </p>
                  </div>
                ))}
              </section>
            </div>
          )}

          {tab === "unsupported" && (
            <div className="space-y-6">
              <p className="text-small leading-relaxed text-ink-2">
                <RichText text={h.unsupported.intro} />
              </p>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.unsupported.v1Title}
                </h3>
                <ul className="list-disc space-y-1 pl-4 text-small leading-relaxed text-ink-2">
                  {h.unsupported.v1Items.map((item, i) => (
                    <li key={i}>
                      <RichText text={item} />
                    </li>
                  ))}
                </ul>
              </section>
              <section className="space-y-2">
                <h3 className="text-body font-medium text-ink">
                  {h.unsupported.errorsTitle}
                </h3>
                <Table>
                  <THead>
                    <Tr>
                      <Th>{h.unsupported.colCode}</Th>
                      <Th>{h.unsupported.colMeaning}</Th>
                      <Th>{h.unsupported.colFix}</Th>
                    </Tr>
                  </THead>
                  <TBody>
                    {h.unsupported.errors.map((row) => (
                      <Tr key={row.code}>
                        <Td>
                          <code className="break-all font-mono text-small text-ink">
                            {row.code}
                          </code>
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.meaning} />
                        </Td>
                        <Td className="text-small leading-relaxed text-ink-2">
                          <RichText text={row.fix} />
                        </Td>
                      </Tr>
                    ))}
                  </TBody>
                </Table>
                <p className="text-small leading-relaxed text-ink-2">
                  <RichText text={h.unsupported.errorsNote} />
                </p>
              </section>
            </div>
          )}
        </div>
      </div>
    </Dialog>
  );
}
