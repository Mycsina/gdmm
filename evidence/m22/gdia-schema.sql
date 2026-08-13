-- GDIA userdata.db schema dump (read-only), 2026-08-13
-- Source: CrossOver bottle, drive_c/users/crossover/AppData/Local/EvilSoft/IAGD/data/userdata.db
-- (231,395,328 bytes, mtime 2026-07-27 20:11; SQLite 3, WAL mode; IA:GD 1.5.9702.23804)
-- table BuddyItemRecord_v2
CREATE TABLE BuddyItemRecord_v2 (id_item TEXT not null, record TEXT not null, primary key (id_item, record));

-- table BuddySubscription
CREATE TABLE BuddySubscription (Id INTEGER not null, Nickname TEXT, LastSyncTimestamp INTEGER, IsHidden INTEGER, primary key (Id));

-- table ComputedItemStat
CREATE TABLE ComputedItemStat (Id INTEGER not null, playeritemid INTEGER, stat TEXT, value REAL, primary key (Id));

-- table DatabaseItemStat_v2
CREATE TABLE DatabaseItemStat_v2 (id_databaseitemstat  integer primary key autoincrement, id_databaseitem INTEGER, Stat TEXT, TextValue TEXT, val1 REAL, constraint FK_95F02CAE foreign key (id_databaseitem) references DatabaseItem_v2);

-- table DatabaseItem_v2
CREATE TABLE DatabaseItem_v2 (id_databaseitem INTEGER not null, baserecord TEXT unique, name TEXT, hash INTEGER, namelowercase TEXT, primary key (id_databaseitem));

-- table ItemTag
CREATE TABLE ItemTag (Tag TEXT not null, Name TEXT, primary key (Tag));

-- table PlayerItem
CREATE TABLE "PlayerItem" (
	"Id"	INTEGER NOT NULL,
	"baserecord"	TEXT,
	"PrefixRecord"	TEXT,
	"SuffixRecord"	TEXT,
	"ModifierRecord"	TEXT,
	"TransmuteRecord"	TEXT,
	"Seed"	INTEGER,
	"MateriaRecord"	TEXT,
	"RelicCompletionBonusRecord"	NUMERIC,
	"RelicSeed"	INTEGER,
	"EnchantmentRecord"	TEXT,
	"PrefixRarity"	INTEGER,
	"UNKNOWN"	INTEGER,
	"EnchantmentSeed"	INTEGER,
	"MateriaCombines"	INTEGER,
	"StackCount"	INTEGER,
	"Name"	TEXT,
	"namelowercase"	TEXT,
	"Rarity"	TEXT,
	"LevelRequirement"	REAL,
	"Mod"	TEXT,
	"IsHardcore"	INTEGER,
	"cloudid"	TEXT,
	"cloud_hassync"	INTEGER,
	"created_at"	INTEGER, AscendantAffixNameRecord TEXT, AscendantAffix2hNameRecord TEXT, RerollsUsed INT, "AffixRerollsUsed" INTEGER,
	PRIMARY KEY("Id")
);

-- table PlayerItemRecord
CREATE TABLE PlayerItemRecord (PlayerItemId INTEGER not null, Record TEXT not null, primary key (PlayerItemId, Record));

-- table ReplicaItem2
CREATE TABLE ReplicaItem2 (Id INTEGER not null, playeritemid INTEGER unique, buddyitemid TEXT unique, primary key (Id));

-- table ReplicaItemRow
CREATE TABLE ReplicaItemRow (Id INTEGER not null, replicaitemid INTEGER, Type INTEGER, Text TEXT, TextLowercase TEXT, primary key (Id));

