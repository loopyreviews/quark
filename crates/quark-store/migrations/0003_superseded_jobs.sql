-- A pipeline is its newest work. A job whose place in its pipeline a newer job has taken (the
-- same name submitted again, or the pipeline applied again) is superseded: it keeps its record,
-- its logs and its usage, it is still removed with its pipeline, and it no longer counts as the
-- pipeline's when the pipeline is read. Before this, a pipeline that failed once stayed failed
-- however often it was fixed and applied again.
ALTER TABLE jobs ADD COLUMN superseded_at INTEGER;

-- Jobs that already have a newer one of their name in their pipeline.
UPDATE jobs SET superseded_at = (
    SELECT min(n.submitted_at) FROM jobs n
    WHERE n.user_id = jobs.user_id AND n.pipeline = jobs.pipeline AND n.name = jobs.name
      AND (n.submitted_at > jobs.submitted_at
           OR (n.submitted_at = jobs.submitted_at AND n.id > jobs.id))
)
WHERE pipeline IS NOT NULL AND EXISTS (
    SELECT 1 FROM jobs n
    WHERE n.user_id = jobs.user_id AND n.pipeline = jobs.pipeline AND n.name = jobs.name
      AND (n.submitted_at > jobs.submitted_at
           OR (n.submitted_at = jobs.submitted_at AND n.id > jobs.id))
);
