-- Versions 0004–0006 are used by the Skill Hub development line.
DROP INDEX idx_prompts_pin_order_unique;
DROP INDEX idx_prompts_mini_list;

ALTER TABLE prompts RENAME COLUMN pin_order TO old_pin_order;
ALTER TABLE prompts ADD COLUMN pin_order INTEGER
  CHECK (pin_order IS NULL OR pin_order > 0);

UPDATE prompts SET pin_order = old_pin_order WHERE is_pinned = 1;

WITH legacy_pins AS MATERIALIZED (
  SELECT id,
    (SELECT COALESCE(MAX(pin_order), 0) FROM prompts)
      + ROW_NUMBER() OVER (ORDER BY copy_count DESC, updated_at DESC, id ASC) AS new_pin_order
  FROM prompts
  WHERE is_pinned = 1 AND old_pin_order IS NULL
)
UPDATE prompts
SET pin_order = legacy_pins.new_pin_order
FROM legacy_pins
WHERE prompts.id = legacy_pins.id;

ALTER TABLE prompts DROP COLUMN old_pin_order;

CREATE UNIQUE INDEX idx_prompts_pin_order_unique
  ON prompts(pin_order) WHERE pin_order IS NOT NULL;

CREATE INDEX idx_prompts_mini_list
  ON prompts(is_pinned, pin_order);
