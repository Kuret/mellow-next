-- Child streams have no independent roster. Access follows membership in
-- the original stream and stops if that stream's epoch changes.
CREATE TABLE scopes (
    child TEXT NOT NULL PRIMARY KEY REFERENCES streams(scope),
    parent TEXT NOT NULL REFERENCES streams(scope),
    parent_epoch TEXT NOT NULL,
    CHECK (child != parent)
) STRICT;
CREATE INDEX scopes_by_parent ON scopes(parent);
PRAGMA user_version = 2;
