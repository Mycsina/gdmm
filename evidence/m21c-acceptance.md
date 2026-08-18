# M21c milestone D acceptance evidence

Status: HISTORICAL. This file records the 2026-08-11 M21c D checkpoint.

Important caveat: all three 300-second runs had zero search-phase candidates
and zero search iterations. They exercised initialization inserts only. This
file is evidence of the checkpoint, not proof of full search-phase acceptance.

Branch m21/d-acceptance @ ca87315. Release binary. Game data auto-discovered at
$HOME/Library/Application Support/CrossOver/Bottles/Steam/drive_c/Program Files
(x86)/Steam/steamapps/common/Grim Dawn.

## Tier 2: short live smoke (20 s)

Command:

    cargo run --release -q -- search 2 5 --skill grenado --objective diverse \
      --chains 8 --workers 8 --seconds 20 --archive evidence/smoke.json \
      --archive-interval 10 --archive-journal evidence/smoke.journal

Key output:

    shared archive: 6 attempts, 1 successes, 5 rejected, 0 evictions, 1 entries, 1 cells (pure-dps=0 pure-clear=0 pure-survival=0 dps-survival-floor=0 clear-survival-floor=0 low-complexity=1 low-farm=0 dirichlet-random=0)
    archive rejections: non-finite=0 duplicate-hash=5 cell-representative=0 dominated=0
    archive accepted deltas: replacements=0 dominance-removals=0 capacity-evictions=0
    evicted history retained: 0 (cap 512)

    == hypervolume (dps,survival,clear vs fixed reference dps=0 clear=0 survival=0 burst=0 energy=0 buttons=10 apm=300 farm=10) ==
      as-discovered: 1507.4591
      after compaction: 1507.4591

Checkpoint render (`archive evidence/smoke.json --dimensions dps,survival,clear`):

    build              hash        dps  survival  clear
        1  8376e9ac00e5bba9  25475.602    13.844  0.321

Journal: 6 lines (1 accepted insert from chain 5; 5 duplicate-hash rejections of the
same build from other chains). Line 1 shows `"accepted":true`, `inserted_cell` and
`net_len_change:1`; the rest are `"accepted":false, "rejection":"duplicate-hash"`.

Tier 2 verdict: PASS (run completed, entries=1 > 0, cells=1 >= 1, checkpoint valid,
journal shows insert activity).

## Tier 3 run 1: Grenado, 300 s (no rotation)

Command:

    cargo run --release -q -- search 2 5 --skill grenado --objective diverse \
      --chains 8 --workers 8 --seconds 300 --archive evidence/grenado-300.json \
      --archive-interval 30 --archive-journal evidence/grenado-300.journal

Per-chain init: 7/8 chains inserted 1 init build, 1 chain inserted 0;
all chains 0 search candidates (300 s budget consumed by init; search 0.00s).

    shared archive: 14 attempts, 6 successes, 8 rejected, 0 evictions, 6 entries, 6 cells (pure-dps=1 pure-clear=1 pure-survival=1 dps-survival-floor=1 clear-survival-floor=0 low-complexity=1 low-farm=1 dirichlet-random=0)
    archive rejections: non-finite=0 duplicate-hash=6 cell-representative=0 dominated=2
    archive accepted deltas: replacements=0 dominance-removals=0 capacity-evictions=0
    evicted history retained: 0 (cap 512)

    == view 1: archive-as-discovered ==
    6 entries, 6 cells

    == view 2: archive-after-offline-epsilon-compaction ==
    6 entries, 6 cells

    == hypervolume (dps,survival,clear vs fixed reference dps=0 clear=0 survival=0 burst=0 energy=0 buttons=10 apm=300 farm=10) ==
      as-discovered: 243483.8238
      after compaction: 243483.8238

Checkpoint render:

    build              hash         dps  survival  clear
        1  8c24992b4d9337ce  189888.797   300.000  0.321
        2  621a5771a0c63159   82127.383    12.445  0.321
        3  d2126ce97bf84829   37468.086   300.000  0.321
        4  7757c7b078ed21a2   26280.387    14.126  0.321
        5  dca35fe3c11503d4   24807.289   300.000  0.321
        6  776ccaaf927added   21069.285   300.000  0.321

