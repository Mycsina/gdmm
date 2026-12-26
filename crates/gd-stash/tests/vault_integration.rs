use gd_model::items::ItemDb;
use gd_stash::{
    Direction, GameSession, ItemState, OperationState, OutgoingRequest, ReceiptOutcome, Scope,
    TransferTarget, Vault, VaultFilter,
    mailbox::Mailbox,
    protocol::SessionKey,
    simulator::{CrashPoint, ExecutionOutcome, SimulatedGameEndpoint},
};
use rusqlite::Connection;
use tempfile::TempDir;

fn create_synthetic_gdia_db(path: &std::path::Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "
        CREATE TABLE PlayerItem (
            Id INTEGER PRIMARY KEY,
            BaseRecord TEXT,
            PrefixRecord TEXT,
            SuffixRecord TEXT,
            ModifierRecord TEXT,
            TransmuteRecord TEXT,
            Seed INTEGER,
            MateriaRecord TEXT,
            RelicCompletionBonusRecord TEXT,
            RelicSeed INTEGER,
            EnchantmentRecord TEXT,
            EnchantmentSeed INTEGER,
            MateriaCombines INTEGER,
            StackCount INTEGER,
            Mod TEXT,
            IsHardcore INTEGER,
            Name TEXT,
            NameLowercase TEXT,
            Rarity TEXT,
            LevelRequirement REAL,
            PrefixRarity INTEGER,
            CloudId TEXT,
            cloud_hassync INTEGER,
            created_at INTEGER,
            unknown INTEGER,
            AscendantAffixNameRecord TEXT,
            AscendantAffix2hNameRecord TEXT,
            RerollsUsed INTEGER,
            AffixRerollsUsed INTEGER
        );
        CREATE TABLE DatabaseItem_v2 (
            id_databaseitem INTEGER PRIMARY KEY,
            baserecord TEXT,
            name TEXT
        );
        INSERT INTO DatabaseItem_v2 (id_databaseitem, baserecord, name) VALUES
            (1, 'records/items/gearhead/d001_head.dbr', 'Lokarr''s Gaze'),
            (2, 'records/items/gearring/d002_ring.dbr', 'Leovinus'' Ring'),
            (3, 'records/items/gearhead/d003_badseed.dbr', 'Corrupt Seed Helm');
        CREATE TABLE ReplicaItem2 (
            Id INTEGER PRIMARY KEY,
            PlayerItemId INTEGER
        );
        CREATE TABLE ReplicaItemRow (
            Id INTEGER PRIMARY KEY,
            ReplicaItemId INTEGER,
            Type INTEGER,
            Text TEXT
        );
        -- Row 1: normal softcore item with negative signed seed (-1 -> u32::MAX)
        INSERT INTO PlayerItem (
            Id, BaseRecord, PrefixRecord, SuffixRecord, Seed, RelicSeed, EnchantmentSeed,
            StackCount, Mod, IsHardcore, Name, Rarity, LevelRequirement, RerollsUsed, AffixRerollsUsed
        ) VALUES (
            1, 'records/items/gearhead/d001_head.dbr', 'records/items/lootaffixes/prefix/a01.dbr', '',
            -1, -2147483648, 0, 1, '', 0, 'Lokarr''s Gaze', 'Epic', 1.0, 0, 0
        );
        -- Row 2: physically identical duplicate of Row 1 (must get a distinct UUID!)
        INSERT INTO PlayerItem (
            Id, BaseRecord, PrefixRecord, SuffixRecord, Seed, RelicSeed, EnchantmentSeed,
            StackCount, Mod, IsHardcore, Name, Rarity, LevelRequirement, RerollsUsed, AffixRerollsUsed
        ) VALUES (
            2, 'records/items/gearhead/d001_head.dbr', 'records/items/lootaffixes/prefix/a01.dbr', '',
            -1, -2147483648, 0, 1, '', 0, 'Lokarr''s Gaze', 'Epic', 1.0, 0, 0
        );
        -- Row 3: hardcore item
        INSERT INTO PlayerItem (
            Id, BaseRecord, Seed, StackCount, Mod, IsHardcore, Name, Rarity, LevelRequirement
        ) VALUES (
            3, 'records/items/gearring/d002_ring.dbr', 12345, 1, '', 1, 'Leovinus'' Ring', 'Epic', 1.0
        );
        -- Row 4: out-of-range seed (must be quarantined, NOT crash migration!)
        INSERT INTO PlayerItem (
            Id, BaseRecord, Seed, RelicSeed, StackCount, Mod, IsHardcore, Name
        ) VALUES (
            4, 'records/items/gearhead/d003_badseed.dbr', 100, 4294967296, 1, '', 0, 'Corrupt Seed Helm'
        );
        -- Replica lines for Row 1 + one orphan replica line
        INSERT INTO ReplicaItem2 (Id, PlayerItemId) VALUES (10, 1), (11, 9999);
        INSERT INTO ReplicaItemRow (Id, ReplicaItemId, Type, Text) VALUES
            (100, 10, 0, '+40% Experience Gained'),
            (101, 10, 1, '+1 to All Skills'),
            (102, 11, 0, 'Orphaned tooltip line');
        ",
    )
    .unwrap();
}

