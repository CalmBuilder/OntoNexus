-- A preparation receipt authenticates a translation within this KB. It does
-- not confer a review, a grant, or authority to issue personal advice.
CREATE TABLE review_package_receipts (
    kb_id uuid NOT NULL REFERENCES knowledge_bases(id) ON DELETE CASCADE,
    bundle_sha256 text NOT NULL,
    rule_sha256 text NOT NULL,
    prepared_by uuid NOT NULL,
    prepared_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY(kb_id, bundle_sha256, rule_sha256)
);
CREATE INDEX review_package_rule ON review_package_receipts(kb_id,rule_sha256);
