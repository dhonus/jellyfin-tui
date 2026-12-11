-- used to make sure albums are downloaded sequentially
ALTER TABLE tracks ADD COLUMN queued_at INTEGER;
