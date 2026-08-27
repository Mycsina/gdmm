//! Field-usage coverage: classify every field on model-visited records as
//! consumed (supported), deliberately ignored (listed), explicitly
//! unsupported (listed debt), or unclassified (no disposition), and enumerate
//! the unclassified fields so development builds can reject them and the
//! `coverage` command can report them.
//!
//! The coverage principle this enforces: a parser that silently ignores a new
//! stat field produces plausible but wrong builds. Unclassified fields are
//! therefore a warning in release mode and a test failure in development
//! builds. Explicitly-unsupported fields are known debt: reported by name and
//! count, but not a development failure. The "read set" (which fields the
//! typed model's evaluation actually consumes) is supplied by the model
//! crate; this module owns the classification machinery and the disposition
//! lists.

use std::collections::{BTreeMap, BTreeSet};

/// Fields the typed model reads by name as metadata (skill system, item
/// attributes, links) rather than as stat vectors. These are consumed even
/// though they are never interned.
pub const CONSUMED_METADATA: &[&str] = &[
    // skill system metadata
    "skillTier",
    "skillMasteryLevelRequired",
    "skillMaxLevel",
    "skillUltimateLevel",
    "exclusiveSkill",
    "dualWieldOnly",
    "skillDisplayName",
    "buffSkillName",
    "Class",
    "spawnObjects",
    "initialSkillName",
    "attackSkillName",
    "conversionInType",
    "conversionOutType",
    "conversionPercentage",
    "conversionInType2",
    "conversionOutType2",
    "conversionPercentage2",
    "dualRangedOnly",
    "skillCooldownReductionChance",
    // button-burden classification metadata (skills.rs button_metadata):
    // the debuff marker, ground-aim marker, and the defensive-stat fields
    // the classifier reads by name.
    "debufSkill",
    // skills.rs reads the instant-cast flag by name to zero the cast time
    // of the skill's cadence model.
    "instantCast",
    "targetingMode",
    "damageAbsorption",
    "damageAbsorptionPercent",
    "defensiveBlockAmountModifier",
    // item metadata
    "itemNameTag",
    "itemLevel",
    "itemClassification",
    "FileDescription",
    "levelRequirement",
    "strengthRequirement",
    "dexterityRequirement",
    "intelligenceRequirement",
    "attributeScalePercent",
    "characterBaseAttackSpeed",
    "characterBaseAttackSpeedTag",
    "itemSetName",
    "setMembers",
    "setName",
    "craftingMaterial",
    "bonusTableName",
    "lootRandomizerName",
    "description",
    "itemText",
    "defensiveProtection",
    "defensiveBlock",
    "defensiveBlockChance",
    "offensivePierceRatioMin",
    "offensivePierceRatioMax",
    // devotion metadata
    "skillName",
];
/// Prefixes of numbered metadata fields the model reads by name (the model
/// does not know their full names ahead of time).
pub const CONSUMED_METADATA_PREFIXES: &[&str] = &[
    "augmentSkillName",
    "augmentSkillLevel",
    "augmentMasteryName",
    "augmentMasteryLevel",
    "modifiedSkillName",
    "modifierSkillName",
    "itemSkillName",
    "itemSkillLevel",
    "itemSkillModifierControl",
    "randomizerName",
    "devotionButton",
    "affinityGivenName",
    "affinityRequiredName",
    "affinityGiven",
    "affinityRequired",
    "skillName",
    // debuff-field families the button classifier scans (the per-type
    // RR variants, their Min/Max/Duration siblings, enemy damage reduction,
    // and taunt).
    "offensiveTaunt",
    "offensiveTotalDamageReductionPercent",
    "offensiveElementalReductionPercent",
    "offensivePhysicalReductionPercent",
    "offensiveElementalResistanceReduction",
    "offensivePhysicalResistanceReduction",
    "offensiveTotalResistanceReduction",
    // The MI/affix bonus-damage pools. The item
    // extractor translates `offensiveBonus{Type}{Min,Max}` onto the consumed
    // `offensive{Type}{Min,Max}` flat pools (same engine draw order: Physical,
    // then BonusPhysical); `{Type}Chance` companions gate the
    // fold (chance payloads stay out of the deterministic baseline).
    "offensiveBonus",
];

/// Prefixes of fields deliberately ignored by the model (see
/// [`KNOWN_IRRELEVANT`] for the same rationale applied to fixed names).
pub const KNOWN_IRRELEVANT_PREFIXES: &[&str] = &[
    // Skill unlock-level metadata (class trees) and pet level tables;
    // level-100 builds and pet modeling are out of scope.
    "skillLevel",
    // Devotion tree star-type metadata.
    "skillType",
    // Monster special-attack timers.
    "specialAttack",
    // Devotion UI constellation-graph links (the model resolves legality
    // through affinity, not the UI graph).
    "devotionConstellation",
    // Loot-randomizer level bounds and drop weights: the search treats each
    // affix pool as a uniform set.
    "randomizerLevel",
    "randomizerWeight",
    // Monster gear chances.
    "chanceToEquip",
    // Devotion affinity-display numbers and color channels.
    "affinity0",
    "constellationActive",
    "constellationAvailable",
    "constellationUnavailable",
    "ascendantAlpha",
    "ascendantBlue",
    "ascendantGreen",
    "ascendantRed",
    "eldritchAlpha",
    "eldritchBlue",
    "eldritchGreen",
    "eldritchRed",
    "chaosAlpha",
    "chaosBlue",
    "chaosGreen",
    "chaosRed",
    "orderAlpha",
    "orderBlue",
    "orderGreen",
    "orderRed",
    "primordialAlpha",
    "primordialBlue",
    "primordialGreen",
    "primordialRed",
    "pulseColorA",
    "pulseColorB",
];

