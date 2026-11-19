CREATE TABLE legacy_upgrade_migration_history (
    version INTEGER PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);

CREATE TABLE legacy_upgrade_pin_order (
    prompt_id TEXT PRIMARY KEY,
    pin_order INTEGER
);
