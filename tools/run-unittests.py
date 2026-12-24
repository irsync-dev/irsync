#!/usr/bin/env -S uv run --script
# /// script
# requires-python = "==3.15.*"
# ///
"""Runs a unittest suite on every core (#1078).

  run-unittests.py [-j N] [-v] -s DIR [-p PATTERN] [-t TOP]

Finds the tests as `python -m unittest discover` does, with the same -s, -p
and -t, and runs them in N worker processes, one per core by default.
Processes, not threads: some tests change the working directory. Each
test is a job of its own, except that a module with setUpModule or
tearDownModule, and a class with setUpClass or tearDownClass, stay whole
in one worker, so what they build is built once. A worker puts the
working directory and the environment back after each job.

It reports as unittest does: a mark per test (a line with -v), then each
failure and error, a count and OK or FAILED. It exits 0 when every test
passed or was skipped, 1 when one failed, and 5 when there were none, as
unittest does. It needs only the standard library, so it also runs as
`python3 tools/run-unittests.py`, in another project's environment.
"""
import argparse
import concurrent.futures
import multiprocessing
import os
import sys
import time
import unittest

# Set in each worker by start_worker.
_TESTS = {}


def walk(suite):
    """The tests of suite, in order."""
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from walk(item)
        else:
            yield item


def discover(start, pattern, top):
    return list(walk(unittest.TestLoader().discover(start, pattern, top)))


def overrides(cls, name):
    """Whether cls has its own fixture method name, not unittest's no-op."""
    own = getattr(cls, name, None)
    base = getattr(unittest.TestCase, name)
    return own is not None and getattr(own, "__func__", own) is not base.__func__


def job_key(test):
    """The tests with the same key run together, in one worker."""
    cls = type(test)
    module = sys.modules.get(cls.__module__)
    if module is not None and (hasattr(module, "setUpModule") or hasattr(module, "tearDownModule")):
        return cls.__module__
    if overrides(cls, "setUpClass") or overrides(cls, "tearDownClass"):
        return f"{cls.__module__}.{cls.__qualname__}"
    return test.id()


def jobs(tests):
    """The test ids grouped into jobs: whole fixtures first, then the rest
    in the order unittest would run them."""
    groups = {}
    for test in tests:
        groups.setdefault(job_key(test), []).append(test.id())
    return sorted(groups.values(), key=lambda ids: len(ids) == 1)


class Collect(unittest.TestResult):
    """Records each outcome as plain data the parent can print."""

    def __init__(self):
        super().__init__()
        self.records = []

    def _record(self, test, kind, text=""):
        self.records.append((kind, str(test), text))

    def addSuccess(self, test):
        super().addSuccess(test)
        self._record(test, "ok")

    def addFailure(self, test, err):
        super().addFailure(test, err)
        self._record(test, "FAIL", self.failures[-1][1])

    def addError(self, test, err):
        super().addError(test, err)
        self._record(test, "ERROR", self.errors[-1][1])

    def addSkip(self, test, reason):
        super().addSkip(test, reason)
        self._record(test, "skip", reason)

    def addExpectedFailure(self, test, err):
        super().addExpectedFailure(test, err)
        self._record(test, "expected failure")

    def addUnexpectedSuccess(self, test):
        super().addUnexpectedSuccess(test)
        self._record(test, "unexpected success")

    def addSubTest(self, test, subtest, err):
        super().addSubTest(test, subtest, err)
        if err is not None:
            failed = issubclass(err[0], test.failureException)
            kind, text = ("FAIL", self.failures[-1][1]) if failed else ("ERROR", self.errors[-1][1])
            self._record(subtest, kind, text)


def start_worker(start, pattern, top):
    for test in discover(start, pattern, top):
        _TESTS[test.id()] = test


def run_job(ids):
    """Runs one job in a worker; returns (tests run, records)."""
    cwd, env = os.getcwd(), dict(os.environ)
    result = Collect()
    began = time.perf_counter()
    try:
        unittest.TestSuite(_TESTS[i] for i in ids).run(result)
    finally:
        os.chdir(cwd)
        os.environ.clear()
        os.environ.update(env)
    return result.testsRun, result.records, time.perf_counter() - began, os.getpid()


