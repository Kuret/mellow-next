-- A recovery slot participates in delivery key changes without membership
-- of any log. Keep the claim digest after consumption to retry a lost reply.
CREATE TABLE recovery (
    slot TEXT PRIMARY KEY REFERENCES admissions(device),
    proof BLOB UNIQUE NOT NULL CHECK (length(proof)=32),
    sealed TEXT CHECK (length(sealed) BETWEEN 56 AND 49152),
    activated TEXT UNIQUE REFERENCES admissions(device),
    CHECK (activated IS NULL OR sealed IS NULL)
) STRICT;
CREATE UNIQUE INDEX one_recovery ON recovery((1)) WHERE sealed IS NOT NULL;
CREATE TRIGGER cancel_recovery AFTER UPDATE OF revoked ON devices
WHEN NEW.revoked = 1 BEGIN
    UPDATE recovery SET sealed=NULL WHERE slot=NEW.device;
END;
PRAGMA user_version = 6;
