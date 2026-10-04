use crate::store::Store;
use crate::vocab::{SparseBuilder, SparseStat, StatVocab};
use gd_data::record::{FieldValue, Record};

/// Equipment slots (mirrors the game's gear UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    Head,
    Shoulders,
    Chest,
    Hands,
    Legs,
    Waist,
    Feet,
    Amulet,
    Medal,
    Ring1,
    Ring2,
    MainHand,
    OffHand,
    Relic,
}

pub const SLOTS: &[Slot] = &[
    Slot::Head,
    Slot::Shoulders,
    Slot::Chest,
    Slot::Hands,
    Slot::Legs,
    Slot::Waist,
    Slot::Feet,
    Slot::Amulet,
    Slot::Medal,
    Slot::Ring1,
    Slot::Ring2,
    Slot::MainHand,
    Slot::OffHand,
    Slot::Relic,
];

/// Contribution of a slot's local armor to the character-sheet average.
/// Waist armor is added to every hit region; the six protective slots are
/// weighted by the installed combat-region chances (which sum to 100%).
pub fn armor_slot_weight(slot: Slot) -> Option<f32> {
    Some(match slot {
        Slot::Head => 0.15,
        Slot::Shoulders => 0.15,
        Slot::Chest => 0.26,
        Slot::Hands => 0.12,
        Slot::Legs => 0.20,
        Slot::Feet => 0.12,
        Slot::Waist => 1.0,
        _ => return None,
    })
}

impl Slot {
    pub fn name(&self) -> &'static str {
        match self {
            Slot::Head => "Head",
            Slot::Shoulders => "Shoulders",
            Slot::Chest => "Chest",
            Slot::Hands => "Hands",
            Slot::Legs => "Legs",
            Slot::Waist => "Waist",
            Slot::Feet => "Feet",
            Slot::Amulet => "Amulet",
            Slot::Medal => "Medal",
            Slot::Ring1 => "Ring 1",
            Slot::Ring2 => "Ring 2",
            Slot::MainHand => "Main Hand",
            Slot::OffHand => "Off Hand",
            Slot::Relic => "Relic",
        }
    }
}

/// Slot-applicability flags declared by augments (`ItemEnchantment`) and
/// components (`ItemRelic` crafting materials) to select which equipment they
/// socket into. Verified against the installed base + GDX1-3 data on
/// 2026-08-02:
///
/// * armor/jewelry: `head`, `shoulders`, `chest`, `hands`, `legs`, `waist`,
///   `feet`, `amulet`, `medal`, `ring`.
/// * melee weapons use `sword`/`axe`/`mace`/`dagger`/`scepter` and a `2h`
///   variant for two-handers (`sword2h`/`axe2h`/`mace2h`/`spear2h`); there is
///   no plain `spear` flag.
/// * ranged weapons use `ranged1h`/`ranged2h` — `gun1h`/`gun2h` never occur
///   in the data (kept below as accepted aliases for mods).
/// * offhands use `shield` (`WeaponArmor_Shield`) and `offhand`
///   (`WeaponArmor_Offhand`, i.e. foci/caster offhands); there is no `focus`
///   flag in the data (kept as an accepted alias).
/// * `bracelet` exists as a field on every addon but is always 0 in base/DLC
///   data; kept as an alias for the ring slots. `relic` likewise never
///   occurs (relics accept no addons in the current data).
pub const SLOT_FLAGS: &[&str] = &[
    "head",
    "shoulders",
    "chest",
    "hands",
    "legs",
    "waist",
    "feet",
    "amulet",
    "medal",
    "ring",
    "bracelet",
    "sword",
    "sword2h",
    "axe",
    "axe2h",
    "mace",
    "mace2h",
    "dagger",
    "scepter",
    "spear2h",
    "ranged1h",
    "ranged2h",
    "gun1h",
    "gun2h",
    "shield",
    "offhand",
    "focus",
    "relic",
];

/// Is `name` a recognized slot-applicability flag (a member of [`SLOT_FLAGS`])?
///
/// Used when parsing addon records so that non-flag fields that happen to be
/// set to 1.0 (e.g. `craftingMaterial`, `physicsMass`, `scale`,
/// `levelRequirement`) are never mistaken for applicability flags.
pub fn is_slot_flag(name: &str) -> bool {
    SLOT_FLAGS.contains(&name)
}

/// Affix-pool family of a `LootRandomizerTable` under
/// `records/items/lootaffixes/` (prefix/suffix trees). The game does not store
/// an item -> affix-table assignment in the records; the pool a table feeds is
/// encoded in the table's own name (the same taxonomy GrimTools and the mod
/// community use). Each family maps to the equipment slots that roll from its
/// tables:
///
/// * `Armor` — the protective slots; Waist also accepts `Jewelry` tables.
/// * `Jewelry` — amulet, medal, rings, and Waist (accessory tables; armor and
///   jewelry leaves are deliberately mixed inside them, e.g. the acceptance
///   fixture's `b_ar040_ar_f` suffix rolls on an amulet).
/// * `JewelryRing` — ring-only tables (`accessory_ring`).
/// * `Weapon1h` / `Weapon2h` — main-hand (and dual-wield offhand) weapons by
///   hand; includes `weapon_caster*` (data-verified 1h-only) and GDX3's
///   `weaponmelee1h`/`weaponrange1h`/`weapon2h_offense` naming.
/// * `WeaponAny` — generic weapon tables (`weapon`, `we`, `wecaster`,
///   `weaponcaster`) that span both hands.
/// * `Focus` — caster offhands (`weapon_focus*`, `off_%damage_fo*`).
/// * `Shield` — shields (`weapon_shield*`, `protection_sh`, `ch_shield*`).
///
/// Tables with no family token (`resistshigh`, `alldamage*_caster`,
/// `classes_*`, `classskills*`, `base_*`) are generic equipment affixes and
/// feed both `Armor` and `Jewelry`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AffixFamily {
    Armor,
    Jewelry,
    JewelryRing,
    Weapon1h,
    Weapon2h,
    WeaponAny,
    Focus,
    Shield,
}

impl AffixFamily {
    pub const COUNT: usize = 8;

    pub fn index(self) -> usize {
        self as usize
    }
}

/// The affix families a table's name encodes, in a stable order. Unknown
/// tables default to the equipment families (`Armor` + `Jewelry`), so a table
/// the classifier does not recognize never silently loses affixes — it can
/// only ever over-allow onto equipment, never onto weapons.
pub fn table_affix_families(table_name: &str) -> Vec<AffixFamily> {
    let name = table_name.to_ascii_lowercase();
    let tokens: Vec<&str> = name
        .split(['_', '.', '%'])
        .filter(|t| !t.is_empty())
        .collect();
    let has = |t: &str| tokens.contains(&t);
    let any_contains = |sub: &str| tokens.iter().any(|x| x.contains(sub));
    let any_start = |pre: &str| tokens.iter().any(|x| x.starts_with(pre));
    // Conduit of Eldritch Secrets / Badge of Mastery are medals. Their names
    // carry class tokens ("arcanist", ...) that must not be read as families.
    if any_contains("conduit") || any_contains("badgeofmastery") {
        return vec![AffixFamily::Jewelry];
    }
    let mut out: Vec<AffixFamily> = Vec::new();
    if has("shield") || has("sh") || any_contains("shield") {
        out.push(AffixFamily::Shield);
    }
    if any_contains("focus") || has("fo") || any_start("fo") {
        out.push(AffixFamily::Focus);
    }
    if has("ring") || any_start("ring") {
        out.push(AffixFamily::JewelryRing);
    }
    if has("armor") || has("ar") || any_start("ar") {
        out.push(AffixFamily::Armor);
    }
    if has("accessory") || has("je") || any_start("je") {
        out.push(AffixFamily::Jewelry);
    }
    let one_hand = any_contains("we1h")
        || any_contains("weaponmelee1h")
        || any_contains("weaponrange1h")
        || any_contains("weapon1h")
        || has("all1h")
        || any_start("1h")
        // Caster tables are 1h weapons (verified against their melee1h leaves);
        // the element combines with "caster" into one token ("casterfire").
        || (has("weapon") && any_start("caster"));
    let two_hand = any_contains("we2h")
        || any_contains("weaponmelee2h")
        || any_contains("weaponrange2h")
        || any_contains("weapon2h")
        || has("all2h")
        || any_start("2h");
    if one_hand {
        out.push(AffixFamily::Weapon1h);
    }
    if two_hand {
        out.push(AffixFamily::Weapon2h);
    }
    // Focus/shield tables are offhand-only; a `weapon_*` prefix there names
    // the offhand pool, not a main-hand weapon pool.
    if !one_hand
        && !two_hand
        && !out.contains(&AffixFamily::Focus)
        && !out.contains(&AffixFamily::Shield)
        && (has("weapon") || has("we") || any_contains("wecaster") || any_contains("weaponcaster"))
    {
        out.push(AffixFamily::WeaponAny);
    }
    if out.is_empty() {
        out.extend([AffixFamily::Armor, AffixFamily::Jewelry]);
    }
    out
}

/// The affix families an equipped item rolls from, derived from its slot and
/// real weapon type. Relics take no prefix/suffix and return an empty list.
pub fn affix_families_for_item(item: &Item) -> Vec<AffixFamily> {
    match item.slot {
        Slot::Head | Slot::Shoulders | Slot::Chest | Slot::Hands | Slot::Legs | Slot::Feet => {
            vec![AffixFamily::Armor]
        }
        // Installed data and multiple unmodded saved belts show ordinary
        // accessory-table affixes on Waist. Ring-only tables stay excluded.
        Slot::Waist => vec![AffixFamily::Armor, AffixFamily::Jewelry],
        Slot::Amulet | Slot::Medal => vec![AffixFamily::Jewelry],
        Slot::Ring1 | Slot::Ring2 => vec![AffixFamily::Jewelry, AffixFamily::JewelryRing],
        Slot::MainHand => {
            let two_hand = item.two_hand
                || item.type_name == "WeaponMagical_Staff"
                || item.type_name == "WeaponMelee_Spear2h";
            if two_hand {
                vec![AffixFamily::Weapon2h, AffixFamily::WeaponAny]
            } else {
                vec![AffixFamily::Weapon1h, AffixFamily::WeaponAny]
            }
        }
        Slot::OffHand => match item.type_name.as_str() {
            "WeaponArmor_Shield" => vec![AffixFamily::Shield],
            "WeaponArmor_Offhand" => vec![AffixFamily::Focus],
            // A dual-wielded second weapon rolls the 1h weapon pool.
            _ => vec![AffixFamily::Weapon1h, AffixFamily::WeaponAny],
        },
        Slot::Relic => Vec::new(),
    }
}

/// Whether `affix_path` is reachable on this exact item: it must appear as a
/// `LootRandomizer` leaf of at least one `LootRandomizerTable` whose family
/// matches the item's slot/type (see [`table_affix_families`]).
pub fn affix_reachable(db: &ItemDb, affix_path: &str, is_prefix: bool, item: &Item) -> bool {
    let families = affix_families_for_item(item);
    if families.is_empty() {
        return false;
    }
    // Ascended affix leaves live outside the /prefix/ and /suffix/
    // directories and carry no slot marker; they are reachable as either.
    let ascended = affix_ascended_tier(db, affix_path).is_some();
    if ascended {
        return ascended_affix_allowed_on(db, affix_path, item);
    }
    db.relic_bonus_tables.iter().any(|(table, leaves)| {
        if table.contains("/completionrelics/") {
            return false;
        }
        if !leaves.iter().any(|leaf| leaf == affix_path) {
            return false;
        }
        let prefix_table = table.contains("/lootaffixes/prefix/");
        let suffix_table = table.contains("/lootaffixes/suffix/");
        if !(prefix_table || suffix_table) || is_prefix != prefix_table {
            return false;
        }
        table_affix_families(table.rsplit('/').next().unwrap_or(table))
            .iter()
            .any(|family| families.contains(family))
    })
}

/// The equipment slot(s) a slot-applicability flag covers. Weapon flags all
/// cover the main-hand slot; per-subtype applicability is resolved against the
/// equipped item by [`flag_applies_to_item`]. Ring flags cover *both* ring
/// slots so a ring augment/component is offered to either.
pub fn flag_slots(flag: &str) -> &'static [Slot] {
    match flag {
        "head" => &[Slot::Head],
        "shoulders" => &[Slot::Shoulders],
        "chest" => &[Slot::Chest],
        "hands" => &[Slot::Hands],
        "legs" => &[Slot::Legs],
        "waist" => &[Slot::Waist],
        "feet" => &[Slot::Feet],
        "amulet" => &[Slot::Amulet],
        "medal" => &[Slot::Medal],
        "ring" | "bracelet" => &[Slot::Ring1, Slot::Ring2],
        "sword" | "sword2h" | "axe" | "axe2h" | "mace" | "mace2h" | "dagger" | "scepter"
        | "spear2h" | "ranged1h" | "ranged2h" | "gun1h" | "gun2h" => &[Slot::MainHand],
        "shield" | "offhand" | "focus" => &[Slot::OffHand],
        "relic" => &[Slot::Relic],
        _ => &[],
    }
}

/// Does a slot-applicability flag apply to the given equipment slot? Ring
/// flags cover both ring slots; weapon flags cover the main-hand slot
/// regardless of subtype (the subtype is matched per item by
/// [`flag_applies_to_item`]).
pub fn flag_matches_slot(flag: &str, slot: Slot) -> bool {
    flag_slots(flag).contains(&slot)
}

/// The slot-applicability flags accepted by a weapon record, derived from its
/// `type_name` and the parsed `two_hand` flag. Two-hand variants are selected
/// by `two_hand` rather than by name suffix so that any record (e.g. from a
/// mod) whose name omits the `2h` marker still resolves to the correct flags.
pub fn weapon_flags(type_name: &str, two_hand: bool) -> &'static [&'static str] {
    match type_name {
        "WeaponMelee_Sword" | "WeaponMelee_Sword2h" if two_hand => &["sword2h"],
        "WeaponMelee_Sword" | "WeaponMelee_Sword2h" => &["sword"],
        "WeaponMelee_Axe" | "WeaponMelee_Axe2h" if two_hand => &["axe2h"],
        "WeaponMelee_Axe" | "WeaponMelee_Axe2h" => &["axe"],
        "WeaponMelee_Mace" | "WeaponMelee_Mace2h" if two_hand => &["mace2h"],
        "WeaponMelee_Mace" | "WeaponMelee_Mace2h" => &["mace"],
        "WeaponMelee_Dagger" => &["dagger"],
        "WeaponMelee_Scepter" => &["scepter"],
        "WeaponMelee_Spear2h" => &["spear2h"],
        "WeaponHunting_Ranged1h" => &["ranged1h"],
        "WeaponHunting_Ranged2h" => &["ranged2h"],
        // Staffs accept no known addon flag in the current data.
        "WeaponMagical_Staff" => &[],
        "WeaponArmor_Shield" => &["shield"],
        "WeaponArmor_Offhand" => &["offhand"],
        _ => &[],
    }
}

/// The slot-applicability flags an equipped item accepts: an augment or
/// component may be applied to this item iff it declares at least one of the
/// returned flags. Armor/jewelry/relic flags come from the equipment slot;
/// weapon flags come from the item's real `type_name` and `two_hand`, so a
/// `sword` augment is only offered to swords and a `ranged1h` augment only to
/// one-handed guns — never the whole main-hand pool.
pub fn flags_for_item(item: &Item) -> &'static [&'static str] {
    match item.slot {
        Slot::Head => &["head"],
        Slot::Shoulders => &["shoulders"],
        Slot::Chest => &["chest"],
        Slot::Hands => &["hands"],
        Slot::Legs => &["legs"],
        Slot::Waist => &["waist"],
        Slot::Feet => &["feet"],
        Slot::Amulet => &["amulet"],
        Slot::Medal => &["medal"],
        Slot::Ring1 | Slot::Ring2 => &["ring", "bracelet"],
        Slot::Relic => &["relic"],
        Slot::MainHand | Slot::OffHand => weapon_flags(&item.type_name, item.two_hand),
    }
}

/// Does a slot-applicability flag apply to this specific equipment item?
pub fn flag_applies_to_item(flag: &str, item: &Item) -> bool {
    flags_for_item(item).contains(&flag)
}

/// Can this augment/component (whose `augment_slots` list declares its
/// enabled flags) be applied to the given equipment item? True iff the addon
/// declares at least one flag the item accepts.
pub fn addon_matches_item(addon: &Item, item: &Item) -> bool {
    addon
        .augment_slots
        .iter()
        .any(|(flag, enabled)| *enabled && flag_applies_to_item(flag, item))
}

/// The equipment slot an item record fills, or `None` if the record is not
/// gear. Only genuine weapon/armor/jewelry/relic records map to a slot;
/// records that merely share the `Weapon` prefix with gear (e.g.
/// `WeaponEnchantmentPak`, `WeaponTrail` — weapon FX/animation records) are
/// rejected so they never pollute the search pool.
pub fn slot_for_type(t: &str) -> Option<Slot> {
    Some(match t {
        "ArmorProtective_Head" => Slot::Head,
        "ArmorProtective_Shoulders" => Slot::Shoulders,
        "ArmorProtective_Chest" => Slot::Chest,
        "ArmorProtective_Hands" => Slot::Hands,
        "ArmorProtective_Legs" => Slot::Legs,
        "ArmorProtective_Waist" => Slot::Waist,
        "ArmorProtective_Feet" => Slot::Feet,
        "ArmorJewelry_Amulet" => Slot::Amulet,
        "ArmorJewelry_Medal" => Slot::Medal,
        "ArmorJewelry_Ring" => Slot::Ring1,
        "ItemRelic" | "ItemArtifact" => Slot::Relic,
        "WeaponArmor_Offhand" | "WeaponArmor_Shield" => Slot::OffHand,
        "WeaponMelee_Sword"
        | "WeaponMelee_Sword2h"
        | "WeaponMelee_Axe"
        | "WeaponMelee_Axe2h"
        | "WeaponMelee_Mace"
        | "WeaponMelee_Mace2h"
        | "WeaponMelee_Dagger"
        | "WeaponMelee_Scepter"
        | "WeaponMelee_Spear2h"
        | "WeaponHunting_Ranged1h"
        | "WeaponHunting_Ranged2h"
        | "WeaponMagical_Staff" => Slot::MainHand,
        _ => return None,
    })
}

pub fn is_gear_type(t: &str) -> bool {
    slot_for_type(t).is_some()
}

/// The equipment slots a base item fills when equipped. Rings can go into
/// either ring slot, so a ring item populates both Ring1 and Ring2 pools.
pub fn fill_slots(slot: Slot) -> &'static [Slot] {
    match slot {
        Slot::Ring1 => &[Slot::Ring1, Slot::Ring2],
        Slot::Ring2 => &[Slot::Ring2],
        Slot::Head => &[Slot::Head],
        Slot::Shoulders => &[Slot::Shoulders],
        Slot::Chest => &[Slot::Chest],
        Slot::Hands => &[Slot::Hands],
        Slot::Legs => &[Slot::Legs],
        Slot::Waist => &[Slot::Waist],
        Slot::Feet => &[Slot::Feet],
        Slot::Amulet => &[Slot::Amulet],
        Slot::Medal => &[Slot::Medal],
        Slot::MainHand => &[Slot::MainHand],
        Slot::OffHand => &[Slot::OffHand],
        Slot::Relic => &[Slot::Relic],
    }
}

