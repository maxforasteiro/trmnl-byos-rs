ALTER TABLE firmware ADD COLUMN target TEXT;
ALTER TABLE device ADD COLUMN firmware_target TEXT;
CREATE UNIQUE INDEX firmware_target_version ON firmware (target, version) WHERE target IS NOT NULL;
ALTER TABLE device ADD COLUMN firmware_served_id INTEGER REFERENCES firmware(id) ON DELETE SET NULL;
ALTER TABLE device ADD COLUMN firmware_served_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE device ADD COLUMN firmware_served_at TEXT;
