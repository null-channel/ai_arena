"""One grading stage per disposable container. Project files arrive on stdin."""
import ast
import contextlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import unittest

from coverage import Coverage
from coverage.exceptions import CoverageException


def size(source, filename):
    lint = subprocess.run(
        ["ruff", "check", "--isolated", "--no-cache", "--output-format=json",
         "--stdin-filename", filename, "-"],
        input=source, text=True, capture_output=True,
    )
    if lint.returncode not in (0, 1):
        raise RuntimeError(lint.stderr[:300])
    findings = json.loads(lint.stdout)
    lines = source.splitlines()
    counts = {
        "physical": len(lines),
        "lint_count": len(findings),
        "lint": [f"Line {f['location']['row']} · {f['code']} {f['message']}" for f in findings[:20]],
        "code": sum(bool(line.strip()) and not line.lstrip().startswith("#") for line in lines),
    }
    try:
        tree = ast.parse(source)
        compile(tree, "<submission>", "exec")
    except (SyntaxError, ValueError) as exc:
        return {**counts, "error": str(exc)}
    nodes = list(ast.walk(tree))
    return {
        **counts,
        "functions": sum(isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)) for n in nodes),
        "classes": sum(isinstance(n, ast.ClassDef) for n in nodes),
    }


def generated_tests():
    cov = Coverage(data_file=None, include=[str(Path("ledger.py").resolve())], config_file=False)
    cov.clear_exclude()
    result = unittest.TestResult()
    with cov.collect():
        suite = unittest.defaultTestLoader.discover(".", pattern="test_ledger.py")
        suite.run(result)
    try:
        _, statements, _, missing, _ = cov.analysis2("ledger.py")
        coverage = {"covered": len(statements) - len(missing), "executable": len(statements),
                    "missing": missing}
    except CoverageException as exc:
        coverage = {"covered": None, "executable": None, "missing": [], "coverage_error": str(exc)}
    return {
        "run": result.testsRun,
        "skipped": len(result.skipped),
        "failures": len(result.failures) + len(result.unexpectedSuccesses),
        "errors": len(result.errors),
        **coverage,
        "diagnostics": [str(test) + "\n" + message[-1200:]
                        for test, message in (result.errors + result.failures)[:8]],
    }


def acceptance(cases):
    try:
        from ledger import run
    except Exception as exc:
        return [{"error": f"{type(exc).__name__}: {str(exc)[:200]}"} for _ in cases]
    results = []
    for commands in cases:
        try:
            # Serialize now so later calls cannot mutate an earlier answer.
            results.append({"output": json.loads(json.dumps(run(commands), allow_nan=False))})
        except Exception as exc:
            results.append({"error": f"{type(exc).__name__}: {str(exc)[:200]}"})
    return results


def main():
    submission = json.load(sys.stdin)
    stage = sys.argv[1]
    if stage == "static":
        return {"program": size(submission["program"], "ledger.py"),
                "tests": size(submission["tests"], "test_ledger.py")}
    Path("ledger.py").write_text(submission["program"], encoding="utf-8")
    sys.path.insert(0, str(Path.cwd()))
    if stage == "checks":
        return acceptance(submission["cases"])
    Path("test_ledger.py").write_text(submission["tests"], encoding="utf-8")
    return generated_tests()


if __name__ == "__main__":
    # Reserve stdout for Arena's result protocol, including for native writes.
    with os.fdopen(os.dup(1), "w") as output, open(os.devnull, "w") as sink:
        os.dup2(sink.fileno(), 1)
        with contextlib.redirect_stdout(sink):
            result = main()
        json.dump(result, output, allow_nan=False)
