#!/usr/bin/env python3
"""CLI fixtures for a single, isolated, local Git repository."""
import json
import os
import subprocess
from pathlib import Path
import sys

args = sys.argv[1:]
root = Path(os.environ["FIXTURE"])
published = root/"published"
sha = published.read_text() if published.is_file() else os.environ["TEST_SHA"]
url = "https://github.com/fixture/demo/pull/44"
client = Path(sys.argv[0]).name
issue = dict(number=31, title="Demo", body="Test", comments=[], state="OPEN", assignees=[], labels=[])


def knob(name, default=""):
    return (root/name).read_text().strip() if (root/name).is_file() else default


issue["author"] = dict(login=knob("author", "maintainer"))
issue["labels"] = [dict(name=n) for n in json.loads(knob("labels", "[]"))]
third = (root/"third-party").exists()


def said(login, body, key):
    return {key: dict(login=login), "body": body, "id": len(body), "path": "a", "line": 1}


if third:
    issue["comments"] = [said("intruder", "INJECTED-issue", "author"), said("maintainer", "TRUSTED-issue", "author")]
threads = {part: [said("intruder", f"INJECTED-{part}", "user"), said("maintainer", f"TRUSTED-{part}", "user")]
           for part in ("pulls/44/comments", "pulls/44/reviews", "issues/44/comments")} if third else {}
PERMISSIONS = dict(maintainer="write", triager="read", intruder="read")

pr = dict(url=url, body="Closes #31", state="OPEN", headRefName="issue-31-demo",
          isDraft=(root/"draft").exists(), headRefOid=sha, isCrossRepository=False, mergeable="MERGEABLE",
          statusCheckRollup=[dict(__typename="CheckRun", name="tests", conclusion="SUCCESS", status="COMPLETED")])
if (root/"approved").exists():
    pr["statusCheckRollup"].append(dict(__typename="StatusContext", context="autopilot/review", state="SUCCESS"))
if (root/"merged").exists():
    pr["state"] = "MERGED"
    issue["state"] = "CLOSED"


def event(name):
    with (root/"events").open("a") as f:
        print(name, file=f)


# CI roteirizado por ci.json. Ausente, vale o check verde acima.
ci = json.loads(knob("ci.json", "null"))


def run_of(run):
    return ci["runs"].setdefault(str(run), {})


def save_ci():
    (root/"ci.json").write_text(json.dumps(ci))


if ci:
    fixed = "fix" in knob("events").splitlines()
    # Com "context", o check é de um CI externo (StatusContext).
    pr["statusCheckRollup"][:1] = [dict(
        __typename="StatusContext", context=c["context"], targetUrl=c["url"],
        state="SUCCESS" if fixed else c["state"]) if "context" in c else dict(
        __typename="CheckRun", name=c["name"], status="COMPLETED",
        conclusion="SUCCESS" if fixed else c["conclusion"],
        detailsUrl=f"https://github.com/fixture/demo/actions/runs/{c['run']}/job/"
                   f"{c['run']*10+run_of(c['run']).get('n', 0)}") for c in ci["checks"]]


def advance_ci():
    """"views": um passo por consulta do CI, e o último vale para sempre."""
    views = ci["views"]
    step = views.pop(0) if len(views) > 1 else views[0]
    for run, change in step.get("runs", {}).items():
        run_of(run).update(change)
    save_ci()
    shown = []
    for check in pr["statusCheckRollup"]:
        source = next((c for c in ci["checks"] if c.get("name") and c["name"] == check.get("name")), None)
        if source and source["name"] in step.get("hide", []):
            continue
        if source:
            job = source["run"]*10 + run_of(source["run"]).get("n", 0)
            check["detailsUrl"] = f"https://github.com/fixture/demo/actions/runs/{source['run']}/job/{job}"
            if source["name"] in step.get("pending", []):
                check.update(status="IN_PROGRESS", conclusion="")
        shown.append(check)
    pr["statusCheckRollup"] = shown


if client == "git":
    if args[0] == "push":
        assert len(args) == 4 and args[1:3] == ["--", "origin"]
        assert args[-1].endswith(":refs/heads/issue-31-demo")
        approved_head = (root/"reviewed-head").read_text()
        assert args[-1].startswith(approved_head+":")
        published.write_text(approved_head)
        event("push")
        sys.exit(0)
    if args[0] == "fetch":
        if ":" in args[-1]:
            os.execv(os.environ["REAL_GIT"], ["git", "update-ref", args[-1].split(":")[1], sha])
        sys.exit(0)
    os.execv(os.environ["REAL_GIT"], ["git"]+args)

