#!/usr/bin/env python3
"""Self-test for gdia-export.py against a synthetic SQLite stash mirroring
the GDIA schema subset the exporter reads (PlayerItem + DatabaseItem_v2).
Run: python3 scripts/test-gdia-export.py
"""
import json
import importlib.util
import os
import sqlite3
import sys
import tempfile
import unittest

_HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location(
    "gdia_export", os.path.join(_HERE, "gdia-export.py")
)
gdia_export = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gdia_export)
export = gdia_export.export


def build_db(path: str) -> None:
    con = sqlite3.connect(path)
    con.execute("CREATE TABLE PlayerItem (Id INTEGER, Name TEXT, baserecord TEXT, "
                "PrefixRecord TEXT, SuffixRecord TEXT, MateriaRecord TEXT, "
                "EnchantmentRecord TEXT, LevelRequirement REAL, Seed INTEGER)")
    con.execute("CREATE TABLE DatabaseItem_v2 (id_databaseitem INTEGER, baserecord TEXT, name TEXT)")
    bases = [
        (1, "records/items/gearhead/a_head.dbr", "A Head"),
        (2, "records/items/geartorso/b_torso.dbr", "B Torso"),
    ]
    con.executemany("INSERT INTO DatabaseItem_v2 VALUES (?, ?, ?)", bases)
    items = [
        # two copies of a_head with different affixes and one component
        (1, "Vigorous A Head", "records/items/gearhead/a_head.dbr",
         "records/items/lootaffixes/prefix/aa.dbr", "", "", "", 50.0, 111),
        (2, "A Head of Celerity", "records/items/gearhead/a_head.dbr", "",
         "records/items/lootaffixes/suffix/zz.dbr",
         "records/items/materia/compa_x.dbr", "", 51.0, 222),
        # one b_torso
        (3, "B Torso", "records/items/geartorso/b_torso.dbr", "", "", "", "", 94.0, 333),
        # unresolved base (no DatabaseItem_v2 row) -> skipped
        (4, "", "records/items/gearfeet/c_future.dbr", "", "", "", "", 0.0, 444),
        # empty base -> skipped
        (5, "Orphan", "", "", "", "", "", 0.0, 555),
    ]
    con.executemany(
        "INSERT INTO PlayerItem VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)", items
    )
    con.commit()
    con.close()


class ExportTest(unittest.TestCase):
    def test_export_dedupes_and_skips(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            db_path = os.path.join(tmp, "userdata.db")
            out_path = os.path.join(tmp, "pool.json")
            build_db(db_path)
            export(db_path, out_path)
            doc = json.load(open(out_path, encoding="utf-8"))
            self.assertEqual(doc["schema"], "gdmm-item-pool-v1")
            self.assertEqual(doc["stats"]["rows"], 5)
            self.assertEqual(doc["stats"]["entries"], 2)
            self.assertEqual(doc["stats"]["skipped_unresolved"], 1)
            self.assertEqual(doc["stats"]["skipped_empty_base"], 1)
            self.assertEqual(doc["stats"]["duplicate_rows_merged"], 1)
            self.assertEqual(doc["stats"]["with_component"], 1)
            self.assertEqual(doc["stats"]["with_affix"], 1)
            by_path = {e["record_path"]: e for e in doc["items"]}
            head = by_path["records/items/gearhead/a_head.dbr"]
            self.assertEqual(head["name"], "A Head")
            self.assertEqual(head["copies"], 2)
            self.assertEqual(head["level"], 51.0)
            self.assertEqual(
                head["prefixes"], ["records/items/lootaffixes/prefix/aa.dbr"]
            )
            self.assertEqual(
                head["suffixes"], ["records/items/lootaffixes/suffix/zz.dbr"]
            )
            self.assertTrue(head["has_component"])
            self.assertFalse(head["has_augment"])
            self.assertEqual(sorted(head["seeds"]), [111, 222])
            torso = by_path["records/items/geartorso/b_torso.dbr"]
            self.assertEqual(torso["copies"], 1)
            self.assertEqual(torso["level"], 94.0)
            self.assertFalse(torso["has_component"])


if __name__ == "__main__":
    unittest.main()
