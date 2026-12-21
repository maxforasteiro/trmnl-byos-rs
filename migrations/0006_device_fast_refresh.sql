ALTER TABLE device ADD COLUMN fast_refresh INTEGER NOT NULL DEFAULT 0 CHECK (fast_refresh IN (0,1));
