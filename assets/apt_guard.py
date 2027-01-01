"""Check Linux package locks for the interactive launcher. No persistent state."""

import hashlib
import os
import shlex
import stat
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

# Keep the SHA-256 of each supported kodokuru.sh when the launcher changes.
# A new checkout at the same pathname cannot identify an old job.
KNOWN_LAUNCHERS = {
    "6a741a7d8bb72b1ecdc99ff2aa9cf1aaeea0a8593e2ec434b72073129f41c60d",  # Kido
    "2dd5a0bbffce393eb6ac3b81292988c680352912e456ce4c2f075a8e35e9d431",  # Web update
    "45459c9a05ac20845a096d48bf81bcf44b063a46fa9ecc84534933a723d7830f",  # Session update label
    "b6cdbae45e0a04928087aca8dd0825c5ae6c6505f80e0eeaa4e9dd8f9e16fa3c",  # Update label
    "611bf6d5d0358d161d7e5ebf496e1eeaa65c9f3682c21084818bad992ad9741b",  # Update status
    "d72fec29658909acbce7936283414aa3366001370d5b2dda543a63a6ce49e4af",  # Launcher menus
    "8ee5bebdd8b9404309a49aaf179b185fa9b3409ccd7ed5e7edd0911909c469fb",  # Data move
    "23e5b93c39159a51841f1fb58d07527d69dac1c1457c86618d242175433905b4",  # Data installation
    "138a1932c49b6d90e85297b24a589e002d05b73f9c097e4d84dd8388523b66c7",  # Kido
    "f903e407b893d5e83912542dc12d917ccffbff8976851ced2fbcdf1409402dcd",  # 4b4ece3
    "31f73c68e59b134f4c92147909930c15eaa2f542056ddf1bf67f457809c6cb1a",  # 5bb8a68
    "e0a2b0b4cd19878729406e260ff5751c7aa0f159caf32f6444f7d10bcf6ac9cb",  # 81d44ac
    "b720e33a11ade6c3d26f5a368f8de4743f04b7d7bd5534c2c243cce0381dac04",  # separate APT stdin
}


class UnverifiedJob(Exception):
    """A specific reason to decline cancellation, safe to display."""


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


def script_identity(st):
    return f"{st.st_dev}:{st.st_ino}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}"


def source_launcher(parent, launcher):
    # Bash holds its script open on fd 255. Pipeline subshells can have
    # identical arguments but no script, so continue to the original Bash.
    # Never resolve cwd through a replacement checkout.
    for _ in range(12):
        if parent <= 1:
            break
        pid, parent, start, _, name, uid = process(parent)
        if name != "bash" or uid != os.getuid():
            continue
        argv = arguments(pid)
        if len(argv) < 2 or argv[1].startswith("-"):
            continue
        script = PROC / str(pid) / "fd/255"
        try:
            st = script.stat()
        except FileNotFoundError:
            continue
        if not stat.S_ISREG(st.st_mode):
            continue
        identity = script_identity(st)
        digest = None
        if st.st_nlink == 0:
            if os.readlink(script) != f"{launcher} (deleted)":
                continue
            if st.st_size > 128 * 1024:
                raise UnverifiedJob("The deleted launcher is larger than any supported version.")
            # Read only the unlinked script, as the calling user. Never run it.
            fd = os.open(script, os.O_RDONLY | os.O_NONBLOCK | os.O_NOCTTY)
            try:
                if script_identity(os.fstat(fd)) != identity:
                    raise UnverifiedJob("The open launcher changed during verification.")
                digest = hashlib.sha256(os.pread(fd, st.st_size, 0)).hexdigest()
            finally:
                os.close(fd)
            if digest not in KNOWN_LAUNCHERS:
                raise UnverifiedJob("The deleted launcher does not match a known KodoKuru version.")
        elif not os.path.samestat(st, launcher.stat()):
            continue
        return pid, start, identity, digest
    raise UnverifiedJob("Cannot verify an open KodoKuru script in the original Bash process.")


def candidate(owner, launcher):
    pid, parent, _, state, name, uid = owner
    if name != "apt-get" or state != "T":
        raise UnverifiedJob("The lock owner is not a stopped apt-get process.")
    if uid not in (0, os.getuid()):
        raise UnverifiedJob("The install belongs to another user.")
    argv = arguments(pid)
    args = argv[1:]
    if args[:8] == OPTIONS + ["install", "-y"]:
        packages = args[8:]
    elif args[:3] == ["install", "-y", "--no-remove"] and args[-14:] == OPTIONS + TRANSFER:
        packages = args[3:-14]
        if packages[:1] == ["--no-install-recommends"]:
            packages = packages[1:]
    else:
        raise UnverifiedJob("The apt-get options do not match a KodoKuru install.")
    if not packages or not set(packages) <= PACKAGES:
        raise UnverifiedJob("The package list does not match KodoKuru dependencies.")
    ancestor = source_launcher(parent, launcher)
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
                raise UnverifiedJob(f"Child PID {child[0]} is not a stopped copy of this apt-get job.")
            members.append(child)
    if any(job[0] in parents for job in members[1:]):
        raise UnverifiedJob("An apt-get child has started another process.")
    return ancestor, sorted(members), packages


