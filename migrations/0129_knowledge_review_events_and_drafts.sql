-- Review history is separate from confidence and from the importer's metadata.
CREATE TABLE knowledge_reviews (
    id uuid PRIMARY KEY,
    kb_id uuid NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    import_id uuid NOT NULL,
    purpose text NOT NULL CHECK (length(btrim(purpose)) BETWEEN 1 AND 128),
    scope text NOT NULL CHECK (length(btrim(scope)) BETWEEN 1 AND 256),
    target_sha256 text NOT NULL CHECK (length(target_sha256)=64),
    target jsonb NOT NULL,
    decision text NOT NULL CHECK (decision IN ('approved','rejected','revoked')),
    previous_id uuid,
    actor_id uuid NOT NULL,
    reason text NOT NULL CHECK (length(btrim(reason)) BETWEEN 1 AND 2000),
    recorded_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    valid_until timestamptz,
    CHECK (valid_until IS NULL OR (decision='approved' AND valid_until>recorded_at)),
    CHECK (decision<>'revoked' OR previous_id IS NOT NULL),
    UNIQUE (kb_id,id),
    FOREIGN KEY (import_id,kb_id) REFERENCES dataset_imports(id,kb_id),
    FOREIGN KEY (kb_id,previous_id) REFERENCES knowledge_reviews(kb_id,id),
    UNIQUE NULLS NOT DISTINCT (kb_id,purpose,scope,target_sha256,previous_id)
);
CREATE INDEX knowledge_reviews_history ON knowledge_reviews(kb_id,purpose,scope,target_sha256,recorded_at DESC);

-- Only historical review drafts. A draft is never executable by the decision engine.
CREATE TABLE knowledge_snapshots (
    id uuid PRIMARY KEY,
    kb_id uuid NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    parent_id uuid,
    actor_id uuid NOT NULL,
    manifest jsonb NOT NULL,
    snapshot_sha256 text NOT NULL CHECK (length(snapshot_sha256)=64),
    status text NOT NULL DEFAULT 'draft' CHECK (status='draft'),
    recorded_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    UNIQUE (kb_id,id),
    FOREIGN KEY (kb_id,parent_id) REFERENCES knowledge_snapshots(kb_id,id)
);

CREATE FUNCTION guard_knowledge_history() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (SELECT 1 FROM knowledge_bases WHERE id=OLD.kb_id) THEN
        RETURN OLD;
    END IF;
    RAISE EXCEPTION 'knowledge history is append-only';
END $$;
CREATE TRIGGER knowledge_reviews_append_only BEFORE UPDATE OR DELETE ON knowledge_reviews
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
CREATE TRIGGER knowledge_snapshots_append_only BEFORE UPDATE OR DELETE ON knowledge_snapshots
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
