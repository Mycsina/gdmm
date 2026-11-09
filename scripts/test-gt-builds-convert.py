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
    def test_semantic_fields_without_buildspec_representation_fail_closed(self):
        build = {
            "data": {
                "skills": [
                    {"name": "sk-class", "level": 12,
                     "autoCastSkill": "sk-proc"},
                    {"name": "sk-proc", "level": 1},
                ],
                "equipment": {
                    "waist": {"ascendedAffix": "aa-waist"},
                    "weapon1": {"ascendedAffix": "aa-weapon"},
                },
                "itemSkills": [{"name": "sk-item", "level": 1}],
                "potions": {"potionHealth": {"container": "it-health"}},
            }
        }
        maps = {
            "dbMasteryData": {"sk-class": {"name": "tagClass01SkillName01A"}},
            "eSkills": {},
            "devotionButtons": {"sk-proc": {
                "constellation": "tagDevotion_A08",
                "constellation_id": "devotionConstellation08",
                "button": 3,
            }},
        }
        features = convert.source_unsupported_features(build, maps)
        by_feature = {feature["feature"]: feature for feature in features}
        self.assertEqual(by_feature["devotion_star_record_paths"]["count"], 1)
        self.assertEqual(by_feature["devotion_proc_bindings"]["count"], 1)
        self.assertEqual(by_feature["item_granted_skill_rows"]["count"], 1)
        self.assertIn("potion_configuration", by_feature)
        self.assertEqual(by_feature["ascended_affix_record_paths"]["count"], 2)
        with self.assertRaises(convert.UnsupportedConversionError):
            convert.validate_source_supported("synthetic", build, maps)














if __name__ == "__main__":
    unittest.main()
