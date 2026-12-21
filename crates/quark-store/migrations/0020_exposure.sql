-- Exposure: controls remember the pipeline that created them, so deleting the pipeline removes
-- them, and finding the ones that ran out does not scan the table.

ALTER TABLE controls ADD COLUMN pipeline TEXT;
CREATE INDEX controls_pipeline ON controls(user_id, pipeline) WHERE pipeline IS NOT NULL;
CREATE INDEX controls_expiry ON controls(expires_at) WHERE expires_at IS NOT NULL;
CREATE INDEX routes_integration ON routes(integration_id) WHERE integration_id IS NOT NULL;
