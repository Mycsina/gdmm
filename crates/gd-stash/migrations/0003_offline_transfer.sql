CREATE TABLE offline_transfer (
    stash_path BLOB PRIMARY KEY NOT NULL,
    item_id TEXT NOT NULL UNIQUE REFERENCES vault_item(item_id),
    before_hash BLOB NOT NULL CHECK (length(before_hash) = 32),
    after_hash BLOB NOT NULL CHECK (length(after_hash) = 32)
) STRICT;
