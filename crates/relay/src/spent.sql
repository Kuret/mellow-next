-- A delayed retry of an old Invite must not reopen a cancelled or
-- expired ticket. Retain only its random permit digest.
CREATE TABLE retired_invites (
    permit BLOB PRIMARY KEY CHECK (length(permit) = 32)
) STRICT;
CREATE TRIGGER retire_invite AFTER DELETE ON invitations BEGIN
    INSERT OR IGNORE INTO retired_invites VALUES(OLD.permit);
END;
CREATE TRIGGER cancel_issued_links AFTER UPDATE OF revoked ON devices
WHEN NEW.revoked = 1 BEGIN
    DELETE FROM invitations WHERE issuer = NEW.device;
END;
PRAGMA user_version = 4;
