#!/usr/bin/env python3
"""Integration tests. Git is local, GitHub and both model CLIs are fixtures."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import unittest

HERE = Path(__file__).resolve().parent
BIN = os.environ["AUTOPILOT_BIN"]


class Workflow(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.repo = self.root / "demo"
        self.repo.mkdir()
        self.state = self.root / "state"
        self.issue_file = self.state / "fixture-demo-issue-31.json"
        self.events = self.root / "events"
        self.events.touch()
        def git(*args):
            return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()
        git("init", "-q", "-b", "main")
        git("config", "user.name", "Test")
        git("config", "user.email", "test@example.org")
        git("commit", "-qm", "empty", "--allow-empty")
        git("remote", "add", "origin", "https://github.com/fixture/demo.git")
        for tool in ("gh", "claude", "codex", "git"):
            shutil.copy(HERE/"fixtures/autopilot-fake.py", self.root/tool)
            (self.root/tool).chmod(0o700)
        self.env = dict(os.environ, FIXTURE=str(self.root), TEST_SHA=git("rev-parse", "HEAD"),
                        REAL_GIT=shutil.which("git"), PATH=str(self.root)+":"+os.environ["PATH"],
                        AUTOPILOT_STATE_DIR=str(self.state), AUTOPILOT_MIN_FREE_MB="0",
                        AUTOPILOT_REFS=str(HERE.parent.parent/"refs"), AUTOPILOT_GH="gh",
                        AUTOPILOT_CLAUDE="claude", AUTOPILOT_CODEX="codex", AUTOPILOT_MEM_SAMPLE_S="0",
                        AUTOPILOT_CI_NONE_S="0", AUTOPILOT_CI_TIMEOUT="1", AUTOPILOT_CI_POLL_S="0")
        for k in ("AUTOPILOT_CI", "AUTOPILOT_STATE_SH", "AUTOPILOT_OWNER_PID"):
            self.env.pop(k, None)

    def trace(self):
        return self.events.read_text().splitlines()

    def ledger(self):
        return json.loads(self.issue_file.read_text())["ledger"][-1]

    def invoke(self, provider, *args, data="", rc=0):
        result = subprocess.run([BIN, "run", "--provider", provider, *args],
                                cwd=self.repo, env=self.env, text=True, input=data, capture_output=True,
                                timeout=45)
        self.stderr = result.stderr
        self.assertEqual(result.returncode, rc, result.stdout+result.stderr)
        return result.stdout

    def prompts(self):
        return [json.loads(line) for line in (self.root/"prompts").read_text().splitlines()]

    def test_third_party_comments_never_reach_the_prompt(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                (self.root/"third-party").touch()
                (self.root/"revise").touch()
                self.invoke(provider, "--issue", "31", "--needs-review")
                seen = self.prompts()
                self.assertNotIn("INJECTED", json.dumps(seen))
                if provider == "codex":
                    self.assertIn("TRUSTED-issue", seen[0]["prompt"])
                    review = next(s for s in seen if s["prompt"].startswith("ROUND:"))
                    self.assertIn("TRUSTED-pulls/44/comments", review["prompt"])
                    fix = next(s for s in seen if "Regras referenciadas para conflitos" in s["prompt"])
                    self.assertIn("AUTOPILOT_CONTEXT_FILE=", fix["prompt"])
                    self.assertIn("TRUSTED-pulls/44/reviews", fix["context"])
                else:
                    for s in seen:
                        self.assertIn("TRUSTED-issue", s["context"])
                    self.assertTrue(any("--address-review" in s["prompt"] for s in seen))
                    later = [s for s in seen if s["prompt"].startswith("ROUND:") or "--address-review" in s["prompt"]]
                    self.assertTrue(later)
                    for s in later:
                        self.assertIn("TRUSTED-pulls/44/comments", s["context"])

    SCORES = '[{"n":31,"gain":5,"effort":2,"why":"demo"}]'
    T1, T2, T3 = "2026-01-01T00:00:01Z", "2026-01-01T00:00:02Z", "2026-01-01T00:00:03Z"

    def put(self, name, value):
        (self.root/name).write_text(value)

    def labeled(self, actor, at):
        return dict(event="labeled", label=dict(name="autopilot-approved"), actor=dict(login=actor), created_at=at)

    def listed(self):
        return [x["number"] for x in json.loads(self.invoke("claude", "--candidates"))]

    def ledger_of(self, name):
        return json.loads((self.state/name).read_text())

    def test_untrusted_issue_is_left_out(self):
        self.put("author", "intruder")
        for provider in ("claude", "codex"):
            self.assertEqual(json.loads(self.invoke(provider, "--candidates")), [])
            self.assertIn("#31 fora da fila", self.stderr)
            self.invoke(provider, "--dry-run")
            self.assertIn("#31 fora da fila", self.stderr)
            self.invoke(provider, "--issue", "31", rc=3)
            self.assertIn("autopilot-approved", self.stderr)
        self.assertEqual(self.trace(), [])
        self.assertFalse((self.repo/".claude"/"worktrees").exists())
        self.assertFalse(list(self.state.glob("*.json")))

    def test_maintainer_approval(self):
        self.put("author", "intruder")
        self.put("labels", '["autopilot-approved"]')
        events = lambda *e: self.put("events-issue.json", json.dumps(list(e)))
        events(self.labeled("triager", self.T1))
        self.assertEqual(self.listed(), [])
        events(self.labeled("maintainer", self.T1))
        self.assertEqual(self.listed(), [31])
        self.put("edited", self.T2)
        self.assertEqual(self.listed(), [])
        events(self.labeled("maintainer", self.T1), self.labeled("maintainer", self.T3))
        self.assertEqual(self.listed(), [31])
        (self.root/"edited").unlink()
        events(self.labeled("maintainer", self.T1), dict(event="renamed", created_at=self.T2))
        self.assertEqual(self.listed(), [])

    def test_permission_failure(self):
        self.put("fail-after", "0")
        self.assertEqual(self.listed(), [])
        self.invoke("claude", "--issue", "31", rc=3)
        self.assertEqual(self.trace(), [])

    def test_trust_lost_before_dispatch_is_skipped(self):
        self.put("revoke-after", "1")
        self.invoke("claude", data=self.SCORES)
        row = self.ledger_of("fixture-demo.json")["ledger"][-1]
        self.assertEqual(row["status"], "skipped")
        self.assertIn("maintainer", row["reason"])
        self.assertEqual(self.trace(), [])

    def test_trust_lost_between_dispatch_and_phase_blocks(self):
        # Consultas 1 (--issue) e 2 (despacho) passam; a da fase já não.
        self.put("revoke-after", "2")
        self.invoke("codex", "--issue", "31")
        row = self.ledger()
        self.assertEqual((row["status"], row["worktree"]), ("blocked", None))
        self.assertIn("maintainer", row["reason"])
        self.assertEqual(self.trace(), [])
        self.assertFalse((self.root/"prompts").exists())
        self.assertFalse((self.repo/".claude"/"worktrees").exists())

    def test_codex_refusal_reports_the_kept_worktree(self):
        (self.root/"revoke-after-deliver").touch()
        self.invoke("codex", "--issue", "31", "--needs-review")
        row = self.ledger()
        self.assertEqual(row["status"], "blocked")
        self.assertIn("maintainer", row["reason"])
        self.assertEqual(Path(row["worktree"]).name.split("-")[:2], ["issue", "31"])
        self.assertTrue(Path(row["worktree"]).is_dir())
        self.assertEqual(self.trace()[-1], "deliver")  # a revisão não chamou o modelo

    def test_permission_failure_at_dispatch_keeps_the_queue(self):
        self.put("fail-after", "1")
        self.invoke("claude", data=self.SCORES, rc=3)
        state = self.ledger_of("fixture-demo.json")
        self.assertEqual([x["n"] for x in state["queue"]], [31])
        self.assertEqual(state["ledger"], [])
        self.assertEqual(self.trace(), [])

    def test_trust_is_rechecked_on_resume(self):
        (self.root/"interrupt").touch()
        self.invoke("claude", data=self.SCORES, rc=3)
        # "interrupt" fica: o bloqueio precisa vir antes do passo ci, que não chama modelo.
        # A fixture do Claude não cria worktree: o teste o registra.
        tree = self.repo/".claude"/"worktrees"/"issue-31-demo"
        subprocess.run(["git", "worktree", "add", "-q", "-b", "issue-31-demo", str(tree)],
                       cwd=self.repo, check=True)
        self.put("author", "intruder")
        self.invoke("claude", "--resume")
        row = self.ledger_of("fixture-demo.json")["ledger"][-1]
        self.assertEqual((row["status"], row["pr"]), ("blocked", "https://github.com/fixture/demo/pull/44"))
        self.assertEqual((row["worktree"], row["cost_usd"]), (str(tree), 1.5))
        self.assertIn("intruder", row["reason"])
        self.assertTrue(tree.is_dir())
        self.assertEqual(self.trace(), ["deliver"])

    def test_interrupted_delivery_without_pending_is_blocked(self):
        (self.root/"publication-interrupt").touch()
        self.invoke("codex", data=self.SCORES, rc=3)
        state = self.ledger_of("fixture-demo.json")
        self.assertEqual((state["pending"], state["current"]["n"]), (None, 31))
        before = self.trace()
        self.put("author", "intruder")
        self.invoke("codex", "--resume")
        row = self.ledger_of("fixture-demo.json")["ledger"][-1]
        self.assertEqual((row["status"], row["pr"]), ("blocked", None))
        self.assertEqual(row["worktree"], str(self.repo/".claude"/"worktrees"/"issue-31-demo"))
        self.assertEqual(self.trace(), before)

    def test_single_issue_resume_keeps_pending(self):
        (self.root/"interrupt").touch()
        self.invoke("claude", "--issue", "31", rc=3)
        (self.root/"interrupt").unlink()
        self.put("author", "intruder")
        before = self.ledger_of("fixture-demo-issue-31.json")["pending"]
        self.invoke("codex", "--issue", "31", "--resume", rc=3)
        self.assertEqual(self.ledger_of("fixture-demo-issue-31.json")["pending"], before)
        self.assertEqual(self.trace(), ["deliver"])

    def test_simulation(self):
        for provider in ("claude", "codex"):
            self.assertEqual([x["number"] for x in json.loads(self.invoke(provider, "--candidates"))], [31])
            self.invoke(provider, "--dry-run", data='[{"n":31,"gain":5,"effort":2,"why":"demo"}]')
            self.invoke(provider, "--issue", "31", "--dry-run")
            self.assertFalse(self.state.exists())
        self.assertEqual(self.events.read_text(), "")

    def test_queue(self):
        self.invoke("claude", "--max", "1", "--needs-review",
                    data='[{"n":31,"gain":5,"effort":2,"why":"demo"}]')
        row = json.loads((self.state / "fixture-demo.json").read_text())
        self.assertEqual(row["ledger"][0]["status"], "ready")
        self.assertFalse(row["queue"])
        self.assertIn("já terminou", self.invoke("codex", "--resume"))
        self.assertFalse(list(self.state.rglob("owner")))

    LABELS = '{"order":"labels","priority":{"P0":1,"P1":2},"effort":{"S":1,"M":2}}'

    def test_label_order_previews_without_scores(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                (self.repo/".autopilot.json").write_text(self.LABELS)
                self.put("labels", '["P0", "P1"]')
                self.assertEqual(json.loads(self.invoke(provider, "--candidates")), {"order": "labels"})
                preview = json.loads(self.invoke(provider, "--dry-run"))
                self.assertEqual(preview["order"], "labels")
                # A #32 da fixture tem needs-human e continua fora.
                self.assertEqual(preview["queue"], [dict(
                    n=31, priority=2, effort=3, priority_labels=["P0", "P1"], effort_labels=[],
                    why="prioridade 2 (conflito entre P0, P1: vale o pior); "
                        "esforço 3 (sem label: vai para o fim)")])
                listed = json.loads(self.invoke(provider, "--candidates", "--order", "score"))
                self.assertEqual([x["number"] for x in listed], [31])
                # De uma subpasta vale o arquivo da raiz.
                root, self.repo = self.repo, self.repo/"sub"
                self.repo.mkdir()
                self.assertEqual(json.loads(self.invoke(provider, "--candidates")), {"order": "labels"})
                self.repo = root
                self.assertFalse(self.state.exists())
                self.assertEqual(self.events.read_text(), "")

    def test_label_order_runs_without_stdin(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                (self.repo/".autopilot.json").write_text(self.LABELS)
                # O gh lista a #33 antes; as labels põem a #31 na frente.
                self.put("extra", '["P1", "S"]')
                self.put("labels", '["P0", "M"]')
                self.invoke(provider, "--max", "1", "--needs-review")
                state = self.ledger_of("fixture-demo.json")
                self.assertEqual([(x["n"], x["status"]) for x in state["ledger"]], [(31, "ready")])
                self.assertEqual([(x["n"], x["priority"], x["effort"], x["why"]) for x in state["queue"]],
                                 [(33, 2, 1, "prioridade 2 (P1); esforço 1 (S)")])

    def test_order_score_overrides_the_file(self):
        (self.repo/".autopilot.json").write_text(self.LABELS)
        self.put("extra", '["P0", "S"]')
        scores = ('[{"n":31,"gain":5,"effort":1,"why":"demo"},'
                  '{"n":33,"gain":1,"effort":5,"why":"demo"}]')
        preview = json.loads(self.invoke("claude", "--order", "score", "--dry-run", data=scores))
        self.assertEqual([x["n"] for x in preview["queue"]], [31, 33])
        self.assertNotIn("order", preview)
        preview = json.loads(self.invoke("claude", "--dry-run"))
        self.assertEqual([x["n"] for x in preview["queue"]], [33, 31])

    def test_label_order_resume_keeps_the_frozen_queue(self):
        # Fila gravada fora da ordem de desempate: retomar não reordena nem lê a configuração.
        (self.repo/".autopilot.json").write_text("arquivo quebrado")
        subprocess.run([BIN, "state", "init", "fixture/demo", '[{"n":31},{"n":5}]'],
                       cwd=self.repo, env=self.env, check=True, capture_output=True)
        self.invoke("claude", "--resume", "--max", "1", "--needs-review")
        state = json.loads((self.state/"fixture-demo.json").read_text())
        self.assertEqual([x["n"] for x in state["queue"]], [5])
        self.assertEqual(state["ledger"][0]["n"], 31)

    def test_lock(self):
        def lock(*args, rc=0):
            result = subprocess.run([BIN, "state", *args], cwd=self.repo, capture_output=True,
                                    env=dict(self.env, AUTOPILOT_OWNER_PID=str(os.getpid())))
            self.assertEqual(result.returncode, rc, result.stderr)
        lock("lock", "fixture/demo", "issue-31")
        for provider in ("codex", "claude"):
            self.invoke(provider, "--issue", "31", rc=75)
            lock("holds", "fixture/demo", "issue-31")
        self.assertFalse(self.issue_file.exists())
        self.assertFalse(self.events.read_text())
        fake = self.root/"ps"
        fake.write_text("#!/bin/sh\nexit 1\n")
        fake.chmod(0o700)
        self.invoke("codex", "--issue", "31", rc=69)
        fake.write_text('#!/bin/sh\nif [ "$4" = "'+str(os.getpid())+'" ]; then exit 1; fi\nexec /bin/ps "$@"\n')
        self.invoke("codex", "--issue", "31", rc=75)
        fake.unlink()
        lock("holds", "fixture/demo", "issue-31")
        lock("unlock", "fixture/demo", "--mine")
        self.assertFalse(list(self.state.rglob("owner")))

    def test_live_contention_and_cancel(self):
        # Barreira da fixture após a trava e antes de qualquer PR.
        for first, second in (("claude", "codex"), ("codex", "claude")):
            marker = self.root/"waiting"
            marker.unlink(missing_ok=True)
            with subprocess.Popen([BIN, "run", "--provider", first,
                                   "--issue", "31", "--reset"], cwd=self.repo,
                                  env=dict(self.env, WAIT_AT_DELIVERY="1"),
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
                try:
                    limit = time.monotonic()+20
                    while not marker.exists() and proc.poll() is None and time.monotonic()<limit:
                        time.sleep(.05)
                    self.assertTrue(marker.exists(), "fase não chegou à barreira")
                    before = self.issue_file.read_bytes()
                    self.invoke(second, "--issue", "31", rc=75)
                    self.assertEqual(self.issue_file.read_bytes(), before)
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                    out, err = proc.communicate(timeout=10)
                self.assertEqual(proc.returncode, 143, out+err)
                self.assertFalse(list(self.state.rglob("owner")))

    def test_critic_rejection(self):
        (self.root/"reject").touch()
        self.invoke("codex", "--issue", "31")
        self.assertEqual(self.trace(), ["scope", "spec", "critic"])
        self.assertEqual(json.loads(self.issue_file.read_text())["ledger"][0]["status"], "blocked")

    def test_cross_resume(self):
        (self.root/"interrupt").touch()
        self.invoke("claude", "--issue", "31", "--needs-review", rc=3)
        self.assertEqual(json.loads(self.issue_file.read_text())["pending"]["step"], "ci")
        (self.root/"interrupt").unlink()
        self.invoke("codex", "--issue", "31", "--resume")
        self.assertEqual(self.events.read_text().splitlines(), ["deliver", "APPROVED", "ready"])
        self.assertFalse(list(self.state.rglob("owner")))

    def journey(self, provider):
        (self.root/"revise").touch()
        self.invoke(provider, "--issue", "31", "--needs-review")
        row = json.loads(self.issue_file.read_text())["ledger"][0]
        self.assertEqual((row["status"], row["fixes"]), ("ready", 1))
        self.assertEqual([r["verdict"] for r in row["review"]], ["REVISE","APPROVED"])
        self.assertFalse(list(self.state.rglob("owner")))
        self.invoke(provider, "--issue", "31")
        self.assertEqual(json.loads(self.issue_file.read_text())["ledger"][0]["status"], "merged")
        planning = {"scope", "spec", "plan", "critic", "implement", "local-review", "push"}
        self.assertEqual([x for x in self.trace() if x not in planning],
                         ["deliver", "REVISE", "fix", "APPROVED", "ready", "merge"])

    def test_architectural_delivery_uses_plan_and_local_correction(self):
        (self.root/"architectural").touch()
        (self.root/"revise-code").touch()
        self.invoke("codex", "--issue", "31", "--needs-review")
        self.assertEqual(self.trace(), ["scope", "spec", "critic", "plan", "critic",
                                        "implement", "local-review", "implement", "local-review",
                                        "implement", "local-review", "local-review", "push", "deliver", "APPROVED", "ready"])
        self.assertEqual([(r["mode"], r["verdict"]) for r in self.ledger()["critic"]],
                         [("spec", "APPROVED"), ("plan", "APPROVED")])

    def test_local_rejection_stops_publication(self):
        (self.root/"reject-code").touch()
        self.invoke("codex", "--issue", "31")
        self.assertEqual(self.trace(), ["scope", "spec", "critic", "implement", "local-review"])
        self.assertEqual(self.ledger()["status"], "blocked")
        self.assertFalse((self.root/"open").exists())
        self.assertFalse((self.root/"published").exists())
        self.invoke("codex", "--issue", "31", "--retry-planning", rc=3)

    def test_resume_before_opening_pr_reuses_checks(self):
        (self.root/"publication-interrupt").touch()
        self.invoke("codex", "--issue", "31", "--needs-review", rc=3)
        (self.root/"publication-interrupt").unlink()
        self.invoke("codex", "--issue", "31", "--resume")
        self.assertEqual(self.trace(), ["scope", "spec", "critic", "implement", "local-review",
                                        "push", "push", "deliver", "APPROVED", "ready"])

    def test_retry_planning_keeps_original_worktree_and_ledger(self):
        (self.root/"reject").touch()
        self.invoke("codex", "--issue", "31", "--needs-review")
        old = self.ledger()
        folder = Path(old["planning"])
        self.assertTrue((folder/"spec-1.md").is_file())
        self.assertTrue((folder/"spec-1-critica.md").is_file())
        self.assertEqual(self.ledger()["status"], "blocked")
        (self.root/"reject").unlink()
        (self.root/"require-seed").touch()
        (self.root/"rewrite").touch()
        before = self.issue_file.read_bytes()
        preview = json.loads(self.invoke("codex", "--issue", "31", "--retry-planning", "--dry-run"))
        self.assertEqual(preview["retry_worktree"], old["worktree"])
        self.assertEqual(before, self.issue_file.read_bytes())
        self.assertTrue(preview["needs_review"])
        self.invoke("codex", "--issue", "31", "--retry-planning")
        self.assertEqual(self.trace(), ["scope", "spec", "critic",
                                        "scope", "spec", "critic", "spec", "critic",
                                        "implement", "local-review", "push", "deliver", "APPROVED", "ready"])
        self.assertEqual(self.ledger()["status"], "ready")
        self.assertTrue((folder/"spec-1.md").is_file())
        self.assertTrue(list(self.state.glob("fixture-demo-issue-31.*.json")))
        self.assertEqual(json.loads((Path(self.ledger()["planning"])/"contexto.json").read_text())["worktree"],
                         old["worktree"])

    def test_claude(self):
        self.journey("claude")

    def test_codex(self):
        self.journey("codex")

    def test_draft(self):
        (self.root/"draft").touch()
        self.invoke("codex", "--issue", "31")
        self.assertEqual(json.loads(self.issue_file.read_text())["ledger"][0]["status"], "ready")
        self.invoke("claude", "--issue", "31", rc=3)
        self.assertFalse(list(self.state.rglob("owner")))

    def test_wrong_sha(self):
        (self.root/"wrong-sha").touch()
        (self.root/"open").touch()
        self.invoke("codex", "--issue", "31", rc=3)
        self.assertFalse((self.root/"approved").exists())
        self.assertEqual(json.loads(self.issue_file.read_text())["pending"]["step"], "review")


if __name__ == "__main__":
    unittest.main(verbosity=2)
