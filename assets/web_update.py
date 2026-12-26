"""KodoKuru's source updater. Embedded in the server so a pull cannot replace
the worker midway through an update. Only the launcher registers a checkout.
The browser never supplies a path, Git argument, URL, service name or command.
"""
import contextlib
import fcntl
import hashlib
import hmac
import http.client
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import ssl
import stat
import subprocess
import sys
import tempfile
import time

UNIT = "kodokuru.service"
UPSTREAM = "https://github.com/effishen/KodoKuru"
ACTIVE = ("building", "restarting")
RELINK = "Run ./kodokuru.sh from the source folder in a separate terminal. Choose 3 then 4 to link this installation."
BUSY = "Another launcher or update operation is in progress. Wait for it to finish."
CHANGED = "The installation changed. Check the launcher status in a separate terminal."
SOURCE = "Use a clean KodoKuru checkout on main with origin/main as its upstream."
SYSTEMD = "Cannot verify the KodoKuru user service. Check it with the launcher outside the web app."
RECOVER = "Open ./kodokuru.sh in a separate terminal and check the running version."


class Problem(Exception):
    """Only fixed messages from this module may be displayed."""


def require(ok, message):
    if not ok:
        raise Problem(message)


def private(path, folder=False):
    s = path.lstat()
    require((stat.S_ISDIR(s.st_mode) if folder else stat.S_ISREG(s.st_mode))
            and s.st_uid == os.getuid() and not s.st_mode & stat.S_IWOTH, CHANGED)
    return s


def read(path, limit=65536):
    require(private(path).st_size <= limit, CHANGED)
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        return f.read(limit + 1).decode().strip()


