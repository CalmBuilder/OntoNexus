-- A template is a complete, immutable set. Adding a field to an existing
-- version must never widen an outstanding read or execute grant.
CREATE FUNCTION valid_virtual_fields(fields jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT count(*) BETWEEN 1 AND 16
       AND count(DISTINCT f->>'source') = count(*)
       AND count(DISTINCT f->>'target') = count(*)
       AND bool_and(coalesce(
           jsonb_typeof(f)='object'
           AND jsonb_typeof(f->'source')='string' AND jsonb_typeof(f->'target')='string'
           AND jsonb_typeof(f->'unit')='string'
           AND f - ARRAY['source','target','unit','sample'] = '{}'::jsonb
           AND f->>'source' ~ '^[a-z][a-z0-9_]{0,63}$'
           AND f->>'target' ~ '^[a-z][a-z0-9_]{0,63}$'
           AND f->>'unit' ~ '^[a-z][a-z0-9_]{0,31}$'
           AND f->>'sample' IN ('zero','low','high','missing'), false))
    FROM jsonb_array_elements(fields) f
$$;

CREATE TABLE virtual_field_templates (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    scenario text CHECK (length(scenario)<=64 AND scenario ~ '^[a-z][a-z0-9_]*_v[1-9][0-9]*$'
                         AND scenario <> 'pump_v1'),
    domain text NOT NULL CHECK (domain ~ '^[a-z][a-z0-9_]{0,63}$'),
    purpose text NOT NULL CHECK (purpose ~ '^[a-z][a-z0-9_]{0,63}$'),
    fields jsonb NOT NULL CHECK (valid_virtual_fields(fields)),
    created_by uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(kb_id,scenario)
);
CREATE TRIGGER frozen_virtual_template BEFORE UPDATE OR DELETE ON virtual_field_templates
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
CREATE TRIGGER no_truncate_virtual_template BEFORE TRUNCATE ON virtual_field_templates
    FOR EACH STATEMENT EXECUTE FUNCTION guard_virtual_catalog();

-- Built-in scenarios stay global and read-only. Custom versions never
-- resolve outside their own KB, even when another KB uses the same key.
CREATE VIEW virtual_scoped_features AS
    SELECT k.id AS kb_id,scenario,domain,purpose,field_key,field_key AS predicate_key,unit,sample_value
    FROM knowledge_bases k CROSS JOIN
        (virtual_profile_scenarios JOIN virtual_profile_features USING(scenario))
    UNION ALL
    SELECT kb_id,scenario,domain,purpose,f->>'source',f->>'target',f->>'unit',
        CASE f->>'sample' WHEN 'zero' THEN 0 WHEN 'low' THEN 5 WHEN 'high' THEN 30 END::bigint
    FROM virtual_field_templates CROSS JOIN LATERAL jsonb_array_elements(fields) f;

CREATE FUNCTION check_virtual_scenario() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (SELECT FROM virtual_scoped_features
        WHERE kb_id=NEW.kb_id AND scenario=NEW.scenario) THEN
        RAISE EXCEPTION 'unknown virtual scenario in knowledge base' USING ERRCODE='23503';
    END IF;
    RETURN NEW;
END $$;
ALTER TABLE virtual_profile_versions DROP CONSTRAINT virtual_profile_versions_scenario_fkey;
CREATE TRIGGER valid_virtual_scenario BEFORE INSERT ON virtual_profile_versions
    FOR EACH ROW EXECUTE FUNCTION check_virtual_scenario();

CREATE OR REPLACE VIEW virtual_profile_purposes AS
    SELECT DISTINCT kb_id,subject_id,profile_version,purpose
    FROM virtual_profile_versions JOIN virtual_scoped_features USING(kb_id,scenario);
