-- The request and receipt tables stay append-only. Locking the immutable
-- request alone cannot invalidate a REPEATABLE READ snapshot after a wait.
LOCK TABLE virtual_decision_requests IN SHARE ROW EXCLUSIVE MODE;
CREATE TABLE virtual_decision_fences (
    kb_id uuid NOT NULL,
    run_id uuid NOT NULL,
    revision bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (kb_id, run_id),
    FOREIGN KEY (kb_id,run_id) REFERENCES virtual_decision_requests ON DELETE CASCADE
);
INSERT INTO virtual_decision_fences(kb_id,run_id)
    SELECT kb_id,run_id FROM virtual_decision_requests;

CREATE FUNCTION advance_virtual_decision_fence() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO virtual_decision_fences(kb_id,run_id) VALUES (NEW.kb_id,NEW.run_id)
    ON CONFLICT (kb_id,run_id) DO UPDATE SET revision=virtual_decision_fences.revision+1;
    RETURN NEW;
END
$$;
CREATE TRIGGER virtual_request_fence AFTER INSERT ON virtual_decision_requests
    FOR EACH ROW EXECUTE FUNCTION advance_virtual_decision_fence();
CREATE TRIGGER virtual_review_fence AFTER INSERT ON virtual_decision_reviews
    FOR EACH ROW EXECUTE FUNCTION advance_virtual_decision_fence();
CREATE TRIGGER virtual_publication_fence AFTER INSERT ON virtual_decision_publications
    FOR EACH ROW EXECUTE FUNCTION advance_virtual_decision_fence();