/// Fields deliberately ignored by the model extraction, listed so they are
/// never reported as unknown. Covers the item NOISE list (cosmetic, physics,
/// editor, cost, and requirement fields) plus the skill-system fields the
/// model excludes because their mechanics are out of scope (charge/combo
/// activation, pet display, racial damage, projectile speed, skill
/// unlock-level metadata, loot-randomizer pool weights, weapon-requirement
/// flags).
pub const KNOWN_IRRELEVANT: &[&str] = &[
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
    "soulbound",
    "cannotPickUp",
    "cannotPickUpMultiple",
    "quest",
    "forcedRelicCompletion",
    "artifactCreateQuantity",
    "artifactCreationCost",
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
    "templateName",
    "skillBaseDescription",
    "unarmedOnly",
    "isPetDisplayable",
    "excludeRacialDamage",
    "skillChargeTime",
    "skillChargeTimeRanged",
    "skillChargeLevel",
    "skillChargeDuration",
    "skillChargeMultipliers",
    "skillDamagePercentage",
    "ProjectileSpeedFactor",
    "skillConnectionOff",
    "skillConnectionOn",
    "skillBlackList",
    "skillChanceWeight",
    "skillExperienceLevels",
    "skillDependancy",
    // Weapon-requirement flags on skills: the model evaluates skills
    // generically and does not enforce weapon-type gates.
    "Axe",
    "Axe2h",
    "Mace",
    "Mace2h",
    "Sword",
    "Sword2h",
    "Dagger",
    "Scepter",
    "Spear2h",
    "Ranged1h",
    "Ranged2h",
    "Shield",
    "Offhand",
    "dualRangedOrAllRangedOnly",
    "dualRangedOrRanged2hOnly",
    // UI / display / tooltip fields.
    "ActorName",
    "ErrorStyle",
    "Style",
    "Height",
    "Width",
    "Line1FormatTag",
    "Line1Style",
    "Line1Tag",
    "Line2Style",
    "Line2Tag",
    "LocationX",
    "LocationY",
    "MasteryEnumeration",
    "StatusIcon",
    "StatusIconRed",
    "displayTag",
    "textTag",
    "itemQualityTag",
    "itemStyleTag",
    "UpperHealthDisplayPercentage",
    "pointsRemaining",
    "pointsTotal",
    "pointsRemainingColorPulse",
    "hotSlotSkillTitlesStyle",
    "rolloverStyle",
    "worldDescOffset",
    "monsterIconHeight",
    "windowLeftPixelOffset",
    "windowScreenAlignmentX",
    "windowScreenAlignmentY",
    "sizeX",
    "sizeY",
    "starColorPulse",
    "starPulseDelayMax",
    "starPulseDelayMin",
    "affinityTitle",
    "buttonColorPulse",
    "clearSearchButton",
    "closeButton",
    "helpButton",
    "infoBox",
    "infoTabClose",
    "infoTabOpen",
    "searchBox",
    "searchBoxBackground",
    "sideBar",
    "undoButton",
    "zoomInButton",
    "zoomOutButton",
    "textBoxX",
    "textBoxY",
    "textBoxXSize",
    "textBoxYSize",
    "textAlignmentX",
    "textAlignmentY",
    "goldCostBoxImage",
    "goldCostNumber",
    "totalAetherBoxImage",
    "totalAetherNumber",
    "totalGoldBoxImage",
    "totalGoldNumber",
    "buttonXPixelSeparator",
    "buttonYPixelSeparator",
    "trackerOverride",
    "trackerShowDetail",
    // Display/visual fields.
    "leftHandWeaponDisplay",
    "medalVisible",
    // Armor weight class ("Light"/"Heavy"/"Caster"): the visual armor
    // appearance set, not a mechanical stat. It sits on armor records among
    // the mesh fields, and no armor-class mechanic is documented in the game
    // data the model consumes.
    "armorClassification",
    "hideFeet",
    "hideHands",
    "hideLegs",
    "hidePrefixName",
    "hideShoulders",
    "hideSuffixName",
    "hideFromUI",
    "showStatusWidgetWhenPet",
    "hiddenFromCombat",
    "startVisible",
    "targetable",
    "trueSight",
    "rotateWhenChatting",
    "preventMaleTransmute",
    "weaponScale",
    "overrideRagdollBehavior",
    "ragDollAmplification",
    "ragdollDecal",
    "ragDollDirection",
    "ragDollEffect",
    "ragDollElevation",
    "ragDollPush",
    "dropHeight",
    "footDirt",
    "footGrass",
    "footSand",
    "footSnow",
    "footStone",
    "footWater",
    "footWood",
    "charAnimationTableName",
    "charBuffFxType",
    "replacementAnims",
    "replacementAnimsFemale",
    "replacementAnimsMale",
    "replacementFootsteps",
    "shapeshiftMeshOverrideFemale",
    "shapeshiftMeshOverrideMale",
    // Monster AI / loot / economy fields.
    "activeSkillSet",
    "autoCastController",
    "autoCastSkill",
    "controller",
    "controllerAggressive",
    "controllerDefensive",
    "factions",
    "factionSource",
    "defaultTeamMajor",
    "defaultTeamMinor",
    "monsterClassification",
    "numAttackSlots",
    "numDefenseSlots",
    "maxVerticalSkills",
    "fleeAnimChance",
    "alertAnimChance",
    "rallyAnimChance",
    "angerMultiplier",
    "causesAnger",
    "ambientPeriodMax",
    "ambientPeriodMin",
    "ambushDissolveTime",
    "deathFromEnemyDelay",
    "deathFromEnemyRange",
    "dropItems",
    "dropRadius",
    "dropVariation",
    "goldGenerator",
    "goldGeneratorChance",
    "giveXP",
    "experiencePoints",
    "invincible",
    "timeBetweenAttacks",
    "walkSpeed",
    "walkDistance",
    "walkUsesRun",
    "waitingAnimDelay",
    "maxDistressCalls",
    "distressCall",
    "distressCallGroup",
    "distressCallRange",
    "distressCallTime",
    "trackSpawns",
    "ignoreDisruption",
    "ignoreDissolveDelay",
    "followTerrain",
    "forceMovement",
    "forceNoCollision",
    "delayMovement",
    "disableMovement",
    "disallowRotation",
    "overkillOnDismiss",
    "potionInfusion",
    "potionModifier",
    "potionTransfusion",
    "untradeable",
    "dlcRequirement",
    "itemSkillAutoController",
    "templateAutoCast",
    "exclusivePotionSkill",
    "pickTemplate",
    "propName",
    "achievementTracking",
    "deleteBehavior",
    "avoidForce",
    "filterCaster",
    "rotationSpeedMultiplier",
    "characterGenderProfile",
    "characterRacialProfile",
    "skillOffsetX",
    "skillOffsetY",
    "skillWeaponTintBlue",
    "skillWeaponTintGreen",
    "skillWeaponTintRed",
    "sparkChance",
    "sparkGap",
    "sparkMaxNumber",
    // Economy fields (gold/XP/experience, costs).
    "itemCostScalePercent",
    "characterIncreasedGold",
    "characterIncreasedExperience",
    "onPickUp",
    "attachPointName",
    "attachDeathEffect",
    "attackTrail",
    "attackEffect",
    "cameraShakeAmplitude",
    "cameraShakeDurationSecs",
    "centerOffsetX",
    "centerOffsetY",
    "coneName",
    "connectionWidth",
    "deathEffect",
    "deathAnimBlendTime",
    "dissolveColorB",
    "dissolveColorG",
    "dissolveColorR",
    "dissolveEffect",
    "dissolveTime",
    "distanceProfile",
    "edgeFade",
    "endEffect",
    "expansionTime",
    "fxChanges",
    "fxMesh",
    "fxMeshDistance",
    "fxPakAlternate",
    "fxPakExtents",
    "fxPakName",
    "fxPakRandAngle",
    "fxPakRandOffsetX",
    "fxPakRandOffsetY",
    "fxPakSpawnDistance",
    "gibEffect",
    "gibThreshold",
    "groundEffect",
    "headVelocity",
    "hitThreshold",
    "isCircular",
    "launchAboveTarget",
    "lightningName",
    "lightningOverride",
    "lightRig",
    "lineEffectName",
    "lineEffectOverride",
    "longFX",
    "longRangeMax",
    "longRangeMin",
    "lootRandomizerScale",
    "lqLightingHighlight",
    "maxMoveRatio",
    "maxRotationSpeed",
    "mediumRangeMax",
    "mediumRangeMin",
    "minRotationSpeed",
    "modSpawnObjects",
    "modSpawnObjects2",
    "modSpawnObjects3",
    "modSpawnObjects4",
    "modSpawnObjectsTimeToLive",
    "nebulaSections",
    "notDispelable",
    "particleEffect1Override",
    "particleEffect2Override",
    "particleEffectAttachPoint1",
    "particleEffectAttachPoint2",
    "particleEffectAttachPoint3",
    "particleEffectName1",
    "particleEffectName2",
    "passThrough",
    "pathingSize",
    "pathMass",
    "petBurstSpawn",
    "petChanges",
    "petLimit",
    "petPadding",
    "petBonusName",
    "projectileDamageRange1Max",
    "projectileDamageRange1Scale",
    "projectileDamageRange2Max",
    "projectileDamageRange2Min",
    "projectileDamageRange2Scale",
    "projectileDamageRange3Max",
    "projectileDamageRange3Min",
    "projectileDamageRange3Scale",
    "projectileDirection",
    "projectileFragmentsName",
    "projectileFragmentsOverride",
    "projectileFXOverride",
    "projectileNames",
    "projectileOverride",
    "projectileStart",
    "radiusEffectName",
    "radiusEffectNames",
    "roundFX",
    "secondaryBeamName",
    "shadowBias",
    "shieldNoRanged",
    "shortRangeMax",
    "startEffect",
    "subSkillName",
    "targetFxFirstOnly",
    "textureWidthEnd",
    "textureWidthMiddle",
    "textureWidthStart",
    "trackerOverride",
    "trackerShowDetail",
    "trailEffect",
    "weaponEnchantment",
    "weaponTrail",
    "weaponTintAlpha",
    // Devotion UI / affinity-display fields.
    "constellationBackground",
    "constellationColorPulse",
    "constellationDisplayTag",
    "constellationFlashPulse",
    "constellationInfoTag",
    "constellationRollover",
    "devotionLinks2",
    "devotionLinks3",
    "devotionLinks4",
    "devotionLinks5",
    "devotionLinks6",
    "devotionLinks7",
    "devotionLinks8",
    // Deliberately-ignored clusters. Every
    // remaining unclassified field was inspected and dispositioned; the
    // reasons below are the one-line contracts for each cluster.
    //
    // Pet/player level axes of PetPlayerScaling tables: the model evaluates
    // at fixed level with authored pet base values, so the level
    // axis is never consumed.
    "minLevel",
    "maxLevel",
    "charLevel",
    // AoE / projectile / beam / wave geometry and clear-shape metadata.
    // Single-target DPS ranking is unaffected (the clear-score hook exists
    // but multi-target is not a ranked objective); mirrors the
    // ProjectileSpeedFactor / shortRangeMax precedents.
    "attackWidth",
    "beamAngle",
    "beamNumber",
    "beamThickness",
    "endRadiusMultiplier",
    "endWidth",
    "explosionDamageScale",
    "explosionDistance",
    "lineLength",
    "lifeTime",
    "maxRange",
    "newBeamDelay",
    "pointBlank",
    "projectileFragmentsLaunchNumberMin",
    "projectileLaunchNumber",
    "projectileLaunchRotation",
    "projectilePeriod",
    "projectilePiercing",
    "projectilePiercingChance",
    "projectileUsesAllDamage",
    "radiusIncrement",
    "segmentLengthMax",
    "segmentLengthMin",
    "segmentRotationMax",
    "segmentRotationMin",
    "skillProjectileAngle",
    "skillProjectileHitTimeToLive",
    "skillProjectileMaximumNumber",
    "skillProjectileMissTimeToLive",
    "skillProjectileSpeedModifier",
    "skillTargetAngle",
    "skillTargetInterval",
    "skillTargetNumber",
    "startWidth",
    "tailTravelSpeed",
    "tailVelocity",
    "targetPrimary",
    "targetRadius",
    "timeBetweenGrow",
    "travelSpeed",
    "travelTime",
    "useTargetDir",
    "waveDepth",
    "waveDistance",
    "waveEndWidth",
    "waveSource",
    "waveStartWidth",
    "waveTime",
    // Skill-system plumbing: activation/lock/targeting flags, secondary-
    // skill machinery, spawn variety weights, and UI
    // tiles. None carry combat-stat values.
    "allowedSkillTypes",
    "bgTile",
    "canUseWhileMoving",
    "cooldownTime",
    "debuff",
    "hurtsTarget",
    "linkDelay",
    "linkLimit",
    "numberOfCycles",
    "overwriteBaseSkill",
    "secondarySkillDistance",
    "selfTarget",
    "skillAllowsWarmUp",
    "skillLocked",
    "skillSet",
    "spawnObjectWeights",
    "spawnObjectWeights2",
    "spawnObjectWeights3",
    "spawnObjectWeights4",
    "specialSecondaryActivation",
    "tetherDelay",
    "tetherDuration",
    "tetherLimit",
    "tetherThickness",
    "useResetsDuration",
    // Equip-QoL, cosmetic, and progression metadata: requirement reductions,
    // light radius, out-of-combat constitution regen (survival models
    // in-combat intake), relic-completion level, artifact classification,
    // potion-shield scaling, and the one granted `nerf` test record's life
    // multiplier.
    "absorbShieldPercentHealth",
    "artifactClassification",
    "characterArmorStrengthReqReduction",
    "characterConstitutionModifier",
    "characterGlobalReqReduction",
    "characterHuntingDexterityReqReduction",
    "characterJewelryIntelligenceReqReduction",
    "characterLevelReqReduction",
    "characterLifeMultModifier",
    "characterLightRadius",
    "characterMeleeDexterityReqReduction",
    "characterMeleeIntelligenceReqReduction",
    "characterMeleeStrengthReqReduction",
    "characterShieldStrengthReqReduction",
    "characterWeaponIntelligenceReqReduction",
    "characterWeaponStrengthReqReduction",
    "completedRelicLevel",
    "defensiveElementalResistanceChance",
];

