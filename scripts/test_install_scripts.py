import hashlib
import os
import subprocess
import tarfile
import tempfile
import time
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
ASSET = "phencord-linux-x86_64.tar.gz"

# Stand in for the programs install.sh asks. curl finds the files in $RELEASE.
UNAME = '[ "$1" = -s ] && echo Linux || echo x86_64'
CURL = """
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift ;;
    https://*) url="$1" ;;
  esac
  shift
done
cp "$RELEASE/${url##*/}" "$out"
"""
WINDOW_WORKS = "echo 'libgtk-3.so.0 => /usr/lib/libgtk-3.so.0'"
LIBRARY_MISSING = "echo 'libwebkit2gtk-4.1.so.0 => not found'"
LDD_FAILS = "echo 'not a dynamic executable' >&2; exit 1"


def program(path, text):
    path.write_text(f"#!/bin/sh\n{text}\n", encoding="utf-8")
    path.chmod(0o755)


@unittest.skipIf(os.name == "nt", "install.sh is for macOS and Linux")
class InstallShTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        self.home = root / "home of ann"
        self.bin = root / "bin"
        self.release = root / "release"
        for made in (self.home, self.bin, self.release):
            made.mkdir()

        program(root / "phencord", 'echo "$@" >> "$HOME/called"')
        program(root / "phencord-installer", 'touch "$HOME/window"')
        (root / "libphencord.so").write_bytes(b"")
        with tarfile.open(self.release / ASSET, "w:gz") as archive:
            for name in ("phencord", "phencord-installer", "libphencord.so"):
                archive.add(root / name, name)
        digest = hashlib.sha256((self.release / ASSET).read_bytes()).hexdigest()
        (self.release / "checksums.sha256").write_text(f"{digest}  {ASSET}\n", encoding="utf-8")

        program(self.bin / "uname", UNAME)
        program(self.bin / "curl", CURL)
        self.env = {
            "PATH": f"{self.bin}:/usr/bin:/bin",
            "HOME": str(self.home),
            "TMPDIR": str(root),
            "RELEASE": str(self.release),
            "DISPLAY": ":0",
        }

    def install(self, ldd):
        program(self.bin / "ldd", ldd)
        done = subprocess.run(
            ["/bin/sh", str(SCRIPTS / "install.sh")], env=self.env, capture_output=True, text=True, timeout=60
        )
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout

    def called(self):
        return (self.home / "called").read_text(encoding="utf-8").split()

    def test_the_window_opens_where_it_can(self):
        self.assertIn("Opening Phencord Installer", self.install(WINDOW_WORKS))
        until = time.monotonic() + 10
        while not (self.home / "window").exists():
            self.assertLess(time.monotonic(), until, "the window did not open")
            time.sleep(0.05)

    def test_without_the_window_there_are_commands_that_work(self):
        for ldd in (LIBRARY_MISSING, LDD_FAILS):
            with self.subTest(ldd=ldd):
                (self.home / "called").unlink(missing_ok=True)
                said = self.install(ldd)
                self.assertNotIn("Opening", said)
                self.assertEqual(self.called(), ["init"])
                commands = [line for line in said.splitlines() if line.startswith("  ")]
                for command in commands:
                    subprocess.run(["/bin/sh", "-c", command], env=self.env, check=True, timeout=60)
                self.assertEqual(self.called(), ["init", "download-phoenix", "install", "run"])
        self.assertFalse((self.home / "window").exists())


class InstallPs1Tests(unittest.TestCase):
    def test_the_window_needs_somebody_who_sees_it(self):
        text = (SCRIPTS / "install.ps1").read_text(encoding="utf-8")
        before = text[: text.index("Start-Process -FilePath $Installer")].splitlines()
        condition = [line.strip() for line in before if line.strip().startswith("if (")][-1]
        for part in ('$env:PHENCORD_NO_OPEN -ne "1"', "[Environment]::UserInteractive", "Test-Path $Installer"):
            self.assertIn(part, condition)


if __name__ == "__main__":
    unittest.main()