MARKS = {"ok": ".", "FAIL": "F", "ERROR": "E", "skip": "s",
         "expected failure": "x", "unexpected success": "u"}


def main():
    parser = argparse.ArgumentParser(
        description="Runs a unittest suite on every core, as 'python -m unittest discover' would.")
    parser.add_argument("-s", "--start-directory", default=".", help="where to look for tests")
    parser.add_argument("-p", "--pattern", default="test*.py", help="the test files' names")
    parser.add_argument("-t", "--top-level-directory", default=None, help="the import root")
    parser.add_argument("-j", "--jobs", type=int, default=0,
                        help="worker processes (default: one per core)")
    parser.add_argument("-v", "--verbose", action="store_true", help="a line per test")
    parser.add_argument("--durations", type=int, default=0, metavar="N",
                        help="list the N slowest jobs")
    args = parser.parse_args()

    start = os.path.abspath(args.start_directory)
    top = args.top_level_directory and os.path.abspath(args.top_level_directory)
    began = time.perf_counter()
    work = jobs(discover(start, args.pattern, top))
    cores = getattr(os, "process_cpu_count", os.cpu_count)() or 1
    workers = max(1, min(args.jobs or cores, len(work) or 1))

    out = sys.stderr
    run = 0
    counts = dict.fromkeys(MARKS, 0)
    problems = []
    with concurrent.futures.ProcessPoolExecutor(
            workers, mp_context=multiprocessing.get_context("spawn"),
            initializer=start_worker, initargs=(start, args.pattern, top)) as pool:
        futures = {pool.submit(run_job, ids): ids for ids in work}
        timings = []
        try:
            for future in concurrent.futures.as_completed(futures):
                n, records, seconds, pid = future.result()
                timings.append((seconds, futures[future], time.perf_counter() - began, pid))
                run += n
                for kind, name, text in records:
                    counts[kind] += 1
                    if kind in ("FAIL", "ERROR"):
                        problems.append((kind, name, text))
                    if args.verbose:
                        shown = f"skipped {text!r}" if kind == "skip" else kind
                        out.write(f"{name} ... {shown}\n")
                    else:
                        out.write(MARKS[kind])
                    out.flush()
        except KeyboardInterrupt:
            pool.shutdown(wait=False, cancel_futures=True)
            raise
    took = time.perf_counter() - began

    if not args.verbose:
        out.write("\n")
    if args.durations:
        out.write("\nSlowest jobs:\n")
        for seconds, ids, _, _ in sorted(timings, key=lambda t: t[0], reverse=True)[:args.durations]:
            more = f" and {len(ids) - 1} more" if len(ids) > 1 else ""
            out.write(f"{seconds:8.3f}s {ids[0]}{more}\n")
    if os.environ.get("RUN_UNITTESTS_TRACE"):
        import json
        with open(os.environ["RUN_UNITTESTS_TRACE"], "w") as f:
            json.dump(timings, f)
    for kind, name, text in problems:
        out.write("=" * 70 + f"\n{kind}: {name}\n" + "-" * 70 + f"\n{text}\n")
    out.write("-" * 70 + f"\nRan {run} test{'s' if run != 1 else ''} in {took:.3f}s "
              f"on {workers} worker{'s' if workers != 1 else ''}\n\n")
    failed = counts["FAIL"] + counts["ERROR"] + counts["unexpected success"]
    details = [f"{label}={counts[kind]}" for kind, label in
               (("FAIL", "failures"), ("ERROR", "errors"), ("skip", "skipped"),
                ("expected failure", "expected failures"),
                ("unexpected success", "unexpected successes")) if counts[kind]]
    if run == 0 and not problems:
        out.write("NO TESTS RAN\n")
        return 5
    out.write(("FAILED" if failed else "OK") + (f" ({', '.join(details)})" if details else "") + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