Journal head (14 lines total; 6 accepted inserts from chains 0,1,2,3,5,6, then
duplicate-hash/dominated rejections):

    {"chain":3,"hash":"8c24992b4d9337ce","accepted":true,"rejection":null,"inserted_cell":[379, 6, 100, 6, 4, -1, -7, -5],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":189888.8,"clear":0.32056108,"survival":300,"burst":1.5167768,"energy":0.4233963,"buttons":1,"apm":73.39802,"farm":1.46}}
    {"chain":6,"hash":"776ccaaf927added","accepted":true,"rejection":null,"inserted_cell":[42, 6, 100, 5, 9, -1, 0, -1],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":21069.285,"clear":0.32056108,"survival":300,"burst":1.3783079,"energy":0.969818,"buttons":1,"apm":5.785714,"farm":0.37}}
    {"chain":2,"hash":"d2126ce97bf84829","accepted":true,"rejection":null,"inserted_cell":[74, 6, 100, 3, 4, -3, -15, -2],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":37468.086,"clear":0.32056108,"survival":300,"burst":0.9498872,"energy":0.48600543,"buttons":3,"apm":152.9576,"farm":0.74}}
    {"chain":5,"hash":"dca35fe3c11503d4","accepted":true,"rejection":null,"inserted_cell":[49, 6, 100, 3, 7, -3, -13, -12],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":24807.29,"clear":0.32056108,"survival":300,"burst":0.9354698,"energy":0.7925121,"buttons":3,"apm":135.70428,"farm":3.0500002}}
    {"chain":6,"hash":"776ccaaf927added","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":21069.285,"clear":0.32056108,"survival":300,"burst":1.3783079,"energy":0.969818,"buttons":1,"apm":5.785714,"farm":0.37}}
    {"chain":2,"hash":"d2126ce97bf84829","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":37468.086,"clear":0.32056108,"survival":300,"burst":0.9498872,"energy":0.48600543,"buttons":3,"apm":152.9576,"farm":0.37}}
    {"chain":5,"hash":"dca35fe3c11503d4","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":24807.29,"clear":0.32056108,"survival":300,"burst":0.9354698,"energy":0.7925121,"buttons":3,"apm":135.70428,"farm":3.0500002}}
    {"chain":3,"hash":"8c24992b4d9337ce","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":189888.8,"clear":0.32056108,"survival":300,"burst":1.5167768,"energy":0.4233963,"buttons":1,"apm":73.39802,"farm":1.46}}
    {"chain":0,"hash":"621a5771a0c63159","accepted":true,"rejection":null,"inserted_cell":[164, 6, 4, 1, -2, -3, -15, 0],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":82127.38,"clear":0.32056108,"survival":12.444649,"burst":0.463501,"energy":-0.1736559,"buttons":3,"apm":156.53033,"farm":0}}
    {"chain":0,"hash":"621a5771a0c63159","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":82127.38,"clear":0.32056108,"survival":12.444649,"burst":0.463501,"energy":-0.1736559,"buttons":3,"apm":156.53033,"farm":0}}
    {"chain":1,"hash":"7757c7b078ed21a2","accepted":true,"rejection":null,"inserted_cell":[52, 6, 4, 1, 3, -3, -14, 0],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":26280.387,"clear":0.32056108,"survival":14.125682,"burst":0.41914874,"energy":0.4614943,"buttons":3,"apm":145.49602,"farm":0}}
    {"chain":1,"hash":"7757c7b078ed21a2","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":26280.387,"clear":0.32056108,"survival":14.125682,"burst":0.41914874,"energy":0.4614943,"buttons":3,"apm":145.49602,"farm":0}}
    {"chain":7,"hash":"275c5f7f1168855b","accepted":false,"rejection":"dominated","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":60210.676,"clear":0.32056108,"survival":14.558641,"burst":0.42997196,"energy":-0.42084268,"buttons":3,"apm":167.11246,"farm":0}}
    {"chain":7,"hash":"275c5f7f1168855b","accepted":false,"rejection":"dominated","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":60210.676,"clear":0.32056108,"survival":14.558641,"burst":0.42997196,"energy":-0.42084268,"buttons":3,"apm":167.11246,"farm":0}}

