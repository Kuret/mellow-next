CREATE TABLE server (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    id TEXT NOT NULL UNIQUE
) STRICT;
CREATE TABLE streams (
    scope TEXT PRIMARY KEY,
    epoch TEXT NOT NULL,
    head INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE devices (
    device TEXT PRIMARY KEY,
    credential BLOB NOT NULL UNIQUE,
    revoked INTEGER NOT NULL DEFAULT 0
) STRICT;
CREATE TABLE members (
    device TEXT NOT NULL REFERENCES devices(device),
    scope TEXT NOT NULL REFERENCES streams(scope),
    PRIMARY KEY (device, scope)
) STRICT;
CREATE TABLE log (
    scope TEXT NOT NULL REFERENCES streams(scope),
    seq INTEGER NOT NULL,
    op TEXT NOT NULL,
    author TEXT NOT NULL REFERENCES devices(device),
    counter INTEGER NOT NULL,
    envelope BLOB NOT NULL,
    PRIMARY KEY (scope, seq),
    UNIQUE (scope, op),
    UNIQUE (scope, author, counter)
) STRICT;
PRAGMA user_version = 1;
