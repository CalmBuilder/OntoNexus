-- All receipts are for virtual fixtures. No external dispatch or real signature.
ALTER TABLE virtual_profile_grants DROP CONSTRAINT virtual_profile_grants_operation_check,
    ADD CHECK (operation IN ('read','execute','review','publish'));

ALTER TABLE virtual_decision_reports ADD UNIQUE(kb_id,run_id,report_sha256);
ALTER TABLE virtual_decision_requests ADD UNIQUE(kb_id,run_id,actor_id);

CREATE TABLE virtual_decision_reviews (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    run_id uuid,
    review_id uuid NOT NULL,
    submitted_by uuid NOT NULL,
    reviewer_id uuid NOT NULL CHECK (reviewer_id <> submitted_by),
    read_grant uuid NOT NULL,
    review_grant uuid NOT NULL CHECK (review_grant <> read_grant),
    report_sha256 text NOT NULL,
    body_sha256 text NOT NULL CHECK (body_sha256 ~ '^[0-9a-f]{64}$'),
    decision text NOT NULL CHECK (decision IN ('approved','returned','rejected')),
    opinion text NOT NULL CHECK (
        (decision='approved' AND opinion='verified') OR
        (decision='returned' AND opinion IN ('missing_input','check_evidence')) OR
        (decision='rejected' AND opinion IN ('out_of_scope','unsupported'))),
    signed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(kb_id,run_id),
    UNIQUE(kb_id,run_id,review_id,decision),
    FOREIGN KEY(kb_id,run_id,submitted_by) REFERENCES virtual_decision_requests(kb_id,run_id,actor_id),
    FOREIGN KEY(kb_id,run_id,report_sha256) REFERENCES virtual_decision_reports(kb_id,run_id,report_sha256),
    FOREIGN KEY(kb_id,read_grant) REFERENCES virtual_profile_grants,
    FOREIGN KEY(kb_id,review_grant) REFERENCES virtual_profile_grants
);
CREATE TABLE virtual_decision_publications (
    kb_id uuid REFERENCES knowledge_bases ON DELETE CASCADE,
    run_id uuid,
    review_id uuid NOT NULL,
    decision text NOT NULL DEFAULT 'approved' CHECK(decision='approved'),
    publisher_id uuid NOT NULL,
    publish_grant uuid NOT NULL,
    published_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(kb_id,run_id),
    FOREIGN KEY(kb_id,run_id,publisher_id) REFERENCES virtual_decision_requests(kb_id,run_id,actor_id),
    FOREIGN KEY(kb_id,run_id,review_id,decision) REFERENCES virtual_decision_reviews(kb_id,run_id,review_id,decision),
    FOREIGN KEY(kb_id,publish_grant) REFERENCES virtual_profile_grants
);
CREATE TRIGGER virtual_review_history BEFORE UPDATE OR DELETE ON virtual_decision_reviews
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
CREATE TRIGGER virtual_publication_history BEFORE UPDATE OR DELETE ON virtual_decision_publications
    FOR EACH ROW EXECUTE FUNCTION guard_knowledge_history();
