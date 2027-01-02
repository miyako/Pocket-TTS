import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
STARTERS = ROOT / "cli-starters"


def json_line(value):
    return (json.dumps(value, ensure_ascii=False, separators=(",", ":")) + "\n").encode("utf-8")


class ContractTests:
    @classmethod
    def setUpClass(cls):
        selected = os.environ.get("TEST_CLI_LANGUAGE")
        if selected not in (None, "none", "go", "rust", "cpp"):
            raise RuntimeError("TEST_CLI_LANGUAGE must be none, go, rust, or cpp")
        if selected == "none":
            raise unittest.SkipTest("CLI toolchains disabled by TEST_CLI_LANGUAGE=none")
        if selected is not None and selected != cls.language:
            raise unittest.SkipTest("TEST_CLI_LANGUAGE selects " + selected)

        config_path = ROOT / "template.json"
        config = json.loads(config_path.read_text(encoding="utf-8")) if config_path.exists() else {}
        initialized = config.get("initialized", False) or (ROOT / "cli").is_dir()
        if initialized:
            configured = config.get("language")
            if configured not in ("go", "rust", "cpp"):
                raise RuntimeError("initialized template.json must configure a CLI language")
            if configured != cls.language:
                if selected is not None:
                    raise RuntimeError(
                        "TEST_CLI_LANGUAGE selects " + selected
                        + " but template.json configures " + configured
                    )
                raise unittest.SkipTest("initialized template selects " + configured)
            original = ROOT / "cli"
            executable_name = config["cli"]
        else:
            original = STARTERS / cls.language
            executable_name = "component-cli"
        if not original.is_dir():
            raise RuntimeError("missing CLI source directory: " + str(original))

        def unavailable(message):
            if selected is not None:
                raise RuntimeError("selected " + cls.language + " toolchain unavailable: " + message)
            raise unittest.SkipTest("unavailable toolchain: " + message)

        missing = [tool for tool in cls.tools if shutil.which(tool) is None]
        if missing:
            unavailable(", ".join(missing))
        compiler = None
        if cls.language == "cpp" and os.name != "nt":
            compiler = next(
                (shutil.which(tool) for tool in ("c++", "g++", "clang++") if shutil.which(tool)),
                None,
            )
            if compiler is None:
                unavailable("C++17 compiler")
        scratch = tempfile.TemporaryDirectory(prefix=".cli-test path ", dir=Path(__file__).parent)
        cls.addClassCleanup(scratch.cleanup)
        root = Path(scratch.name)
        source = root / "source"
        shutil.copytree(original, source)
        environment = os.environ.copy()
        executable_name += ".exe" if os.name == "nt" else ""
        execution_directory = root / "executables with spaces"
        execution_directory.mkdir()
        cls.executable = execution_directory / executable_name
        if cls.language == "go":
            environment.pop("GOOS", None)
            environment.pop("GOARCH", None)
            environment["CGO_ENABLED"] = "0"
            environment.update(
                GOCACHE=str(root / "go-cache"),
                GOPATH=str(root / "go-path"),
                GOTOOLCHAIN="local",
                GOPROXY="off",
                GOSUMDB="off",
            )
            commands = [["go", "build", "-o", str(cls.executable), "."]]
        elif cls.language == "rust":
            environment.pop("CARGO_BUILD_TARGET", None)
            environment["CARGO_TARGET_DIR"] = str(root / "target")
            built_executable = root / "target" / "release" / executable_name
            commands = [["cargo", "build", "--release", "--locked"]]
        else:
            build = root / "build"
            built_executable = build / executable_name
            commands = [
                ["cmake", "-S", str(source), "-B", str(build),
                 "-DCMAKE_BUILD_TYPE=Release",
                 *([] if os.name == "nt" else ["-DCMAKE_CXX_COMPILER=" + compiler]),
                 *(["-A", "x64"] if os.name == "nt" else [])],
                ["cmake", "--build", str(build), "--config", "Release"],
            ]
        for command in commands:
            # A cold release build can take several minutes on hosted runners.
            result = subprocess.run(
                command, cwd=source, env=environment, capture_output=True, timeout=900
            )
            if result.returncode:
                raise RuntimeError(
                    "build failed: " + repr(command) + "\n"
                    + result.stdout.decode("utf-8", errors="replace")
                    + result.stderr.decode("utf-8", errors="replace")
                )
        if cls.language == "cpp" and not built_executable.exists():
            built_executable = build / "Release" / executable_name
        if cls.language != "go":
            shutil.copy2(built_executable, cls.executable)

    def run_cli(self, arguments):
        return subprocess.run(
            [os.fspath(self.executable), *arguments], capture_output=True, timeout=30
        )

    def assert_result(self, arguments, status, stdout, stderr):
        result = self.run_cli(arguments)
        self.assertEqual(result.returncode, status)
        self.assertEqual(result.stdout, stdout)
        self.assertEqual(result.stderr, stderr)

    def parse_stream(self, stream):
        self.assertTrue(stream.endswith(b"\n"), stream)
        return json.loads(stream.decode("utf-8"))

    def test_version(self):
        self.assert_result(
            ["--version"], 0, b'{"protocol":1,"version":"21.0.2"}\n', b""
        )

    def test_dry_run_synthesis(self):
        result = self.run_cli(
            ["synthesize", "--text", "Contract dry run.", "--output-mode", "device", "--dry-run"]
        )
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, b"")
        payload = self.parse_stream(result.stdout)
        self.assertEqual(payload["protocol"], 1)
        self.assertIs(payload["dry_run"], True)
        job = payload["job"]
        self.assertRegex(job["job_id"], r"^job-[0-9]+$")
        self.assertEqual(job["text"], "Contract dry run.")
        self.assertEqual(job["model"], "english")
        self.assertEqual(job["language_code"], "en")
        self.assertEqual(job["quantization"], "f32")
        self.assertEqual(job["allow_clone"], False)
        self.assertEqual(job["mode"], "device")
        self.assertEqual(job["partial_file_policy"], "delete")
        self.assertEqual(
            job["sampling"],
            {
                "temperature": None,
                "steps": None,
                "noise_clamp": None,
                "eos_threshold": None,
                "frames_after_eos": None,
                "seed": None,
            },
        )

    def test_text_round_trip(self):
        texts = [
            "two words",
            "quote \" and \\ slash",
            "line\nbreak and tab\there",
            "日本語 café 😀",
            "$(echo not-executed); `echo nope`; & % !",
            " leading and trailing ",
        ]
        for text in texts:
            with self.subTest(text=text):
                result = self.run_cli(
                    ["synthesize", "--text", text, "--output-mode", "device", "--dry-run"]
                )
                self.assertEqual(result.returncode, 0)
                self.assertEqual(result.stderr, b"")
                payload = self.parse_stream(result.stdout)
                self.assertEqual(payload["job"]["text"], text)

    def test_catalog(self):
        result = self.run_cli(["voices", "--catalog-only", "--model", "english"])
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, b"")
        payload = self.parse_stream(result.stdout)
        self.assertEqual(payload["protocol"], 1)
        self.assertEqual(payload["model"], "english")
        self.assertEqual(payload["language"], "en")
        self.assertEqual(payload["default_voice"], "alba")
        voices = payload["voices"]
        self.assertIsInstance(voices, list)
        self.assertTrue(voices)
        for voice in voices:
            self.assertIsInstance(voice["name"], str)
            self.assertTrue(voice["name"])
            self.assertEqual(voice["model"], "english")
            self.assertEqual(voice["language"], "en")
            self.assertIsInstance(voice["cached"], bool)

    def test_feature_failure(self):
        self.assert_result(
            ["synthesize", "--request", "ignored.json", "--text", "Hello"],
            2,
            b"",
            json_line(
                {
                    "protocol": 1,
                    "error": {
                        "code": "invalid_argument",
                        "message": "--request cannot be combined with synthesis convenience flags",
                        "details": {},
                    },
                }
            ),
        )

    def test_play_missing_file(self):
        missing = Path(tempfile.gettempdir()) / "pocket-tts-cli-missing-playback.wav"
        result = self.run_cli(["play", "--file", os.fspath(missing)])
        self.assertEqual(result.returncode, 2)
        self.assertEqual(result.stdout, b"")
        self.assertEqual(result.stderr.count(b"\n"), 1)
        payload = json.loads(result.stderr.decode("utf-8"))
        self.assertEqual(payload["protocol"], 1)
        self.assertEqual(payload["error"]["code"], "invalid_argument")
        self.assertEqual(payload["error"]["details"]["field"], "file")


class GoCLI(ContractTests, unittest.TestCase):
    language = "go"
    tools = ("go",)


class RustCLI(ContractTests, unittest.TestCase):
    language = "rust"
    tools = ("cargo", "rustc")


class CppCLI(ContractTests, unittest.TestCase):
    language = "cpp"
    tools = ("cmake",)


if __name__ == "__main__":
    unittest.main()
