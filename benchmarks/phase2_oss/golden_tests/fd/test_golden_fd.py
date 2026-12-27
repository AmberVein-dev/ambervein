import subprocess
import sys
import tempfile
from pathlib import Path


def run_fd(fd_bin: str, args: list[str], cwd: Path) -> subprocess.CompletedProcess:
    return subprocess.run(
        [fd_bin, "--color=never", *args],
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        timeout=30,
    )


def lines_set(proc: subprocess.CompletedProcess) -> set[str]:
    return {ln.strip().replace("\\", "/") for ln in proc.stdout.splitlines() if ln.strip()}


def verify_fd_t1(fd_bin: str) -> None:
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        for rel in [
            "main.rs",
            "test_a.rs",
            "foo_test.txt",
            "README.md",
            "foo_bar.rs",
            "foo_bar_baz.rs",
            "a.b.txt",
            "axb.txt",
            "UPPER_one.txt",
            "upper_two.txt",
        ]:
            (root / rel).write_text("x", encoding="utf-8")

        # 1. --help mentions --not
        h = run_fd(fd_bin, ["--help"], root)
        assert h.returncode == 0 and "--not" in h.stdout, f"--not missing in --help: {h.stdout[:300]}"

        # 2. Basic --not without primary pattern
        r1 = run_fd(fd_bin, ["--type", "f", "--not", "test"], root)
        assert r1.returncode == 0, r1.stderr
        s1 = lines_set(r1)
        assert "main.rs" in s1 and "README.md" in s1, f"Missing expected files: {s1}"
        assert "test_a.rs" not in s1 and "foo_test.txt" not in s1, f"Failed to exclude test: {s1}"

        # 3. Repeatable --not
        r2 = run_fd(fd_bin, ["--type", "f", "--not", "test", "--not", "md"], root)
        assert r2.returncode == 0, r2.stderr
        s2 = lines_set(r2)
        assert "main.rs" in s2 and "README.md" not in s2 and "test_a.rs" not in s2, f"Repeatable --not failed: {s2}"

        # 4. Combined with primary pattern + --and
        r3 = run_fd(fd_bin, ["--type", "f", "foo", "--and", "bar", "--not", "baz"], root)
        assert r3.returncode == 0, r3.stderr
        s3 = lines_set(r3)
        assert s3 == {"foo_bar.rs"}, f"Combined --and + --not expected {{'foo_bar.rs'}}, got {s3}"

        # 5. --fixed-strings respected by --not
        r4 = run_fd(fd_bin, ["--type", "f", "--fixed-strings", "--not", "a.b"], root)
        assert r4.returncode == 0, r4.stderr
        s4 = lines_set(r4)
        assert "a.b.txt" not in s4 and "axb.txt" in s4, f"--fixed-strings --not failed: {s4}"

        # 6. Smart-case respected by --not
        r5 = run_fd(fd_bin, ["--type", "f", "--not", "UPPER"], root)
        assert r5.returncode == 0, r5.stderr
        s5 = lines_set(r5)
        assert "UPPER_one.txt" not in s5 and "upper_two.txt" in s5, f"smart-case --not failed: {s5}"

        # 7. Invalid regex in --not exits non-zero
        r6 = run_fd(fd_bin, ["--not", "[unclosed"], root)
        assert r6.returncode != 0, f"Invalid regex in --not should fail with non-zero exit code, got 0"


def verify_fd_t2(fd_bin: str) -> None:
    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        (root / "sub").mkdir()
        for rel in [
            "sub/foo.txt",
            "sub/bar.tar.gz",
            "sub/Makefile",
            "sub/.gitignore",
            "hello.rs",
        ]:
            (root / rel).write_text("x", encoding="utf-8")

        # 1. --format "{/.}=>{e}" across regular, multi-dot, no-ext, hidden no-ext
        r1 = run_fd(fd_bin, ["--hidden", "--type", "f", "--format", "{/}=>{e}"], root)
        assert r1.returncode == 0, r1.stderr
        s1 = lines_set(r1)
        expected = {
            "foo.txt=>txt",
            "bar.tar.gz=>gz",
            "Makefile=>",
            ".gitignore=>",
            "hello.rs=>rs",
        }
        assert s1 == expected, f"--format {{e}} mismatch:\nexpected={expected}\ngot={s1}"

        # 2. Escaped literal {{e}}
        r2 = run_fd(fd_bin, ["--type", "f", "hello.rs", "--format", "{{e}}:{e}"], root)
        assert r2.returncode == 0, r2.stderr
        assert lines_set(r2) == {"{e}:rs"}, f"Escaped {{{{e}}}} failed: {lines_set(r2)}"

        # 3. --exec with {e}
        py = sys.executable
        r3 = run_fd(
            fd_bin,
            ["--hidden", "--type", "f", "--exec", py, "-c", "import sys; print('EXT=' + sys.argv[1])", "{e}"],
            root,
        )
        assert r3.returncode == 0, r3.stderr
        s3 = sorted(ln.strip() for ln in r3.stdout.splitlines() if ln.strip())
        assert s3 == sorted(["EXT=txt", "EXT=gz", "EXT=", "EXT=", "EXT=rs"]), f"--exec {{e}} failed: {s3}"

        # 4. --exec-batch with {e}
        r4 = run_fd(
            fd_bin,
            ["--type", "f", "foo|bar|hello", "--exec-batch", py, "-c", "import sys; print(','.join(sorted(sys.argv[1:])))", "{e}"],
            root,
        )
        assert r4.returncode == 0, r4.stderr
        assert r4.stdout.strip() == "gz,rs,txt", f"--exec-batch {{e}} failed: {r4.stdout!r}"


if __name__ == "__main__":
    task_id = sys.argv[1]
    fd_bin = sys.argv[2]
    if task_id == "FD_T1":
        verify_fd_t1(fd_bin)
    elif task_id == "FD_T2":
        verify_fd_t2(fd_bin)
    else:
        raise ValueError(f"Unknown task_id: {task_id}")
    print(f"GOLDEN {task_id} PASS")
