# 2026-08-13 — Sorcerer "BATE EM MIM" — supplement transcriptions

Scope: the 5 LATER captures task B (m22/full-build-verify) does not cover.
This file complements, and must be read together with,
`fixtures/captures/sorcerer-lvl100/2026-08-13/transcriptions.md` (B's file)
and `fixtures/captures/sorcerer-lvl100/2026-08-13/manifest.json` (B's file).

Sources: PNG captures under `/Volumes/Projects/gd/captures/`
(the 4K originals, 3424x2080). OCR tool: `swift scripts/ocr.swift` (Vision
VNRecognizeTextRequest, accurate, no language correction). Every load-bearing
value was read twice (two independent full-frame OCR passes, marked P1/P2)
and, where the full-frame pass was ambiguous, resolved with zoomed crops
(see the provenance notes per capture; crop coordinates are in original
image pixels, top-left origin).

Cross-reference captures used here but owned by task B's scope (kept only as
reading input; their transcriptions live in B's file): 17.26.33 (attributes
page), 17.27.50 (stats page 1), 17.27.57 / 17.28.03 (damage pages),
17.29.28 (Grenado tooltip with gear).

---

## Capture 1 — "Captura de ecrã 2026-08-13, às 17.36.46.png" (sheet stats page, DoT tab)

### Pass 1 (full frame)

```
Grim Dawn
Ultimate
Electrocute
Electrocute Modifier
Poison
Poison Modifier
Vitality Decay
Vitality Decay Modifier+ 164%
ESTATS
Average Item Level
87
Elapsed Time
3:6:30
Monsters Killed
107313
Bosses and Heroes Killed 2892
Damage Dealt
938046ąłą
Damage Taken
13953
Total Deaths
Greatest Monster Killed
Beronath, Corruptor of
Asterkarn
Mythical Stormcage Legguards
Legendary Pants
1553 Armor
+120% Lightning Damage
+117% Electrocute Damage
+9% Soirit
+86 Offensive Ability
+65 Defensive Abilitv
20% Elemental Resistance
424 Lightning Retaliation
+76° to All Retaliation Damage
+2 to Maelstrom
+2 to Full Spread
+3 to Heavy Ordnance
+2 to Raging Tempest
Granted Skills
Chain Lightning (20% Chance when Hit)
Immense electric force emanates from you, cascading
to additional enemies.
Silk Swatch
Component
Required Plaver Level: 94
Reauired Physiaue: 662
12119/12:119
[Hold Ctrl to Show Detailsl
7 043 595
OHENZ
5083/6118
Kurnbold
... (quest list: Bounty: Igor, Mastering the Shattered Realm,
Paying Debts x3 seals, Open the way to the Lost Oasis)
```

### Pass 2 (full frame)

Identical to pass 1 for all load-bearing lines (item tooltip lines, stat
rows, HP/energy orbs). No value diverged between the passes.

### Provenance / resolutions

- The three DoT rows read `Electrocute / Electrocute Modifier / Poison /
  Poison Modifier / Vitality Decay / Vitality Decay Modifier + 164%` in both
  passes; a zoomed crop of the row region (x=1900..3300, y=440..760, scale 5)
  resolves the modifier values as **+164% for all three rows**
  (Electrocute/Poison/Vitality Decay modifiers). The per-tick damage values
  of the three DoT rows do NOT render as OCR-able text at any crop scale
  (the value column at x≈2170–2250 yields nothing in Vision); they are
  therefore recorded as UNREADABLE here. The damage page (capture 17.28.03,
  B's scope) carries the readable per-type DoT data instead:
  `Electrocute Damage 86 - 138 / Electrocute Modifier +2409% /
  Electrocute Duration +243%`.
- `Total Deaths` value: full-frame pass 1 shows nothing, pass 2 and the
  17.36.50/17.36.54 background read `25` (see next captures).
- `Damage Dealt 938046ąłą`: last digits unreadable; value is ~938,046 + 2-3
  digits. Not load-bearing for this task.
- The legs tooltip (left side) lines all agreed between passes; see capture
  17.50.52 for the same tooltip re-verified.

---

## Capture 2 — "…às 17.36.50.png" (Ulzuin's Torment BELT tooltip)

### Pass 1 (full frame)

```
Ultimate
Ulzuins Torment
Soulbound
Augmented Legendary Belt
70 Armor
+85% Fire Damage
+59% Lightning Damage
+84% Burn Damage
+62% Electrocute Damage
+60 Offensive Ability
+45 Defensive Ability
263 Fire Retaliation
+2 to Vindictive Flame:
+2 to Grenado
+2 to Divine Mandate
+1to all skills in Demolitionist.
Molten Skin
Component
Outcast's Skyguard Powder
The Outcast Epic Augment
Required Plaver Level: 75
Required Physique: 515
[Hold Ctrl to Show Details]
```

(Background: sheet DoT page as in 17.36.46; `Total Deaths` reads 25;
orbs 12119/12119 and 5083/6118.)

### Pass 2 (full frame)

Line-for-line identical to pass 1 (all 20 tooltip lines, same values).

### Provenance

- Two-pass agreement on every line. The only OCR artifacts are cosmetic
  (`Ulzuins` vs "Ulzuin's", `Plaver`, the stray `:` after "Vindictive Flame").
- `Soulbound` / `Augmented Legendary Belt` is the FoA (GDX3) item-ascension
  display. Belt is ascended.

---

## Capture 3 — "…às 17.36.54.png" (Kymon's Badge MEDAL tooltip)

### Pass 1 (full frame)

```
Grim Dawn
Ultimate
* Warding Kymon's Badge of Thunder
Augmented Rare Medal
+44% Fire Damage
+ 168% Lightning Damage
+51% Burn Damage
+166% Electrocute Damage
- 15% Physique Requirement for all Weapons
44% Aether Resistance
47% Chaas Resistance
+3 to Grenado
+3 to Inferno
• Grenado
-0.5 Second Skill Recharge
+30% Crit Damage
Callidor's Tempest
1833-3733 Lightning Damage
100% Aether Damage converted to Lightning Damage
100% Fire Damage converted to Lightning Damage
Wardstone
Component
Glyph of the Stormdlap
Epic Augment
Required Plaver Level: 90
[Hold Ctrl to Show Details]
```

### Pass 2 (full frame)

Identical to pass 1 (same values; only `Chaas`/`Stormdlap` spelling noise
differs, values unchanged).

### Provenance

- Zoomed crop of the damage-modifier block (x=950..1450, y=930..1180,
  scale 6) confirms the leading digits clipped by the crop edge:
  **+44% Fire, +168% Lightning, +51% Burn, +166% Electrocute**.
- `+ 168%` (space between + and 168) appears in both passes; the space is a
  rendering artifact of the capture, the value is 168.
- Medal is ascended ("Augmented Rare Medal").

---

## Capture 4 — "…às 17.37.04.png" (VINDICTIVE FLAME toggle skill page)

### Pass 1 (full frame)

```
Grim Dawn
Ultimate
VINDICTIVE FLAME
Ulzuin's eternal flame once brought life and
healing to the world, but betrayal and
torment twisted this gift inta a weapon of
vengeance. Those sworn to Ulzuin receive
vigor in battle and fiery retaliation upon
their foes.
Buffs are automatically activated.
Current Level : 16 + 7
100% Chance of Activating
130 Energy Reserved
0.9 Second Skill Recharge
3.8 Meter Target Area
540 Physical Damage
3627 Fire Damage
33% Chance of Stun target for 1.5 Seconds
+256 Health Regenerated per second
+19% Total Speed
824 Fire Retaliation
CELESTIAL POWER:
Ghoulish Hunger (100% Chance at
45% Health)
Current Level : 25 / 25
21.6 Second Skill Recharge
5 Second Duration
80% of Attack Damage converted to Health
Healing Effects Increased by 40%
+22% Attack Speed
+22% Casting Speed
18% Physical Resistance
Arcanlot
0/17
10
Undo Points
Points Available: 0
```

(Also visible: orbs 12119/12119, 5083/6118, quest list.)

### Pass 2 (full frame)

Line-for-line identical to pass 1 (all VF lines and the Celestial Power
block, same values).

### Provenance

- Two-pass agreement on all load-bearing lines.
- This is the toggle skill page, not a hover tooltip: it shows VF's passive
  aura stats plus the granted devotion proc (Ghoulish Hunger, 25/25,
  100% chance at 45% health).
- Note for the mechanics agent: the tooltip has NO separate "Flame Burst"
  line in this FoA build — the burst/proc block is
  `100% Chance of Activating / 0.9 Second Skill Recharge / 3.8 Meter Target
  Area` followed by `540 Physical Damage / 3627 Fire Damage / 33% Chance of
  Stun target for 1.5 Seconds`. Owner's statement: "vindictive flame
  activates every 0.9 seconds as long as I'm near an enemy" — consistent
  with these lines (0.9s recharge, 3.8m area, 100% activation).

---

## Capture 5 — "…às 17.50.52.png" (character sheet + MYTHICAL STORMCAGE LEGGUARDS tooltip)

### Pass 1 (full frame)

```
Grim Dawn
Ultimate
BATE EM MIM
Level 100 Sorcerer
ATTRIBUTES
Physique
904
Cunning
Spirit
Health
Energy
1184
12119 / 12119
5083 / 6118
COMBAT STATS
Offensive Ability (?)
2909
Defensive Ability (?)
7455
Damage Per Second (?) 160642
Armor Rating (?)
1779
RESISTANCES
80%
835
Mythical Stormcage Legguards
Legendary Pants
1553 Armor
+120% Lightning Damage
+117% Electrocute Damage
+9% Spirit
+86 Offensive Ability
+65 Defensive Abilitv
20% Elemental Resistance
424 Lightning Retaliation
+ 76° to All Retaliation Damage
+2 to Maelstrom
+2 to Full Spread
+3 to Heavy Ordnance
+2 to Raging Tempest
Granted Skills
Chain Lightning (20% Chance when Hit)
Immense electric force emanates from you, cascading
to additional enemies.
Silk Swatch
Component
Required Plaver Level: 94
Reauired Physiaue: 662
12119/12119
[Hold Ctrl to Show Details]
7 043 595
5083/6118
Kurnbold
```

### Pass 2 (full frame)

Identical to pass 1, including the same `7455` reading for DA and the same
`835` after the resistance block.

### Provenance / resolutions (the load-bearing ambiguities)

- **Defensive Ability = 2455, NOT 7455.**
  Full-frame OCR reads `7455` twice — but the `7` is the game's `(?)`
  tooltip-marker glyph bleeding into the digit string. Evidence:
  1. Zoomed crop of the combat-stats block (x=1800..3400, y=0..1300, scale 3)
     reads `Defensive Ability (C) / 2455`.
  2. Zoomed crop (x=1850..2450, y=840..1340, scale 5) reads `2455` again.
  3. The same block in 17.26.33 (B's capture, cross-read here) OCRs the DA
     value as EMPTY (dim rendering), never as 7xxx.
  4. The model's character sheet computes DA 2446 for this exact build —
     consistent with 2455, impossible for 7455 (a Sorcerer would need
     ~+5,000 DA of gear).
  5. OA 2909 vs DA 2455 is the expected OA>DA Sorcerer shape.
- **Cunning = 514.** The full frame never OCRs the Cunning value (same in
  8 sheet captures from 17.26.33 through 17.50.52 — the row is consistently
  invisible to Vision). Zoomed crop of the attribute rows (x=1700..2800,
  y=540..740, scale 4) reads:
  `Level 100 Sorcerer / ATTRIBUTES / Physique 904 / Cunning 514 /
  Spirit 1184 / Health 12119/12119`.
- **Spirit = 1184** (the full-frame `1184` sits on the Spirit row; bounding
  boxes place it at the Spirit row height, y=1400 vs Spirit label y=1403,
  while the Cunning label is at y=1425).
- **Physique = 904.**
- **Resistances = two rows of five** (GD standard grid, labels too small for
  OCR). Zoomed crop (x=1850..2450, y=840..1340, scale 5) reads the grid as:
  row 1: 80% 80% 80% 80% 80%
  row 2: 80% 83% 80% 80% 17%
  With GD's standard 2x5 layout this is
  Fire 80, Cold 80, Lightning 80, Poison&Acid 80, Pierce 80 /
  Bleeding 80, Vitality 83, Aether 80, Chaos 80, Physical 17.
  (The full-frame `835` is the OCR merging "83%" with a neighbor glyph.)
- Legs tooltip lines: two-pass agreement; also independently verified in the
  17.36.46 capture (same tooltip, same values).
- `Damage Per Second 160642` — two passes agree; the same value appears in
  17.26.33 (B's capture) — the sheet DPS is stable across captures.

---

## Cross-reference (B-owned captures read for this supplement, not transcribed here)

- 17.26.33: sheet identical to 17.50.52 (OA 2909, DA row unreadable, DPS
  160642, armor 1779, phys 904, spirit 1184).
- 17.27.50: Cast Speed **178%**, Cooldown Reduction **+28%**, Skill Energy
  Cost **-5%** (zoomed crop of the value column).
- 17.27.57 / 17.28.03 (damage pages): Lightning Damage 5176-8747 with
  +2607% modifier; Electrocute Damage 86-138 with +2409% modifier and +243%
  duration.
- 17.29.28 (Grenado tooltip with gear, two OCR passes):
  `Current Level: 12 + 14 / 40 Energy Cost / 3 Charges /
  1.2 Second Skill Recharge / 5.3 Meter Radius /
  110893-132400 Lightning Damage /
  100% Chance of Knockdown target for 4 - 6 Seconds` + Celestial Power
  Arcane Bomb 20/20 (0.7s recharge, 1m radius, 6 summon limit, lives 24s,
  Arcane Mark: 4s duration, 6m radius, 3999 Lightning + 1704 Aether,
  -95 OA, -35% Lightning Res, -40% Aether Res). NO fire damage line exists
  in the tooltip (bounding-box check between the radius and knockdown rows
  confirms a single damage line).
