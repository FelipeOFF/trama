ALTER TABLE turns ADD COLUMN model_effort TEXT
    CHECK (model_effort IN ('minimal', 'low', 'medium', 'high', 'xhigh', 'max'));
