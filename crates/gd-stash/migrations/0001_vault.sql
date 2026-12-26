CREATE TABLE service_meta (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    vault_id TEXT NOT NULL,
    schema_version INTEGER NOT NULL,
    inventory_revision INTEGER NOT NULL CHECK (inventory_revision >= 0)
) STRICT;

CREATE TABLE vault_item (
    item_id TEXT PRIMARY KEY NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    base_record TEXT NOT NULL,
    hardcore INTEGER CHECK (hardcore IN (0, 1)),
    mod_name TEXT,
    quantity INTEGER CHECK (quantity >= 0),
    descriptor_version INTEGER NOT NULL CHECK (descriptor_version > 0),
    descriptor BLOB NOT NULL,
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),
    state TEXT NOT NULL CHECK (state IN (
        'available', 'reserved', 'incoming_pending', 'game_pending',
        'game_owned', 'quarantined', 'retired'
    )),
    display_name TEXT,
    rarity TEXT,
    level_requirement REAL,
    unresolved_reason TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;
CREATE INDEX vault_scope ON vault_item(state, hardcore, mod_name);
CREATE INDEX vault_base ON vault_item(base_record);
CREATE INDEX vault_content ON vault_item(content_hash);

CREATE TABLE item_origin (
    item_id TEXT NOT NULL REFERENCES vault_item(item_id),
    source_id TEXT NOT NULL,
    source_key TEXT NOT NULL,
    raw_record BLOB NOT NULL,
    PRIMARY KEY (source_id, source_key)
) STRICT;

CREATE TABLE migration_run (
    migration_id TEXT PRIMARY KEY NOT NULL,
    source_id TEXT NOT NULL UNIQUE,
    source_path TEXT NOT NULL,
    source_manifest_json TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('running', 'complete')),
    started_at INTEGER NOT NULL,
    completed_at INTEGER,
    stats TEXT
) STRICT;

CREATE TABLE legacy_evidence (
    id INTEGER PRIMARY KEY,
    migration_id TEXT NOT NULL REFERENCES migration_run(migration_id),
    kind TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE TABLE replica_capture (
    capture_id TEXT PRIMARY KEY NOT NULL,
    item_id TEXT NOT NULL REFERENCES vault_item(item_id),
    content_hash BLOB NOT NULL CHECK (length(content_hash) = 32),
    game_build TEXT,
    locale TEXT,
    source TEXT NOT NULL,
    captured_at INTEGER NOT NULL
) STRICT;
CREATE INDEX replica_item ON replica_capture(item_id);

CREATE TABLE replica_line (
    capture_id TEXT NOT NULL REFERENCES replica_capture(capture_id),
    ordinal INTEGER NOT NULL,
    legacy_replica_id INTEGER,
    legacy_line_id INTEGER,
    text_class INTEGER,
    raw_text TEXT,
    PRIMARY KEY (capture_id, ordinal)
) STRICT;
