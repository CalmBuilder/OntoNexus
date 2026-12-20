-- Keep the old built-ins and legacy conversion pairs unchanged. Additional
-- dictionaries and scale factors belong to one immutable template version.
ALTER FUNCTION valid_virtual_field(jsonb) RENAME TO valid_legacy_virtual_field;

CREATE FUNCTION valid_virtual_field(f jsonb) RETURNS boolean
LANGUAGE plpgsql IMMUTABLE STRICT AS $$
DECLARE
    base jsonb := f - ARRAY['label','factor','choices'];
    src text := f->>'unit';
    dst text := coalesce(f->>'target_unit',src);
BEGIN
    IF jsonb_typeof(f) <> 'object' THEN RETURN false; END IF;
    IF f ? 'label' AND (jsonb_typeof(f->'label') <> 'string'
       OR length(trim(f->>'label')) NOT BETWEEN 1 AND 80 OR f->>'label' ~ '[[:cntrl:]]') THEN RETURN false; END IF;
    IF f ? 'choices' THEN
        IF jsonb_typeof(f->'choices') <> 'array' OR f ? 'factor' THEN RETURN false; END IF;
        RETURN coalesce(f->>'kind'='enum' AND src=dst AND src ~ '^enum_[a-z][a-z0-9_]{0,26}$'
            AND jsonb_typeof(f->'unit')='string' AND jsonb_typeof(f->'sample')='string'
            AND valid_legacy_virtual_field((base-'target_unit') || '{"unit":"state_v1","sample":"missing"}'::jsonb)
            AND (f->>'sample'='missing' OR (f->'choices') ? (f->>'sample'))
            AND (SELECT count(*) BETWEEN 2 AND 64 AND count(DISTINCT v)=count(*)
                 AND bool_and(jsonb_typeof(v)='string' AND v#>>'{}' ~ '^[a-z][a-z0-9_]{0,63}$'
                              AND v#>>'{}'<>'missing') FROM jsonb_array_elements(f->'choices') v),false);
    END IF;
    IF f ? 'factor' THEN
        -- Built-in pairs cannot be redefined, including identity conversions.
        RETURN coalesce(coalesce(f->>'kind','integer') IN ('integer','decimal')
            AND valid_legacy_virtual_field(base-'target_unit')
            AND jsonb_typeof(f->'target_unit')='string' AND dst ~ '^[a-z][a-z0-9_]{0,31}$'
            AND src NOT IN ('state_v1','bool') AND dst NOT IN ('state_v1','bool')
            AND virtual_unit_factor(src,dst) IS NULL
            AND jsonb_typeof(f->'factor')='number' AND f->>'factor' ~ '^[1-9][0-9]{0,5}$',false);
    END IF;
    RETURN valid_legacy_virtual_field(base);
END $$;

CREATE OR REPLACE FUNCTION valid_virtual_fields(fields jsonb) RETURNS boolean
LANGUAGE sql IMMUTABLE STRICT AS $$
    SELECT count(*) BETWEEN 1 AND 64
       AND count(DISTINCT f->>'source')=count(*) AND count(DISTINCT f->>'target')=count(*)
       AND bool_and(valid_virtual_field(f))
       AND count(DISTINCT (f->>'unit',f->'choices')) FILTER (WHERE f ? 'choices')
         = count(DISTINCT f->>'unit') FILTER (WHERE f ? 'choices')
       AND count(DISTINCT (f->>'unit',f->>'target_unit',f->'factor')) FILTER (WHERE f ? 'factor')
         = count(DISTINCT (f->>'unit',f->>'target_unit')) FILTER (WHERE f ? 'factor')
    FROM jsonb_array_elements(fields) f
$$;

CREATE OR REPLACE VIEW virtual_scoped_features AS
    SELECT k.id AS kb_id,scenario,domain,purpose,field_key,field_key AS predicate_key,unit,sample_value,
        'integer'::text AS kind,unit AS target_unit,to_jsonb(sample_value) AS raw_value,virtual_unit_factor(unit,unit) AS factor,NULL::text AS label
    FROM knowledge_bases k CROSS JOIN
        (virtual_profile_scenarios JOIN virtual_profile_features USING(scenario))
    UNION ALL
    SELECT kb_id,scenario,domain,purpose,f->>'source',f->>'target',f->>'unit',
        CASE f->>'sample' WHEN 'zero' THEN 0 WHEN 'low' THEN 5 WHEN 'high' THEN 30 END::bigint,
        coalesce(f->>'kind','integer'),coalesce(f->>'target_unit',f->>'unit'),
        CASE WHEN f ? 'choices' THEN nullif(f->'sample','"missing"'::jsonb) ELSE CASE f->>'sample' WHEN 'zero' THEN '0'::jsonb WHEN 'low' THEN '5'::jsonb WHEN 'high' THEN '30'::jsonb
            WHEN 'tenth' THEN '0.1'::jsonb WHEN 'half' THEN '0.5'::jsonb WHEN 'fraction' THEN '2.75'::jsonb
            WHEN 'yes' THEN 'true'::jsonb WHEN 'no' THEN 'false'::jsonb
            WHEN 'idle' THEN '"idle"'::jsonb WHEN 'running' THEN '"running"'::jsonb WHEN 'fault' THEN '"fault"'::jsonb END END,
        coalesce((f->>'factor')::integer, virtual_unit_factor(f->>'unit',coalesce(f->>'target_unit',f->>'unit'))),
        f->>'label'
    FROM virtual_field_templates CROSS JOIN LATERAL jsonb_array_elements(fields) f;

ALTER TABLE virtual_field_templates ADD COLUMN display jsonb NOT NULL DEFAULT '{}'::jsonb
    CHECK (jsonb_typeof(display)='object' AND display - ARRAY['scenario','purpose']='{}'
      AND (NOT display ? 'scenario' OR (jsonb_typeof(display->'scenario')='string'
           AND length(trim(display->>'scenario')) BETWEEN 1 AND 80 AND display->>'scenario' !~ '[[:cntrl:]]'))
      AND (NOT display ? 'purpose' OR (jsonb_typeof(display->'purpose')='string'
           AND length(trim(display->>'purpose')) BETWEEN 1 AND 80 AND display->>'purpose' !~ '[[:cntrl:]]')));
