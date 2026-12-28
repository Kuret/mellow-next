-- NULL preserves the proxy credentials of existing relays. A direct relay
-- records only the fingerprint. Its private key never enters a DB backup.
ALTER TABLE server ADD COLUMN direct_pin BLOB
    CHECK (direct_pin IS NULL OR (length(direct_pin) = 32 AND direct_pin <> zeroblob(32)));
PRAGMA user_version = 7;
