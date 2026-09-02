#!/usr/bin/env python3
"""Check the machine-readable schema emitted by the M26 study prototype."""

import argparse
import json
from pathlib import Path


REQUIRED_RECORD_KEYS = {
    "problem",
    "mode",
    "data_fingerprint",
    "owner_spec",
    "domain_sizes",
    "start_gates",
    "start",
    "selector",
    "seed",
    "iterations",
    "accepted",
    "rejected",
    "initial",
    "final",
    "best",
    "frontier_hashes",
    "frontier_cells",
    "kernel",
    "operators",
    "timing_ms",
    "work",
    "outcome_work",
    "telemetry",
    "accounting",
}
REQUIRED_KERNEL_KEYS = {
    "attempts",
    "repaired",
    "distinct",
    "duplicates",
    "accepted",
    "improving",
    "new_best",
    "statuses",
    "requested_scopes",
    "changed_scopes",
    "stage_traces",
}
REQUIRED_ACCOUNTING_KEYS = {
    "kernel_pre_finalization_full_evaluator_requests",
    "kernel_evaluation_reuses",
    "definition",
}
REQUIRED_SCHEDULE_KEYS = {
    "kind",
    "scope",
    "selector",
    "kernel_only",
    "required_kernel_attempts",
    "observed_kernel_attempts",
    "quota_met",
    "deadline_seconds",
    "legacy_evaluator_budget",
}


def check(path: Path) -> None:
    records = json.loads(path.read_text())
    assert isinstance(records, list) and records, "output must be a non-empty record list"

    scheduled = 0
    for index, record in enumerate(records):
        prefix = f"record {index}"
        assert isinstance(record, dict), f"{prefix}: must be an object"
        missing = REQUIRED_RECORD_KEYS - record.keys()
        assert not missing, f"{prefix}: missing keys {sorted(missing)}"

        kernel = record["kernel"]
        assert isinstance(kernel, dict), f"{prefix}: kernel must be an object"
        missing = REQUIRED_KERNEL_KEYS - kernel.keys()
        assert not missing, f"{prefix}: kernel missing keys {sorted(missing)}"

        accounting = record["accounting"]
        assert isinstance(accounting, dict), f"{prefix}: accounting must be an object"
        missing = REQUIRED_ACCOUNTING_KEYS - accounting.keys()
        assert not missing, f"{prefix}: accounting missing keys {sorted(missing)}"
        assert (
            accounting["definition"]
            == "kernel operator evaluated count before finalization; not KernelRepairStats.evaluated"
        ), f"{prefix}: unexpected accounting definition"

        mode = record["mode"]
        if mode.startswith("scheduled_"):
            scheduled += 1
            schedule = record.get("schedule")
            assert isinstance(schedule, dict), f"{prefix}: scheduled record has no schedule"
            missing = REQUIRED_SCHEDULE_KEYS - schedule.keys()
            assert not missing, f"{prefix}: schedule missing keys {sorted(missing)}"
            assert schedule["kind"] == "fixed_compatible_gear_scope", f"{prefix}: wrong schedule kind"
            assert schedule["selector"] == "RoundRobin", f"{prefix}: wrong scheduled selector"
            assert schedule["kernel_only"] is True, f"{prefix}: schedule must be kernel-only"
            assert isinstance(schedule["scope"], str), f"{prefix}: scope must be normalized text"
            assert " " not in schedule["scope"], f"{prefix}: scope contains spaces"
            assert schedule["observed_kernel_attempts"] == kernel["attempts"], (
                f"{prefix}: schedule/kernel attempt counts disagree"
            )
            assert schedule["quota_met"] == (
                schedule["observed_kernel_attempts"] >= schedule["required_kernel_attempts"]
            ), f"{prefix}: quota flag is inconsistent"
            expected_requests = {
                "MainHand+OffHand": 22_912,
                "Head+Shoulders+Chest+Hands": 27_584,
            }.get(schedule["scope"])
            assert accounting["kernel_pre_finalization_full_evaluator_requests"] == expected_requests, (
                f"{prefix}: scheduled accounting differs from the accepted fixture"
            )
        else:
            assert "schedule" not in record, f"{prefix}: natural record has a schedule"
            assert accounting["kernel_pre_finalization_full_evaluator_requests"] in {0, 993}, (
                f"{prefix}: natural accounting differs from the accepted fixture"
            )

        assert accounting["kernel_pre_finalization_full_evaluator_requests"] == record["work"][
            "full_evaluator_requests"
        ], f"{prefix}: accounting does not match categorized work"

    assert scheduled > 0, "output has no scheduled control records"


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    check(args.output)
    print(f"validated {args.output}")


if __name__ == "__main__":
    main()
