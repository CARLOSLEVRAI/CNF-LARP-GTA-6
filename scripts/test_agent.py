"""Regression tests for the local validation tools using generated inputs."""

import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent


class Workflows(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def invoke(self, script, *args):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPTS / script), *map(str, args)],
            capture_output=True, text=True,
        )

    def test_frame_time_window_excludes_warmup_and_end(self):
        source = self.root / "capture.csv"
        output = self.root / "report.json"
        source.write_text(
            "os,gpu\nLinux,Example GPU\nfps,frametime,elapsed\n"
            "10,100,500000000\n50,20,1000000000\n100,10,1500000000\n10,100,2000000000\n",
            encoding="utf-8",
        )
        result = self.invoke("agent.py", "frame-times", source, output, "--start", 1, "--duration", 1)
        self.assertEqual(result.returncode, 0, result.stderr)
        report = json.loads(output.read_text())
        self.assertEqual(report["frames"], 2)
        self.assertAlmostEqual(report["average_fps"], 1000 / 15)
        self.assertEqual(report["one_percent_low_fps"], 50)
        self.assertEqual(report["p99_ms"], 20)
        incomplete = self.root / "incomplete.json"
        result = self.invoke(
            "agent.py", "frame-times", source, incomplete, "--start", 1, "--duration", 2,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(incomplete.exists())

    @unittest.skipUnless(importlib.util.find_spec("PIL"), "install Pillow for PNG comparisons")
    def test_frame_comparison_detects_pixel_and_missing_frame(self):
        from PIL import Image

        before = self.root / "before"
        after = self.root / "after"
        strict = self.root / "strict"
        before.mkdir()
        after.mkdir()
        frame = Image.new("RGBA", (2, 2), (30, 60, 90, 255))
        frame.save(before / "frame.png")
        frame.save(before / "extra.png")
        frame.putpixel((0, 0), (31, 60, 90, 255))
        frame.save(after / "frame.png")
        result = self.invoke("compare_frames.py", before, after, strict)
        self.assertEqual(result.returncode, 1, result.stderr)
        report = json.loads((strict / "frames.json").read_text())
        self.assertEqual(report["failed_frames"], 2)
        self.assertEqual(report["frames"][0]["status"], "missing-candidate")
        changed = report["frames"][1]
        self.assertEqual(changed["changed_fraction"], 0.25)
        self.assertEqual(changed["mean_absolute_channel_error"], 0.0625)
        self.assertTrue((strict / changed["strip"]).is_file())

        (before / "extra.png").unlink()
        result = self.invoke(
            "compare_frames.py", before, after, self.root / "tolerant", "--channel-tolerance", 1,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_runtime_output_policy_follows_symlinks(self):
        from agent import external_path

        protected = self.root / "protected"
        protected.mkdir()
        (protected / ".larp-root").touch()
        with self.assertRaisesRegex(ValueError, "outside the source tree"):
            external_path(protected / "output")
        alias = self.root / "alias"
        try:
            alias.symlink_to(protected, target_is_directory=True)
        except OSError:
            self.skipTest("symlinks are unavailable for this user")
        with self.assertRaisesRegex(ValueError, "outside the source tree"):
            external_path(alias / "output")