-- table buddyitems_v6
CREATE TABLE buddyitems_v6 (id_item_remote TEXT not null, id_buddy INTEGER not null, baserecord TEXT, prefixrecord TEXT, suffixrecord TEXT, modifierrecord TEXT, transmuterecord TEXT, materiarecord TEXT, stackcount INTEGER, ishardcore INTEGER, mod TEXT, name TEXT, namelowercase TEXT, levelrequirement REAL, created_at INTEGER, rarity TEXT, prefixrarity INTEGER, seed INTEGER, relicseed INTEGER, enchantmentseed INTEGER, AscendantAffixNameRecord TEXT, AscendantAffix2hNameRecord TEXT, RerollsUsed INTEGER, "AffixRerollsUsed" INTEGER, primary key (id_item_remote, id_buddy));

-- table deletedplayeritem_v3
CREATE TABLE deletedplayeritem_v3 (id TEXT not null, primary key (id));

-- table hibernate_unique_key
CREATE TABLE hibernate_unique_key ( next_hi INTEGER );

-- index idx_computeditemstat_playeritemid
CREATE INDEX idx_computeditemstat_playeritemid on ComputedItemStat (playeritemid);

-- index idx_computeditemstat_stat_value
CREATE INDEX idx_computeditemstat_stat_value on ComputedItemStat (stat, value);

-- index idx_databaseitemstatv2_parent
CREATE INDEX idx_databaseitemstatv2_parent on DatabaseItemStat_v2 (id_databaseitem);

-- index idx_databaseitemstatv2_parent_stat
CREATE INDEX idx_databaseitemstatv2_parent_stat on DatabaseItemStat_v2 (id_databaseitem);

-- index idx_databaseitemstatv2_stat
CREATE INDEX idx_databaseitemstatv2_stat on DatabaseItemStat_v2 (Stat);

-- index idx_databaseitemstatv2_tv
CREATE INDEX idx_databaseitemstatv2_tv on DatabaseItemStat_v2 (TextValue);

-- index idx_databaseitemv2_baserecord
CREATE INDEX idx_databaseitemv2_baserecord on DatabaseItem_v2 (baserecord);

-- index idx_databaseitemv2_record
CREATE INDEX idx_databaseitemv2_record on DatabaseItem_v2 (baserecord);

-- index idx_playeritem_baserecord
CREATE INDEX idx_playeritem_baserecord on PlayerItem (baserecord);

-- index idx_playeritem_levelreq
CREATE INDEX idx_playeritem_levelreq on PlayerItem (LevelRequirement);

-- index idx_playeritem_lowercasename
CREATE INDEX idx_playeritem_lowercasename on PlayerItem (namelowercase);

-- index idx_playeritem_name
CREATE INDEX idx_playeritem_name on PlayerItem (name, Id);

-- index idx_playeritem_prefix
CREATE INDEX idx_playeritem_prefix on PlayerItem (PrefixRecord);

-- index idx_playeritem_rarity
CREATE INDEX idx_playeritem_rarity on PlayerItem (Rarity);

-- index idx_playeritem_suffix
CREATE INDEX idx_playeritem_suffix on PlayerItem (SuffixRecord);

-- index idx_playeritemrecord_record
CREATE INDEX idx_playeritemrecord_record on PlayerItemRecord (record);

-- index idx_replicaitem_buddyitemid
CREATE INDEX idx_replicaitem_buddyitemid on ReplicaItem2 (buddyitemid);

-- index idx_replicaitem_playeritemid
CREATE INDEX idx_replicaitem_playeritemid on ReplicaItem2 (playeritemid);

-- index idx_replicaitemstat_replicaitemid
CREATE INDEX idx_replicaitemstat_replicaitemid on ReplicaItemRow (replicaitemid);

-- table itemskill_mapping
CREATE TABLE itemskill_mapping (id_skill INTEGER not null, id_databaseitem INTEGER not null, primary key (id_skill, id_databaseitem));

-- table itemskill_v2
CREATE TABLE itemskill_v2 (id_skill  integer primary key autoincrement, Description TEXT, Name TEXT, Record TEXT, Trigger TEXT, Level INTEGER, id_databaseitem INTEGER);

-- table settings
CREATE TABLE settings (setting TEXT not null, val1 INTEGER, V2 TEXT, primary key (setting));

-- table sqlite_sequence
CREATE TABLE sqlite_sequence(name,seq);

