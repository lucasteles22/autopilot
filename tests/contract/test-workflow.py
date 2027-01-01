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

    def diary(self, kind="call"):
        lines = (self.state/"usage"/"fixture-demo.jsonl").read_text().splitlines()
        return [r for r in map(json.loads, lines) if r["kind"] == kind]

    def test_usage_diary_records_calls(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.put("reviews.json", json.dumps([dict(id=7, commit_id=self.env["TEST_SHA"],
                         user=dict(login="maintainer"), body="### Achados\n1. demo\n### O que foi conferido\nx")]))
                self.put("reviews-old.json", json.dumps([dict(id=6, commit_id=self.env["TEST_SHA"],
                         user=dict(login="maintainer"), body="### Achados\n1. antigo\n### O que foi conferido\nx")]))
                self.invoke(provider, "--issue", "31", "--needs-review")
                rows = self.diary()
                review = rows[-1]
                # reviews-old.json (gravada antes da execução, mesmo SHA) nunca é herdada.
                self.assertEqual((review["phase"], review["result"], review["blocking"]), ("review", "APPROVED", 0))
                self.assertEqual((review["findings"], review["sha"]), (["1. demo"], self.ledger()["review"][-1]["sha"]))
                self.assertTrue(all(r["run"]["key"] == "fixture/demo@issue-31" and r["counted"] for r in rows))
                if provider == "claude":
                    self.assertEqual([r["phase"] for r in rows], ["deliver", "review"])
                    self.assertEqual([r["cost_usd"] for r in rows], [1.5, 1.5])
                    self.assertEqual(rows[0]["tokens"], dict(input=35, cached=20, output=3))
                    self.assertEqual([s["kind"] for s in rows[0]["subagents"]], ["critic", "local-review"])
                else:
                    self.assertEqual([r["stage"] for r in rows],
                                     ["planning", "planning", "critic", "implement", "local-review", "review"])
                    self.assertTrue(all(r["cost_usd"] is None and r["tokens"]["input"] == 50 for r in rows))

    def test_usage_diary_never_inherits_an_old_review(self):
        # Só a review antiga existe no SHA: a desta rodada não foi publicada.
        self.put("reviews-old.json", json.dumps([dict(id=6, commit_id=self.env["TEST_SHA"],
                 user=dict(login="maintainer"), body="### Achados\n1. antigo")]))
        self.invoke("claude", "--issue", "31", "--needs-review")
        review = self.diary()[-1]
        self.assertEqual((review["phase"], review["result"]), ("review", "APPROVED"))
        self.assertNotIn("findings", review)

    def test_usage_diary_limits_and_errors(self):
        for knob_name, counted in (("usage-limit", False), ("exit-code", True)):
            with self.subTest(knob_name):
                self.setUp()
                self.put(knob_name, "1")
                self.invoke("claude", "--issue", "31", rc=3 if knob_name == "usage-limit" else 0)
                [row] = self.diary()
                self.assertEqual((row["result"], row["counted"], row["cost_usd"]), ("error", counted, 1.5))

    def test_usage_diary_records_red_ci(self):
        self.put("ci.json", json.dumps(dict(mode="never", runs={}, checks=[
            dict(name="tests", run=5, conclusion="FAILURE", annotations=["assert failed"])])))
        self.invoke("claude", "--issue", "31", "--needs-review")
        [row] = self.diary("ci")
        self.assertEqual((row["failed"], row["issue"]), (["tests"], 31))

    def test_usage_diary_failure_is_harmless(self):
        self.state.mkdir()
        (self.state/"usage").write_text("arquivo no lugar do diretório")
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertEqual(self.ledger()["status"], "ready")
        self.assertIn("diário de uso", self.stderr)

    def test_usage_diary_resume_does_not_repeat_cached_calls(self):
        (self.root/"publication-interrupt").touch()
        self.invoke("codex", "--issue", "31", "--needs-review", rc=3)
        (self.root/"publication-interrupt").unlink()
        self.invoke("codex", "--issue", "31", "--resume", "--needs-review")
        stages = [r["stage"] for r in self.diary()]
        for stage, times in (("planning", 2), ("critic", 1), ("implement", 1), ("local-review", 1), ("review", 1)):
            self.assertEqual(stages.count(stage), times, stages)

    def test_usage_diary_records_interruption(self):
        import signal
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                env = dict(self.env, WAIT_AT_DELIVERY="1")
                process = subprocess.Popen([BIN, "run", "--provider", provider, "--issue", "31"], cwd=self.repo,
                                           env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
                deadline = time.monotonic() + 30
                while not (self.root/"waiting").exists() and time.monotonic() < deadline:
                    time.sleep(0.05)
                process.send_signal(signal.SIGTERM)
                process.communicate(timeout=30)
                row = self.diary()[-1]
                self.assertEqual((row["result"], row["counted"]), ("interrupted", False))

    def test_usage_diary_fix_call(self):
        (self.root/"revise").touch()
        self.invoke("claude", "--issue", "31", "--needs-review")
        [row] = [r for r in self.diary() if r["phase"] == "fix"]
        self.assertEqual((row["stage"], row["result"], row["counted"]), ("fix", "ok", True))

    def test_usage_diary_standalone_phase_has_no_run(self):
        result = subprocess.run([BIN, "phase", "31", "deliver"], cwd=self.repo, env=self.env,
                                text=True, capture_output=True, timeout=45)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIsNone(self.diary()[0]["run"])

    def test_usage_diary_rejected_local_review(self):
        (self.root/"reject-code").touch()
        self.invoke("codex", "--issue", "31")
        row = self.diary()[-1]
        self.assertEqual((row["stage"], row["result"], row["blocking"]), ("local-review", "REJECT", 1))
        self.assertEqual(row["findings"], ["- Regressão: não publicar."])

    def usage(self, *args, rc=0):
        result = subprocess.run([BIN, "usage", *args], cwd=self.repo, env=self.env, text=True,
                                capture_output=True, timeout=45)
        self.assertEqual(result.returncode, rc, result.stdout+result.stderr)
        self.stderr = result.stderr
        return result.stdout

    def test_usage_report(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.invoke(provider, "--issue", "31", "--needs-review")
                out = self.usage()
                self.assertIn("pronta (merge não confirmado)", out)
                self.assertIn("revisão no PR", out)
                for phase in (("deliver (claude)", "review (claude)") if provider == "claude"
                              else ("planning (codex)", "implement (codex)", "review (codex)")):
                    self.assertIn(phase, out)
                (self.root/"merged").touch()
                self.assertIn("#31 · entregue", self.usage())
                if provider == "codex":
                    self.assertIn("1. demo", self.usage("--issue", "31"))
        self.setUp()
        self.assertIn("Sem registros para fixture/demo.", self.usage())
        # Duas execuções: o estado da primeira é arquivado e continua contando.
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertTrue(list(self.state.glob("fixture-demo-issue-31.*.json")))
        self.assertNotIn("sem detalhe", self.usage())
        self.usage("--issue", "x", rc=64)
        self.usage("sem-barra", rc=64)

    def test_usage_report_pr_query_failure_and_interruption(self):
        import signal
        self.invoke("claude", "--issue", "31", "--needs-review")
        (self.root/"pr-state-fail").touch()
        self.assertIn("pronta (merge não confirmado)", self.usage("--issue=31"))
        self.assertIn("1 consulta(s) de PR falharam", self.stderr)
        (self.root/"pr-state-fail").unlink()
        (self.root/"pr-state-hang").touch()
        self.env["AUTOPILOT_DIARY_TIMEOUT"] = "1"
        start = time.monotonic()
        self.usage()
        self.assertLess(time.monotonic() - start, 15)
        self.assertIn("1 consulta(s) de PR falharam", self.stderr)
        del self.env["AUTOPILOT_DIARY_TIMEOUT"]
        (self.root/"waiting").unlink()
        process = subprocess.Popen([BIN, "usage"], cwd=self.repo, env=self.env, text=True,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        deadline = time.monotonic() + 30
        while not (self.root/"waiting").exists() and time.monotonic() < deadline:
            time.sleep(0.05)
        process.send_signal(signal.SIGINT)
        out, err = process.communicate(timeout=30)
        self.assertEqual((process.returncode, out), (130, ""), err)

    def test_usage_diary_queries_have_a_timeout(self):
        for knob_name in ("reviews-hang", "slow-author"):
            with self.subTest(knob_name):
                self.setUp()
                self.env["AUTOPILOT_DIARY_TIMEOUT"] = "1"
                self.put(knob_name, "1")
                if knob_name == "slow-author":
                    self.put("reviews.json", json.dumps([dict(id=7, commit_id=self.env["TEST_SHA"],
                             user=dict(login="slowpoke"), body="### Achados\n1. demo")]))
                start = time.monotonic()
                self.invoke("claude", "--issue", "31", "--needs-review")
                self.assertLess(time.monotonic() - start, 20)
                self.assertNotIn("findings", self.diary()[-1])

    def test_usage_diary_refused_review_is_an_error(self):
        (self.root/"wrong-sha").touch()
        self.invoke("codex", "--issue", "31", "--needs-review", rc=3)
        row = self.diary()[-1]
        self.assertEqual((row["stage"], row["result"]), ("review", "error"))
        self.assertFalse({"findings", "blocking"} & set(row))

    def test_usage_report_blocked_ci_and_bad_state(self):
        self.put("ci.json", json.dumps(dict(mode="never", runs={}, checks=[
            dict(name="tests", run=5, conclusion="FAILURE", annotations=["assert failed"])])))
        self.invoke("claude", "--issue", "31", "--needs-review")
        (self.state/"quebrado.json").write_text("{")
        out = self.usage()
        self.assertIn(": tests", out)
        self.assertIn("quebrado.json", self.stderr)
        self.setUp()
        (self.root/"reject-code").touch()
        self.invoke("codex", "--issue", "31")
        out = self.usage()
        self.assertIn("#31 · bloqueada", out)
        self.assertIn("Não entregues", out)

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

    INFRA = "The hosted runner: GitHub Actions 2 lost communication with the server. Anything"
    CODE = "Process completed with exit code 1."
    PLANNING = {"scope", "spec", "plan", "critic", "implement", "local-review", "push"}

    def check(self, name="tests", run=77, conclusion="FAILURE", annotations=(INFRA,)):
        return dict(name=name, run=run, conclusion=conclusion,
                    annotations=None if annotations is None else list(annotations))

    def ci(self, mode="once", checks=None, runs=None, **extra):
        self.put("ci.json", json.dumps(dict(mode=mode, checks=checks or [self.check()], runs=runs or {}, **extra)))

    def steps(self):  # sem o planejamento do Codex
        return [x for x in self.trace() if x not in self.PLANNING]

    def after_rerun(self):
        return self.trace()[self.trace().index("rerun"):]

    def pending(self):
        return json.loads(self.issue_file.read_text())["pending"]

    def assert_blocked(self, *fragments):
        row = self.ledger()
        self.assertEqual(row["status"], "blocked", self.stderr)
        for fragment in fragments:
            self.assertIn(fragment, row["reason"])

    def test_infra_rerun_once(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.ci()
                self.invoke(provider, "--issue", "31", "--needs-review")
                self.assertEqual(self.steps(), ["deliver", "rerun", "APPROVED", "ready"])
                self.assertNotIn("push", self.after_rerun())
                self.assertTrue(self.ledger()["reruns"][0]["requested"])
                self.assertIn("autopilot: rerun de infraestrutura — tests (run 77)",
                              (self.root/"comments").read_text())

    def test_infra_persistent_blocks(self):
        self.ci("always")
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver", "rerun"])
        self.assert_blocked("persistente", "https://github.com/fixture/demo/actions/runs/77",
                            "tests", self.env["TEST_SHA"], "--issue 31")

    def test_infra_attempt_two_without_state_blocks(self):
        self.ci(runs={"77": dict(attempt=2)})
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("persistente")

    def test_infra_one_persistent_run_reruns_none(self):
        self.ci(checks=[self.check(), self.check("lint", 78)], runs={"77": dict(attempt=2)})
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("persistente", "actions/runs/77")

    def test_infra_run_in_progress_waits(self):
        self.ci(runs={"77": dict(status="in_progress")})
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("não concluiu", "actions/runs/77", self.env["TEST_SHA"], "--issue 31")

    def test_infra_resume_does_not_rerun_again(self):
        # Na segunda variante a anotação já não é legível: continua sendo espera, não fix.
        for annotations in ([self.INFRA], None):
            with self.subTest(annotations=annotations):
                self.setUp()
                self.ci("stale", interrupt_after_rerun=True)
                self.invoke("claude", "--issue", "31", rc=3)
                pending = self.pending()
                self.assertEqual((pending["step"], pending["reruns"][0]["requested"]), ("ci", True))
                self.ci("stale", checks=[self.check(annotations=annotations)], runs={"77": dict(attempt=1)})
                self.invoke("codex", "--issue", "31", "--resume")
                self.assertEqual(self.trace(), ["deliver", "rerun"])
                self.assert_blocked("nova tentativa", "actions/runs/77", "--issue 31")

    def test_infra_requested_run_is_never_rerun_again(self):
        # O rollup mostra um job fora do registro com a execução ainda na tentativa 1.
        for annotations in ([self.INFRA], None):
            with self.subTest(annotations=annotations):
                self.setUp()
                self.ci("stale", interrupt_after_rerun=True)
                self.invoke("claude", "--issue", "31", rc=3)
                self.ci("stale", checks=[self.check(annotations=annotations)],
                        runs={"77": dict(attempt=1, n=1)})
                self.invoke("claude", "--issue", "31", "--resume")
                self.assertEqual(self.trace(), ["deliver", "rerun"])
                self.assert_blocked("nova tentativa")

    def test_infra_unreadable_retried_run_with_record_waits(self):
        for n in (0, 1):  # job dentro e fora do registro
            with self.subTest(n=n):
                self.setUp()
                self.ci(rerun_error="HTTP 502")
                self.invoke("claude", "--issue", "31", rc=3)
                self.ci(checks=[self.check(annotations=None)], runs={"77": dict(attempt=2, n=n)})
                self.invoke("claude", "--issue", "31", "--resume")
                self.assertEqual(self.trace(), ["deliver"])
                self.assert_blocked("nova tentativa")

    def test_infra_rerun_refused_flapping_run_is_bounded(self):
        self.env.update(AUTOPILOT_CI_TIMEOUT="2", AUTOPILOT_CI_POLL_S="1")
        self.ci(rerun_error="HTTP 502", flap=True)
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("HTTP 502", "actions/runs/77", "--issue 31")
        self.assertLessEqual(len((self.root/"refusals").read_text().splitlines()), 4)

    def test_infra_refusal_reason_is_one_line(self):
        self.ci(rerun_error="HTTP 403: Resource not accessible\nsegunda linha")
        self.invoke("claude", "--issue", "31")
        self.assert_blocked("Resource not accessible segunda linha")
        self.assertNotIn("\n", self.ledger()["reason"])

    def test_infra_rerun_refused(self):
        for error in ("HTTP 403: Resource not accessible", "run 77 cannot be rerun"):
            with self.subTest(error):
                self.setUp()
                self.ci(rerun_error=error)
                self.invoke("claude", "--issue", "31")
                self.assertEqual(self.trace(), ["deliver"])
                self.assert_blocked(error, "actions/runs/77", "--issue 31")

    def test_infra_rerun_transient_failure_resumes(self):
        for error in ("HTTP 502", "HTTP 403: API rate limit exceeded",
                      "run 77 cannot be rerun; API rate limit exceeded"):
            with self.subTest(error):
                self.setUp()
                self.ci(rerun_error=error)
                self.invoke("claude", "--issue", "31", "--needs-review", rc=3)
                self.assertFalse(self.pending()["reruns"][0]["requested"])
                self.ci()
                self.invoke("claude", "--issue", "31", "--resume", "--needs-review")
                self.assertEqual(self.trace(), ["deliver", "rerun", "APPROVED", "ready"])

    def test_infra_rerun_refused_but_run_moved_on(self):
        for meanwhile in (dict(attempt=2), dict(status="in_progress")):
            with self.subTest(meanwhile=meanwhile):
                self.setUp()
                self.env["AUTOPILOT_CI_TIMEOUT"] = "20"
                views = [{}, {}, self.DONE] if "status" in meanwhile else None
                self.ci(rerun_error="HTTP 403: already running", meanwhile=meanwhile, views=views)
                self.invoke("claude", "--issue", "31", "--needs-review")
                self.assertEqual(self.trace(), ["deliver", "APPROVED", "ready"])
                self.assertEqual(self.ledger()["status"], "ready")
                if views:
                    self.assert_views_seen()

    def test_infra_refusal_survives_unreadable_run(self):
        self.ci(rerun_error="HTTP 403: Resource not accessible", after_refusal="fail")
        self.invoke("claude", "--issue", "31", rc=3)
        self.assertIn("Resource not accessible", self.stderr)
        self.assertIn("HTTP 504", self.stderr)
        self.assertFalse(self.pending()["reruns"][0]["requested"])

    def test_infra_cancel_after_refusal(self):
        self.ci(rerun_error="HTTP 403: Resource not accessible", after_refusal="cancel")
        self.invoke("claude", "--issue", "31", rc=143)
        self.assertNotIn("Resource not accessible", self.stderr)

    # Passos de "views": o resumo do PR omite o check enquanto a execução roda.
    OMITTED = dict(hide=["tests"], runs={"77": dict(status="in_progress")})
    DONE = dict(runs={"77": dict(status="completed")})

    def assert_views_seen(self):
        self.assertEqual(len(json.loads((self.root/"ci.json").read_text())["views"]), 1)

    def omissions(self):
        """Com outro check verde à vista e como único check."""
        for checks in ([self.check(), self.check("lint", 78, "SUCCESS")], [self.check()]):
            self.setUp()
            self.env["AUTOPILOT_CI_TIMEOUT"] = "20"
            yield checks

    def test_infra_omitted_check_waits_for_the_run(self):
        for checks in self.omissions():
            self.ci(checks=checks, views=[{}, self.OMITTED, self.OMITTED, self.DONE])
            self.invoke("claude", "--issue", "31", "--needs-review")
            self.assertEqual(self.trace(), ["deliver", "rerun", "APPROVED", "ready"])
            self.assert_views_seen()

    def test_infra_omitted_check_that_fails_again_blocks(self):
        for checks in self.omissions():
            self.ci("always", checks=checks, views=[{}, self.OMITTED, self.OMITTED, self.DONE])
            self.invoke("claude", "--issue", "31")
            self.assertEqual(self.trace(), ["deliver", "rerun"])
            self.assert_blocked("persistente", "actions/runs/77", "--issue 31")

    def test_infra_omitted_check_on_resume(self):
        for checks in self.omissions():
            self.ci(interrupt_after_rerun=True)
            self.invoke("claude", "--issue", "31", rc=3)
            self.ci(checks=checks, runs={"77": dict(attempt=2, n=1)}, views=[self.OMITTED, self.OMITTED, self.DONE])
            self.invoke("codex", "--issue", "31", "--resume")
            self.assertEqual(self.trace(), ["deliver", "rerun"])
            self.assert_blocked("persistente", "actions/runs/77")

    def test_infra_omitted_check_is_bounded(self):
        failed = dict(hide=["tests"], runs={"77": dict(status="completed")})
        for last, fragment in ((self.OMITTED, "não concluiu"), (failed, "persistente")):
            for checks in self.omissions():
                with self.subTest(fragment):
                    self.env["AUTOPILOT_CI_TIMEOUT"] = "1"
                    self.ci("always", checks=checks, views=[{}, last])
                    self.invoke("claude", "--issue", "31")
                    self.assertEqual(self.trace(), ["deliver", "rerun"])
                    self.assert_blocked(fragment, "CI: tests em", "https://github.com/fixture/demo/actions/runs/77",
                                        self.env["TEST_SHA"], "Confira", "--issue 31")

    def test_infra_unrequested_record(self):
        # (execução, resumo do PR, motivo do bloqueio ou None se o CI é aceito)
        cases = ((dict(attempt=1), {}, None),
                 (dict(attempt=2), {}, "persistente"),
                 (dict(attempt=1), dict(hide=["tests"]), "persistente"))
        for run, view, fragment in cases:
            with self.subTest(run=run, view=view):
                self.setUp()
                self.ci(rerun_error="HTTP 502")
                self.invoke("claude", "--issue", "31", "--needs-review", rc=3)
                self.ci(checks=[self.check(conclusion="SUCCESS")], views=[view],
                        runs={"77": dict(run, conclusion="failure")})
                self.invoke("claude", "--issue", "31", "--resume", "--needs-review")
                if fragment:
                    self.assertEqual(self.trace(), ["deliver"])
                    self.assert_blocked(fragment, "actions/runs/77")
                else:
                    self.assertEqual(self.trace(), ["deliver", "APPROVED", "ready"])

    def test_infra_running_checks_renew_the_deadline(self):
        # O CI passa do prazo contado da omissão, e a execução fecha logo depois dos jobs.
        self.env.update(AUTOPILOT_CI_TIMEOUT="4", AUTOPILOT_CI_POLL_S="1")
        pending = dict(pending=["tests"])
        self.ci(views=[{}, self.OMITTED, pending, pending, pending, {}, self.DONE])
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertEqual(self.trace(), ["deliver", "rerun", "APPROVED", "ready"])
        self.assert_views_seen()

    def test_infra_manual_rerun_in_progress_waits(self):
        running = {"77": dict(attempt=2, status="in_progress")}
        self.ci(runs=running)
        self.invoke("claude", "--issue", "31")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("não concluiu", "actions/runs/77", "--issue 31")
        # Sem registro, a omissão do check também não vale como CI verde.
        failed = dict(runs={"77": dict(status="completed", n=1)})
        for checks in self.omissions():
            self.ci(checks=checks, runs=running, views=[{}, self.OMITTED, self.OMITTED, failed])
            self.invoke("claude", "--issue", "31")
            self.assertEqual(self.trace(), ["deliver"])
            self.assert_blocked("persistente", "actions/runs/77")

    def test_infra_two_runs_rerun_together(self):
        self.ci(checks=[self.check(), self.check("lint", 78)])
        self.invoke("claude", "--issue", "31", "--needs-review")
        self.assertEqual(self.trace(), ["deliver", "rerun", "rerun", "APPROVED", "ready"])
        row = self.ledger()
        self.assertEqual((row["status"], [(r["run"], r["requested"]) for r in row["reruns"]]),
                         ("ready", [(77, True), (78, True)]))

    def test_infra_resume_attempt_two_without_request(self):
        self.ci(rerun_error="HTTP 502")
        self.invoke("claude", "--issue", "31", rc=3)
        self.ci(runs={"77": dict(attempt=2)})
        self.invoke("claude", "--issue", "31", "--resume")
        self.assertEqual(self.trace(), ["deliver"])
        self.assert_blocked("nova tentativa")

    def test_ambiguous_failures_go_to_fix(self):
        cases = dict(
            code=[self.check(annotations=[self.CODE])],
            mixed=[self.check(annotations=[self.INFRA, self.CODE])],
            timeout=[self.check(conclusion="TIMED_OUT")],
            startup=[self.check(conclusion="STARTUP_FAILURE", annotations=[])],
            unreadable=[self.check(annotations=None)],
            two_checks=[self.check(), self.check("lint", 78, annotations=[self.CODE])],
            other_sha=[self.check()])
        for name, checks in cases.items():
            with self.subTest(name):
                self.setUp()
                runs = {"77": dict(sha="f"*40)} if name == "other_sha" else {}
                self.ci(checks=checks, runs=runs)
                self.invoke("claude", "--issue", "31", "--needs-review")
                self.assertIn("fix", self.trace())
                self.assertNotIn("rerun", self.trace())

    def assert_evidence(self, prompt):
        check = json.loads(prompt["context"])["ci"][0]
        self.assertEqual((check["name"], check["conclusion"], check["run_attempt"]), ("tests", "FAILURE", 1))
        self.assertEqual(check["url"], "https://github.com/fixture/demo/actions/runs/77/job/770")
        self.assertEqual(check["annotations"], [self.CODE])
        self.assertIn("LOG-LINE", check["log"])

    def test_fix_context_carries_checks_and_log(self):
        for provider in ("claude", "codex"):
            with self.subTest(provider):
                self.setUp()
                self.ci(checks=[self.check(annotations=[self.CODE])])
                self.invoke(provider, "--issue", "31", "--needs-review")
                seen = self.prompts()
                # O prompt de implementação do Codex cita a flag, mas não tem contexto.
                fix = [s for s in seen if "--address-review" in s["prompt"] and s["context"]]
                self.assertEqual(len(fix), 1)
                self.assert_evidence(fix[0])
                others = [s for s in seen if s["context"] and s not in fix]
                self.assertFalse([s for s in others if "ci" in json.loads(s["context"])])

    def test_fix_context_caps_annotations(self):
        self.ci(checks=[self.check(annotations=["é"*600]*25)])
        self.invoke("claude", "--issue", "31", "--needs-review")
        fix = next(s for s in self.prompts() if "--address-review" in s["prompt"])
        self.assertEqual(json.loads(fix["context"])["ci"][0]["annotations"], ["é"*500]*20)

    def test_standalone_fix_phase_carries_evidence(self):
        (self.root/"open").touch()
        self.ci(checks=[self.check(annotations=[self.CODE])])
        result = subprocess.run([BIN, "phase", "31", "fix"], cwd=self.repo, env=self.env, text=True,
                                capture_output=True, timeout=45)
        self.assertEqual(result.returncode, 0, result.stdout+result.stderr)
        self.assert_evidence(self.prompts()[-1])

    def test_fix_context_carries_external_ci(self):
        url = "https://ci.example.com/builds/9"
        for state in ("FAILURE", "ERROR"):
            with self.subTest(state):
                self.setUp()
                self.ci(checks=[dict(context="external/ci", state=state, url=url)])
                self.invoke("claude", "--issue", "31", "--needs-review")
                self.assertNotIn("rerun", self.trace())
                fix = next(s for s in self.prompts() if "--address-review" in s["prompt"])
                check = json.loads(fix["context"])["ci"][0]
                self.assertEqual((check["name"], check["conclusion"], check["url"]),
                                 ("external/ci", state, url))

    def test_wrong_sha(self):
        (self.root/"wrong-sha").touch()
        (self.root/"open").touch()
        self.invoke("codex", "--issue", "31", rc=3)
        self.assertFalse((self.root/"approved").exists())
        self.assertEqual(json.loads(self.issue_file.read_text())["pending"]["step"], "review")


if __name__ == "__main__":
    unittest.main(verbosity=2)
