-- Only a newly initialized personal relay has this row. Existing test
-- devices never inherit authority to register new credentials.
CREATE TABLE personal_sync (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    scope TEXT NOT NULL UNIQUE REFERENCES streams(scope),
    epoch TEXT NOT NULL
) STRICT;
CREATE TABLE invitations (
    permit BLOB PRIMARY KEY CHECK (length(permit) = 32),
    scope TEXT NOT NULL REFERENCES personal_sync(scope),
    epoch TEXT NOT NULL,
    issuer TEXT REFERENCES devices(device),
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL CHECK (expires > created),
    candidate TEXT UNIQUE,
    credential BLOB UNIQUE CHECK (length(credential) = 32),
    request TEXT,
    grant TEXT,
    CHECK ((candidate IS NULL) = (credential IS NULL)),
    CHECK ((candidate IS NULL) = (request IS NULL)),
    CHECK (candidate IS NOT NULL OR grant IS NULL)
) STRICT;
-- At most one outstanding invitation per device, including first setup.
CREATE UNIQUE INDEX invitation_per_issuer ON invitations(COALESCE(issuer, ''));
CREATE TABLE admissions (
    device TEXT PRIMARY KEY REFERENCES devices(device),
    scope TEXT NOT NULL REFERENCES personal_sync(scope),
    epoch TEXT NOT NULL,
    issuer TEXT REFERENCES devices(device),
    permit BLOB NOT NULL UNIQUE CHECK (length(permit) = 32)
) STRICT;
PRAGMA user_version = 3;