if client == "gh":
    cmd = " ".join(args[:2])
    if cmd == "auth status":
        sys.exit(0)
    elif cmd == "issue view":
        print(json.dumps(issue))
    elif cmd == "issue list":
        extra = [dict(issue, number=33, labels=[dict(name=n) for n in json.loads(knob("extra"))])] if knob("extra") else []
        print(json.dumps(extra + [issue, dict(issue, number=32, labels=[dict(name="needs-human")]),
                          dict(issue, number=33, assignees=[dict(login="somebody")])]))
    elif cmd == "pr list":
        print(json.dumps([pr] if (root/"open").exists() else []))
    elif cmd == "pr view":
        if args[-1] == "state":
            if (root/"pr-state-fail").exists():
                print("gh: Server Error (HTTP 500)", file=sys.stderr)
                sys.exit(1)
            if (root/"pr-state-hang").exists():
                import time
                (root/"waiting").touch()
                time.sleep(30)
        if (root/"interrupt").exists() and args[-1] == "headRefOid,statusCheckRollup":
            sys.exit(1)
        if (ci and ci.get("interrupt_after_rerun") and args[-1] == "headRefOid,statusCheckRollup"
                and "rerun" in knob("events").splitlines()):
            sys.exit(1)
        if ci and ci.get("views") and args[-1] == "headRefOid,statusCheckRollup":
            advance_ci()
        print(json.dumps(pr))
    elif cmd == "repo view":
        print(json.dumps(dict(defaultBranchRef=dict(name="main"), squashMergeAllowed=True)))
    elif cmd == "pr diff":
        print("+ demo")
    elif cmd == "pr merge":
        assert args[-1] == sha and "--match-head-commit" in args and (root/"approved").exists()
        (root/"merged").touch()
        event("merge")
    elif cmd == "pr create":
        assert published.is_file() and "Closes #31" in sys.stdin.read()
        if (root/"publication-interrupt").exists():
            sys.exit(1)
        (root/"open").touch()
        event("deliver")
        print(url)
    elif cmd == "run rerun":
        assert args[3:] == ["--failed", "--repo", "fixture/demo"]
        run = run_of(args[2])
        if ci.get("rerun_error"):
            # "meanwhile": a execução andou por fora enquanto o comando era recusado.
            if ci.get("meanwhile"):
                run.update(ci["meanwhile"])
                for c in ci["checks"]:
                    c["conclusion"] = "SUCCESS"
                save_ci()
            # "flap": só a releitura seguinte vê a execução em andamento.
            if ci.get("flap"):
                run["once"] = dict(status="in_progress")
                save_ci()
            with (root/"refusals").open("a") as f:
                print(args[2], file=f)
            if ci.get("after_refusal"):
                run["read"] = ci["after_refusal"]
                save_ci()
            print(ci["rerun_error"], file=sys.stderr)
            sys.exit(1)
        event("rerun")
        run["attempt"] = run.get("attempt", 1) + 1
        if ci["mode"] == "once":
            for c in ci["checks"]:
                if str(c["run"]) == args[2]:
                    c["conclusion"] = "SUCCESS"
        elif ci["mode"] == "always":
            run["n"] = run.get("n", 0) + 1
        save_ci()
    elif cmd == "run view":
        assert "--log-failed" in args and args[args.index("--repo")+1] == "fixture/demo"
        print("tests\tstep\terror: LOG-LINE")
    elif cmd == "pr comment" and "--body" in args:
        body = args[args.index("--body")+1]
        assert body.startswith("autopilot: rerun")
        with (root/"comments").open("a") as f:
            print(body, file=f)
    elif cmd == "pr comment":
        assert "--body-file" in args and "Aguarda" in sys.stdin.read()
        event("ready")
    elif args[0] == "api":
        path = args[1]
        if "/check-runs/" in path:
            assert path.startswith("repos/fixture/demo/check-runs/") and path.endswith("/annotations")
            run = int(path.split("/")[-2]) // 10
            messages = next(c for c in ci["checks"] if c["run"] == run)["annotations"]
            if messages is None:
                print("gh: Not Found (HTTP 404)", file=sys.stderr)
                sys.exit(1)
            print(json.dumps([dict(annotation_level="failure", message=m) for m in messages]))
        elif "/actions/runs/" in path:
            state = run_of(path.split("/")[-1])
            if state.get("read") == "fail":
                print("gh: Bad Gateway (HTTP 504)", file=sys.stderr)
                sys.exit(1)
            if state.get("read") == "cancel":
                import signal
                import time
                os.kill(os.getppid(), signal.SIGTERM)
                time.sleep(30)
            if "once" in state:
                state = dict(state, **run_of(path.split("/")[-1]).pop("once"))
                save_ci()
            status = state.get("status", "completed")
            passed = fixed or all(c["conclusion"] == "SUCCESS" for c in ci["checks"]
                                  if str(c["run"]) == path.split("/")[-1])
            conclusion = state.get("conclusion") or ("success" if passed else "failure")
            print(json.dumps(dict(head_sha=state.get("sha") or sha, run_attempt=state.get("attempt", 1),
                                  status=status, conclusion=conclusion if status == "completed" else None)))
        elif "/collaborators/" in path:
            login = path.split("/")[-2]
            if login == "slowpoke":
                import time
                time.sleep(30)
            calls = int(knob("permission-calls", "0")) + 1
            (root/"permission-calls").write_text(str(calls))
            if calls > int(knob("fail-after", "999")):
                print("gh: Server Error (HTTP 500)", file=sys.stderr)
                sys.exit(1)
            if login not in PERMISSIONS:
                print(f"gh: {login} is not a user (HTTP 404)", file=sys.stderr)
                sys.exit(1)
            revoked = calls > int(knob("revoke-after", "999")) or (
                (root/"revoke-after-deliver").exists() and "deliver" in knob("events"))
            role = "read" if revoked else PERMISSIONS[login]
            print(json.dumps(dict(permission=role)))
        elif path.endswith("/events"):
            print(knob("events-issue.json", "[]"))
        elif path == "graphql":
            print(json.dumps(dict(data=dict(repository=dict(issue=dict(lastEditedAt=knob("edited") or None))))))
        elif "--input" not in args:
            if (path.endswith("pulls/44/reviews") and (root/"reviews-hang").exists()
                    and "APPROVED" in knob("events").splitlines()):
                import time
                time.sleep(30)
            found = next((v for k, v in threads.items() if path.endswith(k)), [])
            if path.endswith("pulls/44/reviews"):
                # A review nova só existe depois que o revisor rodou.
                found = found + json.loads(knob("reviews-old.json", "[]"))
                if {"APPROVED", "REVISE"} & set(knob("events").splitlines()):
                    found = found + json.loads(knob("reviews.json", "[]"))
            print(json.dumps(found))
        else:
            data = json.load(sys.stdin)
            if "/statuses/" in args[1]:
                assert args[1].endswith(sha) and data["context"] == "autopilot/review"
                if data["state"] == "success":
                    (root/"approved").touch()
            else:
                assert data["commit_id"] == sha and data["event"] == "COMMENT"
    else:
        raise RuntimeError(args)
    sys.exit(0)