fn test_session(session_id: &str, now: i64) -> GameSession {
    GameSession {
        session_id: session_id.into(),
        game_build: "26655545".into(),
        abi_revision: "verified-test-v1".into(),
        state_revision: 1,
        character_id: Some("CCarlos".into()),
        scope: Some(Scope {
            hardcore: false,
            mod_name: String::new(),
        }),
        multiplayer: Some(false),
        loading: false,
        waiting: false,
        transfer_open: true,
        shared_tab_count: 6,
        staging_tab: 6,
        outgoing_tab: 5,
        build_verified: true,
        deposit_enabled: true,
        extract_enabled: true,
        lease_expires_at_ms: now + 5_000,
    }
}

#[test]
fn lossless_gdia_migration_preserves_duplicates_signed_seeds_quarantine_and_idempotency() {
    let dir = TempDir::new().unwrap();
    let legacy_db = dir.path().join("userdata.db");
    let vault_db = dir.path().join("vault.sqlite3");
    let backup_db = dir.path().join("vault-backup.sqlite3");
    create_synthetic_gdia_db(&legacy_db);

    let mut vault = Vault::open(&vault_db).unwrap();
    let report = vault
        .migrate_gdia(&legacy_db, "legacy-gen-1", None)
        .unwrap();
    assert_eq!(report.legacy_player_item_count, 4);
    assert_eq!(report.imported_available, 3);
    assert_eq!(report.imported_quarantined, 1);
    assert_eq!(report.already_migrated, 0);
    assert_eq!(report.legacy_replica_line_count, 3);
    assert_eq!(report.imported_replica_lines, 2);
    assert_eq!(report.retained_orphan_replica_lines, 1);

    // Repeating migration with the same generation adds zero rows.
    let rerun = vault
        .migrate_gdia(&legacy_db, "legacy-gen-1", None)
        .unwrap();
    assert_eq!(rerun.imported_available, 0);
    assert_eq!(rerun.imported_quarantined, 0);
    assert_eq!(rerun.already_migrated, 4);

    let summary = vault.summary().unwrap();
    assert_eq!(summary.total_items, 4);
    assert_eq!(summary.available, 3);
    assert_eq!(summary.quarantined, 1);
    assert_eq!(summary.softcore, 3);
    assert_eq!(summary.hardcore, 1);

    // Both identical copies exist with distinct UUIDs and exact signed-to-u32 seeds.
    let copies = vault
        .query_items(&VaultFilter {
            base_record: Some("records/items/gearhead/d001_head.dbr"),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(copies.len(), 2);
    assert_ne!(copies[0].item_id, copies[1].item_id);
    assert_eq!(copies[0].content_hash, copies[1].content_hash);
    assert_eq!(copies[0].descriptor.item_seed, Some(u32::MAX));
    assert_eq!(copies[0].descriptor.raw_item_seed, Some(-1));
    assert_eq!(copies[0].descriptor.component_seed, Some(2_147_483_648));
    assert_eq!(
        copies[0].descriptor.raw_component_seed,
        Some(-2_147_483_648)
    );

    // Replica text search finds the item with "+40% Experience Gained".
    let by_replica = vault
        .query_items(&VaultFilter {
            text: Some("Experience Gained"),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(by_replica.len(), 1);
    assert_eq!(
        vault.replica_lines(&by_replica[0].item_id).unwrap().len(),
        2
    );

    // Export to InventorySnapshot preserves physical duplicates with Vault source identity.
    let mut item_db = ItemDb::default();
    item_db
        .by_path
        .insert("records/items/gearhead/d001_head.dbr".into(), 0);
    let snap = vault
        .to_inventory_snapshot(&item_db, Some(false), Some(""))
        .unwrap();
    assert_eq!(snap.items.len(), 2);
    assert!(
        snap.items
            .iter()
            .all(|it| it.instance_id.starts_with("vault:"))
    );
    assert_ne!(snap.items[0].instance_id, snap.items[1].instance_id);

    // Online backup produces matching logical hash.
    let backup = vault.backup_to(&backup_db).unwrap();
    let restored = Vault::open(&backup_db).unwrap();
    assert_eq!(backup.logical_hash, restored.logical_hash().unwrap());
}

#[test]
fn simulator_outgoing_incoming_rejections_and_crash_quarantine() {
    let dir = TempDir::new().unwrap();
    let legacy_db = dir.path().join("userdata.db");
    let vault_db = dir.path().join("vault.sqlite3");
    let bridge = dir.path().join("bridge");
    create_synthetic_gdia_db(&legacy_db);

    let mut vault = Vault::open(&vault_db).unwrap();
    vault
        .migrate_gdia(&legacy_db, "legacy-gen-1", None)
        .unwrap();

    let copies = vault
        .query_items(&VaultFilter {
            base_record: Some("records/items/gearhead/d001_head.dbr"),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(copies.len(), 2);
    let first = &copies[0];
    let second = &copies[1];

    let now = 1_800_000_000_000i64;
    let session_id = "4a211e97-8442-4451-bdcb-af7476a76aba";
    let key = SessionKey::from_bytes([7u8; 32]);
    let mailbox = Mailbox::open(&bridge, session_id, key).unwrap();
    let session = test_session(session_id, now);
    let mut game = SimulatedGameEndpoint::new(session.clone(), 4).unwrap();

    // 1. Happy path outgoing transfer of first duplicate copy -> second remains Available.
    let op1_id = "11111111-1111-4111-8111-111111111111";
    let op1 = vault
        .reserve_outgoing(
            &mailbox,
            &OutgoingRequest {
                op_id: op1_id.into(),
                item_id: first.item_id.clone(),
                expected_revision: first.revision,
                content_hash: first.content_hash,
                scope: Scope {
                    hardcore: false,
                    mod_name: String::new(),
                },
                target: TransferTarget { tab: 5 },
                expected_state_revision: 1,
            },
            &session,
            now,
        )
        .unwrap();
    assert_eq!(op1.state, OperationState::Reserved);
    assert_eq!(
        vault.get_item(&first.item_id).unwrap().unwrap().state,
        ItemState::Reserved
    );
    assert_eq!(
        vault.get_item(&second.item_id).unwrap().unwrap().state,
        ItemState::Available
    );

    assert_eq!(vault.flush_outbox(&mailbox, now).unwrap(), 1);
    let prepared = game.prepare(&mailbox, op1_id, now + 100).unwrap();
    assert_eq!(
        vault
            .accept_receipt(&mailbox, &prepared, now + 150)
            .unwrap(),
        ReceiptOutcome::Advanced(OperationState::Prepared)
    );
    vault
        .authorize(&mailbox, op1_id, &session, now + 200)
        .unwrap();
    assert_eq!(vault.flush_outbox(&mailbox, now + 210).unwrap(), 1);
    assert_eq!(
        game.execute(
            &mailbox,
            op1_id,
            Direction::ToGame,
            now + 250,
            CrashPoint::None
        )
        .unwrap(),
        ExecutionOutcome::Applied
    );
    assert_eq!(game.count(5), 1);
    let ingested = vault.ingest_receipts(&mailbox, op1_id, now + 300).unwrap();
    assert!(!ingested.is_empty());
    assert_eq!(
        vault.operation(op1_id).unwrap().unwrap().state,
        OperationState::AppliedPendingSave
    );
    let save_ev = game.save(op1_id).unwrap();
    vault
        .confirm_saved(&mailbox, op1_id, &save_ev, now + 400)
        .unwrap();
    assert_eq!(
        vault.operation(op1_id).unwrap().unwrap().state,
        OperationState::GameOwned
    );
    assert_eq!(
        vault.get_item(&first.item_id).unwrap().unwrap().state,
        ItemState::GameOwned
    );
    assert_eq!(
        vault.get_item(&second.item_id).unwrap().unwrap().state,
        ItemState::Available
    );

    // 2. Closed stash pre-mutation rejection safely releases second copy back to Available.
    game.session.transfer_open = false;
    let op2_id = "22222222-2222-4222-8222-222222222222";
    vault
        .reserve_outgoing(
            &mailbox,
            &OutgoingRequest {
                op_id: op2_id.into(),
                item_id: second.item_id.clone(),
                expected_revision: second.revision,
                content_hash: second.content_hash,
                scope: Scope {
                    hardcore: false,
                    mod_name: String::new(),
                },
                target: TransferTarget { tab: 5 },
                expected_state_revision: 1,
            },
            &session,
            now + 500,
        )
        .unwrap();
    vault.flush_outbox(&mailbox, now + 510).unwrap();
    let rej = game.prepare(&mailbox, op2_id, now + 550).unwrap();
    vault.accept_receipt(&mailbox, &rej, now + 560).unwrap();
    assert_eq!(
        vault.get_item(&second.item_id).unwrap().unwrap().state,
        ItemState::Available
    );
    game.session.transfer_open = true;

    // 3. Crash after mutation -> recovery quarantines item (never double-transferable!).
    let second_fresh = vault.get_item(&second.item_id).unwrap().unwrap();
    let op3_id = "33333333-3333-4333-8333-333333333333";
    vault
        .reserve_outgoing(
            &mailbox,
            &OutgoingRequest {
                op_id: op3_id.into(),
                item_id: second_fresh.item_id.clone(),
                expected_revision: second_fresh.revision,
                content_hash: second_fresh.content_hash,
                scope: Scope {
                    hardcore: false,
                    mod_name: String::new(),
                },
                target: TransferTarget { tab: 5 },
                expected_state_revision: 1,
            },
            &session,
            now + 600,
        )
        .unwrap();
    vault.flush_outbox(&mailbox, now + 610).unwrap();
    let prep3 = game.prepare(&mailbox, op3_id, now + 620).unwrap();
    vault.accept_receipt(&mailbox, &prep3, now + 630).unwrap();
    vault
        .authorize(&mailbox, op3_id, &session, now + 640)
        .unwrap();
    vault.flush_outbox(&mailbox, now + 650).unwrap();
    assert_eq!(
        game.execute(
            &mailbox,
            op3_id,
            Direction::ToGame,
            now + 660,
            CrashPoint::AfterMutation
        )
        .unwrap(),
        ExecutionOutcome::Interrupted(CrashPoint::AfterMutation)
    );
    let quarantined = vault
        .recover_session(session_id, now + 20_000, true)
        .unwrap();
    assert_eq!(quarantined, 1);
    assert_eq!(
        vault.get_item(&second.item_id).unwrap().unwrap().state,
        ItemState::Quarantined
    );
    assert_eq!(vault.summary().unwrap().unresolved_reconciliations, 1);

    // 4. Incoming staging extraction happy path -> item becomes Available in vault.
    let mut incoming_desc = first.descriptor.clone();
    incoming_desc.base_record = Some("records/items/gearhead/d099_new.dbr".into());
    incoming_desc.item_seed = Some(98765);
    incoming_desc.raw_item_seed = Some(98765);
    let placement_id = "55555555-5555-4555-8555-555555555555";
    game.place_saved(6, placement_id, incoming_desc).unwrap();
    let op4_id = "44444444-4444-4444-8444-444444444444";
    let obs = game
        .observe(&mailbox, op4_id, placement_id, now + 690)
        .unwrap();
    let op4 = vault
        .observe_incoming(&mailbox, &obs, &session, now + 700)
        .unwrap();
    assert_eq!(op4.direction, Direction::ToVault);
    assert_eq!(
        vault.get_item(&op4.item_id).unwrap().unwrap().state,
        ItemState::IncomingPending
    );
    vault
        .authorize(&mailbox, op4_id, &session, now + 740)
        .unwrap();
    vault.flush_outbox(&mailbox, now + 750).unwrap();
    assert_eq!(
        game.execute(
            &mailbox,
            op4_id,
            Direction::ToVault,
            now + 760,
            CrashPoint::None
        )
        .unwrap(),
        ExecutionOutcome::Applied
    );
    vault.ingest_receipts(&mailbox, op4_id, now + 770).unwrap();
    let save4 = game.save(op4_id).unwrap();
    vault
        .confirm_saved(&mailbox, op4_id, &save4, now + 780)
        .unwrap();
    assert_eq!(
        vault.get_item(&op4.item_id).unwrap().unwrap().state,
        ItemState::Available
    );
}
