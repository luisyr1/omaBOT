CREATE TABLE approval_requests (
    id TEXT PRIMARY KEY NOT NULL,
    opened_at_ms INTEGER NOT NULL,
    opened_on TEXT NOT NULL,
    shown_to INTEGER NOT NULL CHECK (shown_to BETWEEN 0 AND 3),
    resolved_by TEXT CHECK (resolved_by IN ('human', 'coordinator', 'rule', 'grant', 'expiry')),
    outcome TEXT CHECK (outcome IN ('allowed', 'denied', 'expired')),
    resolved_at_ms INTEGER,
    CHECK ((resolved_by IS NULL) = (outcome IS NULL)),
    CHECK ((resolved_by IS NULL) = (resolved_at_ms IS NULL)),
    CHECK ((resolved_by = 'expiry') = (outcome = 'expired'))
);

CREATE INDEX approval_requests_opened_on ON approval_requests(opened_on);
