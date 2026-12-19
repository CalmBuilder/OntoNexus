-- Separate from public traces and from the legacy field-count smoke tests.
CREATE TABLE virtual_decision_requests (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    run_id uuid,
    actor_id uuid NOT NULL,
    request_id uuid NOT NULL,
    read_grant uuid NOT NULL,
    execute_grant uuid NOT NULL CHECK (execute_grant <> read_grant),
    snapshot_id uuid NOT NULL,
    snapshot_sha256 text NOT NULL CHECK (snapshot_sha256 ~ '^[0-9a-f]{64}$'),
    submitted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (kb_id,run_id),
    UNIQUE (kb_id,actor_id,request_id),
    FOREIGN KEY (kb_id,read_grant) REFERENCES virtual_profile_grants,
    FOREIGN KEY (kb_id,execute_grant) REFERENCES virtual_profile_grants,
    FOREIGN KEY (kb_id,snapshot_id) REFERENCES knowledge_snapshots(kb_id,id)
);
CREATE TABLE virtual_decision_reports (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    run_id uuid,
    report jsonb NOT NULL CHECK (report->>'status' IS NOT DISTINCT FROM 'pending_review'
        AND report->'deliverable' IS NOT DISTINCT FROM 'false'::jsonb),
    report_sha256 text NOT NULL CHECK (report_sha256 ~ '^[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (kb_id,run_id),
    FOREIGN KEY (kb_id,run_id) REFERENCES virtual_decision_requests
);
CREATE TRIGGER virtual_request_history BEFORE UPDATE OR DELETE ON virtual_decision_requests
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
CREATE TRIGGER virtual_report_history BEFORE UPDATE OR DELETE ON virtual_decision_reports
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