/// Weapon family relevant to Grim Dawn's separate melee/ranged dual-wield
/// permissions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OneHandWeaponKind {
    Melee,
    Ranged,
}

/// Return the dual-wield family for an actual one-handed weapon record.
pub fn one_hand_weapon_kind(item: &Item) -> Option<OneHandWeaponKind> {
    Some(match item.type_name.as_str() {
        "WeaponHunting_Ranged1h" => OneHandWeaponKind::Ranged,
        "WeaponMelee_Sword"
        | "WeaponMelee_Axe"
        | "WeaponMelee_Mace"
        | "WeaponMelee_Dagger"
        | "WeaponMelee_Scepter" => OneHandWeaponKind::Melee,
        _ => return None,
    })
}

/// Item-aware slot compatibility. One-handed weapons are represented by the
/// database as main-hand records, but may occupy OffHand when a whole build
/// has the matching dual-wield permission.
pub fn item_fills_slot(item: &Item, slot: Slot) -> bool {
    fill_slots(item.slot).contains(&slot)
        || (slot == Slot::OffHand && one_hand_weapon_kind(item).is_some())
}

/// True for dev/sandbox/test records that must not appear in the search pool.
pub fn is_dev_record(path: &str) -> bool {
    path.starts_with("records/sandbox/")
        || path.starts_with("records/developer/")
        || path.contains("/test_")
        || path.contains("_test.dbr")
        || path.starts_with("records/dummy")
}

/// The record-path roots the game reserves for player inventory items: any
/// gear record under these roots is player-usable unconditionally. Some of
/// these records have no references from other records yet are legitimately
/// obtainable (white drops, faction vendor stock, and quest rewards), so
/// eligibility cannot be reference-based for the item namespace.
const ITEM_NAMESPACE_ROOTS: [&str; 3] = [
    "records/items/",
    "records/endlessdungeon/items/",
    "records/storyelements/rewards/",
];

/// The record-path roots that hold actor equipment (NPC appearance pieces,
/// player default body meshes, enemy-worn gear). Gear under these roots is
/// NOT player inventory by construction; a piece becomes player-usable only
/// when a loot-bearing record references it (e.g. the Black Legion /
/// Zealot / Necromancer shoulder drops, Kymon's nemesis shield).
const ACTOR_EQUIPMENT_ROOTS: [&str; 2] =
    ["records/creatures/", "records/endlessdungeon/creatures/"];

/// Whether the record path is a player inventory item namespace root.
fn is_item_namespace(path: &str) -> bool {
    ITEM_NAMESPACE_ROOTS
        .iter()
        .any(|root| path.starts_with(root))
}

/// The gear records the player can never legitimately obtain: gear-typed
/// records outside the item namespace with no loot-bearing reference. A
/// reference is loot-bearing when any non-dev record names the path in a
/// field that is not an actor-appearance field (`default*Piece` on a
/// creature record equips the actor; it never makes the piece obtainable).
///
/// This is a direct-reference predicate, not a recursive loot-table
/// resolution: the installed data contains no item reachable only through a
/// reference chain (every obtainable piece is named directly by a loot
/// table, chest table, creature loot field, ruleset, or reward record), and
/// the scan runs once per store at `build_item_db` time.
fn not_player_usable_paths(store: &Store) -> std::collections::HashSet<String> {
    let mut loot_referenced: std::collections::HashSet<String> = std::collections::HashSet::new();
    for rec in store.records.values() {
        if is_dev_record(&rec.path) {
            continue;
        }
        let actor = ACTOR_EQUIPMENT_ROOTS
            .iter()
            .any(|root| rec.path.starts_with(root));
        for field in &rec.fields {
            if actor && field.name.starts_with("default") && field.name.ends_with("Piece") {
                continue;
            }
            for value in &field.values {
                if let FieldValue::Str(path) = value {
                    loot_referenced.insert(path.clone());
                }
            }
        }
    }
    store
        .records
        .values()
        .filter(|rec| is_gear_type(&rec.type_name))
        .filter(|rec| !is_item_namespace(&rec.path))
        .filter(|rec| !loot_referenced.contains(&rec.path))
        .map(|rec| rec.path.clone())
        .collect()
}

/// Where a weapon can be equipped (main hand only, or also offhand).
pub enum WeaponHand {
    OneHand,
    TwoHand,
    OffHand,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Classification {
    Common,
    Magical,
    Rare,
    Epic,
    Legendary,
    Set,
    Other,
}

/// Installed record families proved to be inventory rows rather than
/// equipable base gear. This is intentionally a closed list: unrecognized
/// Store types remain unknown to ownership-pool classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KnownNonGearKind {
    Component,
    Augment,
    Affix,
    RelicBonus,
    OneShotScroll,
    QuestItem,
    FactionBooster,
    UsableSkill,
    DifficultyUnlock,
    Note,
    DevotionReset,
    AttributeReset,
    FactionWarrant,
    ArtifactFormula,
}

#[derive(Debug, Clone)]
pub struct ItemSkillModifier {
    /// Skill record whose behavior this modifier changes.
    pub modified_skill: String,
    /// Modifier record retained for inspection/debugging.
    pub modifier_skill: String,
    /// Stats contributed only while evaluating `modified_skill` (or a main
    /// skill whose modifier scope contains it).
    pub stats: Vec<SparseStat>,
    /// Skill-local damage conversions: (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: u32,
    pub path: String,
    pub type_name: String,
    pub name: String,
    pub slot: Slot,
    pub level: u8,
    /// Per-level damage scaling percent (weapons); base stats scale with the
    /// item's actual level by this factor. VALIDATED: a10_sword001 (54-89 @
    /// lvl 59, scale 38%) crafts at level 101 to 69-113 = x1.273.
    pub attribute_scale: f32,
    pub classification: Classification,
    pub stats: Vec<SparseStat>,
    /// Damage conversions: (in type, out type, percent).
    pub conversions: Vec<(u8, u8, f32)>,
    /// Skill bonuses from gear: (skill record path, bonus levels), from
    /// augmentSkillName1/2 + augmentSkillLevel1/2.
    pub skill_bonuses: Vec<(String, u8)>,
    /// Mastery-wide skill bonuses: (mastery record path, bonus levels), from
    /// augmentMasteryName1/2 + augmentMasteryLevel1/2.
    pub mastery_bonuses: Vec<(String, u8)>,
    /// `modifiedSkillNameN` + `modifierSkillNameN` pairs resolved through the
    /// referenced Skill_Modifier record. These are never global gear stats.
    pub skill_modifiers: Vec<ItemSkillModifier>,
    /// The pet-bonus stats of the record linked through `petBonusName`: pet
    /// stats never fold into the player sheet or the player's damage pools.
    pub pet_bonus: Vec<SparseStat>,
    /// Armor piercing percent (weapon phys -> pierce conversion of the
    /// weapon-damage pool). Verified on the official forums: converts the
    /// weapon-damage component (weapon + flat phys added to attacks), NOT
    /// skill flat phys; capped at 100%; lowest conversion priority.
    pub pierce_ratio: f32,
    /// (slot_flag_name, enabled) — used by augments.
    pub augment_slots: Vec<(String, bool)>,
    /// Skills granted/modified: (link field, target path).
    pub links: Vec<(String, String)>,
    /// Skills granted by this record (`itemSkillName` + `itemSkillLevelEq` +
    /// `itemSkillAutoController`): the granted skill record path, its level
    /// (numeric or the equip's item-level formula), and the auto-cast
    /// controller when the grant is a proc. Set tiers carry their own
    /// per-tier grants (see `SetRecord::granted_skills`).
    pub granted_skills: Vec<ItemGrant>,
    /// Base attack speed offset + speed-class tag (weapons).
    pub base_attack_speed: f32,
    pub attack_speed_tag: Option<String>,
    /// `lootRandomizerJitter` percent: the engine-level roll range the
    /// affix's stats display in the v1.3 tooltips
    /// (`nominal * (1 ± jitter/100)`). Only affix (`LootRandomizer`) records
    /// carry a nonzero jitter in the installed data (base gear, components,
    /// augments, and sets are fixed; Ascended affixes carry jitter 0).
    pub jitter: f32,
    pub reqs: [u32; 4], // level, strength, dexterity, intelligence
    pub set: Option<String>,
    pub armor: f32,
    pub block: f32,
    pub block_chance: f32,
    /// Authored shield block recovery time in seconds (`blockRecoveryTime`).
    pub block_recovery_seconds: f32,
    /// Dual-wield grant of the item's own granted skill (`itemSkillName`,
    /// resolved through the skill record's `dualWieldOnly` /
    /// `dualRangedOnly` flags). Each Barrelsmith pistol's granted skill
    /// carries `dualRangedOnly = 1` and the in-game tooltip reads "Also
    /// enables the ability to dual wield ranged weapons" (2026-08-13
    /// captures, OCR-verified), so mixed-tier pistol pairs are legal
    /// in-game without the same-set 2-piece tier.
    pub dual_wield_melee: bool,
    pub dual_wield_ranged: bool,
    pub two_hand: bool,
}

const NOISE: &[&str] = &[
    "actorHeight",
    "actorRadius",
    "allowTransparency",
    "maxTransparency",
    "castsShadows",
    "unloadedBoundingBoxExtents",
    "physicsFriction",
    "physicsMass",
    "physicsRestitution",
    "scale",
    "shadowOffsetX",
    "shadowOffsetY",
    "outlineThickness",
    "blockAbsorption",
    "itemCost",
    "itemCostName",
    "lootRandomizerCost",
    "lootRandomizerJitter",
    "marketAdjustmentPercent",
    "itemLevel",
    "levelRequirement",
    "strengthRequirement",
    "dexterityRequirement",
    "intelligenceRequirement",
    "soulbound",
    "cannotPickUp",
    "cannotPickUpMultiple",
    "quest",
    "forcedRelicCompletion",
    "artifactCreateQuantity",
    "artifactCreationCost",
    "itemNameTag",
    "itemText",
    "description",
    "FileDescription",
    "bitmap",
    "mesh",
    "baseTexture",
    "bumpTexture",
    "glowTexture",
    "dropSound",
    "dropSound3D",
    "dropSoundWater",
    "hitSound",
    "swipeSound",
    "blockSound",
    "shader",
    "weaponTrail",
    "characterBaseAttackSpeed",
    "characterBaseAttackSpeedTag",
    "itemClassification",
    "reagent1BaseName",
    "reagent1Quantity",
    "reagentBaseBaseName",
    "reagentBaseQuantity",
    "artifactName",
    "artifactFormulaBitmapName",
    "warpSkin",
    "warpBone",
    "warpMesh",
    "warpTexture",
    "outlineOpacity",
    "tint",
    "outlineTexture",
    "enchantName",
    "enchantDescription",
    "enchantCostFormula",
    "enchantItemName",
    "enchantSound",
    "enchantTexture",
];

fn as_float(v: &FieldValue) -> Option<f32> {
    match v {
        FieldValue::Float(x) => Some(*x),
        FieldValue::UInt(u) => Some(*u as f32),
        FieldValue::Str(_) => None,
    }
}

fn float_last(rec: &Record, name: &str) -> f32 {
    rec.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| f.values.iter().rev().find_map(as_float))
        .unwrap_or(0.0)
}

fn str_first<'a>(rec: &'a Record, name: &str) -> Option<&'a str> {
    rec.fields.iter().find(|f| f.name == name).and_then(|f| {
        f.values.iter().find_map(|v| match v {
            FieldValue::Str(s) => Some(s.as_str()),
            _ => None,
        })
    })
}

/// Extracted stat data shared by items, affixes, and augments.
pub type ExtractedStats = (
    Vec<SparseStat>,
    Vec<(u8, u8, f32)>,
    Vec<(String, String)>,
    Vec<(String, u8)>,
    Vec<(String, u8)>,
);

/// Extract a sparse stat vector + conversions + links from any item-like record.
pub fn extract_stats(rec: &Record, _store: &Store, vocab: &mut StatVocab) -> ExtractedStats {
    let mut builder = SparseBuilder::default();
    let mut conversions = Vec::new();
    let mut links = Vec::new();
    let mut skill_bonuses = Vec::new();
    let mut mastery_bonuses = Vec::new();

    for f in &rec.fields {
        let name = f.name.as_str();
        if NOISE.contains(&name)
            || name.contains("Bitmap")
            || name.contains("Sound")
            || name.contains("FxPak")
            || name.contains("Tex")
        {
            continue;
        }
        // Skill bonuses: augmentSkillNameN + augmentSkillLevelN (string field,
        // must be parsed before the numeric-only early continue).
        if let Some(skill) = name.strip_prefix("augmentSkillName")
            && skill.parse::<u32>().is_ok()
        {
            let lvl = float_last(rec, &format!("augmentSkillLevel{skill}")).round() as u8;
            for v in &f.values {
                if let FieldValue::Str(s) = v {
                    skill_bonuses.push((s.clone(), lvl));
                }
            }
        }
        if let Some(mastery) = name.strip_prefix("augmentMasteryName")
            && mastery.parse::<u32>().is_ok()
        {
            let lvl = float_last(rec, &format!("augmentMasteryLevel{mastery}")).round() as u8;
            for v in &f.values {
                if let FieldValue::Str(s) = v {
                    mastery_bonuses.push((s.clone(), lvl));
                }
            }
        }
        // String links to other records must be retained even when the field
        // has no numeric values. These include relic bonus tables and
        // item-granted/modified skill records.
        for v in &f.values {
            if let FieldValue::Str(s) = v
                && s.ends_with(".dbr")
                && !s.starts_with("records/fx/")
                && !s.starts_with("records/sounds/")
                && !s.starts_with("ui/")
            {
                links.push((name.to_string(), s.clone()));
            }
        }
        let values: Vec<f32> = f.values.iter().filter_map(as_float).collect();
        if values.is_empty() {
            continue;
        }
        // A paired chance field makes this a proc payload (for example,
        // Gildam Arcanum's 4% chance of 70% cooldown reduction), not a
        // permanent character-sheet stat. Chance-based resets/reductions are
        // retained as raw record data but deliberately excluded from the
        // deterministic baseline until proc modeling exists.
        if name == "skillCooldownReduction" && float_last(rec, "skillCooldownReductionChance") > 0.0
        {
            continue;
        }
        // MI base damage: offensiveBase{X} is added on top of offensive{X}.
        if let Some(rest) = name.strip_prefix("offensiveBase") {
            let idx = vocab.intern(&format!("offensive{rest}"));
            for v in values {
                builder.add(idx, v);
            }
            continue;
        }
        // Bonus flat damage ("+X {Type} Damage" on MI weapons, faction
        // gear, and loot affixes): offensiveBonus{Type}{Min,Max} draws
        // exactly like offensive{Type}{Min,Max} in the engine's flat-damage
        // order (GDIA FLAT: Physical, then BonusPhysical), so it joins the
        // same consumed pool. A paired offensiveBonus{Type}Chance marks a
        // chance-gated proc payload; like chance-gated skillCooldownReduction
        // above, those stay out of the deterministic baseline.
        if let Some(rest) = name.strip_prefix("offensiveBonus") {
            let suffix = rest
                .strip_suffix("Min")
                .map(|t| (t, "Min"))
                .or_else(|| rest.strip_suffix("Max").map(|t| (t, "Max")));
            if let Some((ty, suffix)) = suffix {
                let gated = float_last(rec, &format!("offensiveBonus{ty}Chance")) > 0.0;
                if !gated {
                    let idx = vocab.intern(&format!("offensive{ty}{suffix}"));
                    for v in values {
                        builder.add(idx, v);
                    }
                }
                continue;
            }
        }
        if let Some(in_type) = str_first(rec, "conversionInType") {
            if name == "conversionPercentage"
                && let Some(out_type) = str_first(rec, "conversionOutType")
                && let Some((i, o)) =
                    crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
            {
                conversions.push((i, o, float_last(rec, "conversionPercentage")));
            }
            if name == "conversionPercentage2"
                && let Some(out_type) = str_first(rec, "conversionOutType2")
            {
                let in_type = str_first(rec, "conversionInType2").unwrap_or(in_type);
                if let Some((i, o)) =
                    crate::damage::type_index(in_type).zip(crate::damage::type_index(out_type))
                {
                    conversions.push((i, o, float_last(rec, "conversionPercentage2")));
                }
            }
        }

        let idx = vocab.intern(name);
        for v in values {
            builder.add(idx, v);
        }
    }
    (
        builder.build(),
        conversions,
        links,
        skill_bonuses,
        mastery_bonuses,
    )
}

/// Resolve the `petBonusName` link of an item into the pet-bonus record's
/// stat vector. Pet bonuses (e.g. "+32% pet damage") are granted to
/// pet-scaling pets only; they are never folded into the player sheet or the
/// player's damage pools.
fn pet_bonus_stats(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Vec<SparseStat> {
    let Some(path) = rec
        .fields
        .iter()
        .find(|f| f.name == "petBonusName")
        .and_then(|f| {
            f.values.iter().find_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            })
        })
    else {
        return Vec::new();
    };
    let mut bonus_rec = store.get(path);
    // Items point `petBonusName` at a `SkillSecondary_PetModifier` LINK
    // node whose own stat arrays are empty; the actual bonus stats live on
    // the pet-side skill the node modifies (`petSkillName`). Follow that one
    // hop; anything else resolves
    // directly as before.
    if let Some(node) = bonus_rec
        && node.type_name == "SkillSecondary_PetModifier"
    {
        let target = node
            .fields
            .iter()
            .find(|f| f.name == "petSkillName")
            .and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) => Some(s.as_str()),
                    _ => None,
                })
            });
        if let Some(target) = target {
            bonus_rec = store.get(target).or(bonus_rec);
        }
    }
    let Some(bonus_rec) = bonus_rec else {
        return Vec::new();
    };
    let (stats, _, _, _, _) = extract_stats(bonus_rec, store, vocab);
    stats
}

/// Resolve the numbered skill-modifier pairs present on item-like records.
///
/// Grim Dawn stores the target skill on the item, while the actual added
/// damage/conversion lives in a separate `Skill_Modifier` record. Keeping the
/// pair typed prevents these bonuses from leaking into the global sheet.
fn extract_skill_modifiers(
    rec: &Record,
    store: &Store,
    vocab: &mut StatVocab,
) -> Vec<ItemSkillModifier> {
    let mut out = Vec::new();
    for field in &rec.fields {
        let Some(suffix) = field.name.strip_prefix("modifiedSkillName") else {
            continue;
        };
        if suffix.parse::<u32>().is_err() {
            continue;
        }
        let Some(modified_skill) = field.values.iter().find_map(|value| match value {
            FieldValue::Str(path) => Some(path.clone()),
            _ => None,
        }) else {
            continue;
        };
        let Some(modifier_skill) = str_first(rec, &format!("modifierSkillName{suffix}")) else {
            continue;
        };
        let Some(modifier_record) = store.get(modifier_skill) else {
            continue;
        };
        let parsed = crate::skills::parse_skill(modifier_record, store, vocab);
        out.push(ItemSkillModifier {
            modified_skill,
            modifier_skill: modifier_skill.to_string(),
            stats: parsed.level_stats.first().cloned().unwrap_or_default(),
            conversions: parsed.conversions,
        });
    }
    out
}

