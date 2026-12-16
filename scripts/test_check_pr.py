"""Pruebas locales. No consultan la red ni necesitan un token."""

import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch


SCRIPT = Path(__file__).with_name("check-pr.py")
SPEC = importlib.util.spec_from_file_location("check_pr", SCRIPT)
check_pr = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check_pr)
HEAD = "a" * 40
BRANCH_OK = "bot/0b6c3f2e-5d1a-4c8e-9f70-1a2b3c4d5e6f-valida-pr"
BASE = "b" * 40
OTHER = "c" * 40
GOOD = "Añade cambios\n\nRefs: #10\nBot: ejemplo\nEngine: simulado/fake\n"


def event(**overrides):
    data = {
        "head": {"ref": BRANCH_OK, "sha": HEAD},
        "base": {"sha": BASE},
        "title": "Añade el validador",
        "body": "## Issue\n\nCloses #10\n",
    }
    data.update(overrides)
    return {"number": 123, "pull_request": data}


def entry(message=GOOD, sha=HEAD):
    return {"sha": sha, "commit": {"message": message}}


class CheckPR(unittest.TestCase):
    def run_check(self, payload, commits):
        with tempfile.TemporaryDirectory() as work:
            folder = Path(work)
            (folder / "event.json").write_text(json.dumps(payload), encoding="utf-8")
            (folder / "commits.json").write_text(json.dumps(commits), encoding="utf-8")
            return subprocess.run(
                [sys.executable, "-I", str(SCRIPT.resolve()), "--event", "event.json", "--commits", "commits.json"],
                cwd=folder, capture_output=True, text=True, timeout=10,
            )

    def assert_rejected(self, payload, commits, explanation):
        result = self.run_check(payload, commits)
        self.assertEqual(result.returncode, 1)
        self.assertIn(explanation, result.stderr)

    def test_human_branch_unaffected(self):
        result = self.run_check(event(head={"ref": "parche/manual"}, title="", body=None), [])
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("Rama humana", result.stdout)

    def test_bot_with_two_commits_and_closes(self):
        result = self.run_check(event(), [entry(sha=OTHER), entry()])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_bot_with_refs(self):
        result = self.run_check(event(body="## Issue\n\n- Refs #10"), [entry()])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_bot_with_refs_colon(self):
        result = self.run_check(event(body="## Issue\n\nRefs: #10"), [entry()])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_invalid_branch(self):
        self.assert_rejected(event(head={"ref": "bot/10-sin-nombre", "sha": HEAD}), [entry()], "formato")
        self.assert_rejected(event(head={"ref": "bot/ejemplo/10-valida-pr", "sha": HEAD}), [entry()], "formato")

    def test_branch_without_slug(self):
        ref = BRANCH_OK.removesuffix("-valida-pr")
        result = self.run_check(event(head={"ref": ref, "sha": HEAD}), [entry()])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_task_without_issue_needs_no_closes(self):
        plain = "Añade cambios\n\nBot: ejemplo\nEngine: simulado/fake\n"
        result = self.run_check(event(body="Sin issue."), [entry(plain)])
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_blank_title(self):
        self.assert_rejected(event(title="  "), [entry()], "título no vacío")

    def test_wrong_issue_number(self):
        self.assert_rejected(event(body="Closes #100"), [entry()], "Closes #10")

    def test_missing_trailers_in_any_commit(self):
        self.assert_rejected(event(), [entry(), entry("Cambio\n", OTHER)], "Bot, Engine")

    def test_empty_trailer(self):
        self.assert_rejected(event(), [entry("Cambio\n\nBot: ejemplo\nEngine:   \n")], "Engine")

    def test_nonterminal_trailers(self):
        self.assert_rejected(event(), [entry(GOOD + "\nEsto no es un trailer.\n")], "Bot, Engine")

    def test_mismatched_sha(self):
        self.assert_rejected(event(), [entry(sha=OTHER)], "cabecera del evento")

    def test_untrusted_markup_not_echoed(self):
        result = self.run_check(event(title="::error::mensaje falso", body="Refs #10\n\n$(false)"), [entry()])
        self.assertEqual(result.returncode, 0)
        self.assertNotIn("mensaje falso", result.stdout + result.stderr)
        self.assertNotIn("$(false)", result.stdout + result.stderr)

