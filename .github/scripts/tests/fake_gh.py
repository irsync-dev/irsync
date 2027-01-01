#!/usr/bin/env python3
"""A stand-in for the gh CLI, for the release script tests.

State lives in the JSON file named by FAKE_GH_STATE:
  releases: {tag: {"body": str, "isDraft": bool, "isPrerelease": bool}}
    (api releases with a --jq that selects .draft lists only the drafts); for
    sign-release.sh also "databaseId": int, "targetCommitish": str,
    "immutable": bool and "assets": {name: content}
  tags: [tag, ...]
  branches: [name, ...] (optional, default [])
  generated: str (what generate-notes returns)
  bad_attestations: [asset name, ...] (attestation verify fails for these)
  drop_upload: [asset name, ...] (release upload leaves these out)
  not_immutable: bool (publishing leaves the release mutable)
  swap_on_upload, swap_on_publish: {asset name: content} (replaces these
    assets right after a release upload, or after publishing)
  new_id_on_upload: int (the release gets this databaseId on upload)
  compare: str (the status of compare/A...B; default "ahead")
  compare_files: [path, ...] (the files compare/A...B lists, for --jq '.files[]...')
  create_ref_fails: str (creating a ref fails with this message)
  api_fails: [path, ...] (gh api fails for an endpoint repos/OWNER/REPO/path...)
  keys_at_commit: str (packaging/signing/release-keys.pub in any commit)
  attested_commit, attested_ref: str (what attestation verify checks
    --source-digest and --source-ref against, when set)
  patched: {field: value} (the fields of the last PATCH of a release)
  runs: [{"workflow": name, "status": str}, ...] (what run list --workflow
    name --json status lists; other run list calls give the site run)
  pulls: {sha: [head sha, ...]} (the pull requests commits/SHA/pulls lists,
    each numbered pull_number, default 1)
  artifacts: [{"name": str, "run": int, "expired": bool}, ...] (what
    actions/artifacts?name= lists, the run's head_sha from run_ids; and
    actions/runs/ID/artifacts, those of run ID)
  run_ids: {"ID": {"event", "path", "conclusion", "head_sha"}} (actions/runs/ID)
  run_jobs: {"ID": [{"name", "conclusion", "runner_name", "steps"}, ...]}
    (actions/runs/ID/jobs; a list of such lists gives one per call, and the
    last one from then on)
  workflow_runs: [{"id", "event", "path", "conclusion", "head_sha",
    "head_branch", "pull_requests": [{"number": N}]}, ...] (what
    actions/workflows/NAME/runs?...&head_sha=SHA lists: those of NAME (path,
    default ci.yml) with head_sha SHA, and, when the query has them, on
    branch=B (head_branch, default B) and with status=S (conclusion))
  refs: {branch: sha} (git/ref/heads/BRANCH; also written when a ref is made;
    matching-refs/heads gives them when --jq asks for .object.sha)
  commits: {sha: {...}} (commits/SHA)
  statuses: {sha: [{"context", "state", "description", "target_url"}, ...]}
    (commits/SHA/status; a POST to statuses/SHA replaces the context's one)
  reruns: ["ID", ...] (the runs whose failed jobs were started again)
  calls: [argv, ...] (appended by every call)
Only the calls the scripts make are understood; anything else fails.
"""
import json
import os
import sys

path = os.environ["FAKE_GH_STATE"]
with open(path) as f:
    state = json.load(f)
args = sys.argv[1:]
state.setdefault("calls", []).append(args)


def save():
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(state, f)


def fail(msg):
    save()
    print(msg, file=sys.stderr)
    sys.exit(1)


def opt(name):
    return args[args.index(name) + 1] if name in args else None


def fields(flags=("-f",)):
    return {a.split("=", 1)[0]: a.split("=", 1)[1]
            for i, a in enumerate(args) if i and args[i - 1] in flags}


def positional(start):
    """The arguments from args[start:] that are not options or their values."""
    takes_value = {"-X", "-f", "-F", "-H", "--jq", "--dir", "--repo",
                   "--signer-workflow", "--ref", "--json",
                   "--source-digest", "--source-ref"}
    out, i = [], start
    while i < len(args):
        if args[i] in takes_value:
            i += 2
        elif args[i].startswith("-"):
            i += 1
        else:
            out.append(args[i])
            i += 1
    return out


def digest(content):
    import hashlib
    return "sha256:" + hashlib.sha256(content.encode()).hexdigest()


def release(tag):
    rel = state["releases"].get(tag)
    if rel is None:
        fail("release not found")
    return rel


