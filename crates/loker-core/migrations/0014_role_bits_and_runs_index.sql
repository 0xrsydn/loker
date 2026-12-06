-- role_bits holds a job's roles and modifiers as one bit each (Role::bit,
-- Modifier::bit), so a role filter is one AND against a mask built from the
-- filter instead of walking the role JSON of every row. 0 means not built yet:
-- Store::open fills it for every row with a role (canonical_jobs_role_bits_unbuilt).
-- Both search indexes take role_bits in place of role so they still cover every
-- filter. ingestion_runs_source lets the latest run per source be read from an
-- index instead of a correlated scan of every run.
ALTER TABLE canonical_jobs ADD COLUMN role_bits INTEGER NOT NULL DEFAULT 0;
DROP INDEX canonical_jobs_search;
DROP INDEX canonical_jobs_listing;
CREATE INDEX canonical_jobs_search
  ON canonical_jobs (fts_rowid, status, posted, scope, seniority, min_years, role_bits, eligibility, id);
CREATE INDEX canonical_jobs_listing
  ON canonical_jobs (status, posted, id, scope, seniority, min_years, role_bits, eligibility);
CREATE INDEX canonical_jobs_role_bits_unbuilt ON canonical_jobs (id)
  WHERE role IS NOT NULL AND role_bits = 0;
CREATE INDEX ingestion_runs_source ON ingestion_runs (source_id, id);
