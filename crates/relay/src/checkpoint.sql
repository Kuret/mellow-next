-- Disposable acceleration for a first join. The authoritative log, operation
-- receipts, and restore procedure remain independent of this cache.
CREATE TABLE join_checkpoint (
    scope TEXT NOT NULL PRIMARY KEY,
    seq INTEGER NOT NULL,
    point BLOB NOT NULL CHECK (length(point) BETWEEN 1 AND 1024),
    sealed BLOB NOT NULL CHECK (length(sealed) BETWEEN 54 AND 8388608),
    FOREIGN KEY(scope, seq) REFERENCES log(scope, seq)
) STRICT;
PRAGMA user_version=8;
