-- The existing append-only policy and snapshot digest cover the entire plan.
ALTER TABLE knowledge_policies ADD COLUMN decision jsonb
    CHECK (decision IS NULL OR jsonb_typeof(decision) = 'object');
