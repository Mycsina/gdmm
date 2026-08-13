# Chain summary — objective-diverse search (04-diverse-300s.log)

Config: demolitionist + arcanist, main skill grenado, 300 s, seed 1308,
12 chains / 10 workers, ALNS mode, ultimate difficulty (enemy DA 3000, armor 4000,
absorption 100, resists 60x10), locks: salvo + crossfire, init-budget 60 s.

All 12 chains ran ALNS iterations > 0 (init-budget cap 60 s held per chain).

| chain                 | init | init-infeasible | init-time | candidates | infeasible | iters | accepted | inserts | search-time | best fitness |
|-----------------------|------|-----------------|-----------|------------|------------|-------|----------|---------|-------------|--------------|
| pure-dps              | 1/1  | 0               | 60.00s    | 18         | 5          | 18    | 4        | 8       | 240.01s     | 204.8        |
| pure-clear            | 1/1  | 1               | 63.15s    | 6          | 5          | 6     | 2        | 1       | 237.02s     | 6.4          |
| pure-survival         | 0/1  | 1               | 63.42s    | 16         | 15         | 16    | 9        | 1       | 236.61s     | 2.8          |
| dps-survival-floor    | 0/1  | 1               | 62.45s    | 8          | 8          | 8     | 4        | 0       | 237.55s     | 22.8         |
| clear-survival-floor  | 0/1  | 1               | 64.24s    | 11         | 11         | 11    | 6        | 0       | 237.62s     | 6.4          |
| low-complexity        | 1/1  | 0               | 60.00s    | 24         | 2          | 24    | 15       | 5       | 240.01s     | 40.0         |
| low-farm              | 1/1  | 0               | 60.00s    | 18         | 4          | 18    | 9        | 5       | 239.99s     | 40.0         |
| dirichlet-random      | 0/1  | 1               | 66.11s    | 9          | 9          | 9     | 4        | 0       | 239.16s     | 16.9         |
| epsilon-constrained   | 1/1  | 1               | 62.98s    | 15         | 15         | 15    | 3        | 0       | 237.03s     | 21.9         |
| dirichlet-random      | 0/1  | 1               | 65.46s    | 6          | 6          | 6     | 5        | 0       | 235.60s     | 9.2          |
| dirichlet-random      | 0/1  | 1               | 62.54s    | 3          | 3          | 3     | 2        | 0       | 237.82s     | 3.8          |
| dirichlet-random      | 0/1  | 1               | 69.91s    | 5          | 5          | 5     | 2        | 0       | 230.51s     | 1.0          |

Shared archive: 59 attempts, 20 successes, 39 rejected, 0 evictions,
17 entries, 17 cells (pure-dps=8 pure-clear=1 pure-survival=1 dps-survival-floor=0
clear-survival-floor=0 low-complexity=5 low-farm=5, dirichlet/epsilon chains 0 each).

Rejections: non-finite=0 duplicate-hash=11 cell-representative=1 dominated=27.
Accepted deltas: replacements=0 dominance-removals=3 capacity-evictions=0.

Locks (header): salvo -> 2 matching items (Barrelsmith's Salvo lvl 65 / lvl 94),
crossfire -> 2 matching items (Barrelsmith's Crossfire lvl 65 / lvl 94).
Lock violations across all 17 archived builds: 0 (every entry carries
d008_gun1h.dbr = Barrelsmith's Salvo in Main Hand and d009_gun1h.dbr =
Barrelsmith's Crossfire in Off Hand, both the lvl 65 versions).
