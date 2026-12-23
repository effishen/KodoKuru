"""Check Linux package locks for the interactive launcher. No persistent state."""

import os
import shlex
import subprocess
import sys
import time
from pathlib import Path

PROC = Path("/proc")
LIMIT = 120
PACKAGES = set("curl git ca-certificates build-essential tar gzip bubblewrap "
               "qemu-system-arm qemu-system-x86 qemu-utils openssh-client openssh-sftp-server".split())
OPTIONS = ["-o", "APT::Color=0", "-o", "Dpkg::Use-Pty=0", "-o", "Dpkg::Progress-Fancy=0"]
TRANSFER = ["-o", "quiet=0", "-o", "Acquire::http::Timeout=20",
            "-o", "Acquire::https::Timeout=20", "-o", "Acquire::Retries=0"]


def log(message):
    print(f"[{int(time.time())}] {message}", flush=True)


def lock_paths():
    config = subprocess.check_output(
        ["/usr/bin/apt-config", "shell", "STATUS", "Dir::State::status/f",
         "LISTS", "Dir::State::lists/d", "ARCHIVES", "Dir::Cache::archives/d"],
        text=True, stderr=subprocess.DEVNULL)
    values = dict(item.split("=", 1) for item in shlex.split(config))
    db = Path(values["STATUS"]).parent
    return (db / "lock-frontend", db / "lock", Path(values["LISTS"]) / "lock",
            Path(values["ARCHIVES"]) / "lock")


def owners(paths):
    # Match the device and inode, not the mere presence of a lock file.
    files = {}
    for path in paths:
        try:
            st = path.stat()
        except FileNotFoundError:
            continue
        files[(os.major(st.st_dev), os.minor(st.st_dev), st.st_ino)] = path
    found = {}
    for entry in (PROC / "locks").read_text().splitlines():
        cols = entry.split()
        if len(cols) < 6 or cols[1] == "->":  # waiting, not holding
            continue
        major, minor, ino = cols[5].split(":")
        key = (int(major, 16), int(minor, 16), int(ino))
        if key in files:
            found.setdefault(int(cols[4]), {})[cols[5]] = files[key]
    return found


def process(pid):
    path = PROC / str(pid)
    raw = (path / "stat").read_bytes()
    before, fields = raw.rsplit(b") ", 1)
    fields = fields.split()
    name = before.split(b"(", 1)[1].decode("ascii", "replace")
    return (pid, int(fields[1]), int(fields[19]), fields[0].decode(), name, path.stat().st_uid)


def arguments(pid):
    return (PROC / str(pid) / "cmdline").read_bytes().decode(errors="replace").rstrip("\0").split("\0")


def source_launcher(parent, launcher):
    # The earlier launcher did not mark APT jobs. Require a live ancestor in
    # this exact checkout and account. Never infer ownership from package names.
    for _ in range(12):
        if parent <= 1:
            break
        pid, parent, start, _, name, uid = process(parent)
        if name != "bash" or uid != os.getuid():
            continue
        argv = arguments(pid)
        if len(argv) > 1 and not argv[1].startswith("-"):
            source = PROC / str(pid) / "cwd" / argv[1]
            if source.resolve(strict=True) == launcher:
                return pid, start
    return None


def candidate(owner, launcher):
    pid, parent, _, state, name, uid = owner
    if name != "apt-get" or state != "T" or uid not in (0, os.getuid()):
        return None
    argv = arguments(pid)
    args = argv[1:]
    if args[:8] == OPTIONS + ["install", "-y"]:
        packages = args[8:]
    elif args[:3] == ["install", "-y", "--no-remove"] and args[-14:] == OPTIONS + TRANSFER:
        packages = args[3:-14]
        if packages[:1] == ["--no-install-recommends"]:
            packages = packages[1:]
    else:
        return None
    if not packages or not set(packages) <= PACKAGES:
        return None
    ancestor = source_launcher(parent, launcher)
    if not ancestor:
        return None
    members = [owner]
    parents = set()
    for entry in PROC.iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            child = process(int(entry.name))
        except (FileNotFoundError, ProcessLookupError):
            continue
        parents.add(child[1])
        if child[1] == pid:
            if child[3:] != ("T", "apt-get", uid) or arguments(child[0]) != argv:
                return None
            members.append(child)
    if any(job[0] in parents for job in members[1:]):
        return None  # More than one level of children is not a known job.
    return ancestor, sorted(members), packages