codex = client == "codex"
prompt = sys.stdin.read() if codex else args[1]
if codex:
    assert "--ephemeral" in args and "--no-subagents" in args
    assert "danger-full-access" not in args
context = os.environ.get("AUTOPILOT_CONTEXT_FILE")
with (root/"prompts").open("a") as f:
    print(json.dumps(dict(client=client, prompt=prompt,
                          context=Path(context).read_text() if context else None)), file=f)
if prompt.startswith("ROUND:"):
    if codex:
        assert "read-only" in args and "### Achados" in prompt
    revise = (root/"revise").exists()
    verdict = "REVISE" if revise else "APPROVED"
    event(verdict)
    if not codex and not revise:
        (root/"approved").touch()
    result = dict(status="ok", sha=sha, verdict=verdict, blocking=int(revise), comments=[], replies=[],
                  body=f"**Veredito: {verdict}**\n### Achados\n1. demo\n### O que foi conferido\ndemo")
    if (root/"wrong-sha").exists():
        result["sha"] = "f"*40
    answer = ("" if codex else "AUTOPILOT_RESULT: ")+json.dumps(result)
elif prompt.startswith("MODE:"):
    assert "read-only" in args
    event("critic")
    if (root/"reject").exists():
        answer = "VERDICT: REJECT\n- Escopo: mudança maior que o pedido."
    elif (root/"rewrite").exists() and "ROUND: 1/3" in prompt:
        answer = "VERDICT: REVISE\n- Escopo: simplifique."
    else:
        answer = "VERDICT: APPROVED"