class GitCheckPR(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.remote = self.root / "origen"
        self.checkout = self.root / "base"
        self.git(self.root, "init", "-q", "-b", "main", str(self.remote))
        self.git(self.remote, "config", "user.name", "Ejemplo")
        self.git(self.remote, "config", "user.email", "ejemplo" + "@" + "example.invalid")
        for _ in range(3):
            self.commit("Historia común sin trailers")
        self.common = self.commit("Cambio común sin trailers")
        self.base = self.commit("Avanza main sin trailers")
        self.git(self.remote, "switch", "-q", "--detach", self.common)
        self.first = self.commit(GOOD)
        # Estos archivos de la cabecera no deben acabar en el árbol de trabajo.
        (self.remote / "solo-cabecera").write_text("No se hace checkout.\n")
        (self.remote / ".gitmodules").write_text("[contenido no válido\n")
        self.git(self.remote, "add", ".")
        self.head = self.commit(GOOD)
        self.set_head(self.head)
        self.git(
            self.root, "clone", "-q", "--depth=1", "--no-tags", "--branch=main",
            self.remote.as_uri(), str(self.checkout),
        )
        self.assertTrue((self.checkout / ".git" / "shallow").exists())
        hooks = self.checkout / ".git" / "hooks"
        hook = hooks / "reference-transaction"
        hook.write_text("#!/bin/sh\ntouch hook-ejecutado\nexit 1\n")
        hook.chmod(0o755)
        self.addCleanup(os.chdir, Path.cwd())
        os.chdir(self.checkout)

    def git(self, cwd, *args):
        return subprocess.check_output(
            ["git", "-c", "core.hooksPath=" + check_pr.os.devnull, "-c", "advice.detachedHead=false", *args], cwd=cwd,
        ).decode().strip()

    def commit(self, message):
        self.git(self.remote, "commit", "-q", "--allow-empty", "-m", message)
        return self.git(self.remote, "rev-parse", "HEAD")

    def set_head(self, sha):
        self.git(self.remote, "update-ref", "refs/pull/123/head", sha)

    def read(self, **overrides):
        payload = event(**{
            "head": {"ref": BRANCH_OK, "sha": self.head},
            "base": {"sha": self.base},
            **overrides,
        })
        with patch.object(check_pr, "remote_transport", return_value=("file", None)):
            return check_pr.read_remote_commits(payload, payload["pull_request"])

    def test_reads_real_diverged_commits_only_without_checkout_or_hooks(self):
        commits = self.read()
        self.assertEqual({commit["sha"] for commit in commits}, {self.first, self.head})
        self.assertEqual(check_pr.verify_commits(commits, self.head), {"10"})
        self.assertEqual(self.git(self.checkout, "rev-parse", "HEAD"), self.base)
        for filename in ("solo-cabecera", ".gitmodules", "hook-ejecutado"):
            self.assertFalse((self.checkout / filename).exists())

    def test_rejects_stale_event_even_when_commit_exists(self):
        self.set_head(self.first)
        with self.assertRaisesRegex(check_pr.InvalidPR, "cabecera del PR cambió"):
            self.read()

    def test_detects_head_moving_after_fetch(self):
        read_git_commits = check_pr.read_git_commits

        def read_then_move(*args):
            commits = read_git_commits(*args)
            self.set_head(self.first)
            return commits

        with patch.object(check_pr, "read_git_commits", side_effect=read_then_move):
            with self.assertRaisesRegex(check_pr.InvalidPR, "cabecera del PR cambió"):
                self.read()

    def test_incomplete_shallow_range_is_rejected(self):
        with patch.object(check_pr, "FETCH_DEPTH", 2):
            # La divergencia queda fuera de lo descargado por ambos lados.
            self.git(self.remote, "switch", "-q", "main")
            for _ in range(3):
                self.base = self.commit("Avanza otra vez")
            self.git(self.checkout, "fetch", "-q", "--depth=1", "origin", self.base)
            self.git(self.checkout, "switch", "-q", "--detach", self.base)
            with self.assertRaisesRegex(check_pr.InvalidPR, "historial descargado"):
                self.read()

    def test_accepts_shallow_boundary_shared_by_both_tips(self):
        with patch.object(check_pr, "FETCH_DEPTH", 3):
            self.assertEqual(len(self.read()), 2)
        self.assertTrue((self.checkout / ".git" / "shallow").exists())

    def test_rejects_excess_commits(self):
        with patch.object(check_pr, "MAX_COMMITS", 1):
            with self.assertRaisesRegex(check_pr.InvalidPR, "entre 1 y 1 commits"):
                self.read()

    def test_rejects_oversized_messages(self):
        with patch.object(check_pr, "MAX_BYTES", 10):
            with self.assertRaisesRegex(check_pr.InvalidPR, "límite de tamaño"):
                self.read()

    def test_rejects_other_checkout(self):
        with self.assertRaisesRegex(check_pr.InvalidPR, "checkout no corresponde"):
            self.read(base={"sha": self.common})

    def test_rejects_origin_unrelated_to_runner(self):
        with patch.dict(check_pr.os.environ, {
            "GITHUB_REPOSITORY": "ejemplo/omabot",
            "GITHUB_SERVER_URL": "https://gitea.example.invalid/forja",
        }):
            with self.assertRaisesRegex(check_pr.InvalidPR, "origen Git no coincide"):
                check_pr.remote_transport()


class GitCredentials(unittest.TestCase):
    def test_passes_token_only_to_https_command_and_disables_trace(self):
        with patch.dict(check_pr.os.environ, {
            "OMABOT_JOB_TOKEN": "ficticio",
            "GIT_TRACE_CURL": "1",
        }), patch.object(check_pr.subprocess, "run") as git:
            check_pr.run_git("ls-remote", "origin", transport=("https", "ficticio"))
            argv = git.call_args.args[0]
            options = git.call_args.kwargs
            self.assertIn("--config-env=http.extraHeader=OMABOT_GIT_HTTP_HEADER", argv)
            self.assertIn("http.followRedirects=false", argv)
            self.assertNotIn("ficticio", " ".join(argv))
            self.assertNotIn("OMABOT_JOB_TOKEN", options["env"])
            self.assertNotIn("GIT_TRACE_CURL", options["env"])
            self.assertEqual(options["env"]["OMABOT_GIT_HTTP_HEADER"], "Authorization: Basic " +
                             check_pr.base64.b64encode(b"x-access-token:ficticio").decode())
            self.assertEqual(options["stderr"], subprocess.DEVNULL)
            check_pr.run_git("log")
            self.assertNotIn("OMABOT_GIT_HTTP_HEADER", git.call_args.kwargs["env"])


if __name__ == "__main__":
    unittest.main()