fn number_at(rec: &Record, field_name: &str, index: usize) -> Option<f32> {
    rec.fields
        .iter()
        .find(|field| field.name == field_name)
        .and_then(|field| field.values.get(index))
        .and_then(as_float)
}

/// Extract per-piece tiers from a scalar `augment*NameN` path and its parallel
/// `*LevelN` tier array. Set records store the identity once; only the level is
/// indexed by piece count. Values never carry forward because the active tier
/// replaces (rather than accumulates) the prior tier in the engine.
fn extract_set_tier_bonuses(
    rec: &Record,
    name_prefix: &str,
    level_prefix: &str,
    tier_count: usize,
) -> Vec<Vec<(String, u8)>> {
    let mut out = vec![Vec::new(); tier_count];
    for field in &rec.fields {
        let Some(suffix) = field.name.strip_prefix(name_prefix) else {
            continue;
        };
        if !suffix.is_empty() && suffix.parse::<u32>().is_err() {
            continue;
        }
        let level_field = format!("{level_prefix}{suffix}");
        let Some(path) = str_first(rec, &field.name) else {
            continue;
        };
        for (tier, bonuses) in out.iter_mut().enumerate() {
            let level = number_at(rec, &level_field, tier).unwrap_or(0.0).round() as u8;
            if level != 0 {
                bonuses.push((path.to_string(), level));
            }
        }
    }
    out
}

fn extract_set_tier_modifiers(
    rec: &Record,
    store: &Store,
    vocab: &mut StatVocab,
    tier_count: usize,
) -> Vec<Vec<ItemSkillModifier>> {
    let mut out = vec![Vec::new(); tier_count];
    for field in &rec.fields {
        let Some(suffix) = field.name.strip_prefix("modifiedSkillName") else {
            continue;
        };
        if suffix.parse::<u32>().is_err() {
            continue;
        }
        let modifier_field = format!("modifierSkillName{suffix}");
        let (Some(modified_skill), Some(modifier_skill)) =
            (str_first(rec, &field.name), str_first(rec, &modifier_field))
        else {
            continue;
        };
        let Some(modifier_record) = store.get(modifier_skill) else {
            continue;
        };
        let parsed = crate::skills::parse_skill(modifier_record, store, vocab);
        for (tier, modifiers) in out.iter_mut().enumerate() {
            if number_at(rec, "itemSkillModifierControl", tier).unwrap_or(0.0) <= 0.0 {
                continue;
            }
            modifiers.push(ItemSkillModifier {
                modified_skill: modified_skill.to_string(),
                modifier_skill: modifier_skill.to_string(),
                stats: parsed.level_stats.first().cloned().unwrap_or_default(),
                conversions: parsed.conversions.clone(),
            });
        }
    }
    out
}

fn extract_set_tier_granted_skills(rec: &Record, tier_count: usize) -> Vec<Vec<ItemGrant>> {
    let mut out = vec![Vec::new(); tier_count];
    for field in &rec.fields {
        let Some(suffix) = field.name.strip_prefix("itemSkillName") else {
            continue;
        };
        // Unlike augmentSkillNameN, the granted-skill field is commonly the
        // unnumbered `itemSkillName` parallel array (for example Barrelsmith's
        // two-piece item_duelist grant). Mods may also use numbered variants.
        if !suffix.is_empty() && suffix.parse::<u32>().is_err() {
            continue;
        }
        let Some(path) = str_first(rec, &field.name) else {
            continue;
        };
        // The tier-level control array (`itemSkillLevel[tier]` > 0 enables
        // the tier) plus the grant's level expression (`itemSkillLevelEq`,
        // e.g. "2" for the mythic Barrelsmith set's Duelist grant). When the
        // control itself exceeds 1 it is the literal level.
        let control_field = format!("itemSkillLevel{suffix}");
        let level_expr = str_first(rec, &format!("itemSkillLevelEq{suffix}"))
            .and_then(GrantLevel::parse)
            .unwrap_or(GrantLevel::Fixed(1));
        let controller_field = format!("itemSkillAutoController{suffix}");
        let auto_controller = str_first(rec, &controller_field).map(|s| s.to_string());
        for (tier, skills) in out.iter_mut().enumerate() {
            let control = number_at(rec, &control_field, tier).unwrap_or(0.0);
            if control <= 0.0 {
                continue;
            }
            let level = if control > 1.0 {
                GrantLevel::Fixed(control.round() as u8)
            } else {
                level_expr
            };
            skills.push(ItemGrant {
                skill: path.to_string(),
                level,
                auto_controller: auto_controller.clone(),
            });
        }
    }
    out
}

/// Parse a gear item record.
pub fn parse_item(rec: &Record, store: &Store, vocab: &mut StatVocab) -> Option<Item> {
    let slot = slot_for_type(&rec.type_name)?;
    let (mut stats, conversions, links, skill_bonuses, mastery_bonuses) =
        extract_stats(rec, store, vocab);
    let skill_modifiers = extract_skill_modifiers(rec, store, vocab);
    let name_tag = str_first(rec, "itemNameTag").map(|s| s.to_string());
    let name = name_tag
        .as_ref()
        .and_then(|t| store.display_name(t))
        .map(|s| s.to_string())
        .or_else(|| str_first(rec, "FileDescription").map(|s| s.to_string()))
        .unwrap_or_else(|| {
            rec.path
                .rsplit('/')
                .next()
                .unwrap_or(&rec.path)
                .trim_end_matches(".dbr")
                .to_string()
        });
    let classification = match str_first(rec, "itemClassification") {
        Some("Common") => Classification::Common,
        Some("Magical") => Classification::Magical,
        Some("Rare") => Classification::Rare,
        Some("Epic") => Classification::Epic,
        Some("Legendary") => Classification::Legendary,
        Some("Set") => Classification::Set,
        _ => Classification::Other,
    };
    let two_hand = rec.type_name.ends_with("2h") || rec.type_name == "WeaponHunting_Ranged2h";
    let set = str_first(rec, "itemSetName").map(|s| s.to_string());
    let armor = armor_slot_weight(slot)
        .map(|_| float_last(rec, "defensiveProtection"))
        .unwrap_or(0.0);
    let block_recovery_seconds = float_last(rec, "blockRecoveryTime").max(0.0);
    // A protective item's `defensiveProtection` is local to its hit region,
    // except belt armor which applies to every region. Store the weighted
    // sheet-average contribution in the normal stat vector so both the full
    // evaluator and search fast path use the same value; keep the raw value in
    // `Item::armor` for inspection.
    if let Some(weight) = armor_slot_weight(slot) {
        let armor_idx = vocab.intern("defensiveProtection");
        stats.retain(|(idx, _)| *idx != armor_idx);
        if armor != 0.0 {
            stats.push((armor_idx, armor * weight));
        }
    }
    let block_recovery_idx = vocab.intern("blockRecoveryTime");
    stats.retain(|(idx, _)| *idx != block_recovery_idx);
    if block_recovery_seconds > 0.0 {
        stats.push((block_recovery_idx, block_recovery_seconds));
    }
    let (dual_wield_melee, dual_wield_ranged) = str_first(rec, "itemSkillName")
        .and_then(|path| store.get(path))
        .map(|skill| {
            (
                float_last(skill, "dualWieldOnly") != 0.0,
                float_last(skill, "dualRangedOnly") != 0.0,
            )
        })
        .unwrap_or((false, false));
    Some(Item {
        id: 0, // assigned by the db
        path: rec.path.clone(),
        type_name: rec.type_name.clone(),
        name,
        slot,
        level: float_last(rec, "itemLevel") as u8,
        attribute_scale: float_last(rec, "attributeScalePercent"),
        classification,
        stats,
        conversions,
        skill_bonuses,
        mastery_bonuses,
        skill_modifiers,
        pet_bonus: pet_bonus_stats(rec, store, vocab),
        augment_slots: vec![],
        links,
        granted_skills: ItemGrant::from_record(rec),
        base_attack_speed: float_last(rec, "characterBaseAttackSpeed"),
        attack_speed_tag: str_first(rec, "characterBaseAttackSpeedTag").map(|s| s.to_string()),
        reqs: [
            float_last(rec, "levelRequirement") as u32,
            float_last(rec, "strengthRequirement") as u32,
            float_last(rec, "dexterityRequirement") as u32,
            float_last(rec, "intelligenceRequirement") as u32,
        ],
        set,
        jitter: float_last(rec, "lootRandomizerJitter"),
        pierce_ratio: float_last(rec, "offensivePierceRatioMin")
            .max(float_last(rec, "offensivePierceRatioMax"))
            .min(100.0),
        armor,
        block: float_last(rec, "defensiveBlock"),
        block_chance: float_last(rec, "defensiveBlockChance"),
        block_recovery_seconds,
        dual_wield_melee,
        dual_wield_ranged,
        two_hand,
    })
}

/// The level of an item-granted skill (`itemSkillLevelEq`): either a fixed
/// number or the equip's item-level formula the game uses for randomizer
/// grants (`itemLevel/4+1` etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantLevel {
    /// A fixed level literal (`"1"`, `"2"`, ...).
    Fixed(u8),
    /// `itemLevel/4+k` (equivalently `(itemLevel*.25)+k`): the grant's level
    /// scales with the equipped base item's level, integer division.
    ItemLevelQuarterPlus(u8),
}

impl GrantLevel {
    /// Parse the `itemSkillLevelEq` string. All authored forms in the
    /// installed data are the fixed literals and the quarter-level formulas.
    pub fn parse(raw: &str) -> Option<GrantLevel> {
        let t = raw.trim();
        if let Ok(n) = t.parse::<u8>() {
            return Some(GrantLevel::Fixed(n));
        }
        let t = t.to_ascii_lowercase().replace(' ', "");
        t.strip_prefix("itemlevel/4+")
            .or_else(|| t.strip_prefix("(itemlevel/4)+"))
            .or_else(|| t.strip_prefix("(itemlevel*.25)+"))
            .and_then(|k| k.parse::<u8>().ok())
            .map(GrantLevel::ItemLevelQuarterPlus)
    }

    /// The effective level against an equip's base item level. Fixed grants
    /// resolve to their literal; formula grants use integer division
    /// (floor), matching the game's tooltip convention.
    pub fn resolve(&self, item_level: u8) -> u8 {
        match self {
            GrantLevel::Fixed(n) => *n,
            GrantLevel::ItemLevelQuarterPlus(k) => (item_level / 4).saturating_add(*k),
        }
    }
}

/// One item-granted skill (`itemSkillName`): the skill record path, its
/// level expression, and the auto-cast controller when the grant is a proc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemGrant {
    pub skill: String,
    pub level: GrantLevel,
    pub auto_controller: Option<String>,
}

impl ItemGrant {
    /// Extract every grant from an item-like record: the `itemSkillName`
    /// field (unnumbered and numbered variants), its parallel
    /// `itemSkillLevelEq` (or `itemSkillLevelN`), and the parallel
    /// `itemSkillAutoController` (or `itemSkillAutoControllerN`).
    pub fn from_record(rec: &Record) -> Vec<ItemGrant> {
        let mut out = Vec::new();
        let controller_of = |name: &str| -> Option<String> {
            rec.fields.iter().find(|f| f.name == name).and_then(|f| {
                f.values.iter().find_map(|v| match v {
                    FieldValue::Str(s) if s.ends_with(".dbr") => Some(s.clone()),
                    _ => None,
                })
            })
        };
        for field in &rec.fields {
            let Some(suffix) = field.name.strip_prefix("itemSkillName") else {
                continue;
            };
            if !suffix.is_empty() && suffix.parse::<u32>().is_err() {
                continue;
            }
            let level = str_first(rec, &format!("itemSkillLevelEq{suffix}"))
                .and_then(GrantLevel::parse)
                .or_else(|| {
                    // Numbered per-level literals (itemSkillLevelN) fall back
                    // to the level-1 value.
                    let lvl = float_last(rec, &format!("itemSkillLevel{suffix}"));
                    (lvl > 0.0).then_some(GrantLevel::Fixed(lvl.round() as u8))
                })
                .unwrap_or(GrantLevel::Fixed(1));
            for value in &field.values {
                if let FieldValue::Str(s) = value
                    && s.ends_with(".dbr")
                {
                    out.push(ItemGrant {
                        skill: s.clone(),
                        level,
                        auto_controller: controller_of(&format!("itemSkillAutoController{suffix}")),
                    });
                }
            }
        }
        out
    }
}

/// A set: member item paths + per-piece-count bonus vectors.
#[derive(Debug, Clone)]
pub struct SetRecord {
    pub path: String,
    pub name: String,
    pub members: Vec<String>,
    /// stats indexed by piece count (index 0 = 1 piece)
    pub stats: Vec<Vec<SparseStat>>,
    pub conversions: Vec<(u8, u8, f32)>,
    /// Skill bonuses indexed by active piece-count tier.
    pub skill_bonuses: Vec<Vec<(String, u8)>>,
    /// Mastery-wide skill bonuses indexed by active piece-count tier.
    pub mastery_bonuses: Vec<Vec<(String, u8)>>,
    /// Targeted skill modifiers indexed by active piece-count tier.
    pub skill_modifiers: Vec<Vec<ItemSkillModifier>>,
    /// Item-granted skills indexed by active piece-count tier.
    pub granted_skills: Vec<Vec<ItemGrant>>,
    /// Exact-tier grants of the engine's melee/ranged dual-wield capability.
    pub dual_wield_melee: Vec<bool>,
    pub dual_wield_ranged: Vec<bool>,
}

/// Whether an affix is an Ascended affix and, if so, which item tier it rolls
/// on. Ascended affixes were added by Fangs of Asterkarn (GDX3) and live
/// under `records/items/lootaffixes/ascended/`. The tier is encoded in the
/// ascending tables' `FileDescription`:
///
/// * `"Rare / Epic / Legendary"` (`*_mastery*a` tables) — the mastery affixes
///   that roll on rare/epic/legendary items (monster infrequents included).
/// * `"Common"` (`*_mastery*b` tables) — the stronger mastery affixes that
///   roll only on common/magical base items.
/// * no description (the shared `*_offense` / `*_defense` tables) — plain
///   stat affixes that roll on anything.
///
/// The tier rules read: Tier-1 on Rare/Epic/Legendary/Set items, Tier-2 on
/// Common/Magical items, and regular Ascended bonuses on either group.
/// Affix records carry `lootRandomizerJitter = 0`
/// for the Ascended leaves (verified in the installed data), so an Ascended
/// affix's own stats never roll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum AscendedTier {
    /// `FileDescription = "Rare / Epic / Legendary"` — mastery bonuses for
    /// rare (incl. monster infrequent), epic, legendary, and set items.
    RareEpicLegendary,
    /// `FileDescription = "Common"` — mastery affixes for common/magical
    /// items only.
    Common,
    /// Undescribed offense/defense tables — plain stats, any affixable item.
    Regular,
}

/// Item category named by an `ItemAscensionFormula` table field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AscendedFamily {
    Accessory,
    Armor,
    Offhand,
    OneHandMelee,
    OneHandRanged,
    Shield,
    TwoHandMelee,
    TwoHandRanged,
}

