ALTER TABLE playlist_item ADD COLUMN refresh_rate INTEGER;
ALTER TABLE extension ADD COLUMN honor_cache_headers BOOLEAN NOT NULL DEFAULT 0;
ALTER TABLE extension_exchange ADD COLUMN expires TEXT NOT NULL DEFAULT '[]';
