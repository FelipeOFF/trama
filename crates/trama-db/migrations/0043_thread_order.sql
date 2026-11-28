-- The place of a thread in the order the person drags in the sidebar (#144, L20), among the
-- threads listed with it: the smallest first. A thread never dragged has none.
ALTER TABLE thread_marks ADD COLUMN manual_position INTEGER;
