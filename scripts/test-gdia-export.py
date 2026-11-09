#!/usr/bin/env python3
"""Physical-item conservation checks against a synthetic GDIA SQLite stash.

The assertions cover physical copies and unresolved-item accounting.
"""
import contextlib
import importlib.util
import io
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest

_HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("gdia_export", _HERE / "gdia-export.py")
gdia_export = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gdia_export)

HEAD = "records/items/gearhead/a_head.dbr"
WEAPON = "records/items/gearweapons/swords2h/test.dbr"
RELIC = "records/items/relics/test.dbr"
UNKNOWN = "records/items/gearfeet/c_future.dbr"
PREFIX = "records/items/lootaffixes/prefix/aa.dbr"
SUFFIX = "records/items/lootaffixes/suffix/zz.dbr"
COMPONENT = "records/items/materia/compa_x.dbr"
AUGMENT = "records/items/enchants/test.dbr"
ASCENDED = "records/items/lootaffixes/ascended/test.dbr"
SECOND_ASCENDED = "records/items/lootaffixes/ascended/test_2h.dbr"
COMPLETION = "records/items/lootaffixes/completion/test.dbr"


def build_db(path: Path) -> None:
    with sqlite3.connect(path) as con:
        con.execute("""CREATE TABLE PlayerItem (
            Id INTEGER, Name TEXT, baserecord TEXT, PrefixRecord TEXT,
            SuffixRecord TEXT, ModifierRecord TEXT, TransmuteRecord TEXT,
            MateriaRecord TEXT, RelicCompletionBonusRecord TEXT,
            EnchantmentRecord TEXT, Seed INTEGER, RelicSeed INTEGER,
            EnchantmentSeed INTEGER, StackCount INTEGER, LevelRequirement REAL,
            Rarity TEXT, PrefixRarity INTEGER, IsHardcore INTEGER, Mod TEXT,
            AscendantAffixNameRecord TEXT, AscendantAffix2hNameRecord TEXT,
            RerollsUsed INTEGER, AffixRerollsUsed INTEGER
        )""")
        con.execute("""CREATE TABLE DatabaseItem_v2 (
            id_databaseitem INTEGER, baserecord TEXT, name TEXT
        )""")
        con.executemany("INSERT INTO DatabaseItem_v2 VALUES (?, ?, ?)", [
            (1, HEAD, "A Head"), (2, WEAPON, "Test Sword"), (3, RELIC, "Test Relic"),
        ])
        # Each dictionary is one source-owned physical row. Matching base
        # records must not merge item instances or their independent layers.
        rows = [
            dict(Id=1, Name="Vigorous A Head", baserecord=HEAD,
                 PrefixRecord=PREFIX, Seed=111, LevelRequirement=50,
                 StackCount=1, RerollsUsed=2),
            dict(Id=2, Name="A Head of Celerity", baserecord=HEAD,
                 SuffixRecord=SUFFIX, MateriaRecord=COMPONENT,
                 EnchantmentRecord=AUGMENT, Seed=222, RelicSeed=223,
                 EnchantmentSeed=224, LevelRequirement=51, StackCount=2,
                 AffixRerollsUsed=3),
            dict(Id=3, Name="", baserecord=WEAPON, Seed=333,
                 AscendantAffixNameRecord=ASCENDED,
                 AscendantAffix2hNameRecord=SECOND_ASCENDED,
                 ModifierRecord="records/items/modifiers/test.dbr",
                 TransmuteRecord="records/items/transmutes/test.dbr", StackCount=1),
            dict(Id=4, baserecord=UNKNOWN, Seed=444),
            dict(Id=5, Name="Orphan", baserecord="", Seed=555),
            dict(Id=6, baserecord=RELIC, Seed=666, StackCount=1,
                 RelicCompletionBonusRecord=COMPLETION),
        ]
        for row in rows:
            columns = ", ".join(row)
            placeholders = ", ".join("?" for _ in row)
            con.execute(f"INSERT INTO PlayerItem ({columns}) VALUES ({placeholders})",
                        list(row.values()))


def export_document(db_path: Path, output: Path) -> dict:
    with contextlib.redirect_stdout(io.StringIO()):
        gdia_export.export(str(db_path), str(output))
    return json.loads(output.read_text())


class ExportTest(unittest.TestCase):
    def setUp(self) -> None:
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.db_path = Path(self.directory.name) / "userdata.db"
        self.output = Path(self.directory.name) / "pool.json"
        build_db(self.db_path)

    def test_duplicate_bases_keep_distinct_instances_seeds_and_layers(self) -> None:
        doc = export_document(self.db_path, self.output)
        rows = {row["gdia_id"]: row for row in doc["items"]}
        self.assertEqual(set(rows), {1, 2, 3, 6})
        self.assertEqual(rows[1]["base_record"], rows[2]["base_record"])
        self.assertEqual(rows[1]["item_seed"], 111)
        self.assertEqual(rows[2]["item_seed"], 222)
        self.assertEqual(rows[1]["prefix_record"], PREFIX)
        self.assertEqual(rows[1]["suffix_record"], "")
        self.assertEqual(rows[1]["seed_rerolls"], 2)
        self.assertEqual(rows[2]["prefix_record"], "")
        self.assertEqual(rows[2]["suffix_record"], SUFFIX)
        self.assertEqual(rows[2]["component_record"], COMPONENT)
        self.assertEqual(rows[2]["augment_record"], AUGMENT)
        self.assertEqual(rows[2]["component_seed"], 223)
        self.assertEqual(rows[2]["augment_seed"], 224)
        self.assertEqual(rows[2]["stack_count"], 2)
        self.assertEqual(rows[2]["affix_rerolls"], 3)
        self.assertEqual(rows[3]["ascended_affix_record"], ASCENDED)
        self.assertEqual(rows[3]["ascended_affix_2h_record"], SECOND_ASCENDED)
        self.assertEqual(rows[3]["modifier_record"], "records/items/modifiers/test.dbr")
        self.assertEqual(rows[3]["transmute_record"], "records/items/transmutes/test.dbr")
        self.assertEqual(rows[6]["relic_completion_bonus_record"], COMPLETION)

    def test_unresolved_physical_item_remains_accounted_for(self) -> None:
        doc = export_document(self.db_path, self.output)
        self.assertEqual(len(doc["unresolved"]), 1)
        self.assertEqual(doc["unresolved"][0]["gdia_id"], 4)
        self.assertEqual(doc["unresolved"][0]["base_record"], UNKNOWN)



if __name__ == "__main__":
    unittest.main()