if args[:2] == ["release", "view"]:
    rel = state["releases"].get(args[2])
    if rel is None:
        fail("release not found")
    want = opt("--json")
    if want == "body":
        print(rel["body"])
    elif want == "isDraft,isPrerelease":
        print(f'{str(rel["isDraft"]).lower()} {str(rel["isPrerelease"]).lower()}')
    elif want == "isDraft,isImmutable,assets,targetCommitish,databaseId":
        print(f'{str(rel["isDraft"]).lower()} {rel["targetCommitish"]} {rel["databaseId"]}')
        for name in rel["assets"]:
            print(name)
    elif want == "assets":
        for name in rel["assets"]:
            print(name)
    elif want == "isDraft,targetCommitish,assets":
        print(f'{str(rel["isDraft"]).lower()} {rel["targetCommitish"]}')
        for name in rel["assets"]:
            print(name)
    elif want == "isDraft,isImmutable,databaseId,assets":
        print(f'{str(rel["isDraft"]).lower()} {str(rel.get("immutable", False)).lower()} '
              f'{rel["databaseId"]}')
        for name, content in rel["assets"].items():
            print(f"{digest(content)} {name}")
    else:
        fail(f"unexpected --json {want}")
elif args[:2] == ["release", "edit"]:
    with open(opt("--notes-file")) as f:
        state["releases"][args[2]]["body"] = f.read()
elif args[:2] == ["release", "download"]:
    rel = release(args[2])
    for name, content in rel["assets"].items():
        # newline="": the bytes as stored, as GitHub gives them.
        with open(os.path.join(opt("--dir"), name), "w", encoding="utf-8", newline="") as f:
            f.write(content)
elif args[:2] == ["release", "upload"]:
    rel = release(args[2])
    for upload in positional(3):
        name = os.path.basename(upload)
        if name in rel["assets"] and "--clobber" not in args:
            fail(f"asset {name} already exists")
        if name in state.get("drop_upload", []):
            continue
        # newline="": stored as they are, as GitHub does (minisign on Windows
        # writes CR LF).
        with open(upload, encoding="utf-8", newline="") as f:
            rel["assets"][name] = f.read()
    rel["assets"].update(state.get("swap_on_upload", {}))
    if "new_id_on_upload" in state:
        rel["databaseId"] = state["new_id_on_upload"]
elif args[:2] == ["attestation", "verify"]:
    if os.path.basename(args[2]) in state.get("bad_attestations", []):
        fail(f"no attestation for {args[2]}")
    for flag, key in (("--source-digest", "attested_commit"), ("--source-ref", "attested_ref")):
        if key in state and opt(flag) != state[key]:
            fail(f"the attestation has {state[key]}, not {flag} {opt(flag)}")
    print("Verification succeeded!")
elif args[:2] == ["workflow", "run"]:
    pass
elif args[:2] == ["run", "list"] and opt("--json") == "status":
    for run in state.get("runs", []):
        if run["workflow"] == opt("--workflow"):
            print(run["status"])
elif args[:2] == ["run", "list"]:
    # The newest site.yml run, as sign-release.sh asks for it (--jq gives the id).
    if not state.get("no_site_run"):
        print(state.get("site_run", 7001))
elif args[:2] == ["run", "rerun"]:
    if state.get("site_rerun_fails"):
        fail("run 7001 cannot be rerun; This workflow is already running")
