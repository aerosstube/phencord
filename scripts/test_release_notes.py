import unittest

import release_notes as rn

LOG = """a1b2c3d feat(show-hidden-channels): list hidden channels in their place
b2c3d4e fix: keep the window open
c3d4e5f perf(host)!: start plugins later
d4e5f6a test(host): do not blame the watcher for a slow disk
e5f6a7b Update the picture
"""
FILES = [name for _, name in rn.INSTALLERS] + ["phencord-windows-x86_64.zip", "checksums.sha256"]


def notes(**changes):
    given = {
        "tag": "v0.3.6",
        "channel": "beta",
        "previous": "v0.3.5",
        "commits": rn.parse_commits(LOG),
        "files": FILES,
        "phoenix": "2.0.102043",
        "commit": "41d720aa1b2c3d4e5f",
    }
    return rn.release_notes(**{**given, **changes})


class ReleaseNotesTests(unittest.TestCase):
    def test_every_installer_is_a_link_above_the_changes(self):
        text = notes()
        for _, name in rn.INSTALLERS:
            link = f"[{name}](https://github.com/aerosstube/phencord/releases/download/v0.3.6/{name})"
            self.assertLess(text.index(link), text.index("## New"))

    def test_windows_for_usual_computers_comes_first(self):
        rows = [line for line in notes().splitlines() if line.startswith("| ") and "](" in line]
        self.assertIn("PhencordInstaller-windows-x86_64.exe", rows[0])

    def test_a_file_that_was_not_built_is_not_offered(self):
        text = notes(files=[name for name in FILES if "linux-aarch64" not in name])
        self.assertNotIn("linux-aarch64", text)

    def test_changes_are_sorted_by_kind(self):
        text = notes()
        new, faster, fixed, other = (text.index(t) for t in ("## New", "## Faster", "## Fixed", "Other changes (2)"))
        self.assertTrue(new < faster < fixed < other)
        self.assertIn("- **show-hidden-channels** list hidden channels in their place (`a1b2c3d`)", text[new:faster])
        self.assertIn("- **host** start plugins later (`c3d4e5f`)", text[faster:fixed])
        self.assertIn("- keep the window open (`b2c3d4e`)", text[fixed:other])
        self.assertIn("- **host** do not blame the watcher for a slow disk (`d4e5f6a`)", text[other:])
        self.assertIn("- Update the picture (`e5f6a7b`)", text[other:])

    def test_other_files_are_folded_below_the_changes(self):
        text = notes()
        self.assertLess(text.index("## Fixed"), text.index("releases/download/v0.3.6/checksums.sha256"))
        self.assertEqual(text.count("<details>"), text.count("</details>"))

    def test_the_first_release_has_nothing_to_compare_with(self):
        self.assertIn("compare/v0.3.5...v0.3.6", notes())
        self.assertNotIn("compare/", notes(previous=""))

    def test_a_nightly_sends_people_to_the_latest_release(self):
        text = notes(tag="v0.3.6-nightly.20261224.9", channel="nightly", built="2026-12-24")
        self.assertTrue(text.startswith("A test build of `main`."))
        self.assertIn("/releases/latest)", text.splitlines()[0])
        self.assertIn("PHENCORD_CHANNEL=nightly sh", text)
        self.assertIn("built 2026-12-24 UTC", text)
        self.assertNotIn("/releases/latest)", notes())

    def test_a_release_without_commits_says_so(self):
        self.assertIn("No changes in the code", notes(commits=[]))


if __name__ == "__main__":
    unittest.main()
