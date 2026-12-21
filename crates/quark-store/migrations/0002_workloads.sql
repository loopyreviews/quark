-- Stage 2: what the scheduler and the controllers need beyond the tables of 0001.

-- Why a queued job waits, as the last scheduling pass worked it out, so reading a job or the queue
-- does not have to plan again.
ALTER TABLE jobs ADD COLUMN queue_position INTEGER;
ALTER TABLE jobs ADD COLUMN waiting_on TEXT NOT NULL DEFAULT '[]';   -- [job id]
ALTER TABLE jobs ADD COLUMN estimated_start INTEGER;
-- Delete the record and its logs once the job has finished (DELETE /pipelines, ?replace=true).
ALTER TABLE jobs ADD COLUMN discard INTEGER NOT NULL DEFAULT 0;
-- cu_used holds the final total once every interval of the job is closed.
ALTER TABLE jobs ADD COLUMN cu_settled INTEGER NOT NULL DEFAULT 0;

-- Jobs that are not finished, for the scheduler and the job controller.
CREATE INDEX jobs_unfinished ON jobs(state)
    WHERE state IN ('queued', 'starting', 'running');

-- One row per pod Quark has admitted: the scheduler's record of what holds room on which node.
-- A row is written in the same transaction that admits its workload, before the pod exists, so a
-- restart between the two finds the row and creates the pod. When the workload no longer wants the
-- pod, `ended_at` is set; the row is deleted only once the cluster has let the pod go, so the room
-- stays counted while the pod is still terminating.
CREATE TABLE pods (
    name          TEXT PRIMARY KEY,              -- <workload id>-<attempt or generation>-<index>
    workload_id   TEXT NOT NULL,
    kind          TEXT NOT NULL,                 -- job | service
    user_id       TEXT NOT NULL,
    namespace     TEXT NOT NULL,
    generation    INTEGER NOT NULL,              -- the job's attempt, or the service's generation
    idx           INTEGER NOT NULL,              -- worker or replica index
    node          TEXT NOT NULL,
    resources     TEXT NOT NULL,                 -- Resources of this pod alone
    cu_rate       REAL NOT NULL,                 -- fixed at admission
    priority      INTEGER NOT NULL,
    preemptible   INTEGER NOT NULL DEFAULT 0,
    admitted_at   INTEGER NOT NULL,
    deadline_at   INTEGER,                       -- job deadline or service expiry; NULL for persistent
    uid           TEXT,                          -- the cluster's id for the pod, once it was seen
    ready         INTEGER NOT NULL DEFAULT 0,
    waiting_since INTEGER,                       -- first seen unable to pull its image
    ended_at      INTEGER
) STRICT;
CREATE INDEX pods_workload ON pods(workload_id);

CREATE INDEX services_live ON services(state) WHERE deleted_at IS NULL;
CREATE INDEX services_pipeline ON services(user_id, pipeline) WHERE pipeline IS NOT NULL;
CREATE INDEX usage_open_all ON usage_intervals(ended_at) WHERE ended_at IS NULL;
CREATE INDEX usage_end ON usage_intervals(ended_at);