impl AscendedFamily {
    fn from_formula_field(field: &str) -> Option<Self> {
        let family = field
            .strip_suffix("TablesAffix")
            .or_else(|| field.strip_suffix("TablesMastery"))?;
        Some(match family {
            "accessory" => Self::Accessory,
            "armor" => Self::Armor,
            "offhand" => Self::Offhand,
            "oneHandMelee" => Self::OneHandMelee,
            "oneHandRanged" => Self::OneHandRanged,
            "shield" => Self::Shield,
            "twoHandMelee" => Self::TwoHandMelee,
            "twoHandRanged" => Self::TwoHandRanged,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
pub struct AscendedTableRule {
    pub tier: AscendedTier,
    pub families: Vec<AscendedFamily>,
}

impl AscendedTier {
    pub fn label(self) -> &'static str {
        match self {
            AscendedTier::RareEpicLegendary => "rare/epic/legendary",
            AscendedTier::Common => "common/magical",
            AscendedTier::Regular => "regular",
        }
    }
}

/// The ascended tier of the affix leaf, or `None` if the affix is not
/// reachable from any ascending table. The tier is the union over every
/// ascending table that reaches the leaf; a leaf in both tier-1 and tier-2
/// tables is treated as tier-2 (the tighter rule).
pub fn affix_ascended_tier(db: &ItemDb, affix_path: &str) -> Option<AscendedTier> {
    let mut tier: Option<AscendedTier> = None;
    for (table, leaves) in &db.relic_bonus_tables {
        let Some(table_rule) = db.ascended_tables.get(table) else {
            continue;
        };
        if !leaves.iter().any(|leaf| leaf == affix_path) {
            continue;
        }
        tier = Some(match (tier, table_rule.tier) {
            (None, t) => t,
            (Some(AscendedTier::Common), _) => AscendedTier::Common,
            (_, AscendedTier::Common) => AscendedTier::Common,
            (Some(AscendedTier::RareEpicLegendary), _) => AscendedTier::RareEpicLegendary,
            (_, AscendedTier::RareEpicLegendary) => AscendedTier::RareEpicLegendary,
            (Some(AscendedTier::Regular), AscendedTier::Regular) => AscendedTier::Regular,
        });
    }
    tier
}

/// Can this affix roll on this exact item, per the Ascended tier rules?
/// Non-ascended affixes are always allowed here (the Magical/Rare gate is
/// enforced by the callers).
pub fn ascended_affix_allowed_on(db: &ItemDb, affix_path: &str, item: &Item) -> bool {
    let mut ascended = false;
    for (table, leaves) in &db.relic_bonus_tables {
        let Some(rule) = db.ascended_tables.get(table) else {
            continue;
        };
        if !leaves.iter().any(|leaf| leaf == affix_path) {
            continue;
        }
        ascended = true;
        if ascended_tier_allows(rule.tier, item.classification)
            && rule
                .families
                .iter()
                .any(|family| ascended_family_applies_to_item(*family, item))
        {
            return true;
        }
    }
    !ascended
}

fn ascended_tier_allows(tier: AscendedTier, classification: Classification) -> bool {
    match tier {
        AscendedTier::Regular => !matches!(classification, Classification::Other),
        AscendedTier::RareEpicLegendary => matches!(
            classification,
            Classification::Rare
                | Classification::Epic
                | Classification::Legendary
                | Classification::Set
        ),
        AscendedTier::Common => {
            matches!(
                classification,
                Classification::Common | Classification::Magical
            )
        }
    }
}

fn ascended_family_applies_to_item(family: AscendedFamily, item: &Item) -> bool {
    match family {
        AscendedFamily::Accessory => matches!(
            item.slot,
            Slot::Amulet | Slot::Medal | Slot::Ring1 | Slot::Ring2
        ),
        AscendedFamily::Armor => matches!(
            item.slot,
            Slot::Head
                | Slot::Shoulders
                | Slot::Chest
                | Slot::Hands
                | Slot::Legs
                | Slot::Waist
                | Slot::Feet
        ),
        AscendedFamily::Offhand => item.type_name == "WeaponArmor_Offhand",
        AscendedFamily::OneHandMelee => {
            one_hand_weapon_kind(item) == Some(OneHandWeaponKind::Melee)
        }
        AscendedFamily::OneHandRanged => {
            one_hand_weapon_kind(item) == Some(OneHandWeaponKind::Ranged)
        }
        AscendedFamily::Shield => item.type_name == "WeaponArmor_Shield",
        AscendedFamily::TwoHandMelee => {
            (item.type_name.starts_with("WeaponMelee_") && item.two_hand)
                || item.type_name == "WeaponMagical_Staff"
        }
        AscendedFamily::TwoHandRanged => item.type_name == "WeaponHunting_Ranged2h",
    }
}

#[derive(Default)]
pub struct ItemDb {
    pub items: Vec<Item>,
    pub by_path: std::collections::HashMap<String, u32>,
    /// Augments (ItemEnchantment), with per-slot applicability flags.
    pub augments: Vec<Item>,
    /// Components (crafting materials), with per-slot applicability flags.
    pub components: Vec<Item>,
    /// Affixes: (prefix, stats, conversions, name).
    pub prefixes: Vec<Item>,
    pub suffixes: Vec<Item>,
    /// Path indexes over the augments/components/affix pools (the pools are
    /// linearly scanned in the hot paths — `gear_skill_bonus` per allocated
    /// skill — so the lookups are indexed). The affix index carries the
    /// pool tag (`0` = prefix, `1` = suffix) because the pools are separate:
    /// a position is only valid inside its own pool.
    pub augment_by_path: std::collections::HashMap<String, u32>,
    pub component_by_path: std::collections::HashMap<String, u32>,
    pub affix_by_path: std::collections::HashMap<String, (u8, u32)>,
    /// Legal relic completion-bonus leaves (`LootRandomizer` records).
    pub relic_bonuses: Vec<Item>,
    /// Loot-randomizer table path -> recursively reachable `LootRandomizer`
    /// leaf paths. Built for every table under `records/items/lootaffixes/`:
    /// the `/completionrelics/` entries back [`relic_bonus_matches_item`],
    /// and the prefix/suffix entries back [`affix_reachable`] and the search's
    /// per-family affix pools.
    pub relic_bonus_tables: std::collections::HashMap<String, Vec<String>>,
    /// Items by slot (base gear only).
    pub by_slot: [Vec<u32>; 14],
    /// Ascended loot-affix tables (path -> tier), per the table's
    /// `FileDescription`. The tier decides which base-item classifications an
    /// Ascended affix can roll on ([`ascended_affix_allowed_on`]).
    pub ascended_tables: std::collections::HashMap<String, AscendedTableRule>,
    /// Set records by path.
    pub sets: std::collections::HashMap<String, SetRecord>,
    /// The parsed granted-skill database: every skill record
    /// reachable through an item/set grant and every auto-cast controller
    /// the grants reference. Built once by `build_item_db`.
    pub grants: crate::procs::GrantDb,
    /// The game's canonical uninvested default weapon action. This is loaded
    /// from its exact native record, separately from mastery membership and
    /// item grants.
    pub native_default_attack: Option<crate::skills::Skill>,
    /// Paths of gear records the player can never legitimately obtain
    /// (actor equipment with no loot-bearing reference, per
    /// [`not_player_usable_paths`]). These stay in `by_path` so imported
    /// saves resolve and validation can diagnose them, but they never enter
    /// `by_slot` (the search candidate pools). Synthetic test fixtures leave
    /// the set empty, so every fixture item stays eligible.
    pub not_player_usable: std::collections::HashSet<String>,
    /// Source-proved non-gear record paths. Unknown Store classes are not
    /// added here and therefore remain unresolved in ownership pools.
    pub known_non_gear_by_path: std::collections::HashMap<String, KnownNonGearKind>,
}

impl ItemDb {
    /// Whether a gear record is player-usable: `false` only for records the
    /// player can never legitimately obtain (see
    /// [`not_player_usable_paths`]). Build-policy item resolution must
    /// call this predicate before admitting an item.
    pub fn is_player_usable(&self, path: &str) -> bool {
        !self.not_player_usable.contains(path)
    }

    /// Classify a base record for physical-pool admission. Gear paths retain
    /// the player-usability distinction; only explicitly indexed source
    /// families are benign non-candidates.
    pub fn known_non_gear_kind(&self, path: &str) -> Option<KnownNonGearKind> {
        self.known_non_gear_by_path.get(path).copied()
    }
}

/// Whether `bonus_path` is a legal completion bonus for this exact relic.
pub fn relic_bonus_matches_item(db: &ItemDb, bonus_path: &str, base: &Item) -> bool {
    if base.slot != Slot::Relic {
        return false;
    }
    base.links
        .iter()
        .filter(|(field, _)| field == "bonusTableName")
        .any(|(_, table)| {
            db.relic_bonus_tables
                .get(table)
                .is_some_and(|leaves| leaves.iter().any(|leaf| leaf == bonus_path))
        })
}

/// Validate the relationship between main-hand and offhand base items. Shields
/// and caster offhands need no grant. A second one-handed weapon requires a
/// matching exact-tier set grant (data-backed set enablers such as
/// Barrelsmith's item_duelist skill) OR a dual-wield grant on either
/// weapon's own granted skill (`itemSkillName` with `dualWieldOnly` /
/// `dualRangedOnly = 1` — the game's per-gun enabler: each Barrelsmith
/// pistol's granted skill carries `dualRangedOnly = 1` and the tooltip reads
/// "Also enables the ability to dual wield ranged weapons", so mixed-tier
/// pairs are legal in-game without the same-set 2-piece tier).
pub fn loadout_legal(db: &ItemDb, gear: &std::collections::HashMap<Slot, String>) -> bool {
    let Some(main) = gear
        .get(&Slot::MainHand)
        .and_then(|path| db.by_path.get(path))
        .and_then(|&id| db.items.get(id as usize))
    else {
        // Partial optimizer states may visit OffHand before/without a main
        // hand; defer the relationship check until both sides are present.
        return true;
    };
    let Some(off) = gear
        .get(&Slot::OffHand)
        .and_then(|path| db.by_path.get(path))
        .and_then(|&id| db.items.get(id as usize))
    else {
        return true;
    };
    if main.two_hand {
        return false;
    }
    let Some(off_kind) = one_hand_weapon_kind(off) else {
        return true;
    };
    if one_hand_weapon_kind(main) != Some(off_kind) {
        return false;
    }

    let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for path in gear.values() {
        let Some(item) = db
            .by_path
            .get(path)
            .and_then(|&id| db.items.get(id as usize))
        else {
            continue;
        };
        if let Some(set) = item.set.as_deref() {
            *counts.entry(set).or_default() += 1;
        }
    }
    counts.into_iter().any(|(path, count)| {
        let Some(set) = db.sets.get(path) else {
            return false;
        };
        let tier = count.saturating_sub(1);
        match off_kind {
            OneHandWeaponKind::Melee => set.dual_wield_melee.get(tier).copied().unwrap_or(false),
            OneHandWeaponKind::Ranged => set.dual_wield_ranged.get(tier).copied().unwrap_or(false),
        }
    }) || match off_kind {
        OneHandWeaponKind::Melee => main.dual_wield_melee || off.dual_wield_melee,
        OneHandWeaponKind::Ranged => main.dual_wield_ranged || off.dual_wield_ranged,
    }
}

pub fn build_item_db(store: &Store, vocab: &mut StatVocab) -> ItemDb {
    crate::procs::ensure_proc_rr_fields(vocab);
    let mut db = ItemDb {
        items: Vec::new(),
        by_path: std::collections::HashMap::new(),
        augments: Vec::new(),
        components: Vec::new(),
        prefixes: Vec::new(),
        suffixes: Vec::new(),
        relic_bonuses: Vec::new(),
        relic_bonus_tables: std::collections::HashMap::new(),
        by_slot: std::array::from_fn(|_| Vec::new()),
        ascended_tables: std::collections::HashMap::new(),
        sets: std::collections::HashMap::new(),
        augment_by_path: std::collections::HashMap::new(),
        component_by_path: std::collections::HashMap::new(),
        affix_by_path: std::collections::HashMap::new(),
        grants: crate::procs::GrantDb::default(),
        native_default_attack: store
            .get(NATIVE_DEFAULT_ATTACK_PATH)
            .filter(|record| {
                record.type_name == NATIVE_DEFAULT_ATTACK_TYPE
                    && str_first(record, "templateName") == Some(NATIVE_DEFAULT_ATTACK_TEMPLATE)
            })
            .map(|record| crate::skills::parse_skill(record, store, vocab)),
        not_player_usable: not_player_usable_paths(store),
        known_non_gear_by_path: std::collections::HashMap::new(),
    };

    for rec in store.records.values() {
        let kind = match rec.type_name.as_str() {
            "ItemEnchantment" => Some(KnownNonGearKind::Augment),
            "ItemRelic" if float_last(rec, "craftingMaterial") == 1.0 => {
                Some(KnownNonGearKind::Component)
            }
            "OneShot_Scroll" => Some(KnownNonGearKind::OneShotScroll),
            "QuestItem" => Some(KnownNonGearKind::QuestItem),
            "ItemFactionBooster" => Some(KnownNonGearKind::FactionBooster),
            "ItemUsableSkill" => Some(KnownNonGearKind::UsableSkill),
            "ItemDifficultyUnlock" => Some(KnownNonGearKind::DifficultyUnlock),
            "ItemNote" => Some(KnownNonGearKind::Note),
            "ItemDevotionReset" => Some(KnownNonGearKind::DevotionReset),
            "ItemAttributeReset" => Some(KnownNonGearKind::AttributeReset),
            "ItemFactionWarrant" => Some(KnownNonGearKind::FactionWarrant),
            "ItemArtifactFormula" => Some(KnownNonGearKind::ArtifactFormula),
            _ => None,
        };
        if let Some(kind) = kind {
            db.known_non_gear_by_path.insert(rec.path.clone(), kind);
        }
    }

    for rec in store.records.values() {
        let t = rec.type_name.as_str();
        if t == "ItemEnchantment" {
            let (stats, conversions, links, skill_bonuses, mastery_bonuses) =
                extract_stats(rec, store, vocab);
            let skill_modifiers = extract_skill_modifiers(rec, store, vocab);
            let mut flags = Vec::new();
            for f in &rec.fields {
                // Only recognized slot-applicability flags that are actually
                // enabled; other 1.0 fields (itemLevel, soulbound, physicsMass,
                //...) are not applicability flags. This is what picks up
                // `ranged1h`/`ranged2h` (guns) are recognized as slot flags.
                if is_slot_flag(&f.name) && f.values.iter().find_map(as_float) == Some(1.0) {
                    flags.push((f.name.clone(), true));
                }
            }
            let name_tag = str_first(rec, "itemNameTag")
                .or_else(|| str_first(rec, "lootRandomizerName"))
                .map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| str_first(rec, "FileDescription").unwrap_or("?").to_string());
            db.augments.push(Item {
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses,
                mastery_bonuses,
                skill_modifiers,
                pet_bonus: pet_bonus_stats(rec, store, vocab),
                id: 0,
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Magical,
                stats,
                conversions,
                augment_slots: flags,
                links,
                granted_skills: ItemGrant::from_record(rec),
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                jitter: 0.0,
                // Augments are level-gated in-game ("Requires Level X").
                // `level` stores itemLevel. reqs[0] stores the levelRequirement
                // used for eligibility.
                reqs: [float_last(rec, "levelRequirement") as u32, 0, 0, 0],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                block_recovery_seconds: 0.0,
                dual_wield_melee: false,
                dual_wield_ranged: false,
                two_hand: false,
            });
            db.augment_by_path
                .insert(rec.path.clone(), (db.augments.len() - 1) as u32);
            continue;
        }
        if t == "ItemRelic" && float_last(rec, "craftingMaterial") == 1.0 {
            let (stats, conversions, links, skill_bonuses, mastery_bonuses) =
                extract_stats(rec, store, vocab);
            let skill_modifiers = extract_skill_modifiers(rec, store, vocab);
            let mut flags = Vec::new();
            for f in &rec.fields {
                // The previous `f.name.len < 24` heuristic captured junk
                // fields set to 1.0 (physicsMass, scale, craftingMaterial,
                // completedRelicLevel, itemLevel, levelRequirement, ...) as
                // "flags"; restrict to the real slot-applicability vocabulary,
                // which also picks up `ranged1h`/`ranged2h` for guns.
                if is_slot_flag(&f.name) && f.values.iter().find_map(as_float) == Some(1.0) {
                    flags.push((f.name.clone(), true));
                }
            }
            let name_tag = str_first(rec, "description")
                .or_else(|| str_first(rec, "itemNameTag"))
                .map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    rec.path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&rec.path)
                        .trim_end_matches(".dbr")
                        .to_string()
                });
            db.components.push(Item {
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses,
                mastery_bonuses,
                skill_modifiers,
                pet_bonus: pet_bonus_stats(rec, store, vocab),
                id: 0,
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Magical,
                stats,
                conversions,
                augment_slots: flags,
                links,
                granted_skills: ItemGrant::from_record(rec),
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                jitter: 0.0,
                // Components are level-gated in-game; retain the requirement.
                reqs: [float_last(rec, "levelRequirement") as u32, 0, 0, 0],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                block_recovery_seconds: 0.0,
                dual_wield_melee: false,
                dual_wield_ranged: false,
                two_hand: false,
            });
            db.component_by_path
                .insert(rec.path.clone(), (db.components.len() - 1) as u32);
            continue;
        }
        if t == "LootRandomizer" {
            let (stats, conversions, links, skill_bonuses, mastery_bonuses) =
                extract_stats(rec, store, vocab);
            let skill_modifiers = extract_skill_modifiers(rec, store, vocab);
            let name_tag = str_first(rec, "lootRandomizerName").map(|s| s.to_string());
            let name = name_tag
                .as_ref()
                .and_then(|t| store.display_name(t))
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    rec.path
                        .rsplit('/')
                        .next()
                        .unwrap_or(&rec.path)
                        .trim_end_matches(".dbr")
                        .to_string()
                });
            let item = Item {
                id: 0,
                attribute_scale: 0.0,
                pierce_ratio: 0.0,
                skill_bonuses,
                mastery_bonuses,
                skill_modifiers,
                pet_bonus: pet_bonus_stats(rec, store, vocab),
                path: rec.path.clone(),
                type_name: t.to_string(),
                name,
                slot: Slot::Amulet,
                level: float_last(rec, "itemLevel") as u8,
                classification: Classification::Other,
                stats,
                conversions,
                augment_slots: vec![],
                links,
                granted_skills: ItemGrant::from_record(rec),
                base_attack_speed: 0.0,
                attack_speed_tag: None,
                jitter: float_last(rec, "lootRandomizerJitter"),
                reqs: [float_last(rec, "levelRequirement") as u32, 0, 0, 0],
                set: None,
                armor: 0.0,
                block: 0.0,
                block_chance: 0.0,
                block_recovery_seconds: 0.0,
                dual_wield_melee: false,
                dual_wield_ranged: false,
                two_hand: false,
            };
            if rec.path.contains("/completionrelics/") {
                db.relic_bonuses.push(item);
            } else if rec.path.contains("/prefix/") {
                db.prefixes.push(item);
            } else if rec.path.contains("/prefixunique/") {
                // Installed prefix tables link these LootRandomizer leaves as
                // prefixes; table edges retain the equipment-family rule.
                db.prefixes.push(item);
            } else if rec.path.contains("/suffix/") {
                db.suffixes.push(item);
            } else if rec.path.contains("/lootaffixes/ascended/") {
                // Keep Ascended records in the shared lookup pools for now;
                // canonical builds select them through `gear.ascended`, and
                // validation rejects them in ordinary prefix/suffix fields.
                db.prefixes.push(item.clone());
                db.suffixes.push(item);
            }
            if let Some(idx) = db.prefixes.iter().position(|a| a.path == rec.path) {
                db.affix_by_path.insert(rec.path.clone(), (0, idx as u32));
            } else if let Some(idx) = db.suffixes.iter().position(|a| a.path == rec.path) {
                db.affix_by_path.insert(rec.path.clone(), (1, idx as u32));
            }
            continue;
        }
        if let Some(mut item) = parse_item(rec, store, vocab) {
            if is_dev_record(&rec.path) {
                continue;
            }
            item.id = db.items.len() as u32;
            db.by_path.insert(item.path.clone(), item.id);
            // Non-player-usable records (actor equipment with no
            // loot-bearing reference) resolve through `by_path` for imports
            // and diagnostics but never enter the search slot pools.
            if !db.not_player_usable.contains(&item.path) {
                for &s in SLOTS {
                    if item_fills_slot(&item, s) {
                        db.by_slot[slot_index(s)].push(item.id);
                    }
                }
            }
            db.items.push(item);
        }
    }

    // Relic base records link to a completion-bonus randomizer table. Resolve
    // each lootaffixes table recursively to its legal LootRandomizer leaves so
    // imported bonuses can be validated against the actual relic rather than
    // accepted as arbitrary affixes, and so the search can derive per-family
    // prefix/suffix pools from the same map.
    fn resolve_loot_table(
        store: &Store,
        path: &str,
        visiting: &mut std::collections::HashSet<String>,
        leaves: &mut Vec<String>,
    ) {
        if !visiting.insert(path.to_string()) {
            return;
        }
        let Some(record) = store.get(path) else {
            return;
        };
        if record.type_name == "LootRandomizer" {
            leaves.push(path.to_string());
            return;
        }
        for field in &record.fields {
            if !field.name.starts_with("randomizerName") {
                continue;
            }
            for value in &field.values {
                if let FieldValue::Str(child) = value {
                    resolve_loot_table(store, child, visiting, leaves);
                }
            }
        }
    }

    for rec in store.records.values().filter(|record| {
        record.type_name == "LootRandomizerTable" && record.path.contains("/lootaffixes/")
    }) {
        let mut leaves = Vec::new();
        resolve_loot_table(
            store,
            &rec.path,
            &mut std::collections::HashSet::new(),
            &mut leaves,
        );
        leaves.sort();
        leaves.dedup();
        // Ascending tables encode the item tier their affixes roll on in the
        // FileDescription: "Common" = common/magical base items only,
        // "Rare / Epic / Legendary" = rare (incl. MI)/epic/legendary. The
        // shared offense/defense tables carry no description.
        if rec.path.contains("/lootaffixes/ascended/") {
            let tier = match str_first(rec, "FileDescription") {
                Some("Common") => AscendedTier::Common,
                Some("Rare / Epic / Legendary") => AscendedTier::RareEpicLegendary,
                _ => AscendedTier::Regular,
            };
            db.ascended_tables.insert(
                rec.path.clone(),
                AscendedTableRule {
                    tier,
                    families: Vec::new(),
                },
            );
        }
        db.relic_bonus_tables.insert(rec.path.clone(), leaves);
    }

    // ItemAscensionFormula assigns each randomizer table to an authored item
    // category. This is the legality source; table filenames are descriptive
    // only and shared tables can intentionally serve several categories.
    for rec in store
        .records
        .values()
        .filter(|record| record.type_name == "ItemAscensionFormula")
    {
        for field in &rec.fields {
            let Some(family) = AscendedFamily::from_formula_field(&field.name) else {
                continue;
            };
            for value in &field.values {
                let FieldValue::Str(table) = value else {
                    continue;
                };
                let Some(rule) = db.ascended_tables.get_mut(table) else {
                    continue;
                };
                if !rule.families.contains(&family) {
                    rule.families.push(family);
                }
            }
        }
    }

    // Set records: records/items/lootsets/itemset_*.dbr
    for rec in store.records.values() {
        if !rec.path.contains("/lootsets/itemset_") {
            continue;
        }
        let Some(members_raw) = string_values_of(rec, "setMembers") else {
            continue;
        };
        if members_raw.is_empty() {
            continue;
        }
        let name = str_first(rec, "setName")
            .and_then(|t| store.display_name(t))
            .unwrap_or("?")
            .to_string();
        // Per-piece-count stat arrays.
        let arrays = rec
            .fields
            .iter()
            .filter_map(|f| {
                if NOISE.contains(&f.name.as_str()) {
                    return None;
                }
                let values: Vec<f32> = f.values.iter().filter_map(as_float).collect();
                (!values.is_empty()).then_some((f.name.as_str(), values))
            })
            .collect::<Vec<_>>();
        let counts = arrays
            .iter()
            .map(|(_, v)| v.len())
            .max()
            .unwrap_or(0)
            .max(members_raw.len())
            .max(1);
        let mut stats: Vec<Vec<SparseStat>> = vec![vec![]; counts];
        for (name, values) in &arrays {
            // These numbers parameterize the typed skill/mastery bonuses
            // below; they are not ordinary character-sheet stats.
            if name.starts_with("augmentSkillLevel")
                || name.starts_with("augmentMasteryLevel")
                || name.starts_with("itemSkillLevel")
                || *name == "itemSkillModifierControl"
            {
                continue;
            }
            let idx = vocab.intern(name);
            for (i, v) in values.iter().enumerate() {
                if *v != 0.0 {
                    stats[i].push((idx, *v));
                }
            }
        }
        let mut conversions = Vec::new();
        if let (Some(i), Some(o)) = (
            str_first(rec, "conversionInType").and_then(crate::damage::type_index),
            str_first(rec, "conversionOutType").and_then(crate::damage::type_index),
        ) && let Some(pcts) = rec.fields.iter().find(|f| f.name == "conversionPercentage")
        {
            for pct in pcts.values.iter().filter_map(as_float) {
                conversions.push((i, o, pct));
            }
        }
        let members = members_raw.iter().map(|s| s.to_string()).collect();
        let skill_bonuses =
            extract_set_tier_bonuses(rec, "augmentSkillName", "augmentSkillLevel", counts);
        let mastery_bonuses =
            extract_set_tier_bonuses(rec, "augmentMasteryName", "augmentMasteryLevel", counts);
        let skill_modifiers = extract_set_tier_modifiers(rec, store, vocab, counts);
        let granted_skills = extract_set_tier_granted_skills(rec, counts);
        // A granted skill restricted to dual-ranged/dual-melee is the data
        // signal used by set tiers that enable that loadout. Barrelsmith's
        // 2-piece tier grants item_duelist.dbr (dualRangedOnly=1).
        let mut dual_wield_melee = vec![false; counts];
        let mut dual_wield_ranged = vec![false; counts];
        for (tier, grants) in granted_skills.iter().enumerate() {
            for grant in grants {
                let Some(skill) = store.get(&grant.skill) else {
                    continue;
                };
                dual_wield_ranged[tier] |= float_last(skill, "dualRangedOnly") != 0.0;
                dual_wield_melee[tier] |= float_last(skill, "dualWieldOnly") != 0.0;
            }
        }
        db.sets.insert(
            rec.path.clone(),
            SetRecord {
                path: rec.path.clone(),
                name,
                members,
                stats,
                conversions,
                skill_bonuses,
                mastery_bonuses,
                skill_modifiers,
                granted_skills,
                dual_wield_melee,
                dual_wield_ranged,
            },
        );
    }
    db.grants = build_grant_db(store, vocab, &db);
    db
}

