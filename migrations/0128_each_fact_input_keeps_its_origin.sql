-- Keep the original open statement even when materialization rewrites target_id.
-- Old mappings cannot be reconstructed unambiguously. Leave them unverified.
ALTER TABLE dataset_import_record_map
    ADD COLUMN statement_id UUID,
    ADD COLUMN evidence_document_id UUID,
    ADD COLUMN evidence_sha256 TEXT;

-- NULL distinguishes legacy runs from a new import with zero fact inputs.
ALTER TABLE dataset_imports ADD COLUMN fact_input_count BIGINT CHECK (fact_input_count >= 0);

-- One occurrence per input, including duplicates. Evidence identifiers are
-- historical references, not cascading FKs to the mutable graph.
CREATE TABLE dataset_import_fact_inputs (
    kb_id UUID NOT NULL,
    import_id UUID NOT NULL,
    resource_id UUID NOT NULL,
    row_number BIGINT NOT NULL CHECK (row_number > 0),
    record_type TEXT NOT NULL CHECK (record_type IN ('relation_fact', 'attribute_fact')),
    record_key TEXT NOT NULL,
    content_sha256 TEXT NOT NULL,
    file_sha256 TEXT NOT NULL,
    origin_import_id UUID NOT NULL,
    origin_resource_id UUID NOT NULL,
    origin_row_number BIGINT NOT NULL,
    statement_id UUID,
    document_id UUID,
    evidence_sha256 TEXT,
    fact_id UUID,
    PRIMARY KEY (import_id, resource_id, row_number, record_type, record_key),
    FOREIGN KEY (import_id, kb_id) REFERENCES dataset_imports(id, kb_id) ON DELETE CASCADE,
    FOREIGN KEY (import_id, resource_id) REFERENCES dataset_import_resources(import_id, id) ON DELETE CASCADE
);
CREATE INDEX dataset_import_fact_inputs_fact_idx ON dataset_import_fact_inputs(kb_id, fact_id);
