-- Every Store::open checks merge_stamp, derived_stamp, role_stamp and
-- content_hash = ''. 0010 indexed the other three; 0012 left merge_stamp
-- without an index, so every open scanned canonical_jobs.
CREATE INDEX canonical_jobs_merge_stamp ON canonical_jobs (merge_stamp);
