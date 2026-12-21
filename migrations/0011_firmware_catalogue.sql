ALTER TABLE firmware ADD COLUMN target TEXT;
ALTER TABLE device ADD COLUMN firmware_target TEXT;
CREATE UNIQUE INDEX firmware_target_version ON firmware (target, version) WHERE target IS NOT NULL;
ALTER TABLE device ADD COLUMN firmware_served_id INTEGER REFERENCES firmware(id) ON DELETE SET NULL;
ALTER TABLE device ADD COLUMN firmware_served_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE device ADD COLUMN firmware_served_at TEXT;
-- count -1 = "target changed, offer pending" (also covers a switch back to official firmware, target NULL)
CREATE TRIGGER device_firmware_target_reset AFTER UPDATE OF firmware_target ON device WHEN OLD.firmware_target IS NOT NEW.firmware_target
BEGIN
  UPDATE device SET firmware_served_id = NULL, firmware_served_count = -1, firmware_served_at = NULL WHERE id = NEW.id;
END;
