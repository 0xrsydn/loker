-- merge_stamp names the merge rules (dedup::STAMP) that built a canonical
-- job's JSON from its listings. An ingest rebuilds a job only when one of its
-- listings changes, so without this a fix to the merge would never reach jobs
-- whose listings stay the same. A row with a different stamp is merged again
-- from its stored listings when the store opens; 0 merges every row once.
ALTER TABLE canonical_jobs ADD COLUMN merge_stamp INTEGER NOT NULL DEFAULT 0;
