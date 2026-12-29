DROP INDEX idx_prompts_pin_order_unique;
DROP INDEX idx_prompts_mini_list;

ALTER TABLE prompts RENAME COLUMN pin_order TO old_pin_order;
ALTER TABLE prompts ADD COLUMN pin_order INTEGER
  CHECK (pin_order IS NULL OR pin_order > 0);

UPDATE prompts SET pin_order = old_pin_order WHERE is_pinned = 1;

-- Keep current manual positions. Recover overflow archived by the v19 bridge.
WITH archived AS MATERIALIZED (
 SELECT p.id, (SELECT coalesce(max(pin_order),0) FROM prompts)
 + row_number() OVER (ORDER BY a.pin_order NULLS LAST,p.id) AS pos
 FROM prompts p JOIN legacy_upgrade_pin_order a ON a.prompt_id=p.id
 WHERE p.is_pinned=0 AND (a.pin_order>5 OR a.pin_order IS NULL)
)

UPDATE prompts SET is_pinned=1,pin_order=archived.pos
FROM archived WHERE prompts.id=archived.id;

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

CREATE TABLE usage_start (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), started_at INTEGER NOT NULL, local_date TEXT NOT NULL
);
-- Keep historical events when a prompt is deleted. No clipboard payload.
CREATE TABLE copy_events (
 id TEXT PRIMARY KEY NOT NULL, prompt_id TEXT NOT NULL, copied_at INTEGER NOT NULL,
 copy_date TEXT NOT NULL, source TEXT NOT NULL CHECK(source IN ('main','quick','sticky'))
);
CREATE INDEX copy_events_prompt_date ON copy_events(prompt_id,copy_date,copied_at);
CREATE INDEX copy_events_date ON copy_events(copy_date);
CREATE TABLE glossary (id TEXT PRIMARY KEY NOT NULL, entry TEXT NOT NULL CHECK(json_valid(entry)));
CREATE TABLE rules (text TEXT PRIMARY KEY NOT NULL);
CREATE TABLE prompt_rules (
 prompt_id TEXT NOT NULL REFERENCES prompts(id) ON DELETE CASCADE,
 rule TEXT NOT NULL REFERENCES rules(text), PRIMARY KEY(prompt_id,rule)
);