/// Fields with an explicit unsupported disposition: inspected, meaningful,
/// and NOT consumed by the model. Disposing them as deliberately ignored
/// would silently accept an unconsumed mechanic, so they stay reported: the
/// audit prints them as known debt (names + record counts) instead of failing
/// the development tree. A field NOT listed anywhere (consumed, ignored, or
/// unsupported) stays unclassified — unseen semantics — and fails the
/// development audit until it is disposed by inspection.
///
/// Scope ruling behind this list: "support enough to make a good
/// approximation of what matters: finding a
/// good build that balances DPS and survivability. We don't need to support
/// EVERYTHING." The blocks below are one-line contracts per cluster.
pub const KNOWN_UNSUPPORTED: &[&str] = &[
    // --- Damage conversion and qualifier fields. The typed evaluator does
    // not have a pinned conversion-source/target rule for the conversion
    // fields, or a typed scope/gating rule for the qualifier fields, so these
    // values remain visible debt rather than ordinary damage stats.
    // `defensiveConvert` has no defensive conversion fold, and
    // `offensiveConvertMin` has no offensive conversion target mapping.
    "defensiveConvert",
    "offensiveConvertMin",
    // Qualifier fields occur alongside damage-family fields. Their typed
    // scope and gating semantics are not represented by the evaluator.
    "aetherDamageQualifier",
    "bleedingDamageQualifier",
    "coldDamageQualifier",
    "chaosDamageQualifier",
    "elementalDamageQualifier",
    "fireDamageQualifier",
    "lightningDamageQualifier",
    "lifeDamageQualifier",
    "physicalDamageQualifier",
    "pierceDamageQualifier",
    "poisonDamageQualifier",
    // --- Modifier context fields. `modifierPotency` has no modeled source
    // scope, `negativeDamageMult` has no signed-damage fold, and `purity`
    // has no modeled interaction contract. Their scope and sign/purity
    // interactions are therefore explicit debt.
    "modifierPotency",
    "negativeDamageMult",
    "purity",
    // --- Combo-charge stacks (for example Onslaught). The level and
    // duration metadata remain available to identify affected active
    // records, but the shared stack pool, expiry, consumption, eligibility,
    // and damage scope are not evaluated. Multiplier and spend-reduction
    // fields remain metadata outside ordinary stat vectors.
    "skillComboChargeLevel",
    "skillComboChargeDuration",
    "skillComboChargeMultipliers",
    "skillComboChargeSpendReduction",
    // --- Cooldown/duration refresh procs (Skill_Modifier machinery).
    // "X% chance on <trigger> to refresh cooldowns/durations by Y s". The
    // trigger enums mirror the modeled auto-cast trigger streams' triggerType
    // set. Consuming them needs rotation-scheduler cooldown-reset / energy
    // streams, not a pipeline fold; expected-value treatment would move pins.
    "refreshCooldownAmount",
    "refreshCooldownChance",
    "refreshCooldownTrigger",
    "refreshDurationAmount",
    "refreshDurationChance",
    "refreshDurationMax",
    "refreshDurationTrigger",
    "refreshTime",
    // --- Pet-domain base values. On model-visited
    // records these appear only on Pet/PetPlayerScaling records: pet run /
    // cast speed, the pet healer's cast delay, and the pet-bonus-scaling
    // marker. The player base values are engine constants absent from DBR.
    // The pet model assumes authored static rate + continuous uptime, so
    // none of these change ranked outputs under that assumption.
    "characterRunSpeed",
    "characterRunSpeedJitter",
    "characterSpellCastSpeed",
    "healSkillDelay",
    "isPetBonusScaling",
    // --- Crowd control: out of calculations entirely. Covers attacker CC
    // beyond the modeled Stun / SlowAttackSpeed / Fumble trio, their
    // retaliation carriers, and the defensive resists/max-resists not among
    // the six consumed defensive fields.
    "defensiveConfusion",
    "defensiveDisruption",
    "defensiveFear",
    "defensiveFreezeChance",
    "defensiveFreezeMaxResist",
    "defensivePetrifyMaxResist",
    "defensiveStunMaxResist",
    "defensiveTaunt",
    "defensiveTrapMaxResist",
    // Slow-resist: the defensive counterpart of speed slows, which the CC
    // ruling also takes out of scope.
    "defensiveTotalSpeedResistance",
    "offensiveConfusionChance",
    "offensiveConfusionGlobal",
    "offensiveConfusionMax",
    "offensiveConfusionMin",
    "offensiveConfusionXOR",
    "offensiveDisruptionChance",
    "offensiveDisruptionMin",
    "offensiveFearChance",
    "offensiveFearMax",
    "offensiveFearMin",
    "offensiveFreezeChance",
    "offensiveFreezeMax",
    "offensiveFreezeMin",
    "offensiveFreezeModifier",
    "offensiveKnockdownChance",
    "offensiveKnockdownMax",
    "offensiveKnockdownMin",
    "offensiveKnockdownModifier",
    "offensiveKnockdownXOR",
    "offensivePetrifyChance",
    "offensivePetrifyGlobal",
    "offensivePetrifyMin",
    "offensivePetrifyXOR",
    "offensiveSleepChance",
    "offensiveSleepMax",
    "offensiveSleepMin",
    "offensiveStunGlobal",
    "offensiveStunModifier",
    "offensiveStunXOR",
    "offensiveTrapChance",
    "offensiveTrapMax",
    "offensiveTrapMin",
    "retaliationConfusionChance",
    "retaliationConfusionMin",
    "retaliationFearChance",
    "retaliationFearMin",
    "retaliationFreezeChance",
    "retaliationFreezeMin",
    "retaliationPetrifyMin",
    "retaliationStunChance",
    "retaliationStunMin",
    "stunChance",
    "stunDuration",
    "stunPeriod",
    // --- Block amount modifier: rollengine draws it like a flat defense
    // stat, but its combat mapping (+% block damage vs recovery) is not
    // pinned against a capture; folding blind risks overcounting block.
    "defensiveBlockModifier",
    // --- Defensive DoT-duration / leech-effect resists ("-X% Bleeding
    // duration on you", leech-effect resists). Survival intake model has no
    // per-DoT-duration channel yet.
    "defensiveBleedingDuration",
    "defensiveBleedingDurationModifier",
    "defensiveColdDuration",
    "defensiveFireDuration",
    "defensiveLifeDuration",
    "defensiveLightningDuration",
    "defensivePhysicalDuration",
    "defensivePoisonDuration",
    "defensiveSlowLifeLeach",
    "defensiveSlowLifeLeachDuration",
    "defensiveSlowLifeLeachMaxResist",
    "defensiveSlowManaLeach",
    "defensiveSlowManaLeachDuration",
    "defensiveSlowManaLeachMaxResist",
    // --- Attacker-debuff riders without an existing consumption channel:
    // OA/DA shred and speed-slow riders need an enemy-OA/DA/speed model;
    // attack-skill
    // fumble riders have no path into the survival attacker-CC channel;
    // retaliation slow-of-type riders are DoT-style retaliation pools.
    // The global chance companion of the consumed retaliation
    // slow-attack-speed family has unverified modifier semantics.
    "retaliationSlowAttackSpeedGlobal",
    "offensiveManaBurnDrainMin",
    "offensivePercentCurrentLifeMin",
    "offensiveProjectileFumbleDurationMin",
    "offensiveProjectileFumbleMin",
    "offensiveSlowDamageMultDurationMax",
    "offensiveSlowDamageMultDurationMin",
    "offensiveSlowDamageMultMax",
    "offensiveSlowDamageMultMin",
    "offensiveSlowDamageMultModifier",
    "offensiveSlowDefensiveAbilityChance",
    "offensiveSlowDefensiveAbilityDurationMin",
    "offensiveSlowDefensiveAbilityGlobal",
    "offensiveSlowDefensiveAbilityMin",
    "offensiveSlowDefensiveAbilityXOR",
    "offensiveSlowDefensiveReductionChance",
    "offensiveSlowDefensiveReductionDurationMin",
    "offensiveSlowDefensiveReductionMin",
    "offensiveSlowLifeChance",
    "offensiveSlowLifeModifierChance",
    "offensiveSlowLifeXOR",
    "offensiveSlowLifeGlobal",
    "offensiveSlowManaLeachChance",
    "offensiveSlowManaLeachDurationMin",
    "offensiveSlowManaLeachMin",
    "offensiveSlowOffensiveAbilityChance",
    "offensiveSlowOffensiveAbilityDurationMin",
    "offensiveSlowOffensiveAbilityGlobal",
    "offensiveSlowOffensiveAbilityMin",
    "offensiveSlowOffensiveAbilityXOR",
    "offensiveSlowRunSpeedChance",
    "offensiveSlowRunSpeedDurationMin",
    "offensiveSlowRunSpeedGlobal",
    "offensiveSlowRunSpeedMin",
    "offensiveSlowRunSpeedModifier",
    "offensiveSlowTotalSpeedChance",
    "offensiveSlowTotalSpeedDurationMin",
    "offensiveSlowTotalSpeedGlobal",
    "offensiveSlowTotalSpeedMin",
    "offensiveSlowTotalSpeedXOR",
    "retaliationElementalMin",
    "retaliationSlowFireDurationMin",
    "retaliationSlowFireMin",
    "retaliationSlowLightningChance",
    "retaliationSlowLightningDurationMin",
    "retaliationSlowLightningMin",
    "retaliationSlowManaLeachChance",
    "retaliationSlowManaLeachDurationMin",
    "retaliationSlowManaLeachMin",
    "retaliationSlowPhysicalDurationMin",
    "retaliationSlowPhysicalMin",
    "retaliationSlowPoisonDurationMin",
    "retaliationSlowPoisonMin",
    "retaliationSlowRunSpeedChance",
    "retaliationSlowRunSpeedDurationMin",
    "retaliationSlowRunSpeedGlobal",
    "retaliationSlowRunSpeedMin",
    // --- Chance/rarity companions of already-folded damage terms (flat %,
    // DoT, retaliation): the base terms fold unconditionally today, so the
    // chance gates are documented debt, not new consumption. Weighting them
    // requires per-term chance pairing across the whole pipeline.
    "defensivePhysicalChance",
    "defensiveProtectionChance",
    "offensiveAetherModifierChance",
    "offensiveChaosChance",
    "offensiveColdGlobal",
    "offensiveColdModifierChance",
    "offensiveColdXOR",
    "offensiveElementalChance",
    "offensiveElementalModifierChance",
    "offensiveFireChance",
    "offensiveFireGlobal",
    "offensiveFireModifierChance",
    "offensiveFireXOR",
    "offensiveGlobalChance",
    "offensiveLightningChance",
    "offensiveLightningGlobal",
    "offensiveLightningModifierChance",
    "offensiveLightningXOR",
    "offensivePhysicalChance",
    "offensivePhysicalModifierChance",
    "offensivePierceChance",
    "offensivePierceModifierChance",
    "offensivePoisonModifierChance",
    "offensiveSlowBleedingChance",
    "offensiveSlowBleedingGlobal",
    "offensiveSlowBleedingModifierChance",
    "offensiveSlowBleedingXOR",
    "offensiveSlowColdChance",
    "offensiveSlowColdGlobal",
    "offensiveSlowColdModifierChance",
    "offensiveSlowColdXOR",
    "offensiveSlowFireChance",
    "offensiveSlowFireGlobal",
    "offensiveSlowFireModifierChance",
    "offensiveSlowFireXOR",
    "offensiveSlowLightningChance",
    "offensiveSlowLightningGlobal",
    "offensiveSlowLightningModifierChance",
    "offensiveSlowLightningXOR",
    "offensiveSlowPhysicalChance",
    "offensiveSlowPhysicalGlobal",
    "offensiveSlowPhysicalModifierChance",
    "offensiveSlowPhysicalXOR",
    "offensiveSlowPoisonChance",
    "offensiveSlowPoisonGlobal",
    "offensiveSlowPoisonModifierChance",
    "offensiveTotalDamageModifierChance",
    "retaliationColdChance",
    "retaliationFireChance",
    "retaliationLightningChance",
    "retaliationPhysicalChance",
    "retaliationPoisonChance",
    "retaliationTotalDamageModifierChance",
    // --- Racial bonuses (+X% damage/defense vs monster race Y):
    // opponent-dependent by definition.
    "racialBonusAbsoluteDamage",
    "racialBonusPercentDamage",
    "racialBonusPercentDefense",
    "racialBonusRace",
    // --- Reflection / dispel / enemy-mana-pressure families: their value
    // depends on what the opponent does, which the deterministic scenario
    // does not model.
    "damageAbsorptionReflectPercent",
    "defensiveManaBurn",
    "defensiveManaBurnRatio",
    "defensivePercentCurrentLife",
    "defensivePercentReflectionResistance",
    "defensiveReflect",
    "dispelDamageOverTime",
    "dispelFriendly",
    "offensivePercentCurrentLifeMax",
    // --- Healing / life-restore cluster: +% healing received and life-%
    // restore buffs (Defy Death style) have no active-healing channel in the
    // survival model; life/mana cost variants sit outside the modeled mana
    // budget.
    "characterHealIncreasePercent",
    "skillActiveLifeCost",
    "skillActivePercentLifeCost",
    "skillLifeBonus",
    "skillLifeBonusBuffDuration",
    "skillLifePercent",
    "skillLifePercentBuffDuration",
    "skillLifePercentSlow",
    "skillManaBonus",
    "skillManaPercent",
    "skillManaPercentSlow",
    // --- Buff contagion spread (SkillBuff_Contageous geometry/lifecycle):
    // deliberately excluded from payload folds (procstream engine_fields);
    // party/opponent-dependent spread is out of scope.
    "contagionInterval",
    "contagionLimit",
    "contagionMaxSpread",
    "contagionRadius",
    // --- "+1 to All Skills" gear (epics/endless-dungeon): build-relevant,
    // but consuming it needs wildcard plumbing in effective-level resolution
    // (per-path skill_bonus maps cannot express "all"), which exceeds this
    // family's fold-through mandate. Left visible as debt for a follow-up.
    "augmentAllLevel",
];

