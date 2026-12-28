-- Public fingerprints only. A device can skip several planned rotations
-- without ever reconnecting to a retired TLS key.
CREATE TABLE retired_relay_keys (
    generation INTEGER PRIMARY KEY CHECK (generation > 0),
    pin BLOB NOT NULL UNIQUE CHECK (length(pin) = 32 AND pin <> zeroblob(32))
) STRICT;
PRAGMA user_version=9;
