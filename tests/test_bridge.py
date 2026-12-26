"""Exercise packaging with fake tool output; never compile or sign real code."""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest

SCRIPT = pathlib.Path(__file__).resolve().parents[1] / "scripts/build-bridge.sh"


class BridgePackagingTests(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory(prefix="wallet-bridge-packaging-")
        self.addCleanup(folder.cleanup)
        self.root = pathlib.Path(folder.name)
        (self.root / "scripts").mkdir()
        shutil.copyfile(SCRIPT, self.root / "scripts/build-bridge.sh")
        self.output = self.root / "node/dist/keylet.node"
        self.output.parent.mkdir(parents=True)
        tools = self.root / "tools"
        tools.mkdir()
        stub = f"#!{sys.executable}\n" + '''
import os, pathlib, sys
tool = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]

def fail_if_requested(step):
    if os.environ["FAIL_STEP"] == step:
        sys.exit(1)

if tool == "uname":
    print("Darwin")
elif tool == "cargo":
    fail_if_requested("cargo")
    target = args[args.index("--target") + 1]
    output = pathlib.Path(os.environ["CARGO_TARGET_DIR"]) / target / "release/libwallet_bridge.dylib"
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text(target + "\\n")
elif tool == "lipo":
    if args[0] == "-create":
        fail_if_requested("create")
        pathlib.Path(args[-1]).write_text("".join(pathlib.Path(p).read_text() for p in args[1:args.index("-output")]))
    else:
        assert len(args) == 3 and args[1] == "-verify_arch" and args[2] in ("arm64", "x86_64")
        fail_if_requested(f"verify {args[2]}")
        target = "aarch64" if args[2] == "arm64" else "x86_64"
        assert f"{target}-apple-darwin" in pathlib.Path(args[0]).read_text().splitlines()
elif tool == "codesign":
    fail_if_requested("codesign")
    assert args[:3] == ["--force", "--sign", "-"]
'''
        for name in ["uname", "cargo", "lipo", "codesign"]:
            path = tools / name
            path.write_text(stub)
            path.chmod(0o700)
        self.env = {**os.environ, "PATH": str(tools) + os.pathsep + os.environ["PATH"]}

    def pack(self, fail_step=""):
        self.output.write_text("previous addon")
        return subprocess.run(
            ["/bin/bash", str(self.root / "scripts/build-bridge.sh"), "--universal"],
            env={**self.env, "FAIL_STEP": fail_step}, capture_output=True, check=False,
        )

    def test_release_contains_both_architectures(self):
        result = self.pack()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertCountEqual(self.output.read_text().splitlines(), ["aarch64-apple-darwin", "x86_64-apple-darwin"])
        self.assertEqual(list(self.output.parent.glob(".bridge.*")), [])

    def test_failed_release_preserves_previous_addon(self):
        for step in ["cargo", "create", "verify arm64", "verify x86_64", "codesign"]:
            with self.subTest(step=step):
                result = self.pack(step)
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(self.output.read_text(), "previous addon")
                self.assertEqual(list(self.output.parent.glob(".bridge.*")), [])
