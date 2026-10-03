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
        with self.assertRaisesRegex(
            convert.UnsupportedConversionError,
            r"unsupported source fields.*1 devotion star path mappings.*"
            r"1 GT skill-to-star proc bindings need local verification.*"
            r"2 Ascended slot IDs need exact local paths",
        ):
            convert.validate_source_supported("synthetic", build, maps)

    def test_current_primary_devotion_graph_classifies_four_payloads(self):
        raw = Path("evidence/m48-product-audit/corpus/raw-gt")
        maps = convert.parse_maps(str(raw / "itemdb.js"), str(raw / "calc.js"))
        self.assertEqual(len(maps["devotionButtons"]), 559)
        crossroads = [
            graph for graph in maps["devotionGraph"]
            if graph["tag"] == "tagDevotion_A15"
        ]
        self.assertEqual(
            {graph["affinities"][0]["given_name"] for graph in crossroads
             if graph["affinities"]},
            {"Chaos", "Order", "Eldritch", "Ascendant", "Primordial"},
        )
        for name in (
            "cabalist_ZoXG4R9N", "cold_conjurer_NnMYM8AZ",
            "conjurer_2ELAo6PN", "ritualist_N4DWQyxN",
        ):
            build = __import__("json").loads((raw / f"{name}.json").read_text())
            stars, unknown = convert.devotion_skill_rows(build, maps)
            self.assertEqual(len(stars), 55, name)
            self.assertEqual(unknown, [], name)
            self.assertTrue(all(star["level"] == 1 for star in stars), name)

    def test_lookup_version_and_asset_hash_must_match_adapter(self):
        raw = Path("evidence/m48-product-audit/corpus/raw-gt")
        itemdb, calc = raw / "itemdb.js", raw / "calc.js"
        convert.validate_mapping_lineage("1.3.0.8", itemdb, calc)
        with self.assertRaisesRegex(convert.UnsupportedConversionError,
                                   "no pinned GT lookup adapter"):
            convert.validate_mapping_lineage("1.3.0.6", itemdb, calc)
        with tempfile.TemporaryDirectory() as directory:
            wrong = Path(directory) / "calc.js"
            wrong.write_text("different lookup")
            with self.assertRaisesRegex(convert.UnsupportedConversionError,
                                       "does not match the 1.3.0.8 adapter"):
                convert.validate_mapping_lineage("1.3.0.8", itemdb, wrong)

    def test_devotion_resolver_fails_closed_on_duplicate_graph_and_button_rows(self):
        builds = {"sample": {"data": {"skills": [
            {"name": "sk-star", "level": 1},
        ]}}}
        maps = {
            "dbMasteryData": {},
            "devotionButtons": {"sk-star": {
                "constellation": "tagDevotion_test",
                "constellation_id": "devotionConstellation1",
                "button": 1,
            }},
            "devotionGraph": [{
                "id": "devotionConstellation1",
                "tag": "tagDevotion_test",
                "affinities": [],
                "buttons": [{"button": 1, "skill_id": "sk-star"}],
            }],
        }
        local_constellation = {
            "path": "records/ui/constellations/sample.dbr",
            "fields": {
                "constellationDisplayTag": ["tagDevotion_test"],
                "devotionButton1": ["records/ui/buttons/sample.dbr"],
            },
        }
        paths, errors = convert.resolve_devotion_button_paths(
            builds, maps, [local_constellation, local_constellation]
        )
        self.assertEqual(paths["sample"], {})
        self.assertIn("2 local constellation records", errors["sample"][0])
        resolved, errors = convert.resolve_devotion_skill_paths(
            builds, {"sample": {"sk-star": "records/ui/buttons/sample.dbr"}},
            {"records/ui/buttons/sample.dbr": [
                {"fields": {"skillName": ["records/skills/devotion/a_skill.dbr"]}},
                {"fields": {"skillName": ["records/skills/devotion/a_skill.dbr"]}},
            ]},
        )
        self.assertEqual(resolved["sample"], {})
        self.assertIn("2 local records", errors["sample"][0])

    def test_build_spec_emits_resolved_devotion_star_paths(self):
        build = {
            "masteries": ["01", "02"],
            "data": {
                "bio": {
                    "level": 100, "physique": 50,
                    "cunning": 50, "spirit": 50, "skillPoints": 0,
                },
                "skills": [{"name": "sk-star", "level": 1}],
                "equipment": {},
            },
        }
        info = {
            "item_tags": {}, "affix_tags": {}, "skill_tags": {},
            "granted_skills": {},
            "mastery_skills": {
                "mastery-01": (50, "tagClass01SkillName00A"),
                "mastery-02": (50, "tagClass02SkillName00A"),
            },
            "relic_bonus": None,
        }
        emitted, _, _ = convert.build_spec(
            "sample", build, info,
            {"allItems": {}, "prefixes": {}, "suffixes": {}}, {},
            devotion_paths={"sk-star": "records/skills/devotion/sample_skill.dbr"},
        )
        self.assertEqual(
            emitted["devotion_stars"],
            ["records/skills/devotion/sample_skill.dbr"],
        )

    def test_build_spec_preserves_object_mastery_slots_in_numeric_order(self):
        raw = __import__("json").loads(
            Path("evidence/m48-product-audit/corpus/raw-gt/ritualist_N4DWQyxN.json")
            .read_text()
        )
        build = {
            "masteries": raw["masteries"],
            "data": {
                "bio": {"level": 100, "physique": 50, "cunning": 50,
                        "spirit": 50, "skillPoints": 0},
                "skills": [], "equipment": {},
            },
        }
        info = {
            "item_tags": {}, "affix_tags": {}, "skill_tags": {},
            "granted_skills": {},
            "mastery_skills": {
                "mastery-08": (50, "tagClass08SkillName00A"),
                "mastery-06": (50, "tagClass06SkillName00A"),
            },
            "relic_bonus": None,
        }
        emitted, _, unresolved = convert.build_spec(
            "ritualist", build, info,
            {"allItems": {}, "prefixes": {}, "suffixes": {}}, {},
        )
        self.assertEqual(emitted["classes"], [8, 6])
        self.assertEqual(emitted["mastery"], [50, 50])
        self.assertEqual(unresolved, [])

    def test_mastery_ids_reject_invalid_or_non_two_class_sources(self):
        for masteries in (["03"], ["03", "03"], ["03", "08", "06"],
                          ["invalid", "08"], {"1": "06", "2": "08"},
                          [6.9, 8], [True, 8], ["٦", "08"],
                          {"0": True, "1": "08"}):
            with self.subTest(masteries=masteries):
                with self.assertRaises(convert.UnsupportedConversionError):
                    convert.source_mastery_ids({"masteries": masteries})

        self.assertEqual(convert.source_mastery_ids(
            {"masteries": [3, 8]}), [3, 8])
        self.assertEqual(convert.source_mastery_ids(
            {"masteries": ["03", "08"]}), [3, 8])
        self.assertEqual(convert.source_mastery_ids(
            {"masteries": {"1": "08", "0": "03"}}), [3, 8])

    def test_devotion_path_map_conserves_raw_rows_through_local_graph(self):
        raw = Path("evidence/m48-product-audit/corpus/raw-gt")
        maps = convert.parse_maps(str(raw / "itemdb.js"), str(raw / "calc.js"))
        proof = __import__("json").loads(
            Path("evidence/m49/G-devotion-path-conservation.json").read_text()
        )
        local = __import__("json").loads(
            Path("evidence/m49/G-devotion-store-graph-evidence.json").read_text()
        )
        constellations = local["constellation_records"]
        buttons = {row["path"]: row["skillName"]
                   for row in local["button_records"]}
        button_records = {
            row["path"]: [{"path": row["path"],
                           "fields": {"skillName": row["skillName"]}}]
            for row in local["button_records"]
        }
        graph = {row["id"]: row for row in maps["devotionGraph"]}

        def local_signature(fields):
            ordinals = sorted(
                int(key.removeprefix("devotionButton"))
                for key in fields if key.startswith("devotionButton")
            )
            affinities = []
            for index in range(1, 6):
                given_name = (fields.get(f"affinityGivenName{index}") or [None])[0]
                given = (fields.get(f"affinityGiven{index}") or [0])[0]
                required_name = (fields.get(f"affinityRequiredName{index}") or [None])[0]
                required = (fields.get(f"affinityRequired{index}") or [0])[0]
                if given_name or required_name:
                    affinities.append((given_name, float(given), required_name,
                                       float(required)))
            return ordinals, affinities

        builds = {
            name: __import__("json").loads((raw / f"{name}.json").read_text())
            for name in (
                "cabalist_ZoXG4R9N", "cold_conjurer_NnMYM8AZ",
                "conjurer_2ELAo6PN", "ritualist_N4DWQyxN",
            )
        }
        button_paths, graph_errors = convert.resolve_devotion_button_paths(
            builds, maps, constellations
        )
        self.assertEqual(graph_errors, {})
        resolved_paths, button_errors = convert.resolve_devotion_skill_paths(
            builds, button_paths, button_records
        )
        self.assertEqual(button_errors, {})

        total_rows = 0
        for name, build in builds.items():
            stars, unknown = convert.devotion_skill_rows(build, maps)
            self.assertEqual(unknown, [], name)
            roster = proof["payload_rosters"][name]
            self.assertEqual(
                {(row["gt_skill_id"], row["level"]) for row in roster},
                {(row["id"], row["level"]) for row in stars},
                name,
            )
            self.assertEqual(len(roster), 55, name)
            for star in stars:
                target = proof["gt_skills"][star["id"]]
                source_graph = graph[star["constellation_id"]]
                expected_signature = (
                    sorted(row["button"] for row in source_graph["buttons"]),
                    [(row["given_name"], float(row["given"]),
                      row["required_name"], float(row["required"]))
                     for row in source_graph["affinities"]],
                )
                matches = [row for row in constellations
                           if (row["fields"].get("constellationDisplayTag") or [None])[0]
                           == source_graph["tag"]
                           and local_signature(row["fields"]) == expected_signature]
                self.assertEqual([row["path"] for row in matches],
                                 [target["local_constellation"]], star["id"])
                self.assertEqual(
                    matches[0]["fields"][f"devotionButton{star['button']}"],
                    [target["local_button"]], star["id"],
                )
                self.assertEqual(buttons[target["local_button"]],
                                 [target["local_skill"]], star["id"])
                self.assertEqual(
                    button_paths[name][star["id"]], target["local_button"],
                    star["id"],
                )
                self.assertEqual(
                    resolved_paths[name][star["id"]], target["local_skill"],
                    star["id"],
                )
            total_rows += len(stars)
            unsupported = convert.source_unsupported_features(
                build, maps, resolved_paths[name]
            )
            self.assertNotIn(
                "devotion_star_record_paths",
                {feature["feature"] for feature in unsupported},
                name,
            )
        self.assertEqual(total_rows, 220)

    def test_equal_stat_candidates_are_rejected_as_ambiguous(self):
        candidates = [
            {"path": "records/a.dbr", "fields": {"damageMin": [12.0]}},
            {"path": "records/b.dbr", "fields": {"damageMin": [12.0]}},
        ]
        candidate, reason = convert.pick_candidate(
            candidates, {"damageMin": 12.0}
        )
        self.assertIsNone(candidate)
        self.assertIn("2 candidates tie", reason)

    def test_missing_or_ambiguous_equipped_item_mapping_blocks_publication(self):
        build = {
            "masteries": ["01", "02"],
            "data": {
                "bio": {"level": 100, "physique": 50, "cunning": 50,
                        "spirit": 50, "skillPoints": 0},
                "skills": [],
                "equipment": {"head": {"item": "it-head"}},
            },
        }
        info = {
            "item_tags": {("head", "item"): "tagHead"},
            "affix_tags": {}, "skill_tags": {}, "granted_skills": {},
            "mastery_skills": {
                "mastery-01": (50, "tagClass01SkillName00A"),
                "mastery-02": (50, "tagClass02SkillName00A"),
            },
            "relic_bonus": None, "unresolved": [],
        }
        maps = {"allItems": {"it-head": {"armorPhysical": 12.0}},
                "prefixes": {}, "suffixes": {}}
        candidate_sets = {
            "missing": [],
            "ambiguous": [
                {"path": "records/a.dbr", "fields": {"armorPhysical": [12.0]}},
                {"path": "records/b.dbr", "fields": {"armorPhysical": [12.0]}},
            ],
        }
        with tempfile.TemporaryDirectory() as directory:
            out_dir = Path(directory) / "fixtures"
            out_dir.mkdir()
            previous = out_dir / "sample.json"
            previous.write_text("previous\n")
            for label, candidates in candidate_sets.items():
                with self.subTest(label=label):
                    _, _, unresolved = convert.build_spec(
                        "sample", build, info, maps, {"tagHead": candidates}
                    )
                    self.assertEqual(unresolved[0]["field"], "data.equipment.head.item")
                    self.assertEqual(unresolved[0]["source_id"], "it-head")
                    with self.assertRaises(convert.UnsupportedConversionError):
                        convert.publish_specs(
                            {"sample": ({}, [], unresolved)}, str(out_dir), "unused"
                        )
                    self.assertEqual(previous.read_text(), "previous\n")
                    self.assertEqual(sorted(p.name for p in out_dir.glob("*.json")),
                                     ["sample.json"])

            lookup_info = dict(info)
            lookup_info["item_tags"] = {}
            lookup_info["unresolved"] = [{
                "field": "data.equipment.head.item", "source_id": "it-head",
                "reason": "ID is absent from the pinned item lookup",
            }]
            _, _, unresolved = convert.build_spec(
                "sample", build, lookup_info, maps, {}
            )
            self.assertEqual(unresolved[0]["source_id"], "it-head")
            with self.assertRaises(convert.UnsupportedConversionError):
                convert.publish_specs({"sample": ({}, [], unresolved)}, str(out_dir), "unused")
            self.assertEqual(previous.read_text(), "previous\n")

    def test_canonical_validation_failure_publishes_no_spec_and_preserves_existing(self):
        with tempfile.TemporaryDirectory() as directory:
            out_dir = Path(directory) / "fixtures"
            out_dir.mkdir()
            previous = out_dir / "sample.json"
            previous.write_text("previous\n")
            original_run = convert.subprocess.run

            def reject(args, capture_output, text):
                return convert.subprocess.CompletedProcess(
                    args, 1, stdout="", stderr="Error: invalid build"
                )

            convert.subprocess.run = reject
            try:
                with self.assertRaisesRegex(
                    convert.UnsupportedConversionError, "canonical build validation rejected"
                ):
                    convert.publish_specs(
                        {"sample": ({"level": 100}, [], [])}, str(out_dir), "gdmm"
                    )
            finally:
                convert.subprocess.run = original_run
            self.assertEqual(previous.read_text(), "previous\n")
            self.assertEqual(sorted(p.name for p in out_dir.glob("*.json")),
                             ["sample.json"])
            self.assertEqual(list(out_dir.glob(".gt-builds-stage-*")), [])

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
            "devotionButtons": {},
        }
        error = convert.UnsupportedConversionError("synthetic rejected")
        with tempfile.TemporaryDirectory() as directory:
            status = Path(directory) / "conversion-rejected.json"
            convert.write_rejection_report(
                status, {"synthetic": build}, maps, error
            )
            self.assertTrue(status.exists())
            self.assertFalse((Path(directory) / "synthetic.json").exists())

    def test_final_map_preserves_source_slots_and_does_not_guess_main_skill(self):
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
            "mastery_skills": {
                "mastery-02": (50, "tagClass02SkillName00A"),
                "mastery-01": (50, "tagClass01SkillName00A"),
            },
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
        self.assertNotIn("main_skill", result)
        self.assertEqual(result["gear"], {
            "Main Hand": {"item": weapon},
            "Off Hand": {"item": weapon},
        })


if __name__ == "__main__":
    unittest.main()