Verdict run 1: PASS (6 entries >= 3, 6 distinct dps/survival/clear cells >= 3;
multi-chain: 5 chains contributed inserts -- pure-dps, pure-clear, pure-survival,
dps-survival-floor, low-complexity, low-farm; 2 dominated + 6 duplicate-hash
rejections show the shared archive's dedup works across chains).

## Tier 3 run 2: Pet (Shaman/Arcanist, Briarthorn), 300 s

Command:

    cargo run --release -q -- search 6 5 --skill records/skills/playerclass06/summon_briarthorn1.dbr \
      --objective diverse --chains 8 --workers 8 --seconds 300 \
      --archive evidence/pet-300.json --archive-interval 30 \
      --archive-journal evidence/pet-300.journal

Per-chain init: 6/8 chains inserted; low-complexity inserted 2 (its 2nd insert
dominated-and-replaced another chain's entry). All chains 0 search candidates.

    shared archive: 12 attempts, 7 successes, 5 rejected, 0 evictions, 6 entries, 6 cells (pure-dps=1 pure-clear=1 pure-survival=1 dps-survival-floor=0 clear-survival-floor=0 low-complexity=2 low-farm=1 dirichlet-random=1)
    archive rejections: non-finite=0 duplicate-hash=5 cell-representative=0 dominated=0
    archive accepted deltas: replacements=0 dominance-removals=1 capacity-evictions=0
    evicted history retained: 0 (cap 512)

    == view 1: archive-as-discovered ==
    6 entries, 6 cells

    == view 2: archive-after-offline-epsilon-compaction ==
    6 entries, 6 cells

    == hypervolume (dps,survival,clear vs fixed reference dps=0 clear=0 survival=0 burst=0 energy=0 buttons=10 apm=300 farm=10) ==
      as-discovered: 0.0000
      after compaction: 0.0000

Note: HV is 0.0000 because every pet build scores clear=0.000 and the fixed
reference clear is 0, so each box has zero extent in the clear dimension. The
grid still contains 6 distinct cells (distinct (dps, survival) epsilon bins at
clear=0). This is an honest measurement, not a grid failure.

Checkpoint render:

    build              hash        dps  survival  clear
        1  4b4e6b3e92287e62  22218.148    23.409  0.000
        2  447c95597a6948dd  14058.713    13.436  0.000
        3  2252b64dee40366d   2805.789   300.000  0.000
        4  8937eac42fe20c8f   2743.651    31.058  0.000
        5  266e3c480ef7eeb8    839.582    37.440  0.000
        6  e88d6ef0a0b741f4    146.454    37.440  0.000

Journal head (12 lines total; 7 accepted inserts -- 6 net after the chain-7
insert dominated/replaced chain-1's faeeb6b02e0ae92b, matching
dominance-removals=1):

    {"chain":5,"hash":"e88d6ef0a0b741f4","accepted":true,"rejection":null,"inserted_cell":[0, 0, 12, 6, 9, -1, -2],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":146.45435,"clear":0,"survival":37.44047,"burst":1.6846507,"energy":0.95965195,"buttons":0,"apm":0,"farm":0.74}}
    {"chain":2,"hash":"2252b64dee40366d","accepted":true,"rejection":null,"inserted_cell":[5, 0, 100, 9, 8, -3, -10, -6],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":2805.789,"clear":0,"survival":300,"burst":2.2654035,"energy":0.89589286,"buttons":3,"apm":102.355896,"farm":1.51}}
    {"chain":6,"hash":"8937eac42fe20c8f","accepted":true,"rejection":null,"inserted_cell":[5, 0, 10, 5, 8, -4, -10, -1],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":2743.6511,"clear":0,"survival":31.058489,"burst":1.3091351,"energy":0.89977866,"buttons":4,"apm":103.68923,"farm":0.35}}
    {"chain":2,"hash":"2252b64dee40366d","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":2805.789,"clear":0,"survival":300,"burst":2.2654035,"energy":0.89589286,"buttons":3,"apm":102.355896,"farm":1.51}}
    {"chain":6,"hash":"8937eac42fe20c8f","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":2743.6511,"clear":0,"survival":31.058489,"burst":1.3091351,"energy":0.89977866,"buttons":4,"apm":103.68923,"farm":0.35}}
    {"chain":5,"hash":"266e3c480ef7eeb8","accepted":true,"rejection":null,"inserted_cell":[1, 0, 12, 6, 9, -1, -2],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":839.58234,"clear":0,"survival":37.44047,"burst":1.6846507,"energy":0.9502374,"buttons":0,"apm":3.4722226,"farm":0.74}}
    {"chain":0,"hash":"4b4e6b3e92287e62","accepted":true,"rejection":null,"inserted_cell":[44, 0, 7, 4, 8, -2, -9, -9],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":22218.148,"clear":0,"survival":23.409014,"burst":1.1391791,"energy":0.8468587,"buttons":2,"apm":98.39985,"farm":2.31}}
    {"chain":0,"hash":"4b4e6b3e92287e62","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":22218.148,"clear":0,"survival":23.409014,"burst":1.1391791,"energy":0.8468587,"buttons":2,"apm":98.39985,"farm":2.31}}
    {"chain":1,"hash":"faeeb6b02e0ae92b","accepted":true,"rejection":null,"inserted_cell":[5, 0, 4, 2, 8, -6, -21, 0],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":2673.437,"clear":0,"survival":12.596654,"burst":0.7187335,"energy":0.8743283,"buttons":6,"apm":214.92607,"farm":0}}
    {"chain":1,"hash":"faeeb6b02e0ae92b","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":2673.437,"clear":0,"survival":12.596654,"burst":0.7187335,"energy":0.8743283,"buttons":6,"apm":214.92607,"farm":0}}
    {"chain":7,"hash":"447c95597a6948dd","accepted":true,"rejection":null,"inserted_cell":[28, 0, 4, 3, 8, -3, -10, 0],"replaced":null,"removed_by_dominance":["faeeb6b02e0ae92b"],"net_len_change":0,"evicted":null,"point":{"dps":14058.713,"clear":0,"survival":13.436204,"burst":0.8047776,"energy":0.8026872,"buttons":3,"apm":102.726265,"farm":0}}
    {"chain":7,"hash":"447c95597a6948dd","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":14058.713,"clear":0,"survival":13.436204,"burst":0.8047776,"energy":0.8026872,"buttons":3,"apm":102.726265,"farm":0}}

Verdict run 2: PASS (6 entries >= 3, 6 distinct dps/survival/clear cells >= 3;
multi-chain: 6 chains contributed -- pure-dps, pure-clear, pure-survival,
low-complexity (2 inserts), low-farm, dirichlet-random; the cross-chain
dominance removal (chain 7's insert displacing chain 1's) demonstrates the
shared-archive replacement path).

## Tier 3 run 3: Rotation (Grenado with --rotation), 300 s

Command:

    cargo run --release -q -- search 2 5 --skill grenado --objective diverse \
      --rotation --chains 8 --workers 8 --seconds 300 \
      --archive evidence/rotation-300.json --archive-interval 30 \
      --archive-journal evidence/rotation-300.journal

Per-chain init: 4/8 chains inserted 1 init build; pure-clear and dirichlet-random
failed init (infeasible); clear-survival-floor init failed (0/1); low-complexity
init succeeded but inserted 0 with no journal entry (its build never reached the
archive — the 10 journal lines exactly match the 10 attempts, so no insert was
even attempted for that chain). All chains 0 search candidates.

    shared archive: 10 attempts, 4 successes, 6 rejected, 0 evictions, 4 entries, 4 cells (pure-dps=1 pure-clear=0 pure-survival=1 dps-survival-floor=1 clear-survival-floor=0 low-complexity=0 low-farm=1 dirichlet-random=0)
    archive rejections: non-finite=0 duplicate-hash=4 cell-representative=0 dominated=2
    archive accepted deltas: replacements=0 dominance-removals=0 capacity-evictions=0
    evicted history retained: 0 (cap 512)

    == view 1: archive-as-discovered ==
    4 entries, 4 cells

    == view 2: archive-after-offline-epsilon-compaction ==
    4 entries, 4 cells

    == hypervolume (dps,survival,clear vs fixed reference dps=0 clear=0 survival=0 burst=0 energy=0 buttons=10 apm=300 farm=10) ==
      as-discovered: 217757.9609
      after compaction: 217757.9609

Checkpoint render:

    build              hash         dps  survival  clear
        1  14b4febb76eff7eb  267072.750    23.689  0.321
        2  401d79510aa4b0fd  161488.281   300.000  0.321
        3  56e43b4b1b9cac4f   51872.152    22.581  0.321
        4  947a0a0272e0d842   48670.867    67.968  0.321

Journal head (10 lines total; 4 accepted inserts from chains 0,2,3,6, then
duplicate-hash / dominated rejections):

    {"chain":3,"hash":"401d79510aa4b0fd","accepted":true,"rejection":null,"inserted_cell":[322, 6, 100, 6, -3, -1, -7, -2],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":161488.28,"clear":0.32056108,"survival":300,"burst":1.5167768,"energy":-0.22303659,"buttons":1,"apm":71.5,"farm":0.74}}
    {"chain":2,"hash":"947a0a0272e0d842","accepted":true,"rejection":null,"inserted_cell":[97, 6, 22, 2, -6, -3, -13, 0],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":48670.867,"clear":0.32056108,"survival":67.96779,"burst":0.72949034,"energy":-0.517042,"buttons":3,"apm":139.99625,"farm":0}}
    {"chain":0,"hash":"14b4febb76eff7eb","accepted":true,"rejection":null,"inserted_cell":[534, 6, 7, 2, -6, -3, -1, 0],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":267072.75,"clear":0.32056108,"survival":23.689165,"burst":0.6101387,"energy":-0.58182794,"buttons":3,"apm":169.99625,"farm":0.77}}
    {"chain":6,"hash":"56e43b4b1b9cac4f","accepted":true,"rejection":null,"inserted_cell":[103, 6, 7, 2, -6, -3, -13, -1],"replaced":null,"removed_by_dominance":[],"net_len_change":1,"evicted":null,"point":{"dps":51872.152,"clear":0.32056108,"survival":22.58061,"burst":0.6785539,"energy":-0.517042,"buttons":3,"apm":139.99625,"farm":0.37}}
    {"chain":5,"hash":"6dd7b24b7b25356d","accepted":false,"rejection":"dominated","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":50199.195,"clear":0.32056108,"survival":32.431934,"burst":0.8231276,"energy":-0.5665268,"buttons":3,"apm":133.99625,"farm":0.74}}
    {"chain":3,"hash":"401d79510aa4b0fd","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":161488.28,"clear":0.32056108,"survival":300,"burst":1.5167768,"energy":-0.22303659,"buttons":1,"apm":71.5,"farm":0.74}}
    {"chain":2,"hash":"947a0a0272e0d842","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":48670.867,"clear":0.32056108,"survival":67.96779,"burst":0.72949034,"energy":-0.517042,"buttons":3,"apm":139.99625,"farm":0}}
    {"chain":0,"hash":"14b4febb76eff7eb","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":267072.75,"clear":0.32056108,"survival":23.689165,"burst":0.6101387,"energy":-0.58182794,"buttons":3,"apm":169.99625,"farm":0.77}}
    {"chain":6,"hash":"56e43b4b1b9cac4f","accepted":false,"rejection":"duplicate-hash","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":51872.152,"clear":0.32056108,"survival":22.58061,"burst":0.6785539,"energy":-0.517042,"buttons":3,"apm":139.99625,"farm":0.37}}
    {"chain":5,"hash":"6dd7b24b7b25356d","accepted":false,"rejection":"dominated","inserted_cell":null,"replaced":null,"removed_by_dominance":[],"net_len_change":0,"evicted":null,"point":{"dps":50199.195,"clear":0.32056108,"survival":32.431934,"burst":0.8231276,"energy":-0.5665268,"buttons":3,"apm":133.99625,"farm":0.74}}

Verdict run 3: PASS (4 entries >= 3, 4 distinct dps/survival/clear cells >= 3;
multi-chain: 4 chains contributed -- pure-dps, pure-survival, dps-survival-floor,
low-farm; 2 dominated rejections of the same chain-5 build show cross-chain
dominance filtering).

## Findings

1. All three 300 s runs had 0 search-phase candidates and 0 iterations: the
   per-chain init (beam search + full evaluation) consumed the entire budget
   (per-chain elapsed ~300 s, search 0.00s). Archive content therefore comes
   exclusively from init-phase inserts, one per chain. The diversity machinery
   (chains, shared archive, dedup, dominance, epsilon cells) is still exercised
   by those inserts, but the ALNS search loop is not. If M21c's D milestone
   expects search-phase activity, the per-chain init cost must be reduced or
   the budget shared differently (e.g. run init on a sub-budget, or accept the
   init-only regime as the current norm).
2. HV = 0.0000 for the pet run: every pet build scores clear = 0.000 and the
   fixed clear reference is 0, so all boxes have zero extent in clear. The cell
   grid still has 6 occupied cells. Not a regression; honest measurement.
3. Checkpoints were written (grenado-300.json, pet-300.json, rotation-300.json)
   and render correctly; journals record per-mutation events including
   cross-chain dominance removal (pet run, chain 7 -> chain 1).
