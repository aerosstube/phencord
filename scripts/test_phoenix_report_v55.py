#!/usr/bin/env python3
"""Unit tests for schema v55 field validation in scripts/check-phoenix-report.py."""

from __future__ import annotations

import copy
import unittest

from test_check_phoenix_report import (
    PINS_PATH,
    cpr,
    make_report,
)


class SchemaV55Tests(unittest.TestCase):
    def _validate(self, report: dict, target: str) -> list[str]:
        return cpr.validate_report(report, target, cpr.load_expect(PINS_PATH, target))[0]

    def test_v55_requires_valid_keep_boxes_patch(self) -> None:
        v54 = make_report("macho", "arm64", schema=54)
        del v54["gpui"]["Ok"]["ui_tap"]["keep_boxes_patch"]
        del v54["gpui"]["Ok"]["img_file_kind"]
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

    def test_v55_requires_img_file_kind_except_linux_arm64(self) -> None:
        v54 = make_report("macho", "arm64", schema=54)
        v54["gpui"]["Ok"]["img_file_kind"] = None
        self.assertEqual(self._validate(v54, "osx-arm64"), [])

        for target, fmt, arch in (
            ("osx-arm64", "macho", "arm64"),
            ("win-x64", "pe", "x64"),
            ("linux-x64", "elf", "x64"),
        ):
            rep = make_report(fmt, arch, schema=55)
            for valid_kind in (0, 1, 3):
                ok = copy.deepcopy(rep)
                ok["gpui"]["Ok"]["img_file_kind"] = valid_kind
                self.assertEqual(self._validate(ok, target), [], f"{target} kind={valid_kind}")
            for bad_kind in (None, -1, True, "1"):
                bad = copy.deepcopy(rep)
                bad["gpui"]["Ok"]["img_file_kind"] = bad_kind
                self.assertTrue(self._validate(bad, target), f"{target} bad={bad_kind!r}")

        linuxa = make_report("elf", "arm64", schema=55)
        linuxa["gpui"]["Ok"]["img_file_kind"] = None
        self.assertEqual(self._validate(linuxa, "linux-arm64"), [])
        linuxa_bad = copy.deepcopy(linuxa)
        linuxa_bad["gpui"]["Ok"]["img_file_kind"] = -1
        self.assertTrue(self._validate(linuxa_bad, "linux-arm64"))

    def test_v55_requires_positive_host_state_drop_rva(self) -> None:
        v54 = make_report("macho", "arm64", schema=54)
        del v54["settings"]["Ok"]["host_state_drop_rva"]
        self.assertEqual(self._validate(v54, "osx-arm64"), [])

        for target, fmt, arch in (
            ("osx-arm64", "macho", "arm64"),
            ("win-x64", "pe", "x64"),
            ("linux-x64", "elf", "x64"),
        ):
            rep = make_report(fmt, arch, schema=55)
            for bad_rva in (None, 0, -1, True, "0x100"):
                bad = copy.deepcopy(rep)
                bad["settings"]["Ok"]["host_state_drop_rva"] = bad_rva
                self.assertTrue(self._validate(bad, target), f"{target} bad={bad_rva!r}")


if __name__ == "__main__":
    unittest.main()
