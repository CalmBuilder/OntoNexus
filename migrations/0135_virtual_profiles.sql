-- No free-form payload, graph reference, or generic job. Actor UUIDs in
-- immutable history survive account deletion. Live use requires a users row.
CREATE TABLE virtual_profile_issuers (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    actor_id uuid REFERENCES users ON DELETE CASCADE,
    PRIMARY KEY (kb_id, actor_id)
);
CREATE TABLE virtual_profile_versions (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    subject_id uuid,
    profile_version uuid,
    scenario text NOT NULL CHECK (scenario IN ('walk','meal')),
    created_by uuid NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (kb_id, subject_id, profile_version)
);
CREATE TRIGGER virtual_profile_history BEFORE UPDATE OR DELETE ON virtual_profile_versions
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();

CREATE TABLE virtual_profile_heads (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    subject_id uuid,
    profile_version uuid NOT NULL,
    PRIMARY KEY (kb_id, subject_id),
    FOREIGN KEY (kb_id, subject_id, profile_version) REFERENCES virtual_profile_versions
);
CREATE TABLE virtual_profile_grants (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    grant_version uuid,
    subject_id uuid NOT NULL,
    profile_version uuid NOT NULL,
    actor_id uuid NOT NULL,
    purpose text NOT NULL CHECK (purpose IN ('activity','diet')),
    operation text NOT NULL CHECK (operation IN ('read','execute')),
    issued_by uuid NOT NULL CHECK (issued_by <> actor_id),
    valid_from timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL CHECK (expires_at > valid_from),
    revoked_by uuid,
    revoked_at timestamptz,
    CHECK ((revoked_by IS NULL) = (revoked_at IS NULL)),
    PRIMARY KEY (kb_id, grant_version),
    FOREIGN KEY (kb_id, subject_id, profile_version) REFERENCES virtual_profile_versions
);
CREATE UNIQUE INDEX virtual_one_grant ON virtual_profile_grants
    (kb_id, subject_id, profile_version, actor_id, purpose, operation) WHERE revoked_at IS NULL;

CREATE FUNCTION guard_virtual_grant() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP='DELETE' AND NOT EXISTS (SELECT 1 FROM knowledge_bases WHERE id=OLD.kb_id) THEN
        RETURN OLD;
    END IF;
    IF TG_OP='UPDATE' AND OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
       AND to_jsonb(OLD)-'revoked_at'-'revoked_by' = to_jsonb(NEW)-'revoked_at'-'revoked_by' THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'only one-way revocation allowed';
END $$;
CREATE TRIGGER virtual_grant_history BEFORE UPDATE OR DELETE ON virtual_profile_grants
    FOR EACH ROW EXECUTE FUNCTION guard_virtual_grant();

-- A retry follows the original immutable grant to the full binding.
CREATE TABLE virtual_profile_runs (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    run_id uuid,
    grant_version uuid NOT NULL,
    submitted_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at timestamptz,
    field_count integer CHECK (field_count > 0),
    CHECK ((finished_at IS NULL) = (field_count IS NULL)),
    PRIMARY KEY (kb_id, run_id),
    FOREIGN KEY (kb_id, grant_version) REFERENCES virtual_profile_grants
);