/// Cosmetic/editor field-name patterns shared by the model's item extractor.
/// Matching is case-insensitive; the known stats never contain these tokens.
pub fn irrelevant_by_pattern(name: &str) -> bool {
    const PATTERNS: [&str; 26] = [
        "anim",
        "bitmap",
        "sound",
        "fade",
        "alpha",
        "color",
        "colour",
        "mesh",
        "texture",
        "shader",
        "scroll",
        "padding",
        "button",
        "tooltip",
        "rollover",
        "border",
        "font",
        "background",
        "style",
        "icon",
        "effect",
        "fx",
        "ragdoll",
        "text",
        "pulse",
        "box",
    ];
    let lower = name.to_ascii_lowercase();
    PATTERNS.iter().any(|p| lower.contains(p))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldSupport {
    /// Consumed and used by the typed model's evaluation.
    Supported,
    /// Deliberately ignored; listed in [`KNOWN_IRRELEVANT`].
    Ignored,
    /// Explicitly unsupported; listed in [`KNOWN_UNSUPPORTED`]. Known debt:
    /// reported by the audit, not a failure.
    Unsupported,
    /// No disposition: not consumed, not listed as deliberately ignored, not
    /// listed as explicitly unsupported. Unseen semantics — the development
    /// audit fails on this state.
    Unclassified,
}

impl FieldSupport {
    pub fn label(self) -> &'static str {
        match self {
            FieldSupport::Supported => "supported",
            FieldSupport::Ignored => "ignored",
            FieldSupport::Unsupported => "unsupported",
            FieldSupport::Unclassified => "unclassified",
        }
    }
}

