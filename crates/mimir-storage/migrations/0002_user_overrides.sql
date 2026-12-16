ALTER TABLE items ADD COLUMN user_title TEXT;
ALTER TABLE items ADD COLUMN user_category TEXT;
ALTER TABLE items ADD COLUMN removed_tags_json TEXT NOT NULL DEFAULT '[]';

CREATE INDEX idx_items_owner_url ON items (owner_id, source_url) WHERE deleted_at IS NULL AND source_url IS NOT NULL;
