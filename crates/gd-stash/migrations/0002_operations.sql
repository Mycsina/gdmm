CREATE TABLE transfer_op (
    op_id TEXT PRIMARY KEY NOT NULL,
    item_id TEXT NOT NULL REFERENCES vault_item(item_id),
    direction TEXT NOT NULL CHECK (direction IN ('to_game', 'to_vault')),
    request_hash BLOB NOT NULL CHECK (length(request_hash) = 32),
    expected_revision INTEGER NOT NULL CHECK (expected_revision > 0),
    session_id TEXT NOT NULL,
    scope BLOB NOT NULL,
    request BLOB NOT NULL,
    state TEXT NOT NULL CHECK (state IN (
        'reserved', 'prepare_published', 'prepared', 'execute_published', 'claimed',
        'applied_pending_save', 'game_owned', 'released', 'incoming_pending',
        'authorized', 'extracted_pending_save', 'available', 'reconciliation_required'
    )),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    deadline INTEGER NOT NULL,
    terminal INTEGER NOT NULL CHECK (terminal IN (0, 1)),
    error_code TEXT,
    CHECK (terminal = (state IN ('game_owned', 'released', 'available', 'reconciliation_required')))
) STRICT;
CREATE UNIQUE INDEX one_active_operation ON transfer_op(item_id) WHERE terminal = 0;
CREATE INDEX transfer_session ON transfer_op(session_id, terminal);

CREATE TABLE operation_event (
    event_id INTEGER PRIMARY KEY,
    op_id TEXT NOT NULL REFERENCES transfer_op(op_id),
    from_state TEXT,
    to_state TEXT NOT NULL,
    error_code TEXT,
    created_at INTEGER NOT NULL
) STRICT;
CREATE TRIGGER operation_event_no_update BEFORE UPDATE ON operation_event
BEGIN SELECT RAISE(ABORT, 'operation events are append-only'); END;
CREATE TRIGGER operation_event_no_delete BEFORE DELETE ON operation_event
BEGIN SELECT RAISE(ABORT, 'operation events are append-only'); END;

CREATE TABLE outbox (
    message_id TEXT PRIMARY KEY NOT NULL,
    op_id TEXT NOT NULL REFERENCES transfer_op(op_id),
    message_kind TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    payload BLOB NOT NULL,
    payload_hash BLOB NOT NULL CHECK (length(payload_hash) = 32),
    created_at INTEGER NOT NULL,
    published_at INTEGER,
    acknowledged_at INTEGER,
    UNIQUE (op_id, message_kind)
) STRICT;

CREATE TABLE receipt (
    op_id TEXT NOT NULL REFERENCES transfer_op(op_id),
    phase TEXT NOT NULL,
    payload BLOB NOT NULL,
    payload_hash BLOB NOT NULL CHECK (length(payload_hash) = 32),
    received_at INTEGER NOT NULL,
    PRIMARY KEY (op_id, phase)
) STRICT;

CREATE TABLE mailbox_inbox (
    message_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    sequence INTEGER NOT NULL,
    op_id TEXT NOT NULL REFERENCES transfer_op(op_id),
    payload_hash BLOB NOT NULL CHECK (length(payload_hash) = 32),
    received_at INTEGER NOT NULL,
    UNIQUE (session_id, sequence)
) STRICT;

CREATE TABLE reconciliation_case (
    case_id INTEGER PRIMARY KEY,
    item_id TEXT REFERENCES vault_item(item_id),
    op_id TEXT REFERENCES transfer_op(op_id),
    migration_id TEXT REFERENCES migration_run(migration_id),
    reason TEXT NOT NULL,
    evidence BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    resolved_at INTEGER,
    CHECK (op_id IS NOT NULL OR migration_id IS NOT NULL)
) STRICT;
CREATE INDEX reconciliation_item ON reconciliation_case(item_id, resolved_at);

CREATE TABLE game_snapshot (
    op_id TEXT NOT NULL REFERENCES transfer_op(op_id),
    phase TEXT NOT NULL,
    evidence BLOB NOT NULL,
    PRIMARY KEY (op_id, phase)
) STRICT;