/// Classify one field name: `is_read` reports whether the model's evaluation
/// consumes the field (stat vector read or metadata read). Item base-damage
/// fields (`offensiveBase{X}`) are translated onto their consumed
/// counterpart (`offensive{X}`) before the read check, mirroring the item
/// extractor.
pub fn classify_field(name: &str, is_read: impl Fn(&str) -> bool) -> FieldSupport {
    let translated = name
        .strip_prefix("offensiveBase")
        .map(|rest| format!("offensive{rest}"));
    let consumed = |key: &str| {
        is_read(key)
            || CONSUMED_METADATA.contains(&key)
            || CONSUMED_METADATA_PREFIXES
                .iter()
                .any(|p| key.starts_with(p))
    };
    if consumed(name) || translated.as_deref().is_some_and(consumed) {
        FieldSupport::Supported
    } else if KNOWN_IRRELEVANT.contains(&name)
        || KNOWN_IRRELEVANT_PREFIXES
            .iter()
            .any(|p| name.starts_with(p))
        || irrelevant_by_pattern(name)
    {
        FieldSupport::Ignored
    } else if KNOWN_UNSUPPORTED.contains(&name) {
        FieldSupport::Unsupported
    } else {
        FieldSupport::Unclassified
    }
}

#[derive(Debug, Default)]
pub struct TemplateSummary {
    pub records: usize,
    pub supported: usize,
    pub ignored: usize,
    pub unsupported: usize,
    pub unclassified: usize,
}

