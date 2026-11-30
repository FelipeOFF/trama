-- A startup failure reports its saved error even if the runtime falls before delivery.
ALTER TABLE turns ADD COLUMN native_start_failed INTEGER NOT NULL DEFAULT 0
    CHECK (native_start_failed IN (0, 1));
