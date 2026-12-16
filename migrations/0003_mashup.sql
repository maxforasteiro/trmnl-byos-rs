ALTER TABLE extension ADD COLUMN template_half_horizontal TEXT;
ALTER TABLE extension ADD COLUMN template_half_vertical TEXT;
ALTER TABLE extension ADD COLUMN template_quadrant TEXT;
ALTER TABLE extension ADD COLUMN template_shared TEXT;

ALTER TABLE playlist_item ADD COLUMN mashup TEXT CHECK (mashup IS NULL OR json_valid(mashup));
ALTER TABLE playlist_item ADD COLUMN text_scale_level TEXT CHECK (text_scale_level IS NULL OR text_scale_level IN ('small','regular','large','xlarge'));

ALTER TABLE device ADD COLUMN scale_level TEXT CHECK (scale_level IS NULL OR scale_level IN ('xxsmall','xsmall','small','regular','large','xlarge','xxlarge'));
