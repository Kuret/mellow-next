-- Both ends are real journal entries. Only positions strictly between
-- them may be absent. Create the table on the first successful transfer.
CREATE TABLE IF NOT EXISTS resume_span (
    start INTEGER PRIMARY KEY CHECK(start>0) REFERENCES journal(seq),
    finish INTEGER NOT NULL UNIQUE CHECK(finish>start) REFERENCES journal(seq),
    proof TEXT NOT NULL
) STRICT;