# Only this fixed, isolated Python command can request sudo, after confirmation.
# The privileged process reads no Python files from the checkout. Bind handles
# before rechecking the lock, the launcher, every child and each start time.
CANCEL = r"""
import os, signal, sys, time
from pathlib import Path
def require(valid, reason):
    if not valid:
        sys.exit(f"[{int(time.time())}] STOP {reason} No process was signalled.")
def fields(pid):
    return Path('/proc', str(pid), 'stat').read_bytes().rsplit(b') ',1)[1].split()
owner, ancestor, start, uid = map(int, sys.argv[1:5])
keys = set(sys.argv[5].split(','))
script_id = sys.argv[6]
jobs = [tuple(map(int, job.split(':'))) for job in sys.argv[7:]]
handles = {pid:os.pidfd_open(pid) for pid, _, _ in jobs}
require(owner in handles, "The lock owner is missing from the selected processes.")
for pid, parent, birth in jobs:
    path = Path('/proc',str(pid))
    info = fields(pid)
    require(info[0] == b'T' and int(info[1]) == parent and int(info[19]) == birth,
            f"PID {pid} changed or resumed.")
    require(path.stat().st_uid == os.geteuid() and (path/'exe').samefile('/usr/bin/apt-get'),
            f"Cannot verify the executable or owner of PID {pid}.")
    if os.geteuid() != uid:
        require(('SUDO_UID=' + str(uid)).encode() in (path/'environ').read_bytes().split(b'\0'),
                f"Cannot confirm which sudo user started PID {pid}.")
p = owner
for _ in range(12):
    p = int(fields(p)[1])
    if p == ancestor:
        break
require(p == ancestor and int(fields(p)[19]) == start and Path('/proc',str(p)).stat().st_uid == uid,
        "Cannot confirm the original Bash process.")
st = Path('/proc',str(ancestor),'fd/255').stat()
require(f"{st.st_dev}:{st.st_ino}:{st.st_size}:{st.st_mtime_ns}:{st.st_ctime_ns}" == script_id,
        "The open launcher changed after confirmation.")
for path in Path('/proc').iterdir():
    if not path.name.isdecimal():
        continue
    try:
        parent = int(fields(path.name)[1])
    except (FileNotFoundError, ProcessLookupError):
        continue
    if parent in handles:
        require(int(path.name) in handles, "The install has a new child process.")
locks = [line.split() for line in Path('/proc/locks').read_text().splitlines()]
require(keys == {row[5] for row in locks if row[1]!='->' and row[4]==str(owner) and row[5] in keys},
        "The package locks changed after confirmation.")
for pid in handles:
    require(fields(pid)[0] == b'T', f"PID {pid} resumed.")
for sig in (signal.SIGTERM, signal.SIGCONT):
    for pid in sorted(handles,key=lambda p:p==owner):
        try:
            signal.pidfd_send_signal(handles[pid],sig)
        except ProcessLookupError:
            pass
"""


def stop_job(owner, paths, locks, launcher):
    match = candidate(owner, launcher)
    if not hasattr(os, "pidfd_open"):
        log("STOP Python cannot open process handles on this system. No process was signalled. Check the original terminal.")
        return False
    if not sys.stdin.isatty() or not sys.stderr.isatty():
        log("STOP Cancellation needs an interactive terminal. No process was signalled. Run the launcher in a terminal.")
        return False
    ancestor, jobs, packages = match
    ids = ", ".join(str(job[0]) for job in jobs)
    if ancestor[3]:
        log(f"VERIFY The original {launcher} was deleted. The script still open in Bash PID {ancestor[0]} matches a known KodoKuru version.")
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
               str(ancestor[1]), str(os.getuid()), ",".join(locks[owner[0]]), ancestor[2]]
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
    except UnverifiedJob as exc:
        log(f"STOP {exc} No process was signalled. Check the original terminal.")
        sys.exit(1)
    except OSError as exc:
        location = f" at {exc.filename!r}" if exc.filename else ""
        log(f"ERROR Package check failed{location}. {exc.strerror or type(exc).__name__}. Check the original terminal.")
        sys.exit(1)
    except (ValueError, IndexError, KeyError, subprocess.SubprocessError) as exc:
        log(f"ERROR Cannot read APT settings or Linux lock records ({type(exc).__name__}). Check the package manager.")
        sys.exit(1)
    except KeyboardInterrupt:
        log("CANCELLED Package check stopped.")
        sys.exit(130)
