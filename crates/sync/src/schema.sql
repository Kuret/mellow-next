CREATE TABLE IF NOT EXISTS identity (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    binding BLOB NOT NULL,
    proof TEXT NOT NULL,
    counter INTEGER NOT NULL,
    received INTEGER NOT NULL,
    applied INTEGER NOT NULL
) STRICT;
-- A null sequence marks an unconfirmed local edit. The envelope never changes.
CREATE TABLE IF NOT EXISTS journal (
    op TEXT PRIMARY KEY,
    seq INTEGER UNIQUE,
    local_counter INTEGER UNIQUE,
    receipt INTEGER,
    envelope BLOB NOT NULL,
    CHECK (seq IS NOT NULL OR local_counter IS NOT NULL)
) STRICT;
-- Reserve acknowledged positions before their envelopes arrive. A conflicting
-- replay must fail in the same transaction that would advance the cursor.
CREATE UNIQUE INDEX IF NOT EXISTS reserved_position ON journal(COALESCE(seq,receipt));
CREATE INDEX IF NOT EXISTS outbox ON journal(local_counter) WHERE seq IS NULL;
CREATE TABLE IF NOT EXISTS checkpoint (
    singleton INTEGER PRIMARY KEY CHECK (singleton=1),
    seq INTEGER NOT NULL,
    sealed TEXT NOT NULL
) STRICT;
-- Local UI settings, earlier device-only addresses and closed tabs.
CREATE TABLE IF NOT EXISTS local_state (
    slot INTEGER PRIMARY KEY,
    sealed TEXT NOT NULL
) STRICT;
-- The pending flag and random identity reveal no address or visit time.
-- 1 is waiting to send, 2 belongs to the one durable in-flight batch.
CREATE TABLE IF NOT EXISTS visits (
    id TEXT PRIMARY KEY,
    sealed TEXT NOT NULL,
    received INTEGER NOT NULL,
    pending INTEGER NOT NULL CHECK(pending IN (0,1,2))
) STRICT;
CREATE INDEX IF NOT EXISTS visits_waiting ON visits(pending) WHERE pending<>0;
