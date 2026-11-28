CREATE TABLE IF NOT EXISTS turn_image_warnings (
    turn_id BLOB PRIMARY KEY REFERENCES turns (id) ON DELETE CASCADE,
    image_count INTEGER NOT NULL CHECK (image_count > 0)
) STRICT;
