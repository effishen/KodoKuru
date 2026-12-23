"""Publish an immutable source prerelease from an authorized main workflow."""
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time
import tomllib

APP = "KodoKuru"


def log(message):
    print(f"[{int(time.time())}] {message}", flush=True)


def read(*args):
    return subprocess.check_output(args, text=True).strip()


def git(*args):
    return read("git", *args)


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def summary(revision):
    lines = git("log", "-1", "--format=%B", revision).splitlines()
    if lines and lines[0].startswith("Merge pull request "):
        lines = lines[1:]
    return next((line.strip() for line in lines if line.strip()), "Update the source checkout.")


def version_at(revision):
    data = tomllib.loads(git("show", f"{revision}:Cargo.toml"))
    version = data["workspace"]["package"]["version"]
    require(re.fullmatch(r"\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", version), "Check the Cargo version.")
    return version


def main():
    repo = f"effishen/{APP}"
    start = os.environ["REVISION"]
    require(os.environ["GITHUB_REPOSITORY"] == repo and os.environ["GITHUB_REF"] == "refs/heads/main"
            and re.fullmatch("[a-f0-9]{40}", start) and git("rev-parse", "HEAD") == start,
            "Only publish the selected main revision.")
    log(f"READ {Path.cwd() / 'Cargo.toml'} at {start}")
    revision = start
    version = version_at(revision)
    short = revision[:12]
    tag = f"source-v{version}-{short}"
    prefix = f"{APP}-{version}-{short}"
    title = f"{APP} {version} source · {short}"
    work = Path(os.environ["RUNNER_TEMP"]).resolve()
    archive = work / f"{prefix}.tar.gz"
    notes = work / f"{prefix}.md"
    copy = work / f"{prefix}.download"
    log(f"PACKAGE {revision} from {Path.cwd()} in {archive}")
    git("archive", "--format=tar.gz", f"--prefix={prefix}/", "-o", archive, revision)
    log(f"VERIFY {archive} against {revision}")
    with gzip.open(archive, "rb") as source:
        stamp = subprocess.check_output(["git", "get-tar-commit-id"], input=source.read(1024))
    require(stamp.decode().strip() == revision, "Incorrect source revision.")
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    log(f"VERIFY {archive} SHA-256 {digest}")
    changes = (summary(start) + "\n\nTo update a running source installation, open `./kodokuru.sh` "
               "and choose **3 → 3**. This restarts the app. "
               "This archive contains source code only. The signed Linux binaries are published separately.")
    log(f"WRITE release notes to {notes}")
    notes.write_text(f"{title}\n\n{changes}\n\n"
                     f"Source commit {revision}\n\nSHA-256 {digest}\n")
    # Never move a tag or replace assets on a public release.
    log(f"CHECK {repo} for release {tag}")
    existing = subprocess.run(["gh", "release", "view", tag, "--repo", repo, "--json", "tagName"],
                              stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    if existing.returncode:
        log(f"PUBLISH {archive} and {notes} to {repo} at {tag}")
        subprocess.run(["gh", "release", "create", tag, str(archive), "--repo", repo,
                        "--target", revision, "--prerelease", "--latest=false",
                        "--title", title, "--notes-file", str(notes)], check=True)
    log(f"READ {repo} release {tag} and its tag target")
    target = read("gh", "api", f"repos/{repo}/commits/{tag}", "--jq", ".sha")
    release = json.loads(read("gh", "release", "view", tag, "--repo", repo,
                              "--json", "body,isDraft,isPrerelease,assets,tagName"))
    require(target == revision and release["tagName"] == tag and release["isPrerelease"]
            and not release["isDraft"] and revision in release["body"] and digest in release["body"]
            and version in release["body"] and [v["name"] for v in release["assets"]] == [archive.name],
            "Check the published tag, release notes and file list.")
    log(f"DOWNLOAD {repo} release {tag} to {copy}")
    subprocess.run(["gh", "release", "download", tag, "--repo", repo, "--pattern", archive.name,
                    "--output", str(copy)], check=True)
    require(copy.read_bytes() == archive.read_bytes(), "The published archive differs from the Git archive.")
    log(f"VERIFY {tag} and {copy} match {revision}")


if __name__ == "__main__":
    main()