def atomic(path, text):
    fd, tmp = tempfile.mkstemp(prefix=".web-update-", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as f:
            f.write((text + "\n").encode())
            f.flush()
            os.fsync(f.fileno())
        os.replace(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


def digest(path):
    private(path)
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def run(argv, error, *, cwd=None, timeout=15, env=None):
    # Never copy process output into a diagnostic, progress message or HTTP error.
    try:
        proc = subprocess.run(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              timeout=timeout, check=False)
    except (OSError, subprocess.TimeoutExpired):
        raise Problem(error) from None
    require(proc.returncode == 0, error)
    return proc.stdout.decode(errors="replace").strip()


@contextlib.contextmanager
def exclusive():
    # Same directory lock as Kido. Reserve a job before starting the worker.
    fd = os.open(Path.home(), os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Problem(BUSY) from None
        yield
    finally:
        os.close(fd)


def git(src, *args, error=SOURCE, timeout=15):
    return run(["git", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false",
                "-c", "protocol.file.allow=never", "-c", "core.sshCommand=ssh -oBatchMode=yes",
                *args], error, cwd=src, timeout=timeout)


def revision(src):
    require(src.is_absolute() and src.resolve() == src and not src.is_relative_to(data / "workspaces"), SOURCE)
    private(src, True)
    private(src / ".git", True)
    private(src / "kodokuru.sh")
    require(git(src, "branch", "--show-current") == "main"
            and git(src, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}") == "origin/main", SOURCE)
    remote = git(src, "remote", "get-url", "origin").removesuffix(".git")
    require(remote.lower() in (UPSTREAM.lower(), "git@github.com:effishen/kodokuru"),
            "This checkout must use the official effishen/KodoKuru origin.")
    require(not git(src, "status", "--porcelain", "--untracked-files=normal"),
            "Local files changed. Keep your work and review the checkout before updating.")
    return git(src, "rev-parse", "--verify", "HEAD")


def load():
    require(state_path.exists(), RELINK)
    s = json.loads(read(state_path))
    require(s.get("home") == str(data) and s.get("schema") == 1, RELINK)
    return s


def save(s, phase, message, **items):
    if phase in ("available", "current", "idle"):
        s["progress"] = []
    s.update(phase=phase, message=message, at=int(time.time()), **items)
    if message:
        entry = f'[{s["at"]}] {phase.upper()} {message}'
        s["progress"] = [*s.get("progress", [])[-15:], entry]
    atomic(state_path, json.dumps(s, ensure_ascii=True))


def staged(s):
    job = s["job"]
    require(re.fullmatch("[0-9a-f]{32}", job), CHANGED)
    return releases / (".web-update-" + job)


def register(src):
    # Called under the launcher lock, after a successful installation.
    print(f"[{int(time.time())}] READ Build at {exe}. Register checkout {src}.", flush=True)
    prior = {}
    if state_path.exists() or state_path.is_symlink():
        private(state_path)
        prior = json.loads(read(state_path))
        require(prior.get("schema") == 1, CHANGED)
        if prior.get("job"):
            print(f"[{int(time.time())}] CHECK Remove any pending build at {staged(prior)}.", flush=True)
            staged(prior).unlink(missing_ok=True)
    commit = ""
    if (src / ".git").is_dir():
        try:
            if not git(src, "status", "--porcelain", "--untracked-files=normal"):
                commit = git(src, "rev-parse", "--verify", "HEAD")
        except Problem:
            pass
    s = dict(schema=1, home=str(data), src=str(src), installed=commit,
             source=read(releases / "SOURCE", 80), version=read(releases / "VERSION", 96))
    if prior.get("previous") and (releases / "kodokuru.prev").is_file():
        s["previous"] = prior["previous"]
    save(s, "idle", "")
    print(f"[{int(time.time())}] WRITE Web update settings to {state_path}.", flush=True)


def info():
    return json.loads(read(data / "run/info.json"))


def control(*args, timeout=10):
    return run(["systemctl", "--user", *args], SYSTEMD, timeout=timeout)


def service_status():
    raw = control("show", UNIT, "--no-pager", "--property=FragmentPath,MainPID,ActiveState,InvocationID")
    fields = dict(x.split("=", 1) for x in raw.splitlines() if "=" in x)
    unit = Path.home() / ".config/systemd/user" / UNIT
    require(fields.get("FragmentPath") == str(unit) and not unit.is_symlink(), SYSTEMD)
    private(unit)
    return fields


def identify(s, pid):
    require(read(releases / "SOURCE", 80) == s["source"]
            and read(releases / "VERSION", 96) == s["version"], CHANGED)
    private(exe)
    live = info()
    require(live["pid"] == pid > 1 and live["tls"] and live["version"] == s["version"]
            and exe.samefile(f"/proc/{pid}/exe"), CHANGED)
    unit = Path.home() / ".config/systemd/user" / UNIT
    if unit.exists() or unit.is_symlink() or UNIT in Path(f"/proc/{pid}/cgroup").read_text():
        unit_info = service_status()
        require(unit_info.get("ActiveState") == "active" and unit_info.get("MainPID") == str(pid)
                and unit_info.get("InvocationID") and shutil.which("systemd-run"), SYSTEMD)
        return unit_info["InvocationID"]
    return ""


def check(s, pid):
    src = Path(s["src"])
    service = identify(s, pid)
    current = revision(src)
    git(src, "fetch", "--no-tags", "--no-recurse-submodules", "origin",
        "refs/heads/main:refs/remotes/origin/main", timeout=45,
        error="Cannot fetch main. Check GitHub access and the checkout history.")
    target = git(src, "rev-parse", "--verify", "refs/remotes/origin/main")
    require(re.fullmatch("[0-9a-f]{40}", target), SOURCE)
    git(src, "merge-base", "--is-ancestor", current, target,
        error="The local branch has separate commits. Review it in a terminal.")
    manifest = git(src, "show", target + ":Cargo.toml")
    version = re.search(r'^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"', manifest, re.M)
    require(version, "Cannot read the version of this release.")
    # Use the same public summary as the source release. Never render it as HTML.
    lines = git(src, "log", "-1", "--format=%B", target).splitlines()
    if lines and lines[0].startswith("Merge pull request "):
        lines.pop(0)
    notes = next((line.strip() for line in lines if line.strip()), "")
    notes = "".join(c for c in notes if c.isprintable())[:600]
    same = target == s["installed"] and current == target
    save(s, "current" if same else "available", "You have the latest version." if same else "",
         base=current, target=target, next_version=version[1], notes=notes, service=service,
         ticket=secrets.token_hex(16), checked=int(time.time()), job="")


def stage_build(s, pid):
    src = Path(s["src"])
    require(identify(s, pid) == s["service"] and revision(src) == s["base"], CHANGED)
    target = s["target"]
    require(re.fullmatch("[0-9a-f]{40}", target)
            and git(src, "rev-parse", "refs/remotes/origin/main") == target, CHANGED)
    git(src, "merge", "--ff-only", "--no-edit", target, timeout=90,
        error="Cannot apply the selected revision. Review your local checkout.")
    require(revision(src) == target, CHANGED)
    script = src / "kodokuru.sh"
    save(s, "building", "Building the web app and server. You can keep working.")
    # This launcher mode cannot install an executable or run system setup.
    env = dict(os.environ, KODOKURU_HOME=str(data), KODOKURU_CACHE=str(cache),
               CARGO_TARGET_DIR=str(src / "target"))
    build = subprocess.Popen([script, "--kido-web-build"], cwd=src, env=env,
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, start_new_session=True)
    try:
        build.wait(timeout=7200)
    except subprocess.TimeoutExpired:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(build.pid, signal.SIGKILL)
        build.wait()
        raise Problem("The build timed out. The current app is still running.") from None
    require(not build.returncode, "Build failed. The current app is still running. Use the launcher in a separate terminal to check dependencies.")
    save(s, "building", "Checking the new executable.")
    require(revision(src) == target and identify(s, pid) == s["service"], CHANGED)
    source = run([script, "kido-source-id"], CHANGED, cwd=src)
    require(re.fullmatch("[0-9a-f]{64}", source), CHANGED)
    built = src / "target/release/kodokuru"
    path = staged(s)
    private(built)
    with built.open("rb") as old, path.open("xb") as new:
        shutil.copyfileobj(old, new)
        new.flush()
        os.fchmod(new.fileno(), 0o700)
        os.fsync(new.fileno())
    checksum = digest(path)
    require(checksum == digest(built) and run([path, "--version"], CHANGED) == "kodokuru " + s["next_version"],
            "The new executable did not pass its version check.")
    save(s, "ready", "Build complete. Restart when you are ready.", checksum=checksum, next_source=source,
         ticket=secrets.token_hex(16))


def stopped():
    lock = data / "run/kodokuru.lock"
    private(lock)
    with lock.open("rb") as f:
        try:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return False
        return True


def stop_manual(pid, binary):
    # Bind the signal to the process we inspected, even if a PID is reused.
    fd = os.pidfd_open(pid)
    try:
        require(pid > 1 and info()["pid"] == pid and binary.samefile(f"/proc/{pid}/exe"), CHANGED)
        signal.pidfd_send_signal(fd, signal.SIGTERM)
    finally:
        os.close(fd)
    end = time.monotonic() + 245
    while not stopped():
        require(time.monotonic() < end, "The server did not stop in time. " + RECOVER)
        time.sleep(.25)


def healthy(before, version, service):
    address = ipaddress.ip_address(before["bind"])
    if address.is_unspecified:
        address = ipaddress.ip_address("127.0.0.1" if address.version == 4 else "::1")
    # The server has a self-signed certificate. Pin the fingerprint recorded
    # by the previous process before sending any HTTP request.
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.minimum_version = ssl.TLSVersion.TLSv1_3
    end = time.monotonic() + 40
    while time.monotonic() < end:
        conn = http.client.HTTPSConnection(str(address), before["port"], timeout=2, context=ctx)
        try:
            now = info()
            pid = now["pid"]
            if (pid > 1 and pid != before["pid"] and now["version"] == version and now["tls"]
                    and now["port"] == before["port"] and now["bind"] == before["bind"]
                    and not stopped() and exe.samefile(f"/proc/{pid}/exe")):
                conn.connect()
                fp = hashlib.sha256(conn.sock.getpeercert(True)).hexdigest()
                require(hmac.compare_digest(fp, before["fingerprint"].replace(":", "").lower()),
                        "The server certificate changed.")
                conn.request("GET", "/api/state")
                result = conn.getresponse()
                if (result.status == 200 and json.loads(result.read(65536)).get("version") == version
                        and (not service or service_status().get("MainPID") == str(pid))):
                    return
        except (OSError, ValueError, http.client.HTTPException):
            pass
        finally:
            conn.close()
        time.sleep(.4)
    raise Problem("The new server did not pass its startup check.")


def start(before, version, service):
    require(stopped(), CHANGED)
    if service:
        control("start", UNIT, timeout=90)
    else:
        env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
        run([exe, "--home", data, "--cache", cache, "--no-update", "--no-doctor",
             "start", "--bind", before["bind"], "--port", str(before["port"])],
            "The server did not start.", timeout=250, env=env)
    healthy(before, version, service)


def link_replace(source, dest, job):
    tmp = releases / (".web-update-link-" + job)
    os.link(source, tmp, follow_symlinks=False)
    try:
        os.replace(tmp, dest)
    finally:
        tmp.unlink(missing_ok=True)


def metadata(source, version):
    atomic(releases / "SOURCE", source)
    atomic(releases / "VERSION", version)


def activate(s, pid):
    before = info()
    path = staged(s)
    require(digest(path) == s["checksum"] and identify(s, pid) == s["service"], CHANGED)
    ipaddress.ip_address(before["bind"])
    require(before["fingerprint"] and 0 < before["port"] < 65536, CHANGED)
    service = s["service"]
    prev = releases / "kodokuru.prev"
    if prev.exists() or prev.is_symlink():
        private(prev)
    link_replace(exe, prev, s["job"])
    old = dict(installed=s["installed"], source=s["source"], version=s["version"])
    save(s, "restarting", "Stopping the current server. Keep this page open to reconnect.", previous=old)
    require(identify(s, pid) == service, CHANGED)
    try:
        if service:
            control("stop", UNIT, timeout=255)
        else:
            stop_manual(pid, prev)
        require(stopped(), CHANGED)
        save(s, "restarting", "Starting the new version and checking HTTPS.")
        os.replace(path, exe)
        metadata(s["next_source"], s["next_version"])
        start(before, s["next_version"], service)
    except Exception:
        # Only restore the executable and its two build markers. Never rewind
        # Git, user data, workspace history, settings or credentials.
        if not stopped() and exe.samefile(prev):
            raise Problem("The original server did not stop. " + RECOVER) from None
        try:
            if service:
                control("stop", UNIT, timeout=255)
            elif not stopped():
                stop_manual(info()["pid"], exe)
            require(stopped(), CHANGED)
            if not exe.samefile(prev):
                link_replace(prev, exe, s["job"])
            metadata(old["source"], old["version"])
            start(before, old["version"], service)
        except Exception:
            raise Problem("Could not verify recovery. " + RECOVER) from None
        save(s, "restored", "The update failed its startup check. The previous version is running again.")
        return
    save(s, "success", "Update complete. The new server passed its startup check.",
         installed=s["target"], source=s["next_source"], version=s["next_version"])


def launch(s):
    # The worker must survive a closed tab and the end of the current server.
    # A child of a systemd service would share its shutdown group. Put the
    # worker in its own transient user unit instead. Never start a second app.
    cmd = [str(exe), "--home", str(data), "--cache", str(cache), "web-update-worker", s["job"]]
    if s["service"]:
        run(["systemd-run", "--user", "--quiet", "--collect", "--property=Type=exec",
             "--property=NoNewPrivileges=yes", "--unit=kodokuru-update-" + s["job"], "--", *cmd],
            "Could not start the separate user service. The app is unchanged.")
    else:
        subprocess.Popen(cmd, cwd=Path.home(), start_new_session=True, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, close_fds=True)


def worker(job):
    # The launcher may still be returning the job ID when the unit starts.
    with contextlib.ExitStack() as stack:
        for _ in range(100):
            try:
                stack.enter_context(exclusive())
                break
            except Problem:
                time.sleep(.1)
        else:
            return
        s = load()
        if (s.get("job") != job or s["phase"] not in ACTIVE or s.get("claimed")
                or not 0 <= time.time() - s["at"] < 45):
            return
        s["claimed"] = True
        try:
            if s["phase"] == "building":
                stage_build(s, s["pid"])
            else:
                activate(s, s["pid"])
        except Problem as exc:
            save(s, "failed", str(exc))
        except Exception:
            save(s, "failed", "The update could not finish. " + RECOVER)
        finally:
            if s["phase"] != "ready":
                staged(s).unlink(missing_ok=True)


def interrupted(s):
    # A running worker holds the launcher lock. Allow a short startup window.
    return s["phase"] in ACTIVE and (s.get("claimed") or time.time() - s["at"] > 45)


def public(s):
    keys = ("installed", "version", "source", "target", "next_version", "notes", "ticket",
            "phase", "message", "checked", "at", "progress")
    return {k: s[k] for k in keys if k in s}


def status(pid):
    if not state_path.exists():
        return dict(phase="unavailable", message=RELINK)
    s = load()
    if interrupted(s):
        try:
            with exclusive():
                s = load()
                if interrupted(s):
                    return dict(phase="failed", message="The update was interrupted. " + RECOVER)
        except Problem:
            pass
    if s["phase"] not in ACTIVE:
        require(exe.samefile(f"/proc/{pid}/exe"), "A different build is installed. Restart with the launcher outside KodoKuru.")
    return public(s)


def request(action, pid, ticket):
    if action == "status":
        return status(pid)
    with exclusive():
        s = load()
        if interrupted(s):
            staged(s).unlink(missing_ok=True)
            save(s, "failed", "The update was interrupted. " + RECOVER)
        require(s["phase"] not in ACTIVE, BUSY)
        if action == "check":
            require(s["phase"] != "ready", "Apply or discard the prepared update first.")
            # Invalidate the last offer before any network request. A failed
            # check must not leave an old version labelled as current.
            save(s, "idle", "", ticket="", checked=None)
            check(s, pid)
        else:
            require(ticket and ticket == s.get("ticket"), "This update request expired. Refresh the page.")
            if action == "discard":
                require(s["phase"] == "ready", CHANGED)
                staged(s).unlink(missing_ok=True)
                save(s, "idle", "Update discarded. The current version is still running.", job="", ticket="")
            else:
                require(identify(s, pid) == s.get("service"), CHANGED)
                if action == "build":
                    require(s["phase"] == "available", CHANGED)
                    save(s, "building", "Preparing the selected revision.", job=secrets.token_hex(16),
                         pid=pid, claimed=False, ticket="")
                else:
                    require(action == "apply" and s["phase"] == "ready", CHANGED)
                    require(s["pid"] == pid and digest(staged(s)) == s["checksum"],
                            "The app or the prepared file changed. Discard this update and check again.")
                    save(s, "restarting", "Starting a separate updater.", claimed=False, ticket="")
                try:
                    launch(s)
                except Exception:
                    staged(s).unlink(missing_ok=True)
                    save(s, "failed", "Could not start the separate updater. The app is unchanged.")
        return public(s)


if __name__ == "__main__":
    os.umask(0o077)
    action, home, arg, *params = sys.argv[1:]
    data = Path(home).absolute()
    releases = data / "releases"
    state_path = releases / "web-update.json"
    exe = releases / "kodokuru"
    os.environ.update(GIT_TERMINAL_PROMPT="0", GIT_ALLOW_PROTOCOL="https:ssh", GIT_OPTIONAL_LOCKS="0")
    try:
        require(os.getuid() != 0 and sys.version_info >= (3, 10), RELINK)
        if not releases.is_dir() and action == "status":
            print(json.dumps(dict(phase="unavailable", message=RELINK)))
            sys.exit(0)
        require(data.resolve() == data and releases.resolve() == releases, CHANGED)
        private(data, True)
        private(releases, True)
        if action == "register":
            register(Path(arg).resolve())
        else:
            cache = Path(arg)
            if action == "worker":
                worker(params[0])
            else:
                print(json.dumps(request(action, int(params[0]), params[1])))
    except (Problem, OSError, ValueError, KeyError, TypeError) as exc:
        reason = str(exc) if isinstance(exc, Problem) else CHANGED
        if action in ("register", "worker"):
            print(f"[{int(time.time())}] ERROR {reason}", file=sys.stderr)
            sys.exit(1)
        print(json.dumps({"error": reason}))
