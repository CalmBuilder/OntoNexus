export type Grant = {
  id: string;
  recipient: string;
  purpose: string;
  operation: string;
  expires: string;
  active: boolean;
};
export type Profile = {
  subject_id: string;
  profile_version: string;
  scenario: string;
  created_at: string;
  grants: Grant[];
};
export type Run = {
  id: string;
  mine: boolean;
  purpose: string;
  subject_id: string;
  submitted: string;
  snapshot: string;
  state: string;
  review_id: string | null;
  signed: string | null;
  published: string | null;
};
export type Workspace = {
  actor: string;
  issuer: boolean;
  profiles: Profile[];
  runs: Run[];
  members: { id: string; name: string; email: string }[];
  field_limit?: number;
  catalog: {
    scenario: string;
    domain: string;
    purposes: string[];
    display?: { scenario?: string; purpose?: string };
    labels?: Record<string, string>;
    source_labels?: Record<string, string>;
  }[];
  snapshots: {
    id: string;
    sha: string;
    purpose: string;
    scenario: string;
    created_at: string;
  }[];
};
export type VirtualValue = number | string | boolean | null;
type Reading = {
  kind?: string;
  source_unit?: string;
  source_value?: VirtualValue;
  source_field?: string;
  field: string | null;
  value: VirtualValue;
  unit: string | null;
  expected_unit: string;
  mapping_sources: string[] | null;
  condition: { op: string; operand: unknown; group: number };
  issue: string | null;
};
type Check = {
  review_only?: {
    effect?: "exclude" | "needs_review" | "needs_data";
    reason:
      | "future"
      | "expired"
      | "outside"
      | "exception"
      | "hold"
      | "missing"
      | "review";
    evaluated_at: string;
    meta: import("./pages/ReviewPackage").ReviewMeta;
  };
  name: string;
  rule: string;
  sha256: string;
  status: string;
  role: string;
  readings: Reading[];
};
type Item = {
  evidence?: { rule_sha256: string; sources: string[] };
  name: string;
  rule: string;
  conclusion: { value: unknown };
};
type Receipt = {
  decision: string;
  review_id: string;
  opinion: string;
  reviewer_id: string;
  signed_at: string;
};
type Candidate = {
  subject: string;
  name: string;
  verdict: string;
  checks: Check[];
};
export type Content = {
  items: Item[];
  evidence?: Check[];
  groups?: Candidate[];
};
export type Report = {
  history?: { submitted: string; created: string; published: string };
  report: {
    input_sha256?: string;
    result_sha256?: string;
    profile_version: string;
    snapshot_sha256: string;
    decision: { checks?: Check[]; verdict?: string; items?: Candidate[] };
    candidates: Item[];
    limits: Item[];
    missing: { field: string | null; issue: string }[];
  };
  report_sha256: string;
  review_status: Receipt | null;
  body?: Content;
  body_sha256?: string;
  can_approve?: boolean;
};
export function grants(data: Workspace, p: Profile, purpose: string) {
  return Object.fromEntries(
    p.grants
      .filter(
        (g) => g.recipient === data.actor && g.active && g.purpose === purpose,
      )
      .map((g) => [g.operation, g.id]),
  );
}