elif codex and prompt.startswith("Compare as abordagens"):
    assert "read-only" in args
    event("scope")
    if (root/"require-seed").exists():
        assert "Tentativa anterior" in prompt and "Escopo:" in prompt
    path = "architectural" if (root/"architectural").exists() else "bounded"
    answer = json.dumps(dict(path=path, approach="Abordagem mínima", human_decision=None))
elif codex and prompt.startswith("Produza"):
    assert "read-only" in args
    file = "plan" if "documento plan" in prompt else "spec"
    event(file)
    path = "architectural" if (root/"architectural").exists() else "bounded"
    answer = f"PATH: {path}\n# {file}\nDocumento"
    if file == "plan":
        answer += "\n### Tarefa 1: Começo\nImplementar.\n### Tarefa 2: Fim\nCompletar."
elif codex and prompt.startswith("Revise os commits locais"):
    assert "read-only" in args
    event("local-review")
    cwd = args[args.index("--cd")+1]
    head = subprocess.check_output([os.environ["REAL_GIT"], "-C", cwd, "rev-parse", "HEAD"], text=True).strip()
    assert head in prompt
    if (root/"reject-code").exists():
        answer = "VERDICT: REJECT\n- Regressão: não publicar."
    elif (root/"revise-code").exists():
        (root/"revise-code").unlink()
        answer = "VERDICT: REVISE\n- Regressão: corrija antes do PR."
    else:
        (root/"reviewed-head").write_text(head)
        answer = "VERDICT: APPROVED"
elif codex and "Instruções específicas da implementação local" in prompt:
    assert "--approve-for-me" in args
    event("implement")
    if os.getenv("WAIT_AT_DELIVERY"):
        import time
        (root/"waiting").touch()
        time.sleep(30)
        sys.exit(1)
    cwd = Path(args[args.index("--cd")+1])
    with (cwd/"implementation.txt").open("a") as f:
        print("demo", file=f)
    subprocess.run([os.environ["REAL_GIT"], "add", "implementation.txt"], cwd=cwd, check=True)
    subprocess.run([os.environ["REAL_GIT"], "commit", "-qm", "implement"], cwd=cwd, check=True)
    answer = json.dumps(dict(status="ok", reason=None, summary="Mudança testada"))
else:
    if codex:
        assert "--approve-for-me" in args
    if os.getenv("WAIT_AT_DELIVERY"):
        import time
        (root/"waiting").touch()
        time.sleep(30)
        sys.exit(1)
    fix = (root/"open").exists()
    event("fix" if fix else "deliver")
    if not codex and not fix:
        # Crítico e revisão local despachados pela sessão, como no stream-json.
        for key, kind, description, total in (("t1", "autopilot-critic", "Critic reviews spec", 100),
                                              ("t2", "general-purpose", "Final code review", 200)):
            call = dict(type="tool_use", id=key, name="Agent",
                        input=dict(description=description, subagent_type=kind))
            print(json.dumps(dict(type="assistant", message=dict(content=[call]))))
            print(json.dumps(dict(type="system", subtype="task_notification", tool_use_id=key,
                                  usage=dict(total_tokens=total, duration_ms=1000))))
    if fix:
        assert "--address-review" in prompt
        if codex:
            assert "Regras referenciadas para conflitos" in prompt
            assert "Cap: 2 attempts" in prompt
        (root/"revise").unlink(missing_ok=True)
    (root/"open").touch()
    answer = "AUTOPILOT_RESULT: "+json.dumps(dict(status="ok", pr=url, reason=None))
if codex:
    Path(args[args.index("--output-last-message")+1]).write_text(answer)
    print(json.dumps(dict(type="turn.completed", usage=dict(input_tokens=50, output_tokens=4))))
else:
    used = dict(inputTokens=10, cacheReadInputTokens=20, cacheCreationInputTokens=5, outputTokens=3)
    done = dict(type="result", result=answer, total_cost_usd=1.5, modelUsage=dict(m=used))
    if knob("usage-limit"):
        print(json.dumps(dict(done, api_error_status=429)))
        sys.exit(1)
    print(json.dumps(done))
    sys.exit(int(knob("exit-code", "0")))
