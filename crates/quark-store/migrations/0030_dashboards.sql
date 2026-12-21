-- Membership is independent of the dashboard's target. Editing a chart must
-- neither orphan a manifest dashboard nor adopt a standalone one.
ALTER TABLE dashboards ADD COLUMN pipeline TEXT;
CREATE INDEX dashboards_pipeline ON dashboards(user_id, pipeline);

-- Keep the lifetime counter cheap even with years of ledger history. Only
-- count settled intervals, once, in the same transaction that closes them.
CREATE TABLE settled_cu (
    user_id TEXT PRIMARY KEY,
    units REAL NOT NULL
) STRICT;
INSERT INTO settled_cu SELECT user_id, sum(cu_rate * max(0, ended_at - started_at) / 3600000.0)
    FROM usage_intervals WHERE ended_at IS NOT NULL GROUP BY user_id;

CREATE TRIGGER settle_finished_run AFTER INSERT ON usage_intervals
WHEN NEW.ended_at IS NOT NULL
BEGIN
    INSERT INTO settled_cu VALUES (NEW.user_id, NEW.cu_rate * max(0, NEW.ended_at - NEW.started_at) / 3600000.0)
    ON CONFLICT(user_id) DO UPDATE SET units = units + excluded.units;
END;
CREATE TRIGGER settle_open_run AFTER UPDATE OF ended_at ON usage_intervals
WHEN OLD.ended_at IS NULL AND NEW.ended_at IS NOT NULL
BEGIN
    INSERT INTO settled_cu VALUES (NEW.user_id, NEW.cu_rate * max(0, NEW.ended_at - NEW.started_at) / 3600000.0)
    ON CONFLICT(user_id) DO UPDATE SET units = units + excluded.units;
END;
