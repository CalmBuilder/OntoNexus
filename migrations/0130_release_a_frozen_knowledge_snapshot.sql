-- Preserve every draft. Publication inserts a new immutable child.
ALTER TABLE knowledge_snapshots DROP CONSTRAINT knowledge_snapshots_status_check,
    ADD CHECK (status IN ('draft','ready')),
    ADD CHECK (status <> 'ready' OR (parent_id IS NOT NULL
        AND manifest->>'schema' IS NOT DISTINCT FROM 'knowledge.ready.v1'
        AND manifest->'warnings' IS NOT DISTINCT FROM '[]'::jsonb
        AND jsonb_typeof(manifest->'support') IS NOT DISTINCT FROM 'object'
        AND manifest->'support' <> '{}'::jsonb));
CREATE UNIQUE INDEX knowledge_release_once ON knowledge_snapshots(kb_id,parent_id) WHERE status='ready';

CREATE TABLE knowledge_policies (
    id uuid PRIMARY KEY,
    kb_id uuid NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    purpose text NOT NULL,
    scope text NOT NULL,
    required text[] NOT NULL CHECK (cardinality(required)>0),
    signoff text NOT NULL CHECK (length(btrim(signoff)) BETWEEN 1 AND 512),
    actor_id uuid NOT NULL,
    previous_id uuid,
    recorded_at timestamptz NOT NULL DEFAULT transaction_timestamp(),
    UNIQUE(kb_id,purpose,scope,id),
    FOREIGN KEY (kb_id,purpose,scope,previous_id) REFERENCES knowledge_policies(kb_id,purpose,scope,id),
    UNIQUE NULLS NOT DISTINCT (kb_id,purpose,scope,previous_id)
);
CREATE TRIGGER knowledge_policies_append_only BEFORE UPDATE OR DELETE ON knowledge_policies
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();

-- A write fence on one KB, not a table lock. A stale repeatable-read writer
-- conflicts with a review or policy committed since its snapshot was taken.
CREATE TABLE knowledge_fences (
    kb_id uuid PRIMARY KEY REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    revision bigint NOT NULL
);
CREATE FUNCTION advance_knowledge_fence() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO knowledge_fences VALUES(NEW.kb_id,1)
      ON CONFLICT(kb_id) DO UPDATE SET revision=knowledge_fences.revision+1;
    RETURN NEW;
END $$;
CREATE TRIGGER knowledge_review_fence AFTER INSERT ON knowledge_reviews
    FOR EACH ROW EXECUTE FUNCTION advance_knowledge_fence();
CREATE TRIGGER knowledge_policy_fence AFTER INSERT ON knowledge_policies
    FOR EACH ROW EXECUTE FUNCTION advance_knowledge_fence();
CREATE TRIGGER knowledge_publication_fence AFTER INSERT ON knowledge_snapshots
    FOR EACH ROW WHEN (NEW.status='ready') EXECUTE FUNCTION advance_knowledge_fence();
