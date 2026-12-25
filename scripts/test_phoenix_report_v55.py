#!/usr/bin/env python3
"""Unit tests for schema v55 keep_boxes_patch validation in scripts/check-phoenix-report.py."""

from __future__ import annotations

import copy
import unittest

from test_check_phoenix_report import (
    PINS_PATH,
    cpr,
    make_report,
)


class SchemaV55KeepBoxesTests(unittest.TestCase):
    def _validate(self, report: dict, target: str) -> list[str]:
        return cpr.validate_report(report, target, cpr.load_expect(PINS_PATH, target))[0]

    def test_v55_requires_valid_keep_boxes_patch(self) -> None:
        v54 = make_report("macho", "arm64", schema=54)
        del v54["gpui"]["Ok"]["ui_tap"]["keep_boxes_patch"]
        self.assertEqual(self._validate(v54, "osx-arm64"), [])

        for target, fmt, arch in (
            ("osx-arm64", "macho", "arm64"),
            ("win-x64", "pe", "x64"),
            ("linux-x64", "elf", "x64"),
        ):
            rep = make_report(fmt, arch, schema=55)
            self.assertEqual(self._validate(rep, target), [], f"base v55 {target}")
            for bad_patch in (
                None,
                {"rva": 0, "orig_bytes": [1], "patch_bytes": [2]},
                {"rva": 100, "orig_bytes": [1], "patch_bytes": [1]},
                {"rva": 100, "orig_bytes": [1], "patch_bytes": [1, 2]},
            ):
                bad = copy.deepcopy(rep)
                bad["gpui"]["Ok"]["ui_tap"]["keep_boxes_patch"] = bad_patch
                self.assertTrue(self._validate(bad, target), f"{target} bad={bad_patch!r}")


if __name__ == "__main__":
    unittest.main()
