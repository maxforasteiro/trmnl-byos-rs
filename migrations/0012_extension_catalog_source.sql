ALTER TABLE extension ADD COLUMN catalog_id TEXT;
ALTER TABLE extension ADD COLUMN catalog_version TEXT;

CREATE TABLE extension_backup (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  extension_id INTEGER NOT NULL REFERENCES extension(id) ON UPDATE CASCADE ON DELETE CASCADE,
  catalog_version TEXT,
  snapshot TEXT NOT NULL CHECK (json_valid(snapshot)),
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now'))
);

CREATE INDEX extension_backup_extension_id_index ON extension_backup(extension_id);
