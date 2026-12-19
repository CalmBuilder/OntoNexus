-- Only the immutable snapshot and server engine may determine the diagnostic.
CREATE TABLE knowledge_rule_traces (
    id uuid PRIMARY KEY,
    kb_id uuid NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    snapshot_id uuid NOT NULL,
    actor_id uuid NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    engine text NOT NULL,
    result jsonb NOT NULL,
    result_sha256 text NOT NULL CHECK (length(result_sha256)=64),
    FOREIGN KEY (kb_id,snapshot_id) REFERENCES knowledge_snapshots(kb_id,id),
    UNIQUE(kb_id,snapshot_id,engine)
);
CREATE TRIGGER knowledge_rule_traces_append_only BEFORE UPDATE OR DELETE ON knowledge_rule_traces
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
