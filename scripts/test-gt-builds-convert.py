#!/usr/bin/env python3
"""Regression checks for GrimTools build conversion."""

import importlib.util
import unittest


spec = importlib.util.spec_from_file_location(
    "gt_builds_convert", "scripts/gt-builds-convert.py"
)
convert = importlib.util.module_from_spec(spec)
spec.loader.exec_module(convert)


class ConverterTest(unittest.TestCase):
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
