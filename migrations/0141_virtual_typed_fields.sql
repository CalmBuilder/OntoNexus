-- Opt in per field. Absence of kind/target_unit preserves all 0140 meanings.
-- Use exact decimal multiplication only. Unknown pairs never imply a conversion.
CREATE FUNCTION virtual_unit_factor(src text, dst text) RETURNS integer
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT CASE WHEN src=dst THEN 1
        WHEN (src,dst) IN (('h','min'),('min','s')) THEN 60
        WHEN (src,dst) IN (('kg','g'),('g','mg'),('l','ml')) THEN 1000
        WHEN (src,dst)=('m','cm') THEN 100 END
$$;

CREATE FUNCTION valid_virtual_field(f jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT coalesce(
        jsonb_typeof(f)='object'
        AND f - ARRAY['source','target','unit','sample','kind','target_unit']='{}'::jsonb
        AND jsonb_typeof(f->'source')='string' AND f->>'source' ~ '^[a-z][a-z0-9_]{0,63}$'
        AND jsonb_typeof(f->'target')='string' AND f->>'target' ~ '^[a-z][a-z0-9_]{0,63}$'
        AND jsonb_typeof(f->'unit')='string' AND f->>'unit' ~ '^[a-z][a-z0-9_]{0,31}$'
        AND (NOT f ? 'kind' OR jsonb_typeof(f->'kind')='string')
        AND (NOT f ? 'target_unit' OR (jsonb_typeof(f->'target_unit')='string'
            AND virtual_unit_factor(f->>'unit',f->>'target_unit') IS NOT NULL))
        AND jsonb_typeof(f->'sample')='string'
        AND CASE coalesce(f->>'kind','integer')
            WHEN 'integer' THEN f->>'sample' IN ('missing','zero','low','high')
            WHEN 'decimal' THEN f->>'sample' IN ('missing','zero','tenth','half','fraction')
            WHEN 'boolean' THEN f->>'unit'='bool' AND f->>'sample' IN ('missing','yes','no')
            WHEN 'enum' THEN f->>'unit'='state_v1' AND f->>'sample' IN ('missing','idle','running','fault')
            ELSE false END, false)
$$;

CREATE OR REPLACE FUNCTION valid_virtual_fields(fields jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT count(*) BETWEEN 1 AND 16
       AND count(DISTINCT f->>'source') = count(*)
       AND count(DISTINCT f->>'target') = count(*)
       AND bool_and(valid_virtual_field(f))
    FROM jsonb_array_elements(fields) f
$$;

CREATE OR REPLACE VIEW virtual_scoped_features AS
    SELECT k.id AS kb_id,scenario,domain,purpose,field_key,field_key AS predicate_key,unit,sample_value,
        'integer'::text AS kind,unit AS target_unit,to_jsonb(sample_value) AS raw_value
    FROM knowledge_bases k CROSS JOIN
        (virtual_profile_scenarios JOIN virtual_profile_features USING(scenario))
    UNION ALL
    SELECT kb_id,scenario,domain,purpose,f->>'source',f->>'target',f->>'unit',
        CASE f->>'sample' WHEN 'zero' THEN 0 WHEN 'low' THEN 5 WHEN 'high' THEN 30 END::bigint,
        coalesce(f->>'kind','integer'),coalesce(f->>'target_unit',f->>'unit'),
        CASE f->>'sample' WHEN 'zero' THEN '0'::jsonb WHEN 'low' THEN '5'::jsonb WHEN 'high' THEN '30'::jsonb
            WHEN 'tenth' THEN '0.1'::jsonb WHEN 'half' THEN '0.5'::jsonb WHEN 'fraction' THEN '2.75'::jsonb
            WHEN 'yes' THEN 'true'::jsonb WHEN 'no' THEN 'false'::jsonb
            WHEN 'idle' THEN '"idle"'::jsonb WHEN 'running' THEN '"running"'::jsonb WHEN 'fault' THEN '"fault"'::jsonb END
    FROM virtual_field_templates CROSS JOIN LATERAL jsonb_array_elements(fields) f;
