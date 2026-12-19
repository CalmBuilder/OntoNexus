-- A document or a KB rule can be reviewed without an import batch.
-- Keep the origin in the immutable target even after the document is purged.
ALTER TABLE knowledge_reviews ALTER COLUMN import_id DROP NOT NULL,
    ADD CONSTRAINT knowledge_review_origin CHECK (import_id IS NOT NULL OR
        (target->>'kind'='rule' OR
         (target->>'origin'='document' AND target->>'document' IS NOT NULL
          AND target->>'content_sha256' IS NOT NULL)) IS TRUE);