/// Result of auditing a set of records.
#[derive(Debug, Default)]
pub struct FieldAudit {
    /// Field name -> (support, number of records carrying it, one example
    /// template). Sorted by field name.
    pub fields: BTreeMap<String, (FieldSupport, usize, String)>,
    /// Unclassified fields as (record path, field name), sorted: the
    /// development-mode rejection set.
    pub unknown_records: Vec<(String, String)>,
    /// Explicitly-unsupported fields as (record path, field name), sorted:
    /// the known-debt report set.
    pub debt_records: Vec<(String, String)>,
    /// Template (type_name) -> per-support counts, sorted by template.
    pub templates: BTreeMap<String, TemplateSummary>,
}

impl FieldAudit {
    pub fn unknown_fields(&self) -> impl Iterator<Item = &str> {
        self.fields
            .iter()
            .filter(|(_, (s, _, _))| *s == FieldSupport::Unclassified)
            .map(|(name, _)| name.as_str())
    }

    pub fn unknown_count(&self) -> usize {
        self.unknown_records.len()
    }
}

/// Audit every given record: classify each field and aggregate per-field and
/// per-template statistics.
pub fn audit<'a>(
    records: impl IntoIterator<Item = &'a crate::record::Record>,
    is_read: impl Fn(&str) -> bool,
) -> FieldAudit {
    let mut audit = FieldAudit::default();
    let mut records: Vec<_> = records.into_iter().collect();
    records.sort_by(|a, b| a.path.cmp(&b.path));
    for rec in records {
        let summary = audit.templates.entry(rec.type_name.clone()).or_default();
        summary.records += 1;
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for f in &rec.fields {
            if !seen.insert(f.name.clone()) {
                continue;
            }
            // String fields whose values are record paths are retained as
            // record links by the model's extractors: consumed by retention.
            let is_link = f
                .values
                .iter()
                .any(|v| matches!(v, crate::record::FieldValue::Str(s) if s.ends_with(".dbr")));
            let support = if is_link {
                FieldSupport::Supported
            } else {
                classify_field(&f.name, &is_read)
            };
            let (entry_support, count, _) = audit
                .fields
                .entry(f.name.clone())
                .or_insert_with(|| (support, 0, rec.type_name.clone()));
            *entry_support = support;
            *count += 1;
            match support {
                FieldSupport::Supported => summary.supported += 1,
                FieldSupport::Ignored => summary.ignored += 1,
                FieldSupport::Unsupported => {
                    summary.unsupported += 1;
                    audit.debt_records.push((rec.path.clone(), f.name.clone()));
                }
                FieldSupport::Unclassified => {
                    summary.unclassified += 1;
                    audit
                        .unknown_records
                        .push((rec.path.clone(), f.name.clone()));
                }
            }
        }
    }
    audit
}
