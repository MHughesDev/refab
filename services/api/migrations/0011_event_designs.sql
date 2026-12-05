-- Design events name their design and its project (jobs-api.md, "Designs",
-- "Events"). Older events have neither.
ALTER TABLE notifications ADD COLUMN design_id TEXT;
ALTER TABLE notifications ADD COLUMN project_id TEXT;
