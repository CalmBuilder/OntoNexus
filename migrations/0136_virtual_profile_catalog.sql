-- Scenario keys are permanent versions. New semantics require a NEW key,
-- otherwise existing grants and queued work would change under their owners.
CREATE TABLE virtual_profile_scenarios (
    scenario text PRIMARY KEY CHECK (scenario ~ '^[a-z][a-z0-9_]{0,63}$'),
    domain text NOT NULL CHECK (domain ~ '^[a-z][a-z0-9_]{0,63}$')
);
CREATE TABLE virtual_profile_features (
    scenario text REFERENCES virtual_profile_scenarios,
    purpose text CHECK (purpose ~ '^[a-z][a-z0-9_]{0,63}$'),
    field_key text CHECK (field_key ~ '^[a-z][a-z0-9_]{0,63}$'),
    unit text CHECK (unit ~ '^[a-z][a-z0-9_]{0,31}$'),
    -- Synthetic inputs only. NULL preserves unknown quantities and units.
    sample_value bigint,
    PRIMARY KEY (scenario, purpose, field_key)
);

-- Preserve 0135 identifiers and response fields.
INSERT INTO virtual_profile_scenarios VALUES ('walk','care'), ('meal','care');
INSERT INTO virtual_profile_features VALUES
    ('walk','activity','walk_minutes','min',30),
    ('meal','diet','meal_servings','serving',1);

-- Two different projections of the same synthetic equipment.
INSERT INTO virtual_profile_scenarios VALUES ('pump_v1','equipment');
INSERT INTO virtual_profile_features VALUES
    ('pump_v1','maintenance','runtime_hours','h',120),
    ('pump_v1','maintenance','last_service_hours','h',NULL),
    ('pump_v1','energy','consumption_kwh','kwh',18);

-- Freeze all projections, including their field sets. Extend in migrations only.
CREATE FUNCTION guard_virtual_catalog() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'virtual profile catalog is read-only';
END $$;
CREATE TRIGGER freeze_virtual_scenarios BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE
    ON virtual_profile_scenarios FOR EACH STATEMENT EXECUTE FUNCTION guard_virtual_catalog();
CREATE TRIGGER freeze_virtual_features BEFORE INSERT OR UPDATE OR DELETE OR TRUNCATE
    ON virtual_profile_features FOR EACH STATEMENT EXECUTE FUNCTION guard_virtual_catalog();

ALTER TABLE virtual_profile_versions
    DROP CONSTRAINT virtual_profile_versions_scenario_check,
    ADD FOREIGN KEY (scenario) REFERENCES virtual_profile_scenarios;

-- Keep direct writes at least as strict as the API. Check existing data too.
CREATE VIEW virtual_profile_purposes AS
    SELECT DISTINCT v.kb_id,v.subject_id,v.profile_version,f.purpose
    FROM virtual_profile_versions v JOIN virtual_profile_features f USING (scenario);

DO $$
BEGIN
    IF EXISTS (SELECT FROM virtual_profile_grants g
               LEFT JOIN virtual_profile_purposes p USING(kb_id,subject_id,profile_version,purpose)
               WHERE p.profile_version IS NULL) THEN
        RAISE EXCEPTION 'existing virtual grant has incompatible purpose';
    END IF;
END $$;

CREATE FUNCTION check_virtual_purpose() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NOT EXISTS (SELECT FROM virtual_profile_purposes
                   WHERE kb_id=NEW.kb_id AND subject_id=NEW.subject_id
                     AND profile_version=NEW.profile_version AND purpose=NEW.purpose) THEN
        RAISE EXCEPTION 'incompatible virtual profile purpose' USING ERRCODE='23514';
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER virtual_grant_purpose BEFORE INSERT ON virtual_profile_grants
    FOR EACH ROW EXECUTE FUNCTION check_virtual_purpose();
ALTER TABLE virtual_profile_grants DROP CONSTRAINT virtual_profile_grants_purpose_check;
