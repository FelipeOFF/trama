-- The tag each color shortcut of the thread's menu applies (#160), as the reference keeps a map
-- from color to tag beside its tags (`StoredThreadTags::color_shortcut`). The first click on a
-- color fills its row; deleting the tag empties it, and the next click finds or makes another.

CREATE TABLE IF NOT EXISTS tag_color_shortcuts (
    color  TEXT PRIMARY KEY CHECK (color IN ('orange', 'pink', 'lime', 'purple', 'amber', 'red',
                                             'blue', 'gray')),
    tag_id BLOB NOT NULL REFERENCES tags (id) ON DELETE CASCADE
) STRICT;