# Only this fixed, isolated Python command can request sudo, after confirmation.
# The privileged process reads no Python files from the checkout. Bind handles
# before rechecking the lock, the launcher, every child and each start time.
CANCEL = r"""
import os, signal, sys
from pathlib import Path
def require(valid):
    if not valid:
        sys.exit("The job changed or its identity could not be verified.")
def fields(pid):
    return Path('/proc', str(pid), 'stat').read_bytes().rsplit(b') ',1)[1].split()
owner, ancestor, start, uid = map(int, sys.argv[1:5])
keys = set(sys.argv[5].split(','))
jobs = [tuple(map(int, job.split(':'))) for job in sys.argv[6:]]
handles = {pid:os.pidfd_open(pid) for pid, _, _ in jobs}
require(owner in handles)
for pid, parent, birth in jobs:
    path = Path('/proc',str(pid))
    info = fields(pid)
    require(info[0] == b'T' and int(info[1]) == parent and int(info[19]) == birth)
    require(path.stat().st_uid == os.geteuid() and (path/'exe').samefile('/usr/bin/apt-get'))
    if os.geteuid() != uid:
        require(('SUDO_UID=' + str(uid)).encode() in (path/'environ').read_bytes().split(b'\0'))
p = owner
for _ in range(12):
    p = int(fields(p)[1])
    if p == ancestor:
        break
require(p == ancestor and int(fields(p)[19]) == start and Path('/proc',str(p)).stat().st_uid == uid)
for path in Path('/proc').iterdir():
    if not path.name.isdecimal():
        continue
    try:
        parent = int(fields(path.name)[1])
    except (FileNotFoundError, ProcessLookupError):
        continue
    if parent in handles:
        require(int(path.name) in handles)
locks = [line.split() for line in Path('/proc/locks').read_text().splitlines()]
require(keys == {row[5] for row in locks if row[1]!='->' and row[4]==str(owner) and row[5] in keys})
for pid in handles:
    require(fields(pid)[0] == b'T')
for sig in (signal.SIGTERM, signal.SIGCONT):
    for pid in sorted(handles,key=lambda p:p==owner):
        try:
            signal.pidfd_send_signal(handles[pid],sig)
        except ProcessLookupError:
            pass
"""


def stop_job(owner, paths, locks, launcher):
    match = candidate(owner, launcher)
    if not match or not hasattr(os, "pidfd_open") or not sys.stdin.isatty() or not sys.stderr.isatty():
        log("ACTION REQUIRED Check the original terminal. No process was signalled. Run the launcher again after the lock clears.")
        return False
    ancestor, jobs, packages = match
    ids = ", ".join(str(job[0]) for job in jobs)
    log(f"CHECK Suspended KodoKuru install from {launcher}. PIDs {ids}. Packages {' '.join(packages)}")
    answer = f"CANCEL {owner[0]}"
    log(f"ACTION REQUIRED To end this stopped install, type {answer} and press Enter. Press Enter alone to quit.")
    if sys.stdin.readline().strip() != answer:
        log("CANCELLED Leaving the suspended install unchanged.")
        return False
    if owners(paths) != locks or candidate(process(owner[0]), launcher) != match:
        log("ERROR Lock or process changed. No cancellation attempted.")
        return False
    command = ["/usr/bin/python3", "-ISB", "-c", CANCEL, str(owner[0]), str(ancestor[0]),
               str(ancestor[1]), str(os.getuid()), ",".join(locks[owner[0]])]
    command += [f"{pid}:{parent}:{start}" for pid, parent, start, *_ in jobs]
    if owner[5] != os.geteuid():
        command = ["/usr/bin/sudo", "-p", f"[{int(time.time())}] ACTION REQUIRED Enter your sudo password and press Enter. "] + command
    log(f"REQUEST Recheck PIDs {ids}, then send TERM and CONT to the stopped install.")
    if subprocess.run(command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL).returncode:
        log("ERROR Cannot confirm cancellation. Check the original terminal.")
        return False
    return True


def check(launcher):
    paths = lock_paths()
    start = time.monotonic()
    waited = cancelled = False
    while True:
        locks = owners(paths)
        if not locks:
            if waited:
                log("VERIFY Package locks released. Checking package state.")
            return 11 if cancelled else 10 if waited else 0
        waited = True
        elapsed = int(time.monotonic() - start)
        if elapsed >= LIMIT:
            log("ERROR Still locked after 120s. Check the installer and run KodoKuru again when it finishes.")
            return 1
        for pid, files in locks.items():
            if pid <= 0:
                log("ERROR Unknown package lock owner. Check the system package manager.")
                return 1
            try:
                info = process(pid)
            except (FileNotFoundError, ProcessLookupError):
                continue
            _, _, ticks, state, name, _ = info
            age = int(float((PROC / "uptime").read_text().split()[0]) - ticks / os.sysconf("SC_CLK_TCK"))
            label = name if name in ("apt", "apt-get", "dpkg", "unattended-upgr", "packagekitd") else "process"
            activity = "package list update" if paths[2] in files.values() else "package operation"
            if paths[1] in files.values() and name == "dpkg":
                activity = "configuring or unpacking packages"
            state_name = "SUSPENDED" if state in ("T", "t") else "WAIT"
            log(f"{state_name} {label} PID {pid}, state {state}, age {age}s, {activity}. Lock {next(iter(files.values()))}")
            if state in ("T", "t") and not cancelled:
                if len(locks) != 1:
                    log("STOP Several processes hold package locks. Check the original terminals.")
                    return 1
                if not stop_job(info, paths, locks, launcher):
                    return 1
                cancelled = True
        log(f"WAIT Checking automatically for lock release ({elapsed}s of {LIMIT}s).")
        time.sleep(1 if cancelled else 5)


if __name__ == "__main__":
    try:
        sys.exit(check(Path(sys.argv[1]).resolve(strict=True)))
    except (OSError, ValueError, IndexError, KeyError, subprocess.SubprocessError):
        log("ERROR Cannot verify the package manager state. Check the installer and retry.")
        sys.exit(1)
    except KeyboardInterrupt:
        log("CANCELLED Package check stopped.")
        sys.exit(130)
