-- A merge keeps the oldest canonical job and deletes the others. merged_jobs
-- remembers where each deleted id went, so a link to it can follow the job:
-- into_id is always the surviving job, never another merged id (a later merge
-- of the survivor repoints these rows). A row never names an existing job: a
-- deleted id that is assigned again (new_canonical) drops its row.
CREATE TABLE merged_jobs (
  id        TEXT PRIMARY KEY,
  into_id   TEXT NOT NULL,
  merged_at TEXT NOT NULL
);
CREATE INDEX merged_jobs_into ON merged_jobs (into_id);