/// Exact native record identity for the game's uninvested basic weapon
/// stream. It is not a mastery node or an item grant.
pub const NATIVE_DEFAULT_ATTACK_PATH: &str = "records/skills/default/defaultweaponattack.dbr";
pub const NATIVE_DEFAULT_ATTACK_TYPE: &str = "Skill_WeaponPool_Default";
const NATIVE_DEFAULT_ATTACK_TEMPLATE: &str = "database/templates/skill_weaponpool_default.tpl";

/// Parse every skill record reachable through an item/set grant (plus the
/// linked buff records of granted attack-buffs) and every auto-cast
/// controller the grants reference. One shared database: the rotation
/// scheduler binds item-granted procs through the same machinery as
/// devotion stars, and the evaluator classifies/folds the rest.
pub fn build_grant_db(store: &Store, vocab: &mut StatVocab, db: &ItemDb) -> crate::procs::GrantDb {
    let mut grants = crate::procs::GrantDb::default();
    let mut pending: Vec<&ItemGrant> = Vec::new();
    for item in db
        .items
        .iter()
        .chain(db.prefixes.iter())
        .chain(db.suffixes.iter())
        .chain(db.augments.iter())
        .chain(db.components.iter())
        .chain(db.relic_bonuses.iter())
    {
        pending.extend(item.granted_skills.iter());
    }
    for set in db.sets.values() {
        pending.extend(set.granted_skills.iter().flatten());
    }
    // Controllers: every auto-cast controller the grants reference.
    let mut controller_paths: Vec<&str> = pending
        .iter()
        .filter_map(|g| g.auto_controller.as_deref())
        .collect();
    controller_paths.sort_unstable();
    controller_paths.dedup();
    for path in controller_paths {
        if let Some(parsed) = crate::procs::parse_controller(store, path) {
            grants.controllers.insert(path.to_string(), parsed);
        }
    }
    // Skill records: each unique granted path plus its `buffSkillName`
    // target (the buff payload of attack-buff grants), parsed once.
    let mut skill_paths: Vec<String> = pending
        .iter()
        .map(|g| g.skill.clone())
        .flat_map(|p| {
            let mut out = vec![p.clone()];
            if let Some(rec) = store.get(&p)
                && let Some(buff) = str_first(rec, "buffSkillName")
            {
                out.push(buff.to_string());
            }
            out
        })
        .collect();
    skill_paths.sort();
    skill_paths.dedup();
    for path in &skill_paths {
        let Some(rec) = store.get(path) else {
            continue;
        };
        if !rec.type_name.starts_with("Skill") {
            continue;
        }
        let skill = crate::skills::parse_skill(rec, store, vocab);
        grants.skills.insert(path.clone(), skill);
        if let Some(buff) = crate::skills::string_values(rec, "buffSkillName")
            .into_iter()
            .next()
        {
            grants.buff_paths.insert(path.clone(), buff.to_string());
        }
        // The attack-payload flag follows the proc parser's rule: the
        // skill's own damage fields, or the linked buff record's template.
        let mut type_name = rec.type_name.clone();
        if let Some(buff) = crate::skills::string_values(rec, "buffSkillName")
            .into_iter()
            .next()
            .and_then(|p| store.get(p))
        {
            type_name = buff.type_name.clone();
        }
        let has_damage = crate::procs::has_damage_payload(rec)
            || type_name.starts_with("Skill_Attack")
            || type_name.starts_with("Skill_Targeted");
        grants.damage_flags.insert(path.clone(), has_damage);
    }
    grants
}

