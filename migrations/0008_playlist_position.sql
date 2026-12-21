ALTER TABLE playlist ADD COLUMN position INTEGER;
UPDATE playlist SET position = id;
