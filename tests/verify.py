"""Compare bundled and checked pages, type-check fresh packages and exercise both databases."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

TESTS = Path(__file__).resolve().parent
ROOT = TESTS.parent
CONFIG = ROOT / "pyproject.toml"
BINARY = ROOT / "target/debug/smithplates-sql-python"


def generate(model: Path, config: dict[str, object], output: Path) -> dict[str, str]:
    settings = output.parent / "settings.json"
    settings.write_text(json.dumps(config))
    result = subprocess.run(
        [BINARY, "--settings", settings, "--output", output],
        input=model.read_bytes(),
        capture_output=True,
        env={**os.environ, "SMITHY_ROOT_DIR": str(ROOT)},
    )
    if result.returncode or result.stdout or result.stderr:
        raise AssertionError((model.name, result.returncode, result.stdout, result.stderr))
    return {
        path.relative_to(output).as_posix(): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in output.rglob("*")
        if path.is_file()
    }


def check_package(output: Path, dialect: str) -> None:
    src = output / "src"
    tests = output / "test"
    for test in (TESTS / "python" / output.name).glob("test_*.py"):
        shutil.copy(test, tests)
    # Without a testable lifecycle, conftest.py still imports testcontainers.
    stubs = list(tests.rglob("postgres/stubs")) or [ROOT / "resources/python/src/db/postgres/stubs"]
    # Different projections can define unrelated modules with the same name.
    env = {
        **os.environ,
        "PYTHONPATH": str(src),
        "MYPYPATH": os.pathsep.join(map(str, [src, *stubs])),
        "MYPY_CACHE_DIR": str(output.parent / "mypy"),
        "SMITHPLATES_BIN": str(BINARY),
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONOPTIMIZE": "0",
    }
    subprocess.run(
        [sys.executable, "-m", "mypy", "--explicit-package-bases", "--config-file", CONFIG, src, tests],
        cwd=output,
        env=env,
        check=True,
    )
    if not any(tests.rglob("test_*.py")):
        return
    markers = "integration" if dialect == "both" else f"integration and {dialect}"
    subprocess.run(
        [
            sys.executable,
            "-m",
            "pytest",
            "-q",
            "-c",
            CONFIG,
            "-p",
            "no:cacheprovider",
            "--import-mode=importlib",
            "--strict-markers",
            "-m",
            markers,
            tests,
        ],
        cwd=output,
        env=env,
        check=True,
    )


def check_files(case: str, files: dict[str, str], expected: dict[str, str]) -> None:
    if files.keys() != expected.keys():
        raise AssertionError((case, files.keys() ^ expected.keys()))
    for path, digest in expected.items():
        if files[path] != digest:
            raise AssertionError((case, path, files[path], digest))


def verify(root: Path, dialect: str) -> None:
    cases = json.loads((TESTS / "expected.json").read_text())
    if len(cases) != 27:
        raise AssertionError("expected 27 SQL fixtures")
    # Also exercise both signal types under a custom import root.
    cases["telemetry"] = None
    for name, expected in cases.items():
        print(name, flush=True)
        config = json.loads((TESTS / "settings.json").read_text())
        python = config["python"]
        model = TESTS / "models" / f"{name}.json"
        if name.startswith("sql-additional-templates-"):
            model = TESTS / "models/sql-derive-insert-only.json"
            python["enableExternalTemplates"] = True
            python["sql"]["additionalTemplatesDirectory"] = f"templates/external/{name}"
        elif name == "sql-migration-engine":
            python["sql"]["migrationEngine"] = {"enabled": True}
        elif name == "telemetry":
            model = TESTS / "models/sql-enums.json"
            python["openTelemetry"] = {"enabled": True}
            python["sql"]["rootNamespace"] = "instrumented"
            python["sql"]["outputs"][0]["sourceOutputDir"] = "src/instrumented"

        output = root / name
        files = generate(model, config, output)
        if expected is not None:
            check_files(name, files, expected)
        python.update(enableExternalTemplates=True, templateSourcesDirectory="templates")
        checked = root / f"{name}-checked"
        check_files(checked.name, generate(model, config, checked), files)
        check_package(output, dialect)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dialect", choices=["sqlite", "postgres", "both"], default="both")
    with tempfile.TemporaryDirectory() as scratch:
        verify(Path(scratch), parser.parse_args().dialect)