fn string_values_of<'a>(rec: &'a Record, name: &'a str) -> Option<Vec<&'a str>> {
    rec.fields.iter().find(|f| f.name == name).map(|f| {
        f.values
            .iter()
            .filter_map(|v| match v {
                FieldValue::Str(s) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    })
}

pub fn slot_index(slot: Slot) -> usize {
    SLOTS.iter().position(|&s| s == slot).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn armor_region_weights_match_combat_formula_and_belt_is_global() {
        let regions = [
            Slot::Head,
            Slot::Shoulders,
            Slot::Chest,
            Slot::Hands,
            Slot::Legs,
            Slot::Feet,
        ];
        let total: f32 = regions
            .iter()
            .map(|&slot| armor_slot_weight(slot).unwrap())
            .sum();
        assert!((total - 1.0).abs() < 1e-6);
        assert_eq!(armor_slot_weight(Slot::Waist), Some(1.0));
        assert_eq!(armor_slot_weight(Slot::Amulet), None);
    }

    #[test]
    fn rings_fill_both_ring_slots() {
        assert_eq!(fill_slots(Slot::Ring1), &[Slot::Ring1, Slot::Ring2]);
        // Ring2 is only reachable through the Ring1 rule above; a direct
        // Ring2 assignment still fills just itself.
        assert_eq!(fill_slots(Slot::Ring2), &[Slot::Ring2]);
    }

    #[test]
    fn non_ring_slots_fill_exactly_one_slot() {
        for slot in SLOTS {
            if *slot == Slot::Ring1 {
                continue;
            }
            assert_eq!(fill_slots(*slot), &[*slot], "{slot:?}");
        }
    }

    #[test]
    fn slot_indices_are_stable_and_distinct() {
        let mut seen = [false; 14];
        for (i, slot) in SLOTS.iter().enumerate() {
            assert_eq!(slot_index(*slot), i);
            seen[i] = true;
        }
        assert!(seen.iter().all(|&s| s));
        // Two-handers and offhands occupy separate slots.
        assert_eq!(slot_index(Slot::MainHand), 11);
        assert_eq!(slot_index(Slot::OffHand), 12);
    }

    fn gear_item(path: &str, type_name: &str, slot: Slot, two_hand: bool) -> Item {
        Item {
            id: 0,
            path: path.to_string(),
            type_name: type_name.to_string(),
            name: path.to_string(),
            slot,
            level: 0,
            attribute_scale: 0.0,
            classification: Classification::Common,
            stats: Vec::new(),
            conversions: Vec::new(),
            skill_bonuses: Vec::new(),
            mastery_bonuses: Vec::new(),
            skill_modifiers: Vec::new(),
            pet_bonus: Vec::new(),
            pierce_ratio: 0.0,
            augment_slots: Vec::new(),
            links: Vec::new(),
            granted_skills: Vec::new(),
            base_attack_speed: 0.0,
            attack_speed_tag: None,
            jitter: 0.0,
            reqs: [0; 4],
            set: None,
            armor: 0.0,
            block: 0.0,
            block_chance: 0.0,
            block_recovery_seconds: 0.0,
            dual_wield_melee: false,
            dual_wield_ranged: false,
            two_hand,
        }
    }

    fn addon(path: &str, flags: &[&str]) -> Item {
        let mut it = gear_item(path, "ItemEnchantment", Slot::Amulet, false);
        it.augment_slots = flags.iter().map(|f| (f.to_string(), true)).collect();
        it
    }

    #[test]
    fn slot_for_type_covers_every_gear_type_and_rejects_fx_records() {
        // Every genuine gear type maps to its slot.
        assert_eq!(slot_for_type("ArmorProtective_Head"), Some(Slot::Head));
        assert_eq!(
            slot_for_type("ArmorProtective_Shoulders"),
            Some(Slot::Shoulders)
        );
        assert_eq!(slot_for_type("ArmorProtective_Chest"), Some(Slot::Chest));
        assert_eq!(slot_for_type("ArmorProtective_Hands"), Some(Slot::Hands));
        assert_eq!(slot_for_type("ArmorProtective_Legs"), Some(Slot::Legs));
        assert_eq!(slot_for_type("ArmorProtective_Waist"), Some(Slot::Waist));
        assert_eq!(slot_for_type("ArmorProtective_Feet"), Some(Slot::Feet));
        assert_eq!(slot_for_type("ArmorJewelry_Amulet"), Some(Slot::Amulet));
        assert_eq!(slot_for_type("ArmorJewelry_Medal"), Some(Slot::Medal));
        assert_eq!(slot_for_type("ArmorJewelry_Ring"), Some(Slot::Ring1));
        assert_eq!(slot_for_type("ItemRelic"), Some(Slot::Relic));
        assert_eq!(slot_for_type("ItemArtifact"), Some(Slot::Relic));
        assert_eq!(slot_for_type("WeaponArmor_Shield"), Some(Slot::OffHand));
        assert_eq!(slot_for_type("WeaponArmor_Offhand"), Some(Slot::OffHand));

        // All real weapon subtypes are main-hand gear.
        for t in [
            "WeaponMelee_Sword",
            "WeaponMelee_Sword2h",
            "WeaponMelee_Axe",
            "WeaponMelee_Axe2h",
            "WeaponMelee_Mace",
            "WeaponMelee_Mace2h",
            "WeaponMelee_Dagger",
            "WeaponMelee_Scepter",
            "WeaponMelee_Spear2h",
            "WeaponHunting_Ranged1h",
            "WeaponHunting_Ranged2h",
            "WeaponMagical_Staff",
        ] {
            assert_eq!(slot_for_type(t), Some(Slot::MainHand), "{t}");
        }

        // Records sharing the Weapon prefix that are NOT gear (FX/animation)
        // must be rejected so they never enter the search pool.
        assert_eq!(slot_for_type("WeaponEnchantmentPak"), None);
        assert_eq!(slot_for_type("WeaponTrail"), None);
        assert!(!is_gear_type("WeaponEnchantmentPak"));
        assert!(!is_gear_type("WeaponTrail"));
    }

    #[test]
    fn flag_slots_cover_all_equipment_slots_and_preserve_both_rings() {
        assert_eq!(flag_slots("head"), &[Slot::Head]);
        assert_eq!(flag_slots("shoulders"), &[Slot::Shoulders]);
        assert_eq!(flag_slots("chest"), &[Slot::Chest]);
        assert_eq!(flag_slots("hands"), &[Slot::Hands]);
        assert_eq!(flag_slots("legs"), &[Slot::Legs]);
        assert_eq!(flag_slots("waist"), &[Slot::Waist]);
        assert_eq!(flag_slots("feet"), &[Slot::Feet]);
        assert_eq!(flag_slots("amulet"), &[Slot::Amulet]);
        assert_eq!(flag_slots("medal"), &[Slot::Medal]);
        // Ring flags cover both ring slots (preserved), and bracelet is an
        // accepted alias for the same slots.
        assert_eq!(flag_slots("ring"), &[Slot::Ring1, Slot::Ring2]);
        assert_eq!(flag_slots("bracelet"), &[Slot::Ring1, Slot::Ring2]);
        assert_eq!(flag_slots("relic"), &[Slot::Relic]);

        // Every weapon flag covers the main hand; subtype is per-item.
        for f in [
            "sword", "sword2h", "axe", "axe2h", "mace", "mace2h", "dagger", "scepter", "spear2h",
            "ranged1h", "ranged2h",
        ] {
            assert_eq!(flag_slots(f), &[Slot::MainHand], "{f}");
        }
        for f in ["shield", "offhand"] {
            assert_eq!(flag_slots(f), &[Slot::OffHand], "{f}");
        }
        assert_eq!(flag_slots("nonsense"), &[]);
    }

    #[test]
    fn flag_matches_slot_round_trips_flag_slots() {
        // Round-trips the slot-level mapping used to build addon pools.
        for slot in SLOTS {
            for &flag in SLOT_FLAGS {
                assert_eq!(
                    flag_matches_slot(flag, *slot),
                    flag_slots(flag).contains(slot),
                    "flag {flag} slot {slot:?}"
                );
            }
        }
        // Sanity anchors (incl. the real gun flags that the old hardcoding
        // and search::flag_matches_slot missed).
        assert!(flag_matches_slot("head", Slot::Head));
        assert!(!flag_matches_slot("head", Slot::Chest));
        assert!(flag_matches_slot("ring", Slot::Ring1));
        assert!(flag_matches_slot("ring", Slot::Ring2));
        assert!(!flag_matches_slot("ring", Slot::Amulet));
        assert!(flag_matches_slot("sword2h", Slot::MainHand));
        assert!(flag_matches_slot("ranged1h", Slot::MainHand));
        assert!(flag_matches_slot("ranged2h", Slot::MainHand));
        assert!(!flag_matches_slot("shield", Slot::MainHand));
        assert!(flag_matches_slot("shield", Slot::OffHand));
        assert!(flag_matches_slot("offhand", Slot::OffHand));
        assert!(flag_matches_slot("relic", Slot::Relic));
    }

    #[test]
    fn weapon_flags_cover_melee_ranged_and_offhand_subtypes() {
        // One-handed melee by type, two-handed by the two_hand flag (not by
        // name suffix alone).
        assert_eq!(weapon_flags("WeaponMelee_Sword", false), &["sword"]);
        assert_eq!(weapon_flags("WeaponMelee_Sword2h", true), &["sword2h"]);
        assert_eq!(weapon_flags("WeaponMelee_Sword2h", false), &["sword"]);
        assert_eq!(weapon_flags("WeaponMelee_Axe", false), &["axe"]);
        assert_eq!(weapon_flags("WeaponMelee_Axe2h", true), &["axe2h"]);
        assert_eq!(weapon_flags("WeaponMelee_Mace", false), &["mace"]);
        assert_eq!(weapon_flags("WeaponMelee_Mace2h", true), &["mace2h"]);
        assert_eq!(weapon_flags("WeaponMelee_Dagger", false), &["dagger"]);
        assert_eq!(weapon_flags("WeaponMelee_Scepter", false), &["scepter"]);
        assert_eq!(weapon_flags("WeaponMelee_Spear2h", true), &["spear2h"]);
        // Guns use the real ranged flags, not gun1h/gun2h.
        assert_eq!(weapon_flags("WeaponHunting_Ranged1h", false), &["ranged1h"]);
        assert_eq!(weapon_flags("WeaponHunting_Ranged2h", true), &["ranged2h"]);
        // Offhand subtypes.
        assert_eq!(weapon_flags("WeaponArmor_Shield", false), &["shield"]);
        assert_eq!(weapon_flags("WeaponArmor_Offhand", false), &["offhand"]);
        // Staffs / unknown types accept no known flag.
        assert!(weapon_flags("WeaponMagical_Staff", false).is_empty());
        assert!(weapon_flags("WeaponEnchantmentPak", false).is_empty());
        assert!(weapon_flags("WeaponTrail", false).is_empty());
    }

    #[test]
    fn flags_for_item_uses_type_name_and_two_hand_for_weapons() {
        let sword = gear_item("sword", "WeaponMelee_Sword", Slot::MainHand, false);
        assert_eq!(flags_for_item(&sword), &["sword"]);
        assert!(!flags_for_item(&sword).contains(&"sword2h"));
        assert!(!flags_for_item(&sword).contains(&"axe"));

        let bigsword = gear_item("bigsword", "WeaponMelee_Sword2h", Slot::MainHand, true);
        assert_eq!(flags_for_item(&bigsword), &["sword2h"]);

        let gun = gear_item("gun", "WeaponHunting_Ranged1h", Slot::MainHand, false);
        assert_eq!(flags_for_item(&gun), &["ranged1h"]);

        let biggun = gear_item("biggun", "WeaponHunting_Ranged2h", Slot::MainHand, true);
        assert_eq!(flags_for_item(&biggun), &["ranged2h"]);

        // An axe augment must NOT apply to a sword even though both are
        // main-hand items.
        let axe = gear_item("axe", "WeaponMelee_Axe", Slot::MainHand, false);
        assert_eq!(flags_for_item(&axe), &["axe"]);
    }

    #[test]
    fn flags_for_item_covers_armor_jewelry_and_relic_slots() {
        let head = gear_item("head", "ArmorProtective_Head", Slot::Head, false);
        assert_eq!(flags_for_item(&head), &["head"]);
        let chest = gear_item("chest", "ArmorProtective_Chest", Slot::Chest, false);
        assert_eq!(flags_for_item(&chest), &["chest"]);
        let amulet = gear_item("amulet", "ArmorJewelry_Amulet", Slot::Amulet, false);
        assert_eq!(flags_for_item(&amulet), &["amulet"]);
        let medal = gear_item("medal", "ArmorJewelry_Medal", Slot::Medal, false);
        assert_eq!(flags_for_item(&medal), &["medal"]);
        // Ring items in either ring slot accept the ring (and bracelet) flag.
        let ring = gear_item("ring", "ArmorJewelry_Ring", Slot::Ring1, false);
        assert!(flags_for_item(&ring).contains(&"ring"));
        let ring2 = gear_item("ring2", "ArmorJewelry_Ring", Slot::Ring2, false);
        assert!(flags_for_item(&ring2).contains(&"ring"));
        let relic = gear_item("relic", "ItemArtifact", Slot::Relic, false);
        assert_eq!(flags_for_item(&relic), &["relic"]);
        let shield = gear_item("shield", "WeaponArmor_Shield", Slot::OffHand, false);
        assert_eq!(flags_for_item(&shield), &["shield"]);
        let focus = gear_item("focus", "WeaponArmor_Offhand", Slot::OffHand, false);
        assert_eq!(flags_for_item(&focus), &["offhand"]);
    }

    #[test]
    fn addon_matches_item_matches_subtype_not_just_slot() {
        let sword = gear_item("sword", "WeaponMelee_Sword", Slot::MainHand, false);
        let bigsword = gear_item("bigsword", "WeaponMelee_Sword2h", Slot::MainHand, true);
        let gun = gear_item("gun", "WeaponHunting_Ranged1h", Slot::MainHand, false);
        let head = gear_item("head", "ArmorProtective_Head", Slot::Head, false);

        let sword_aug = addon("sword-aug", &["sword"]);
        let sword2h_aug = addon("sword2h-aug", &["sword2h"]);
        let axe_aug = addon("axe-aug", &["axe"]);
        let gun_aug = addon("gun-aug", &["ranged1h"]);
        let head_aug = addon("head-aug", &["head"]);

        assert!(addon_matches_item(&sword_aug, &sword));
        assert!(
            !addon_matches_item(&axe_aug, &sword),
            "axe augment on a sword"
        );
        assert!(
            !addon_matches_item(&sword2h_aug, &sword),
            "2h augment on a 1h sword"
        );
        assert!(
            !addon_matches_item(&sword_aug, &bigsword),
            "1h augment on a 2h sword"
        );
        assert!(addon_matches_item(&sword2h_aug, &bigsword));
        assert!(
            !addon_matches_item(&gun_aug, &sword),
            "gun augment on a sword"
        );
        assert!(addon_matches_item(&gun_aug, &gun));
        assert!(!addon_matches_item(&head_aug, &sword));
        assert!(addon_matches_item(&head_aug, &head));
        assert!(!addon_matches_item(&head_aug, &chest()));
    }

    fn chest() -> Item {
        gear_item("chest", "ArmorProtective_Chest", Slot::Chest, false)
    }

    #[test]
    fn addon_matches_item_preserves_both_ring_slots() {
        let ring1 = gear_item("ring-a", "ArmorJewelry_Ring", Slot::Ring1, false);
        let ring2 = gear_item("ring-b", "ArmorJewelry_Ring", Slot::Ring2, false);
        let ring_aug = addon("ring-aug", &["ring"]);
        assert!(addon_matches_item(&ring_aug, &ring1));
        assert!(addon_matches_item(&ring_aug, &ring2));
        let bracelet_aug = addon("bracelet-aug", &["bracelet"]);
        assert!(addon_matches_item(&bracelet_aug, &ring1));
        assert!(addon_matches_item(&bracelet_aug, &ring2));
    }

    #[test]
    fn addon_matches_item_ignores_disabled_flags() {
        let sword = gear_item("sword", "WeaponMelee_Sword", Slot::MainHand, false);
        let mut it = addon("off-sword", &["sword"]);
        it.augment_slots = vec![("sword".to_string(), false)];
        assert!(!addon_matches_item(&it, &sword));
        // An addon with no enabled flags matches nothing.
        let empty = addon("empty", &[]);
        assert!(!addon_matches_item(&empty, &sword));
    }

    fn field(name: &str, values: &[f32]) -> gd_data::record::Field {
        gd_data::record::Field {
            name: name.to_string(),
            values: values
                .iter()
                .map(|&v| gd_data::record::FieldValue::Float(v))
                .collect(),
        }
    }

    fn string_field(name: &str, value: &str) -> gd_data::record::Field {
        gd_data::record::Field {
            name: name.to_string(),
            values: vec![gd_data::record::FieldValue::Str(value.to_string())],
        }
    }

    fn string_array_field(name: &str, values: &[&str]) -> gd_data::record::Field {
        gd_data::record::Field {
            name: name.to_string(),
            values: values
                .iter()
                .map(|value| gd_data::record::FieldValue::Str((*value).to_string()))
                .collect(),
        }
    }

    fn record(
        path: &str,
        type_name: &str,
        fields: Vec<gd_data::record::Field>,
    ) -> gd_data::record::Record {
        gd_data::record::Record {
            path: path.to_string(),
            type_name: type_name.to_string(),
            fields,
        }
    }

    fn store_with(recs: Vec<gd_data::record::Record>) -> crate::store::Store {
        crate::store::Store {
            records: recs.into_iter().map(|r| (r.path.clone(), r)).collect(),
            tags: Default::default(),
            anim_durations: Default::default(),
            duplicate_paths: 0,
            parse_errors: 0,
            provenance: Default::default(),
        }
    }

    #[test]
    fn native_default_attack_requires_its_canonical_record_identity() {
        let path = NATIVE_DEFAULT_ATTACK_PATH;
        let rec = record(
            path,
            NATIVE_DEFAULT_ATTACK_TYPE,
            vec![
                string_field("templateName", NATIVE_DEFAULT_ATTACK_TEMPLATE),
                field("skillMaxLevel", &[1.0]),
                field("weaponDamagePct", &[100.0]),
            ],
        );
        let store = store_with(vec![rec]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let native = db.native_default_attack.as_ref().unwrap();
        assert_eq!(native.path, path);
        assert_eq!(native.type_name, NATIVE_DEFAULT_ATTACK_TYPE);
        assert!(db.grants.skill(path).is_none());

        let unexpected = record(
            path,
            NATIVE_DEFAULT_ATTACK_TYPE,
            vec![string_field("templateName", "database/templates/other.tpl")],
        );
        let store = store_with(vec![unexpected]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert!(db.native_default_attack.is_none());
    }

    #[test]
    fn current_installed_store_registers_native_default_outside_trees_and_grants() {
        let game_dir = std::env::var_os("GDMM_GAME_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME set")).join(
                    "Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files (x86)/Steam/steamapps/common/Grim Dawn",
                )
            });
        if !game_dir.join("database/database.arz").is_file() {
            let full_profile = std::env::var_os("GDMM_REAL_TEST").is_some()
                || std::env::var_os("NEXTEST_PROFILE").as_deref()
                    == Some(std::ffi::OsStr::new("full"));
            if full_profile {
                panic!("full-profile native action proof requires the installed database.arz");
            }
            eprintln!("SKIP: Grim Dawn not found at {}", game_dir.display());
            return;
        }
        let store = crate::store::load_model_store(&game_dir).expect("installed Store loads");
        let record = store
            .get(NATIVE_DEFAULT_ATTACK_PATH)
            .expect("canonical default attack exists in the current Store");
        assert_eq!(record.type_name, NATIVE_DEFAULT_ATTACK_TYPE);
        assert_eq!(
            str_first(record, "templateName"),
            Some(NATIVE_DEFAULT_ATTACK_TEMPLATE)
        );
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let native = db
            .native_default_attack
            .as_ref()
            .expect("canonical default action is registered as native");
        assert_eq!(native.path, NATIVE_DEFAULT_ATTACK_PATH);
        assert_eq!(native.type_name, NATIVE_DEFAULT_ATTACK_TYPE);
        assert!(db.grants.skill(NATIVE_DEFAULT_ATTACK_PATH).is_none());
        let trees = crate::skills::class_trees(&store, &mut vocab);
        assert!(trees.iter().all(|tree| {
            tree.skills
                .iter()
                .all(|skill| skill.path != NATIVE_DEFAULT_ATTACK_PATH)
        }));
    }

    #[test]
    fn pet_bonus_resolves_through_the_petmodifier_link_node() {
        // Items point `petBonusName` at a SkillSecondary_PetModifier link
        // node whose own arrays are empty; the bonus stats live one hop
        // away on the pet-side skill.
        let medal = record(
            "records/items/test_medal.dbr",
            "ArmorJewelry_Medal",
            vec![string_field(
                "petBonusName",
                "records/skills/test_petmodifier.dbr",
            )],
        );
        let node = record(
            "records/skills/test_petmodifier.dbr",
            "SkillSecondary_PetModifier",
            vec![string_field(
                "petSkillName",
                "records/skills/test_petskill.dbr",
            )],
        );
        let petskill = record(
            "records/skills/test_petskill.dbr",
            "Skill_Passive",
            vec![field("offensiveDamageMultModifier", &[15.0])],
        );
        let store = store_with(vec![medal, node, petskill]);
        let mut vocab = crate::vocab::StatVocab::new();
        let item = parse_item(
            store.get("records/items/test_medal.dbr").unwrap(),
            &store,
            &mut vocab,
        )
        .unwrap();
        let dmg = vocab.get("offensiveDamageMultModifier").unwrap();
        assert!(
            item.pet_bonus.iter().any(|&(i, v)| i == dmg && v == 15.0),
            "pet bonus must resolve through the link node: {:?}",
            item.pet_bonus
        );
    }

    #[test]
    fn protective_item_keeps_raw_armor_and_folds_weighted_average() {
        let path = "records/items/gearhead/test.dbr";
        let store = store_with(vec![record(
            path,
            "ArmorProtective_Head",
            vec![field("defensiveProtection", &[1000.0])],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let item = parse_item(store.get(path).unwrap(), &store, &mut vocab).unwrap();
        let armor = vocab.get("defensiveProtection").unwrap();
        assert_eq!(item.armor, 1000.0);
        assert_eq!(
            item.stats
                .iter()
                .find(|(idx, _)| *idx == armor)
                .map(|(_, value)| *value),
            Some(150.0)
        );
    }

    #[test]
    fn shield_block_recovery_parses_seconds_and_preserves_reduction_as_a_stat() {
        let path = "records/items/gearweapons/shields/test.dbr";
        let store = store_with(vec![record(
            path,
            "WeaponArmor_Shield",
            vec![
                field("blockRecoveryTime", &[0.65]),
                field("characterDefensiveBlockRecoveryReduction", &[15.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let item = parse_item(store.get(path).unwrap(), &store, &mut vocab).unwrap();
        let recovery = vocab.get("blockRecoveryTime").unwrap();
        let reduction = vocab
            .get("characterDefensiveBlockRecoveryReduction")
            .unwrap();

        assert_eq!(item.block_recovery_seconds, 0.65);
        assert!(item.stats.contains(&(recovery, 0.65)));
        assert!(item.stats.contains(&(reduction, 15.0)));

        let invalid = record(
            "records/items/gearweapons/shields/invalid.dbr",
            "WeaponArmor_Shield",
            vec![field("blockRecoveryTime", &[-0.5])],
        );
        let invalid = parse_item(&invalid, &store, &mut vocab).unwrap();
        assert_eq!(invalid.block_recovery_seconds, 0.0);
        assert!(invalid.stats.iter().all(|(idx, _)| *idx != recovery));
    }

    #[test]
    fn item_skill_modifier_resolves_target_and_modifier_stats() {
        let item_path = "records/items/upgraded/gearweapons/guns1h/d009_gun1h.dbr";
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let modifier =
            "records/skills/itemskillsgdx1/skillmodifiers/upgradedgdx1/gun1h_d009_grenado.dbr";
        let store = store_with(vec![
            record(
                item_path,
                "WeaponHunting_Ranged1h",
                vec![
                    string_field("modifiedSkillName1", grenado),
                    string_field("modifierSkillName1", modifier),
                ],
            ),
            record(
                modifier,
                "Skill_Modifier",
                vec![field("offensiveLightningMin", &[240.0])],
            ),
            record(
                "records/skills/itemskills/item_duelist.dbr",
                "Skill_WPAttack_BasicAttack",
                vec![field("dualRangedOnly", &[1.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let item = parse_item(store.get(item_path).unwrap(), &store, &mut vocab).unwrap();
        let lightning = vocab.get("offensiveLightningMin").unwrap();

        assert_eq!(item.skill_modifiers.len(), 1);
        let parsed = &item.skill_modifiers[0];
        assert_eq!(parsed.modified_skill, grenado);
        assert_eq!(parsed.modifier_skill, modifier);
        assert_eq!(parsed.stats, vec![(lightning, 240.0)]);
        assert!(parsed.conversions.is_empty());
        assert!(
            item.stats.iter().all(|(idx, _)| *idx != lightning),
            "skill-local modifier damage must not become a global item stat"
        );
    }

    #[test]
    fn chance_gated_cooldown_reduction_is_not_a_permanent_item_stat() {
        let proc_path = "records/items/lootaffixes/suffix/chance_cdr.dbr";
        let global_path = "records/items/lootaffixes/suffix/global_cdr.dbr";
        let store = store_with(vec![
            record(
                proc_path,
                "LootRandomizer",
                vec![
                    field("skillCooldownReduction", &[70.0]),
                    field("skillCooldownReductionChance", &[4.0]),
                ],
            ),
            record(
                global_path,
                "LootRandomizer",
                vec![field("skillCooldownReduction", &[14.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let (proc_stats, ..) = extract_stats(store.get(proc_path).unwrap(), &store, &mut vocab);
        let (global_stats, ..) = extract_stats(store.get(global_path).unwrap(), &store, &mut vocab);
        let cdr = vocab.get("skillCooldownReduction").unwrap();

        assert!(proc_stats.iter().all(|(index, _)| *index != cdr));
        assert_eq!(global_stats, vec![(cdr, 14.0)]);
    }

    #[test]
    fn bonus_flat_damage_joins_the_physical_pool_and_chance_gate_holds() {
        // MI/affix "+X Physical Damage": offensiveBonusPhysical{Min,Max}
        // translates onto the consumed offensivePhysical{Min,Max} pool
        // These fields are consumed by the physical damage pool.
        let path = "records/items/gearweapons/test.dbr";
        let store = store_with(vec![record(
            path,
            "WeaponMelee_Mace",
            vec![
                field("offensivePhysicalMin", &[10.0]),
                field("offensiveBonusPhysicalMin", &[12.0]),
                field("offensiveBonusPhysicalMax", &[20.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let (stats, ..) = extract_stats(store.get(path).unwrap(), &store, &mut vocab);
        let phys_min = vocab.get("offensivePhysicalMin").unwrap();
        let phys_max = vocab.get("offensivePhysicalMax").unwrap();
        let bonus_min = vocab.get("offensiveBonusPhysicalMin");
        assert_eq!(stats, vec![(phys_min, 22.0), (phys_max, 20.0)]);
        assert_eq!(bonus_min, None);

        // A paired chance field marks a chance-gated proc payload; those
        // stay out of the deterministic baseline entirely.
        let path = "records/items/lootaffixes/prefix/test.dbr";
        let store = store_with(vec![record(
            path,
            "LootRandomizer",
            vec![
                field("offensiveBonusPhysicalMin", &[12.0]),
                field("offensiveBonusPhysicalMax", &[20.0]),
                field("offensiveBonusPhysicalChance", &[10.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let (stats, ..) = extract_stats(store.get(path).unwrap(), &store, &mut vocab);
        // Only the chance marker itself is interned; nothing reaches the
        // physical pool.
        let chance = vocab.get("offensiveBonusPhysicalChance").unwrap();
        assert_eq!(stats, vec![(chance, 10.0)]);
        assert!(vocab.get("offensivePhysicalMin").is_none());
    }

    #[test]
    fn relic_completion_table_resolves_legal_leaves_recursively() {
        let relic_path = "records/items/gearrelic/test.dbr";
        let table = "records/items/lootaffixes/completionrelics/table.dbr";
        let nested = "records/items/lootaffixes/completionrelics/nested.dbr";
        let bonus = "records/items/lootaffixes/completionrelics/bonus.dbr";
        let store = store_with(vec![
            record(
                relic_path,
                "ItemArtifact",
                vec![string_field("bonusTableName", table)],
            ),
            record(
                table,
                "LootRandomizerTable",
                vec![string_field("randomizerName1", nested)],
            ),
            record(
                nested,
                "LootRandomizerTable",
                vec![string_field("randomizerName1", bonus)],
            ),
            record(
                bonus,
                "LootRandomizer",
                vec![field("characterLife", &[100.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let relic = db
            .by_path
            .get(relic_path)
            .and_then(|&id| db.items.get(id as usize))
            .unwrap();
        assert_eq!(db.relic_bonuses.len(), 1);
        assert_eq!(
            db.relic_bonus_tables.get(table),
            Some(&vec![bonus.to_string()])
        );
        assert!(relic_bonus_matches_item(&db, bonus, relic));
    }

    #[test]
    fn augment_parsing_captures_only_real_slot_flags() {
        let store = store_with(vec![record(
            "records/items/enchantments/aug.dbr",
            "ItemEnchantment",
            vec![
                // Enabled slot flags (incl. the ranged gun flags).
                field("sword", &[1.0]),
                field("ranged1h", &[1.0]),
                field("ranged2h", &[1.0]),
                field("head", &[1.0]),
                // Disabled slot flags (value 0) are not captured.
                field("axe", &[0.0]),
                // Non-flag fields set to 1.0 must not become flags.
                field("physicsMass", &[1.0]),
                field("scale", &[1.0]),
                field("itemLevel", &[50.0]),
                field("soulbound", &[1.0]),
                field("levelRequirement", &[33.0]),
                string_field("augmentSkillName1", "records/skills/test.dbr"),
                field("augmentSkillLevel1", &[2.0]),
                string_field(
                    "augmentMasteryName1",
                    "records/skills/playerclass02/_classtree_class02.dbr",
                ),
                field("augmentMasteryLevel1", &[1.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert_eq!(db.augments.len(), 1);
        let aug = &db.augments[0];
        let mut flags: Vec<&str> = aug
            .augment_slots
            .iter()
            .filter(|(_, e)| *e)
            .map(|(f, _)| f.as_str())
            .collect();
        flags.sort();
        assert_eq!(flags, vec!["head", "ranged1h", "ranged2h", "sword"]);
        // itemLevel stays the item level; levelRequirement is retained.
        assert_eq!(aug.level, 50);
        assert_eq!(aug.reqs[0], 33);
        assert_eq!(
            aug.skill_bonuses,
            vec![("records/skills/test.dbr".to_string(), 2)]
        );
        assert_eq!(
            aug.mastery_bonuses,
            vec![(
                "records/skills/playerclass02/_classtree_class02.dbr".to_string(),
                1
            )]
        );
    }

    #[test]
    fn set_parser_keeps_skill_bonuses_and_modifiers_on_exact_piece_tier() {
        let set_path = "records/items/lootsets/itemset_barrelsmith.dbr";
        let grenado = "records/skills/playerclass02/grenado1.dbr";
        let canister = "records/skills/playerclass02/canisterbomb1.dbr";
        let demo = "records/skills/playerclass02/_classtree_class02.dbr";
        let modifier = "records/skills/itemskills/barrelsmith_grenado.dbr";
        let store = store_with(vec![
            record(
                set_path,
                "ItemSet",
                vec![
                    string_array_field("setMembers", &["gun-a", "gun-b", "helm"]),
                    field("skillCooldownReduction", &[0.0, 14.0, 0.0]),
                    string_field("augmentSkillName1", grenado),
                    field("augmentSkillLevel1", &[0.0, 3.0, 0.0]),
                    string_field("augmentSkillName2", canister),
                    field("augmentSkillLevel2", &[0.0, 3.0, 0.0]),
                    string_field("augmentMasteryName1", demo),
                    field("augmentMasteryLevel1", &[0.0, 1.0, 0.0]),
                    string_field("modifiedSkillName1", grenado),
                    string_field("modifierSkillName1", modifier),
                    field("itemSkillModifierControl", &[0.0, 1.0, 0.0]),
                    string_field(
                        "itemSkillName",
                        "records/skills/itemskills/item_duelist.dbr",
                    ),
                    field("itemSkillLevel", &[0.0, 1.0, 0.0]),
                ],
            ),
            record(
                modifier,
                "Skill_Modifier",
                vec![field("offensiveLightningMin", &[240.0])],
            ),
            record(
                "records/skills/itemskills/item_duelist.dbr",
                "Skill_WPAttack_BasicAttack",
                vec![field("dualRangedOnly", &[1.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let set = db.sets.get(set_path).unwrap();
        let cooldown = vocab.get("skillCooldownReduction").unwrap();
        let lightning = vocab.get("offensiveLightningMin").unwrap();

        assert!(set.skill_bonuses[0].is_empty());
        assert_eq!(
            set.skill_bonuses[1],
            vec![(grenado.to_string(), 3), (canister.to_string(), 3)]
        );
        assert!(
            set.skill_bonuses[2].is_empty(),
            "tier values do not carry forward"
        );
        assert_eq!(set.mastery_bonuses[1], vec![(demo.to_string(), 1)]);
        assert_eq!(set.stats[1], vec![(cooldown, 14.0)]);
        assert!(
            set.stats[1]
                .iter()
                .all(|(idx, _)| Some(*idx) != vocab.get("augmentSkillLevel1")),
            "typed bonus levels are not global stats"
        );
        assert_eq!(set.skill_modifiers[1].len(), 1);
        assert_eq!(set.skill_modifiers[1][0].modified_skill, grenado);
        assert_eq!(set.skill_modifiers[1][0].stats, vec![(lightning, 240.0)]);
        assert!(set.skill_modifiers[2].is_empty());
        assert_eq!(
            set.granted_skills[1],
            vec![ItemGrant {
                skill: "records/skills/itemskills/item_duelist.dbr".to_string(),
                level: GrantLevel::Fixed(1),
                auto_controller: None,
            }]
        );
        assert!(set.granted_skills[0].is_empty());
        assert!(set.granted_skills[2].is_empty());
        assert_eq!(set.dual_wield_ranged, vec![false, true, false]);
        assert_eq!(set.dual_wield_melee, vec![false, false, false]);
    }

    #[test]
    fn item_grants_parse_levels_controllers_and_formulas() {
        // `ItemGrant::from_record` reads the parallel
        // `itemSkillName` / `itemSkillLevelEq` / `itemSkillAutoController`
        // fields (unnumbered and numbered variants), with the numbered
        // per-level literals (`itemSkillLevelN`) as the fallback.
        let rec = record(
            "items/granting.dbr",
            "",
            vec![
                string_field("itemSkillName", "skills/item_proc.dbr"),
                string_field("itemSkillLevelEq", "itemLevel/4+1"),
                string_field(
                    "itemSkillAutoController",
                    "controllers/cast_@enemyonattack_20%.dbr",
                ),
                string_field("itemSkillName1", "skills/item_buff.dbr"),
                string_field("itemSkillLevelEq1", "2"),
                string_field("itemSkillName2", "skills/item_flat.dbr"),
                field("itemSkillLevel2", &[3.0]),
            ],
        );
        let grants = ItemGrant::from_record(&rec);
        assert_eq!(grants.len(), 3);
        assert_eq!(
            grants[0].level,
            GrantLevel::ItemLevelQuarterPlus(1),
            "the formula grant parses"
        );
        assert_eq!(
            grants[0].auto_controller.as_deref(),
            Some("controllers/cast_@enemyonattack_20%.dbr")
        );
        assert_eq!(grants[1].level, GrantLevel::Fixed(2));
        assert_eq!(grants[1].auto_controller, None);
        assert_eq!(
            grants[2].level,
            GrantLevel::Fixed(3),
            "the numbered per-level literal falls back to the level-1 value"
        );
        // Fixed grants resolve to their literal; formula grants use integer
        // division against the equip's base item level (floor), matching the
        // game's tooltip convention.
        assert_eq!(GrantLevel::Fixed(2).resolve(75), 2);
        assert_eq!(GrantLevel::ItemLevelQuarterPlus(1).resolve(100), 26);
        assert_eq!(GrantLevel::ItemLevelQuarterPlus(1).resolve(75), 19);
        assert!(GrantLevel::parse("1").is_some_and(|l| l == GrantLevel::Fixed(1)));
        assert!(GrantLevel::parse("(itemLevel/4)+2").is_some());
        assert!(GrantLevel::parse("(itemLevel*.25)+2").is_some());
        assert!(GrantLevel::parse("scaling nonsense").is_none());
    }

    #[test]
    fn set_tier_grants_carry_control_levels_and_controllers() {
        // A tier-level control above 1 is the literal grant level;
        // a 1-level control defers to `itemSkillLevelEq` (the mythic
        // Barrelsmith set's Duelist grant is the pinned `"1"` case).
        let set_path = "records/items/lootsets/itemset_tiered.dbr";
        let store = store_with(vec![
            record(
                set_path,
                "",
                vec![
                    string_array_field("setMembers", &["gun-a"]),
                    string_field("itemSkillName", "skills/item_tiered.dbr"),
                    field("itemSkillLevel", &[0.0, 1.0, 2.0]),
                    string_field(
                        "itemSkillAutoController",
                        "controllers/cast_@enemyonattackcrit_50%.dbr",
                    ),
                ],
            ),
            record(
                "skills/item_tiered.dbr",
                "Skill_AttackProjectile",
                vec![field("offensiveFireMin", &[10.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let set = db.sets.get(set_path).unwrap();
        assert!(set.granted_skills[0].is_empty());
        assert_eq!(set.granted_skills[1].len(), 1);
        assert_eq!(
            set.granted_skills[1][0].level,
            GrantLevel::Fixed(1),
            "control 1 defers to the level expression"
        );
        assert_eq!(
            set.granted_skills[2][0].level,
            GrantLevel::Fixed(2),
            "control 2 is the literal level"
        );
        assert_eq!(
            set.granted_skills[2][0].auto_controller.as_deref(),
            Some("controllers/cast_@enemyonattackcrit_50%.dbr")
        );
    }

    #[test]
    fn per_weapon_granted_skill_enables_dual_wield_for_mixed_tiers() {
        // Both Barrelsmith pistols grant skills with `dualRangedOnly = 1`.
        // A mixed-tier pair, with one piece from each set record, must
        // therefore be legal without a same-set 2-piece tier.
        let salvo = "records/items/upgraded/gearweapons/guns1h/d008_gun1h.dbr";
        let crossfire = "records/items/gearweapons/guns1h/d009_gun1h.dbr";
        let salvo_skill = "records/skills/itemskills/legendary/item_barrelsmithsalvo.dbr";
        let crossfire_skill = "records/skills/itemskills/legendary/item_barrelsmithcrossfire.dbr";
        let sets = "records/items/lootsets/itemset_d008b.dbr";
        let sets65 = "records/items/lootsets/itemset_d008.dbr";
        let store = store_with(vec![
            record(
                salvo,
                "WeaponHunting_Ranged1h",
                vec![
                    string_field("itemSkillName", salvo_skill),
                    string_field("itemSetName", sets),
                ],
            ),
            record(
                crossfire,
                "WeaponHunting_Ranged1h",
                vec![
                    string_field("itemSkillName", crossfire_skill),
                    string_field("itemSetName", sets65),
                ],
            ),
            record(
                salvo_skill,
                "Skill_WPAttack_BasicAttack",
                vec![field("dualRangedOnly", &[1.0])],
            ),
            record(
                crossfire_skill,
                "Skill_WPAttack_BasicAttack",
                vec![field("dualRangedOnly", &[1.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let gear = std::collections::HashMap::from([
            (Slot::MainHand, salvo.to_string()),
            (Slot::OffHand, crossfire.to_string()),
        ]);
        assert!(
            loadout_legal(&db, &gear),
            "each pistol's own granted skill enables dual-ranged, so the \
             mixed-tier pair is legal (no set records parsed at all)"
        );

        // The same pair without the per-gun grants is illegal: each gun sits
        // in its own (unparsed) set, so no set tier exists either.
        let store = store_with(vec![
            record(
                salvo,
                "WeaponHunting_Ranged1h",
                vec![string_field("itemSetName", sets)],
            ),
            record(
                crossfire,
                "WeaponHunting_Ranged1h",
                vec![string_field("itemSetName", sets65)],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert!(!loadout_legal(&db, &gear));
    }

    #[test]
    fn component_parsing_captures_only_slot_flags_and_retains_level_req() {
        let store = store_with(vec![record(
            "records/items/components/comp.dbr",
            "ItemRelic",
            vec![
                field("craftingMaterial", &[1.0]),
                field("sword2h", &[1.0]),
                field("ranged1h", &[1.0]),
                field("shield", &[1.0]),
                // Junk fields the old len<24 heuristic wrongly captured.
                field("physicsMass", &[1.0]),
                field("physicsFriction", &[1.0]),
                field("scale", &[1.0]),
                field("completedRelicLevel", &[1.0]),
                field("craftingMaterial", &[1.0]),
                field("itemLevel", &[30.0]),
                field("levelRequirement", &[24.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert_eq!(db.components.len(), 1);
        let comp = &db.components[0];
        let mut flags: Vec<&str> = comp
            .augment_slots
            .iter()
            .filter(|(_, e)| *e)
            .map(|(f, _)| f.as_str())
            .collect();
        flags.sort();
        assert_eq!(flags, vec!["ranged1h", "shield", "sword2h"]);
        assert_eq!(comp.level, 30);
        assert_eq!(comp.reqs[0], 24);
    }

    #[test]
    fn affix_parsing_retains_level_requirement_and_skill_bonus() {
        let store = store_with(vec![record(
            "records/items/lootaffixes/prefix/test.dbr",
            "LootRandomizer",
            vec![
                field("levelRequirement", &[75.0]),
                string_field("augmentSkillName1", "records/skills/test.dbr"),
                field("augmentSkillLevel1", &[3.0]),
            ],
        )]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert_eq!(db.prefixes.len(), 1);
        assert_eq!(db.prefixes[0].reqs[0], 75);
        assert_eq!(
            db.prefixes[0].skill_bonuses,
            vec![("records/skills/test.dbr".to_string(), 3)]
        );
    }

    #[test]
    fn addon_level_requirements_are_retained_on_parsing() {
        let store = store_with(vec![
            record(
                "records/items/enchantments/a70.dbr",
                "ItemEnchantment",
                vec![
                    field("levelRequirement", &[70.0]),
                    field("itemLevel", &[90.0]),
                ],
            ),
            record(
                "records/items/enchantments/a0.dbr",
                "ItemEnchantment",
                vec![field("itemLevel", &[1.0])],
            ),
            record(
                "records/items/components/c40.dbr",
                "ItemRelic",
                vec![
                    field("craftingMaterial", &[1.0]),
                    field("levelRequirement", &[40.0]),
                    field("itemLevel", &[50.0]),
                ],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let aug70 = db
            .augments
            .iter()
            .find(|a| a.path.ends_with("a70.dbr"))
            .unwrap();
        assert_eq!(aug70.level, 90);
        assert_eq!(aug70.reqs[0], 70);
        let aug0 = db
            .augments
            .iter()
            .find(|a| a.path.ends_with("a0.dbr"))
            .unwrap();
        assert_eq!(aug0.reqs[0], 0, "no levelRequirement -> 0");
        let comp40 = db
            .components
            .iter()
            .find(|c| c.path.ends_with("c40.dbr"))
            .unwrap();
        assert_eq!(comp40.level, 50);
        assert_eq!(comp40.reqs[0], 40);
    }

    #[test]
    fn player_eligibility_excludes_unreferenced_actor_gear_and_keeps_referenced_drops() {
        // The npcgear family: one record referenced only by a creature's
        // appearance field (never obtainable), one referenced by an enemy
        // loot table (drops), one referenced by a creature loot field
        // (drops), plus the pc default body mesh (never obtainable).
        let store = store_with(vec![
            record(
                "records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr",
                "ArmorProtective_Head",
                vec![
                    string_field("itemNameTag", "tagX"),
                    field("itemLevel", &[50.0]),
                    field("defensiveProtection", &[153.0]),
                ],
            ),
            record(
                "records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr",
                "ArmorProtective_Shoulders",
                vec![
                    string_field("itemNameTag", "tagY"),
                    field("itemLevel", &[1.0]),
                ],
            ),
            record(
                "records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr",
                "WeaponMelee_Mace",
                vec![string_field("itemNameTag", "tagZ")],
            ),
            record(
                "records/creatures/pc/defaultgear/a00_hands01.dbr",
                "ArmorProtective_Hands",
                vec![field("itemLevel", &[1.0])],
            ),
            record(
                "records/creatures/npcs/questnpcs/gdareah/npc_blacklodge_boy_01.dbr",
                "Creature",
                vec![string_field(
                    "lootRightHandItem1",
                    "records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr",
                )],
            ),
            record(
                "records/creatures/enemies/faction/blacklegion_melee_a01.dbr",
                "Creature",
                vec![string_field(
                    "defaultShouldersPiece",
                    "records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr",
                )],
            ),
            record(
                "records/items/loottables/enemyspecific/tdyn_npcshoulders_blacklegiona01.dbr",
                "LootRandomizerTable",
                vec![string_field(
                    "randomizerName1",
                    "records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr",
                )],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        // All four gear records resolve through by_path (imports + diagnostics).
        assert!(
            db.by_path
                .contains_key("records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr")
        );
        assert!(
            db.by_path
                .contains_key("records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr")
        );
        assert!(
            db.by_path
                .contains_key("records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr")
        );
        assert!(
            db.by_path
                .contains_key("records/creatures/pc/defaultgear/a00_hands01.dbr")
        );
        // Appearance-only npcgear and the pc default mesh are not player-usable.
        assert!(!db.is_player_usable("records/creatures/npcs/npcgear/npc_head_blacklegion01.dbr"));
        assert!(!db.is_player_usable("records/creatures/pc/defaultgear/a00_hands01.dbr"));
        // Loot-table and creature-loot-field references make a piece usable.
        assert!(
            db.is_player_usable("records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr")
        );
        assert!(db.is_player_usable("records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr"));
        // The search slot pools contain only the usable pieces.
        let head: Vec<&str> = db.by_slot[slot_index(Slot::Head)]
            .iter()
            .map(|&id| db.items[id as usize].path.as_str())
            .collect();
        assert_eq!(
            head,
            Vec::<&str>::new(),
            "appearance-only npcgear is not in any pool"
        );
        let shoulders: Vec<&str> = db.by_slot[slot_index(Slot::Shoulders)]
            .iter()
            .map(|&id| db.items[id as usize].path.as_str())
            .collect();
        assert_eq!(
            shoulders,
            vec!["records/creatures/npcs/npcgear/npc_shoulder_blacklegion01.dbr"]
        );
        let main: Vec<&str> = db.by_slot[slot_index(Slot::MainHand)]
            .iter()
            .map(|&id| db.items[id as usize].path.as_str())
            .collect();
        assert_eq!(
            main,
            vec!["records/creatures/npcs/npcgear/npc_child_stuffedbear01a.dbr"]
        );
    }

    #[test]
    fn player_eligibility_keeps_the_item_namespace_and_sandbox_references_do_not_count() {
        // A records/items/* piece with no references at all stays usable
        // (white-drop base items are legitimately obtainable without direct
        // references), and a dev-record reference must not make an
        // unreferenced npcgear piece usable.
        let store = store_with(vec![
            record(
                "records/items/gearweapons/axe1h/b100_axe.dbr",
                "WeaponMelee_Axe",
                vec![field("itemLevel", &[1.0])],
            ),
            record(
                "records/creatures/npcs/npcgear/npc_torso002.dbr",
                "ArmorProtective_Chest",
                vec![
                    string_field("itemNameTag", "tagT"),
                    field("itemLevel", &[1.0]),
                ],
            ),
            record(
                "records/sandbox/ben/femalepc_testpose01.dbr",
                "Creature",
                vec![string_field(
                    "lootChestItem1",
                    "records/creatures/npcs/npcgear/npc_torso002.dbr",
                )],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert!(db.is_player_usable("records/items/gearweapons/axe1h/b100_axe.dbr"));
        assert!(
            !db.is_player_usable("records/creatures/npcs/npcgear/npc_torso002.dbr"),
            "dev-record references never make actor gear obtainable"
        );
    }

    #[test]
    fn build_pools_exclude_non_gear_weapon_fx_records() {
        // parse_item on an FX record is rejected by the strict slot_for_type.
        let store = store_with(vec![
            record(
                "records/fx/skillclass08/soulharvest_weaponfx.dbr",
                "WeaponEnchantmentPak",
                vec![field("weaponTintAlpha", &[1.0])],
            ),
            record(
                "records/fx/fxtrails/trail.dbr",
                "WeaponTrail",
                vec![field("FadeAlpha", &[1.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        assert!(
            db.items.is_empty(),
            "FX records must not enter the gear pool, got {}",
            db.items.len()
        );
    }

    #[test]
    fn table_affix_families_classifies_base_and_expansion_names() {
        let fams = |name: &str| {
            let mut v = table_affix_families(name);
            v.sort();
            v
        };
        // Armor and per-slot armor tables.
        assert_eq!(fams("prefixb01_armor_all.dbr"), vec![AffixFamily::Armor]);
        assert_eq!(fams("prefixb01_armor_head.dbr"), vec![AffixFamily::Armor]);
        assert_eq!(
            fams("prefixa01_protection_armor.dbr"),
            vec![AffixFamily::Armor]
        );
        assert_eq!(
            fams("prefixb02_classskills02c_ar.dbr"),
            vec![AffixFamily::Armor]
        );
        // Accessory / jewelry tables (incl. the je tokens and ring-only).
        assert_eq!(
            fams("suffixb01_accessory_all.dbr"),
            vec![AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixa01_alldamagelow01_je.dbr"),
            vec![AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("suffixa02_off_%damage_jelightning.dbr"),
            vec![AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixb01_accessory_ring.dbr"),
            vec![AffixFamily::Jewelry, AffixFamily::JewelryRing]
        );
        assert_eq!(
            fams("suffixb02_accessory_ringpets.dbr"),
            vec![AffixFamily::Jewelry, AffixFamily::JewelryRing]
        );
        // Weapons by hand; caster tables are data-verified 1h.
        assert_eq!(
            fams("prefixb01_weapon_all1h.dbr"),
            vec![AffixFamily::Weapon1h]
        );
        assert_eq!(
            fams("prefixb01_weapon_all2h.dbr"),
            vec![AffixFamily::Weapon2h]
        );
        assert_eq!(
            fams("prefixa01_alldamagehigh01_we1hvitality.dbr"),
            vec![AffixFamily::Weapon1h]
        );
        assert_eq!(
            fams("suffixb02_weapon_2haether.dbr"),
            vec![AffixFamily::Weapon2h]
        );
        assert_eq!(
            fams("prefixb01_weapon_casterfire.dbr"),
            vec![AffixFamily::Weapon1h]
        );
        assert_eq!(
            fams("ascendedaffixes_weaponmelee1h_mastery01a.dbr"),
            vec![AffixFamily::Weapon1h]
        );
        assert_eq!(
            fams("ascendedaffixes_weaponrange2h_mastery09b.dbr"),
            vec![AffixFamily::Weapon2h]
        );
        assert_eq!(
            fams("ascendedaffixes_weapon2h_offense.dbr"),
            vec![AffixFamily::Weapon2h]
        );
        // Generic weapon tables span both hands.
        assert_eq!(
            fams("prefixa01_base_weaponcaster.dbr"),
            vec![AffixFamily::WeaponAny]
        );
        assert_eq!(
            fams("suffixa01_off_%damage_wecasterbleed.dbr"),
            vec![AffixFamily::WeaponAny]
        );
        // Offhand pools.
        assert_eq!(
            fams("prefixb01_weapon_focusfire.dbr"),
            vec![AffixFamily::Focus]
        );
        assert_eq!(
            fams("suffixa01_off_%damage_foaether.dbr"),
            vec![AffixFamily::Focus]
        );
        assert_eq!(
            fams("prefixb01_weapon_shield.dbr"),
            vec![AffixFamily::Shield]
        );
        assert_eq!(
            fams("prefixa01_protection_sh.dbr"),
            vec![AffixFamily::Shield]
        );
        // Generic equipment tables feed armor + jewelry.
        assert_eq!(
            fams("prefixa01_resistshigh.dbr"),
            vec![AffixFamily::Armor, AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixa01_alldamagehigh01_caster.dbr"),
            vec![AffixFamily::Armor, AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixb01_classes_heacccaster.dbr"),
            vec![AffixFamily::Armor, AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixa01_classskills01.dbr"),
            vec![AffixFamily::Armor, AffixFamily::Jewelry]
        );
        // Conduit / Badge of Mastery are medals; their class-name tokens must
        // not leak into the armor family ("arcanist" starts with "ar").
        assert_eq!(
            fams("prefixd02_conduiteldritchsecrets_arcanist.dbr"),
            vec![AffixFamily::Jewelry]
        );
        assert_eq!(
            fams("prefixd01_badgeofmastery.dbr"),
            vec![AffixFamily::Jewelry]
        );
    }

    #[test]
    fn affix_families_for_item_map_slots_and_weapon_types() {
        let head = gear_item("head", "ArmorProtective_Head", Slot::Head, false);
        assert_eq!(affix_families_for_item(&head), vec![AffixFamily::Armor]);
        let waist = gear_item(
            "records/items/gearaccessories/waist/a02_waist001.dbr",
            "ArmorProtective_Waist",
            Slot::Waist,
            false,
        );
        assert_eq!(
            affix_families_for_item(&waist),
            vec![AffixFamily::Armor, AffixFamily::Jewelry]
        );
        let amulet = gear_item("amulet", "ArmorJewelry_Amulet", Slot::Amulet, false);
        assert_eq!(affix_families_for_item(&amulet), vec![AffixFamily::Jewelry]);
        let ring = gear_item("ring", "ArmorJewelry_Ring", Slot::Ring1, false);
        assert_eq!(
            affix_families_for_item(&ring),
            vec![AffixFamily::Jewelry, AffixFamily::JewelryRing]
        );
        // A staff is two-handed even though parse_item's `two_hand` flag does
        // not mark it; Spear2h/Ranged2h derive from the type name.
        let staff = gear_item("staff", "WeaponMagical_Staff", Slot::MainHand, false);
        assert_eq!(
            affix_families_for_item(&staff),
            vec![AffixFamily::Weapon2h, AffixFamily::WeaponAny]
        );
        let sword1h = gear_item("sword", "WeaponMelee_Sword", Slot::MainHand, false);
        assert_eq!(
            affix_families_for_item(&sword1h),
            vec![AffixFamily::Weapon1h, AffixFamily::WeaponAny]
        );
        let shield = gear_item("board", "WeaponArmor_Shield", Slot::OffHand, false);
        assert_eq!(affix_families_for_item(&shield), vec![AffixFamily::Shield]);
        let focus = gear_item("focus", "WeaponArmor_Offhand", Slot::OffHand, false);
        assert_eq!(affix_families_for_item(&focus), vec![AffixFamily::Focus]);
        let off_gun = gear_item("offgun", "WeaponHunting_Ranged1h", Slot::OffHand, false);
        assert_eq!(
            affix_families_for_item(&off_gun),
            vec![AffixFamily::Weapon1h, AffixFamily::WeaponAny]
        );
        let relic = gear_item("relic", "ItemArtifact", Slot::Relic, false);
        assert!(affix_families_for_item(&relic).is_empty());
    }

    #[test]
    fn affix_reachability_follows_table_pools_not_leaf_names() {
        // An `_ar_`-named leaf inside an accessory table is a legal jewelry
        // affix (exactly the acceptance fixture's amulet suffix b_ar040_ar_f);
        // the same leaf must NOT reach armor through a weapon-only table.
        let armor_suffix = "records/items/lootaffixes/suffix/b_ar040_ar_f.dbr";
        let shield_suffix = "records/items/lootaffixes/suffix/b_sh005_f.dbr";
        let store = store_with(vec![
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixb01_accessory_all.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", armor_suffix)],
            ),
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixb01_weapon_shield.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", shield_suffix)],
            ),
            record(
                armor_suffix,
                "LootRandomizer",
                vec![field("characterLife", &[10.0])],
            ),
            record(
                shield_suffix,
                "LootRandomizer",
                vec![field("characterLife", &[10.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let amulet = gear_item("amulet", "ArmorJewelry_Amulet", Slot::Amulet, false);
        let head = gear_item("head", "ArmorProtective_Head", Slot::Head, false);
        let shield = gear_item("board", "WeaponArmor_Shield", Slot::OffHand, false);

        assert!(
            affix_reachable(&db, armor_suffix, false, &amulet),
            "accessory table leaf reaches jewelry"
        );
        assert!(
            !affix_reachable(&db, armor_suffix, false, &head),
            "an accessory-table leaf does not reach armor: the table, not the \
             leaf name, defines the pool"
        );
        assert!(
            affix_reachable(&db, shield_suffix, false, &shield),
            "shield table leaf reaches a shield"
        );
        assert!(
            !affix_reachable(&db, shield_suffix, false, &amulet),
            "shield-only affix must not reach an amulet"
        );
        assert!(
            !affix_reachable(&db, shield_suffix, false, &head),
            "shield-only affix must not reach armor"
        );
        // A prefix path is never reachable as a suffix and vice versa.
        assert!(!affix_reachable(&db, armor_suffix, true, &amulet));
        // Relics take no affixes.
        let relic = gear_item("relic", "ItemArtifact", Slot::Relic, false);
        assert!(!affix_reachable(&db, armor_suffix, false, &relic));
    }

    #[test]
    fn prefixunique_affixes_follow_prefix_table_polarity_and_family() {
        let prefix = "records/items/lootaffixes/prefixunique/a001.dbr";
        let suffix_only = "records/items/lootaffixes/prefixunique/suffix_only.dbr";
        let unknown_table_only = "records/items/lootaffixes/prefixunique/unknown_table_only.dbr";
        let store = store_with(vec![
            record(
                "records/items/lootaffixes/prefix/prefixtables/prefixa001.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", prefix)],
            ),
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixa01_accessory_all.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", suffix_only)],
            ),
            record(
                "records/items/lootaffixes/misc/prefixa001.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", unknown_table_only)],
            ),
            record(prefix, "LootRandomizer", vec![]),
            record(suffix_only, "LootRandomizer", vec![]),
            record(unknown_table_only, "LootRandomizer", vec![]),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let ring = gear_item("ring", "ArmorJewelry_Ring", Slot::Ring1, false);

        assert!(db.prefixes.iter().any(|affix| affix.path == prefix));
        assert!(!db.suffixes.iter().any(|affix| affix.path == prefix));
        assert!(affix_reachable(&db, prefix, true, &ring));
        assert!(!affix_reachable(&db, prefix, false, &ring));
        assert!(!affix_reachable(&db, suffix_only, true, &ring));
        assert!(!affix_reachable(&db, unknown_table_only, true, &ring));
    }

    #[test]
    fn waist_accepts_armor_and_jewelry_but_not_ring_shield_or_weapon_tables() {
        let woven_prefix = "records/items/lootaffixes/prefix/b_ar019_je.dbr";
        let second_belt_suffix = "records/items/lootaffixes/suffix/a040b_off_dmg%pierce_03_je.dbr";
        let shared_affix = "records/items/lootaffixes/prefix/b_ar027_ar.dbr";
        let armor_only = "records/items/lootaffixes/prefix/armor_only.dbr";
        let ring_only = "records/items/lootaffixes/prefix/ring_only.dbr";
        let shield_only = "records/items/lootaffixes/suffix/shield_only.dbr";
        let weapon_only = "records/items/lootaffixes/suffix/weapon_only.dbr";
        let store = store_with(vec![
            record(
                "records/items/lootaffixes/prefix/prefixtables/prefixb01_accessory_all.dbr",
                "LootRandomizerTable",
                vec![
                    string_field("randomizerName1", woven_prefix),
                    string_field("randomizerName2", shared_affix),
                ],
            ),
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixa01_off_%damage_je.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", second_belt_suffix)],
            ),
            record(
                "records/items/lootaffixes/prefix/prefixtables/prefixa01_armor_all.dbr",
                "LootRandomizerTable",
                vec![
                    string_field("randomizerName1", armor_only),
                    string_field("randomizerName2", shared_affix),
                ],
            ),
            record(
                "records/items/lootaffixes/prefix/prefixtables/prefixb01_ring_all.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", ring_only)],
            ),
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixa01_weapon_shield.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", shield_only)],
            ),
            record(
                "records/items/lootaffixes/suffix/suffixtables/suffixb01_weapon_all1h.dbr",
                "LootRandomizerTable",
                vec![string_field("randomizerName1", weapon_only)],
            ),
            record(woven_prefix, "LootRandomizer", vec![]),
            record(second_belt_suffix, "LootRandomizer", vec![]),
            record(shared_affix, "LootRandomizer", vec![]),
            record(armor_only, "LootRandomizer", vec![]),
            record(ring_only, "LootRandomizer", vec![]),
            record(shield_only, "LootRandomizer", vec![]),
            record(weapon_only, "LootRandomizer", vec![]),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);
        let woven = gear_item(
            "records/items/gearaccessories/waist/a02_waist001.dbr",
            "ArmorProtective_Waist",
            Slot::Waist,
            false,
        );
        let second_belt = gear_item(
            "records/items/gearaccessories/waist/a05_waist001.dbr",
            "ArmorProtective_Waist",
            Slot::Waist,
            false,
        );

        assert!(affix_reachable(&db, armor_only, true, &woven));
        assert!(affix_reachable(&db, woven_prefix, true, &woven));
        assert!(affix_reachable(
            &db,
            second_belt_suffix,
            false,
            &second_belt
        ));
        assert!(affix_reachable(&db, shared_affix, true, &woven));
        assert!(!affix_reachable(&db, ring_only, true, &woven));
        assert!(!affix_reachable(&db, shield_only, false, &woven));
        assert!(!affix_reachable(&db, weapon_only, false, &woven));
        assert!(!affix_reachable(&db, woven_prefix, false, &woven));
        assert!(!affix_reachable(
            &db,
            second_belt_suffix,
            true,
            &second_belt
        ));
    }

    #[test]
    fn ascended_tables_classify_tiers_and_gate_item_eligibility() {
        // One tier-1 table (Rare / Epic / Legendary), one tier-2 table
        // (Common), one undescribed regular table, and one non-ascended table
        // for contrast.
        let tier1 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05a.dbr";
        let tier2 = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_mastery05b.dbr";
        let regular =
            "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_armor_offense.dbr";
        let weapon_regular = "records/items/lootaffixes/ascended/ascendedtables/ascendedaffixes_weapon1h_offense.dbr";
        let ordinary = "records/items/lootaffixes/prefix/prefixtables/prefixa01_armor_all.dbr";
        let asc_t1 = "records/items/lootaffixes/ascended/mastery/playerclass05/a301a.dbr";
        let asc_t2 = "records/items/lootaffixes/ascended/mastery/playerclass05/b301a.dbr";
        let asc_regular = "records/items/lootaffixes/ascended/ao301a.dbr";
        let asc_weapon = "records/items/lootaffixes/ascended/ao308c.dbr";
        let normal = "records/items/lootaffixes/prefix/arm_pref.dbr";
        let store = store_with(vec![
            record(
                tier1,
                "LootRandomizerTable",
                vec![
                    string_field("FileDescription", "Rare / Epic / Legendary"),
                    string_field("randomizerName1", asc_t1),
                ],
            ),
            record(
                tier2,
                "LootRandomizerTable",
                vec![
                    string_field("FileDescription", "Common"),
                    string_field("randomizerName1", asc_t2),
                ],
            ),
            record(
                regular,
                "LootRandomizerTable",
                vec![string_field("randomizerName1", asc_regular)],
            ),
            record(
                ordinary,
                "LootRandomizerTable",
                vec![string_field("randomizerName1", normal)],
            ),
            record(
                weapon_regular,
                "LootRandomizerTable",
                vec![string_field("randomizerName1", asc_weapon)],
            ),
            record(
                "records/items/crafting/blueprints/ascension/test_formula.dbr",
                "ItemAscensionFormula",
                vec![
                    string_field("armorTablesMastery", tier1),
                    string_field("armorTablesMastery", tier2),
                    string_field("armorTablesAffix", regular),
                    string_field("oneHandMeleeTablesAffix", weapon_regular),
                ],
            ),
            record(
                asc_t1,
                "LootRandomizer",
                vec![field("characterLife", &[1.0])],
            ),
            record(
                asc_t2,
                "LootRandomizer",
                vec![field("characterLife", &[1.0])],
            ),
            record(
                asc_regular,
                "LootRandomizer",
                vec![field("characterLife", &[1.0])],
            ),
            record(
                normal,
                "LootRandomizer",
                vec![field("characterLife", &[1.0])],
            ),
            record(
                asc_weapon,
                "LootRandomizer",
                vec![field("characterLife", &[1.0])],
            ),
        ]);
        let mut vocab = crate::vocab::StatVocab::new();
        let db = build_item_db(&store, &mut vocab);

        assert_eq!(
            affix_ascended_tier(&db, asc_t1),
            Some(AscendedTier::RareEpicLegendary)
        );
        assert_eq!(affix_ascended_tier(&db, asc_t2), Some(AscendedTier::Common));
        assert_eq!(
            affix_ascended_tier(&db, asc_regular),
            Some(AscendedTier::Regular)
        );
        assert_eq!(affix_ascended_tier(&db, normal), None);
        assert_eq!(
            affix_ascended_tier(&db, asc_weapon),
            Some(AscendedTier::Regular)
        );
        // The ascended leaves enter both affix pools (they carry no
        // prefix/suffix directory marker).
        assert!(db.prefixes.iter().any(|a| a.path == asc_t1));
        assert!(db.suffixes.iter().any(|a| a.path == asc_t1));
        assert!(db.prefixes.iter().any(|a| a.path == asc_t2));
        assert!(db.suffixes.iter().any(|a| a.path == asc_t2));

        // Tier-1 mastery bonus: rare, epic, legendary, and set items.
        let mut rare = gear_item("mi", "ArmorProtective_Head", Slot::Head, false);
        rare.classification = Classification::Rare;
        let mut magical = gear_item("magic", "ArmorProtective_Head", Slot::Head, false);
        magical.classification = Classification::Magical;
        let mut epic = gear_item("epic", "ArmorProtective_Head", Slot::Head, false);
        epic.classification = Classification::Epic;
        let mut legendary = gear_item("legendary", "ArmorProtective_Head", Slot::Head, false);
        legendary.classification = Classification::Legendary;
        let mut set = gear_item("set", "ArmorProtective_Head", Slot::Head, false);
        set.classification = Classification::Set;
        assert!(ascended_affix_allowed_on(&db, asc_t1, &rare));
        assert!(!ascended_affix_allowed_on(&db, asc_t1, &magical));
        assert!(ascended_affix_allowed_on(&db, asc_t1, &epic));
        assert!(ascended_affix_allowed_on(&db, asc_t1, &legendary));
        assert!(ascended_affix_allowed_on(&db, asc_t1, &set));
        // Tier-2 mastery affix: common/magical items only.
        let mut common = gear_item("common", "ArmorProtective_Head", Slot::Head, false);
        common.classification = Classification::Common;
        assert!(ascended_affix_allowed_on(&db, asc_t2, &magical));
        assert!(ascended_affix_allowed_on(&db, asc_t2, &common));
        assert!(!ascended_affix_allowed_on(&db, asc_t2, &rare));
        assert!(!ascended_affix_allowed_on(&db, asc_t2, &epic));
        // Regular ascended affixes roll on anything affixable.
        assert!(ascended_affix_allowed_on(&db, asc_regular, &magical));
        assert!(ascended_affix_allowed_on(&db, asc_regular, &rare));
        let mut other = gear_item("other", "ArmorProtective_Head", Slot::Head, false);
        other.classification = Classification::Other;
        assert!(!ascended_affix_allowed_on(&db, asc_regular, &other));
        let sword = gear_item("sword", "WeaponMelee_Sword", Slot::MainHand, false);
        assert!(ascended_affix_allowed_on(&db, asc_weapon, &sword));
        assert!(affix_reachable(&db, asc_weapon, true, &sword));
        assert!(!ascended_affix_allowed_on(&db, asc_weapon, &magical));
        assert!(!affix_reachable(&db, asc_weapon, true, &magical));
        // Non-ascended affixes are untouched by this layer.
        assert!(ascended_affix_allowed_on(&db, normal, &magical));
        assert!(ascended_affix_allowed_on(&db, normal, &rare));

        // Reachability: ascended leaves are reachable as both prefix and
        // suffix on a family-matching item, and the ordinary prefix is still
        // only reachable as a prefix.
        assert!(affix_reachable(&db, asc_t1, true, &rare));
        assert!(affix_reachable(&db, asc_t1, false, &rare));
        assert!(affix_reachable(&db, normal, true, &rare));
        assert!(!affix_reachable(&db, normal, false, &rare));
    }
}
