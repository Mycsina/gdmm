#!/usr/bin/env python3
"""Regression checks for GrimTools build conversion."""

import importlib.util
import tempfile
import unittest
from pathlib import Path


spec = importlib.util.spec_from_file_location(
    "gt_builds_convert", "scripts/gt-builds-convert.py"
)
convert = importlib.util.module_from_spec(spec)
spec.loader.exec_module(convert)


class ConverterTest(unittest.TestCase):
    def test_unsupported_source_fields_fail_closed(self):
        build = {
            "data": {
                "skills": [{"name": "sk-devotion", "level": 1}],
                "equipment": {
                    "waist": {"ascendedAffix": "aa-waist"},
                    "weapon1": {"ascendedAffix": "aa-weapon"},
                },
            }
        }
        maps = {
            "dbMasteryData": {},
            "eSkills": {
                "sk-devotion": {"skillDisplayName": "tagDevotion_A08"},
            },
        }
        features = convert.source_unsupported_features(build, maps)
        self.assertEqual(features[0]["feature"], "devotion_allocations")
        self.assertEqual(features[0]["count"], 1)
        self.assertEqual(features[1]["feature"], "ascended_affix_modifiers")
        self.assertEqual(features[1]["count"], 2)
        with self.assertRaisesRegex(
            convert.UnsupportedConversionError,
            r"unsupported source fields.*devotion allocations \(1 stars.*"
            r"ascendedAffix modifiers \(2 equipment entries\)",
        ):
            convert.validate_source_supported("synthetic", build, maps)

    def test_rejection_report_does_not_create_a_spec(self):
        build = {
            "data": {
                "skills": [{"name": "sk-devotion", "level": 1}],
                "equipment": {},
            }
        }
        maps = {
            "dbMasteryData": {},
            "eSkills": {
                "sk-devotion": {"skillDisplayName": "tagDevotion_A08"},
            },
        }
        error = convert.UnsupportedConversionError("synthetic rejected")
        with tempfile.TemporaryDirectory() as directory:
            status = Path(directory) / "conversion-rejected.json"
            convert.write_rejection_report(
                status, {"synthetic": build}, maps, error
            )
            self.assertTrue(status.exists())
            self.assertFalse((Path(directory) / "synthetic.json").exists())

    def test_final_map_and_two_hand_active_skill(self):
        self.assertEqual(
            convert.buff_base_path(
                "records/skills/playerclass01/fieldcommand1buff.dbr"
            ),
            "records/skills/playerclass01/fieldcommand1.dbr",
        )
        calls = []
        original = convert.run_map_tags

        def record(gdmm, tags, queries=None):
            calls.append((gdmm, tags, queries))
            return {"tree": []}

        convert.run_map_tags = record
        try:
            convert.run_final_map("gdmm", {"tree"}, [])
        finally:
            convert.run_map_tags = original
        self.assertEqual(calls, [("gdmm", ["tree"], None)])

        skill = "records/skills/playerclass02/grenado1.dbr"
        tree = "records/skills/playerclass02/_classtree_class02.dbr"
        weapon = "records/items/gearweapons/melee2h/d305_axe2h.dbr"
        candidate_map = {
            "tagWeapon": [{
                "path": weapon,
                "class": "WeaponMelee_Axe2h",
                "fields": {"damageMin": [100.0]},
            }],
            "tagClass02SkillName03A": [{
                "path": skill,
                "class": "Skill_Active",
                "fields": {},
            }],
            tree: [{
                "path": tree,
                "class": "SkillTree",
                "fields": {"skillName1": [skill]},
            }],
        }
        build = {
            "data": {
                "bio": {"level": 100, "physique": 50, "cunning": 50,
                         "spirit": 50, "skillPoints": 0},
                "equipment": {
                    "weapon1": {"item": "it-main"},
                    "weapon2": {"item": "it-main"},
                },
                "skills": [{"name": "sk-grenado", "level": 12}],
                "quickbar": {"mouse1": {"left": {
                    "isSkill": True, "skillName": "sk-grenado"
                }}},
            },
            "masteries": ["02", "01"],
        }
        info = {
            "item_tags": {
                ("weapon1", "item"): "tagWeapon",
                ("weapon2", "item"): "tagWeapon",
            },
            "affix_tags": {},
            "skill_tags": {"sk-grenado": "tagClass02SkillName03A"},
            "granted_skills": {},
            "mastery_skills": {},
            "relic_bonus": None,
        }
        maps = {
            "allItems": {"it-main": {"damageMin": 100.0}},
            "prefixes": {}, "suffixes": {},
            "dbMasteryData": {"sk-grenado": {
                "name": "tagClass02SkillName03A"
            }},
            "eSkills": {}, "bonusTableAffixes": {}, "bonusTables": {},
        }
        result, _, unresolved = convert.build_spec(
            "synthetic", build, info, maps, candidate_map
        )
        self.assertEqual(unresolved, [])
        self.assertEqual(result["skills"], {skill: 12})
        self.assertEqual(result["main_skill"], skill)
        self.assertEqual(result["gear"], {"Main Hand": {"item": weapon}})


if __name__ == "__main__":
    unittest.main()