elif args[0] == "api":
    endpoint = positional(1)[0]
    repo = os.environ["GH_REPO"]
    tags_prefix = f"repos/{repo}/git/matching-refs/tags/"
    heads_prefix = f"repos/{repo}/git/matching-refs/heads/"
    if any(endpoint.startswith(f"repos/{repo}/{p}") for p in state.get("api_fails", [])):
        fail("gh: Bad Gateway (HTTP 502)")
    if endpoint.startswith(tags_prefix):
        for t in state["tags"]:
            if t.startswith(endpoint[len(tags_prefix):]):
                print(t)
    elif endpoint.startswith(heads_prefix):
        for b in state.get("branches", []):
            if b.startswith(endpoint[len(heads_prefix):]):
                print(f"{b} {state['refs'][b]}" if ".object.sha" in (opt("--jq") or "") else b)
    elif endpoint.startswith(f"repos/{repo}/compare/"):
        if (opt("--jq") or "").startswith(".files"):
            for name in state.get("compare_files", []):
                print(name)
        else:
            print(state.get("compare", "ahead"))
    elif endpoint == f"repos/{repo}/git/refs":
        if "create_ref_fails" in state:
            fail(state["create_ref_fails"])
        name = fields()["ref"].removeprefix("refs/heads/")
        state.setdefault("branches", []).append(name)
        state.setdefault("refs", {})[name] = fields()["sha"]
        print("{}")
    elif endpoint.startswith(f"repos/{repo}/git/ref/heads/"):
        name = endpoint[len(f"repos/{repo}/git/ref/heads/"):]
        if name not in state.get("refs", {}):
            fail("gh: Not Found (HTTP 404)")
        print(json.dumps({"object": {"sha": state["refs"][name]}}))
    elif endpoint.startswith(f"repos/{repo}/git/refs/heads/") and opt("-X") == "DELETE":
        name = endpoint[len(f"repos/{repo}/git/refs/heads/"):]
        if name not in state.get("branches", []):
            fail("gh: Reference does not exist (HTTP 422)")
        state["branches"].remove(name)
    elif endpoint.startswith(f"repos/{repo}/contents/packaging/signing/release-keys.pub?ref="):
        if "keys_at_commit" not in state:
            fail("gh: Not Found (HTTP 404)")
        print(state["keys_at_commit"])
    elif endpoint == f"repos/{repo}/releases":
        drafts_only = "select(.draft)" in (opt("--jq") or "")
        for t, rel in state["releases"].items():
            if rel.get("isDraft") or not drafts_only:
                print(t)
    elif endpoint.startswith(f"repos/{repo}/releases/") and opt("-X") == "PATCH":
        rid = int(endpoint.rsplit("/", 1)[1])
        tag = next(t for t, r in state["releases"].items() if r.get("databaseId") == rid)
        state["patched"] = fields(("-f", "-F"))
        if state["patched"].get("draft") == "false":
            state["releases"][tag].update(isDraft=False,
                                          immutable=not state.get("not_immutable"))
            state["releases"][tag]["assets"].update(state.get("swap_on_publish", {}))
            state["tags"].append(tag)
    elif endpoint.startswith(f"repos/{repo}/commits/") and "/status?" in endpoint:
        print(json.dumps({"statuses": state.get("statuses", {}).get(endpoint.split("/")[-2], [])}))
    elif endpoint.startswith(f"repos/{repo}/statuses/") and opt("-X") == "POST":
        new = fields()
        have = state.setdefault("statuses", {}).setdefault(endpoint.rsplit("/", 1)[1], [])
        have[:] = [s for s in have if s["context"] != new["context"]] + [new]
        print("{}")
    elif endpoint.endswith("/rerun-failed-jobs") and opt("-X") == "POST":
        state.setdefault("reruns", []).append(endpoint.split("/")[-2])
        print("{}")
    elif endpoint.startswith(f"repos/{repo}/commits/") and endpoint.count("/") == 4:
        print(json.dumps(state["commits"][endpoint.rsplit("/", 1)[1]]))
    elif endpoint.startswith(f"repos/{repo}/commits/") and endpoint.endswith("/pulls"):
        sha = endpoint.split("/")[-2]
        print(json.dumps([{"head": {"sha": h}, "number": state.get("pull_number", 1)}
                          for h in state.get("pulls", {}).get(sha, [])]))
    elif endpoint.startswith(f"repos/{repo}/actions/artifacts?name="):
        name = endpoint.split("name=", 1)[1].split("&", 1)[0]
        print(json.dumps({"artifacts": [
            {"expired": a.get("expired", False),
             "workflow_run": {"id": a["run"], "head_sha": state["run_ids"][str(a["run"])]["head_sha"]}}
            for a in state.get("artifacts", []) if a["name"] == name]}))
    elif endpoint.startswith(f"repos/{repo}/actions/workflows/") and "/runs?" in endpoint:
        name = endpoint.split("/")[-2]
        query = dict(q.split("=", 1) for q in endpoint.split("?", 1)[1].split("&"))
        print(json.dumps({"workflow_runs": [
            r for r in state.get("workflow_runs", [])
            if r["head_sha"] == query["head_sha"]
            and r.get("path", ".github/workflows/ci.yml") == f".github/workflows/{name}"
            and ("branch" not in query or r.get("head_branch", query["branch"]) == query["branch"])
            and ("status" not in query or r.get("conclusion") == query["status"])]}))
    elif endpoint.startswith(f"repos/{repo}/actions/runs/") and "/artifacts?" in endpoint:
        run_id = int(endpoint.split("/")[-2])
        print(json.dumps({"artifacts": [
            {"name": a["name"], "expired": a.get("expired", False)}
            for a in state.get("artifacts", []) if a["run"] == run_id]}))
    elif endpoint.startswith(f"repos/{repo}/actions/runs/") and "/jobs?" in endpoint:
        listed = state.get("run_jobs", {}).get(endpoint.split("/")[-2])
        if listed is None:
            fail("gh: Not Found (HTTP 404)")
        if listed and isinstance(listed[0], list):
            listed = listed.pop(0) if len(listed) > 1 else listed[0]
        print(json.dumps({"jobs": listed}))
    elif endpoint.startswith(f"repos/{repo}/actions/runs/"):
        run = state.get("run_ids", {}).get(endpoint.rsplit("/", 1)[1])
        if run is None:
            fail("gh: Not Found (HTTP 404)")
        print(json.dumps(run))
    elif endpoint == f"repos/{repo}/releases/generate-notes":
        state["generate"] = fields()
        print(state["generated"])
    else:
        fail(f"unexpected endpoint {endpoint}")
else:
    fail(f"unexpected call {args}")
save()
