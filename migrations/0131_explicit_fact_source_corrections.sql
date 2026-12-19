-- Retain every source record. A correction is staged off the current index
-- until the entire import (including its fact input manifest) can commit.
ALTER TABLE dataset_import_record_map
    ADD COLUMN current_version boolean NOT NULL DEFAULT true,
    ADD COLUMN previous_import_id uuid,
    ADD COLUMN previous_sha256 text,
    ADD COLUMN correction_reason text,
    ADD COLUMN corrected_by uuid,
    ADD COLUMN corrected_at timestamptz,
    ADD CONSTRAINT fact_correction_complete CHECK (
        (previous_import_id IS NULL AND previous_sha256 IS NULL AND correction_reason IS NULL
         AND corrected_by IS NULL AND corrected_at IS NULL)
        OR (previous_import_id IS NOT NULL AND previous_import_id <> import_id
         AND record_type IN ('relation_fact','attribute_fact')
         AND previous_sha256 IS NOT NULL AND length(previous_sha256)=64
         AND previous_sha256 <> content_sha256
         AND correction_reason IS NOT NULL AND length(btrim(correction_reason)) BETWEEN 1 AND 2000
         AND corrected_by IS NOT NULL AND (NOT current_version OR corrected_at IS NOT NULL))
    );

DROP INDEX dataset_import_record_map_data_key_idx;
CREATE UNIQUE INDEX dataset_import_record_map_data_key_idx
    ON dataset_import_record_map (kb_id,record_type,record_key)
    WHERE current_version AND record_type IN ('entity','relation_fact','attribute_fact');
CREATE UNIQUE INDEX fact_source_one_successor
    ON dataset_import_record_map (kb_id,record_type,record_key,previous_import_id)
    WHERE corrected_at IS NOT NULL;

-- Serialize a replacement with publication and validation of the old source.
CREATE TRIGGER fact_correction_fence AFTER UPDATE OF current_version ON dataset_import_record_map
    FOR EACH ROW WHEN (OLD.current_version AND NOT NEW.current_version)
    EXECUTE FUNCTION advance_knowledge_fence();
