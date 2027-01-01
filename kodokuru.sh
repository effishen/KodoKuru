#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Kido. Edit only the JSON between the first two delimiter lines.
# KIDO NATIVE 1
case "${1:-}" in
    --move-data) ;; # Run the KodoKuru migration hook without a build or startup.
    ""|--install-service|--uninstall-service|menu|--menu|kido-status|kido-version|kido-source-id|launcher-check|launcher-update|install|install-start|uninstall|purge|service-install|service-remove|enable|disable|backup|restore) ;;
    *)
# Explicit CLI and app-specific build operations.
set -euo pipefail
if (( EUID == 0 )); then export PATH=/usr/sbin:/usr/bin:/sbin:/bin; fi

SELF="$(readlink -f "${BASH_SOURCE[0]}")"
ROOT="$(dirname "$SELF")"
LAUNCH_DIR="$PWD"
DATA="${KODOKURU_HOME:-$HOME/KodoKuruData}"
OLD_HOME="${XDG_DATA_HOME:-$HOME/.local/share}/kodokuru"
if [[ -z "${KODOKURU_HOME:-}" && -f "$OLD_HOME/kodokuru.toml" && ! -e "$DATA" ]]; then DATA="$OLD_HOME"; fi
BIN="${KODOKURU_BIN:-$DATA/releases/kodokuru}"
MIN_RUST="1.89"
NODE_MAJOR="22"
NODE_MIRROR="${KODOKURU_NODE_MIRROR:-https://nodejs.org/dist}"
ORIG_ARGS=("$@")

if [ -t 2 ]; then C_Y=$'\033[1;33m' C_R=$'\033[1;31m' C_0=$'\033[0m'; else C_Y="" C_R="" C_0=""; fi
say() { printf '[%s] %skodokuru.sh:%s %s\n' "$(date +%s)" "$C_Y" "$C_0" "$*" >&2; }
die() { printf '[%s] %skodokuru.sh:%s %s\n' "$(date +%s)" "$C_R" "$C_0" "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

# Host management must work even on a clean VPS without Rust, Node or an
# application cache. Never elevate from the web account or run its checkout
# with sudo. Root goes straight to the local administration menu.
host_menu() {
  if (( EUID == 0 )); then
    local path="$ROOT/assets/kodokuru-host.sh"
    while [[ "$path" != / ]]; do
      [[ ! -L "$path" && $(stat -c %u "$path") == 0 && $((8#$(stat -c %a "$path") & 022)) == 0 ]] ||
        die "Host management needs a trusted root-owned checkout. Check $path."
      path="$(dirname "$path")"
    done
  fi
  exec /bin/bash "$ROOT/assets/kodokuru-host.sh" "$@"
}
if [[ "${1:-}" == host ]]; then
  shift
  host_menu "$@"
fi
KIDO_NATIVE=""
case "${1:-}" in
  --kido-resume)
    shift
    [[ -x "$BIN" ]] || die "Rebuild before restarting."
    exec "$BIN" --no-update --no-doctor start "$@";;
  --kido-build|--kido-web-build|--kido-prepare|--kido-activate|--kido-start|--kido-restart)
    KIDO_NATIVE="$1"
    set -- --no-update start
    if [[ "$(id -un)" == kodokuru ]]; then
      set -- "$@" --bind 127.0.0.1
      if [[ ! -e /dev/kvm ]]; then set -- --no-doctor "$@"; fi
    fi
    ;;
esac

# ------------------------------------------------------------ parse arguments
# Take --update / --force-restart (this script's own); read, but pass on,
# the binary's options this script also cares about.
CMD=""
CMD_POS=-1
NO_UPDATE=0
NO_DOCTOR=0
CACHE_ARG=""
INFO_ONLY=0
WANT_UPDATE=0
WANT_RESTART=0
PASS=()   # arguments for the binary
GLOBAL=() # --home/--cache, to ask the binary whether KodoKuru is running
args=("$@")
i=0
while [ $i -lt ${#args[@]} ]; do
  a="${args[$i]}"
  case "$a" in
    --update) WANT_UPDATE=1; i=$((i + 1)); continue ;;
    --force-restart) WANT_RESTART=1; i=$((i + 1)); continue ;;
    --no-update) NO_UPDATE=1 ;;
    --no-doctor) NO_DOCTOR=1 ;;
    --cache) GLOBAL+=("$a" "${args[$((i + 1))]:-}"); PASS+=("$a"); i=$((i + 1)); CACHE_ARG="${args[$i]:-}"; a="$CACHE_ARG" ;;
    --cache=*) CACHE_ARG="${a#--cache=}"; GLOBAL+=("$a") ;;
    --home) GLOBAL+=("$a" "${args[$((i + 1))]:-}"); PASS+=("$a"); i=$((i + 1)); a="${args[$i]:-}"; DATA=$a ;;
    --home=*) GLOBAL+=("$a"); DATA=${a#--home=} ;;
    -h | --help | -V | --version) INFO_ONLY=1 ;;
    -*) ;;
    *) [ -z "$CMD" ] && CMD="$a" && CMD_POS=${#PASS[@]} ;;
  esac
  PASS+=("$a")
  i=$((i + 1))
done
[[ -n "$DATA" ]] || die "Choose a data folder."
if [[ "$DATA" != /* ]]; then DATA="$LAUNCH_DIR/$DATA"; fi
BIN="${KODOKURU_BIN:-$DATA/releases/kodokuru}"
if [[ -z "${KODOKURU_BIN:-}" && ( -L "$DATA" || -L "$DATA/releases" || -L "$BIN" ) ]]; then
  die "Check the data folder and program links at $DATA/releases before starting."
fi
# `restart` and `update` (in a git checkout) mean the same as the flags.
case "$CMD" in
  restart) WANT_RESTART=1 ;;
  update) [ -d "$ROOT/.git" ] && WANT_UPDATE=1 ;;
esac
case "$CMD" in
  "" | start | restart | update) HEAVY=1 ;; # may update, install and build
  *) HEAVY=0 ;;                              # stop/status/logs/doctor/help: just run
esac
[ $INFO_ONLY -eq 1 ] && HEAVY=0
[ $NO_UPDATE -eq 1 ] && WANT_UPDATE=0

update_checkout() {
  [ $NO_UPDATE -eq 1 ] && return 0
  if [[ ! -e "$ROOT/.git" ]]; then
    [[ -z "$KIDO_NATIVE" ]] || die "Missing Git checkout at $ROOT."
    return 0
  fi
  cd "$ROOT"
  if ! git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then
    [[ -z "$KIDO_NATIVE" ]] || die "Set the upstream branch for $ROOT before updating."
    return 0
  fi
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    [[ -z "$KIDO_NATIVE" ]] || die "Local changes at $ROOT. Keep them and review the checkout first."
    say "local changes in the checkout — skipping git pull"
    return 0
  fi
  local before after
  before="$(git rev-parse HEAD)"
  say "UPDATE Source code at $ROOT"
  if ! GIT_TERMINAL_PROMPT=0 git pull --ff-only -q 2>/dev/null; then
    [[ -z "$KIDO_NATIVE" ]] || die "Cannot update $ROOT. Check Git access and branch history. No build or restart."
    say "git pull failed (offline or diverged) — continuing with the current version"
    return 0
  fi
  after="$(git rev-parse HEAD)"
  if [ "$before" != "$after" ]; then
    PULLED=1
    say "updated $(git log --oneline "$before..$after" | wc -l | tr -d ' ') commit(s)"
    if [[ "$KIDO_NATIVE" != --kido-source ]] && ! git diff --quiet "$before" "$after" -- kodokuru.sh; then
      say "the launcher itself changed; restarting it"
      cd "$LAUNCH_DIR"
      exec "$SELF" "${ORIG_ARGS[@]}"
    fi
  else
    say "KEEP Source code is current at $ROOT."
  fi
}
if [[ "${1:-}" == --kido-source ]]; then
  NO_UPDATE=0
  KIDO_NATIVE=--kido-source
  update_checkout
  exit 0
fi

CACHE="${CACHE_ARG:-${KODOKURU_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/kodokuru}}"
mkdir -p "$CACHE/tools"
# Resolve a relative --cache before the update check changes directories.
CACHE="$(realpath -- "$CACHE")"
export PATH="$HOME/.cargo/bin:$PATH"
[ -x "$CACHE/tools/node/bin/node" ] && export PATH="$CACHE/tools/node/bin:$PATH"
export KODOKURU_LAUNCHER=1
# How you ran this script, so the binary's hints use the same command.
export KODOKURU_LAUNCHER_CMD="$0"

[ "$(uname -s)" = "Linux" ] || say "warning: only Linux is supported so far ($(uname -s) detected)"

if [[ "$KIDO_NATIVE" == --kido-web-build ]]; then
  # Only compile for the separate updater. Do not install system packages,
  # request elevated permissions or replace the active release.
  (( EUID != 0 )) || die "Use the regular application account."
  SUDO=__none__
elif [ "$(id -u)" -eq 0 ]; then
  SUDO=""
  [ $HEAVY -eq 1 ] && say "warning: running as root — VM environments need a normal user (Lima refuses root)"
elif [ "$(id -un)" = kodokuru ]; then
  # A locked service account cannot answer a sudo prompt.
  SUDO="__none__"
elif have sudo; then
  SUDO="sudo"
else
  SUDO="__none__"
fi

as_root() {
  if [ "$SUDO" = "__none__" ]; then
    die "need root to run: $* (install sudo or run that command as root)"
  fi
  $SUDO "$@"
}

# -------------------------------------------------------- system packages
apt_missing() {
  local missing=() p
  for p in "$@"; do
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -xE '(install|hold) ok installed' >/dev/null || missing+=("$p")
  done
  echo "${missing[@]:-}"
}

# Keep the terminal and apt-install.log in sync, including quiet periods.
apt_line() { printf '[%(%s)T] %s\n' -1 "$*"; }

# APT draws the current transfer on one changing line. Keep readable samples
# and APT's measured rate. Only APT's own network timeout can stop a transfer.
apt_progress() {
  local step=$1 start=$SECONDS line="" chunk status seen=0
  local reading last="" printed="" sample=-5 changed=$SECONDS waited=-10 network=0 other=0 issue=0
  while :; do
    status=0
    IFS= read -r -t 10 chunk || status=$?
    line+="$chunk"
    if (( status > 128 )); then
      if [[ $SUDO == sudo && $seen == 0 ]]; then
        apt_line "WAIT No output from $step yet ($((SECONDS - start))s). Check for a sudo prompt above. Otherwise, wait."
      else
        apt_line "WAIT $step has run for $((SECONDS - start))s. Waiting for the next message."
      fi
      continue
    fi
    case "$line" in
      [0-9]*'% ['*)
        # Ignore changes to the ETA when checking for a repeated reading.
        reading="${line%]*}]"
        if [[ $reading != "$last" ]]; then
          last=$reading
          changed=$SECONDS
        fi
        if (( SECONDS - changed >= 10 )); then
          if (( SECONDS - waited >= 10 )); then
            apt_line "WAIT $step has shown the same reading for $((SECONDS - changed))s. $reading"
            waited=$SECONDS
          fi
        elif (( SECONDS - sample >= 3 )) && [[ $line != "$printed" && ( $line == *B/* || $line == *B/s* ) ]]; then
          apt_line "DOWNLOAD ${line%% *} overall ${line#* }"
          printed=$line
          sample=$SECONDS
        fi ;;
      *'... '[0-9]*%|"") ;;
      "Waiting for cache lock:"*) apt_line "WAIT APT will retry automatically. $line" ;;
      *)
        apt_line "APT $line"
        case "$line" in
          *": dpkg was interrupted,"*) issue=76 ;;
          *": Could not get lock "*|*": Unable to acquire the dpkg frontend lock "*) issue=77 ;;
          "E: Failed to fetch "*|"Error: Failed to fetch "*)
            case "$line" in
              *"timed out"*|*"Connection failed"*|*"Connection refused"*|*"Connection reset"*|\
              *"Could not connect"*|*"Unable to connect"*|*"Temporary failure resolving"*|\
              *"Could not resolve"*|*"Network is unreachable"*|*" 502 "*|*" 503 "*|*" 504 "*) network=1 ;;
              *) other=1 ;;
            esac ;;
          *": Unable to fetch some archives"*|*": Some files failed to download"*) ;;
          "E: "*|"Error: "*|*"Hash Sum mismatch"*|*"Certificate verification failed"*) other=1 ;;
        esac ;;
    esac
    (( status == 0 )) || break
    seen=1
    line=""
  done
  # Signal a recoverable transfer error only after draining all output.
  if (( issue )); then return "$issue"; fi
  if (( network && !other )); then return 75; fi
  return 0
}

apt_admin() {
  local -a prompt=()
  if [[ $SUDO == sudo ]]; then
    prompt=(-p "$(apt_line "ACTION REQUIRED Enter your sudo password for $1 and press Enter.") ")
  fi
  shift
  as_root "${prompt[@]}" "$@"
}

apt_run() {
  local step=$1 start=$SECONDS
  shift
  local -a result options=()
  if [[ $1 == apt-get ]]; then
    options=(-o APT::Color=0 -o Dpkg::Use-Pty=0 -o Dpkg::Progress-Fancy=0 -o quiet=0
      -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20 -o Acquire::Retries=0)
    if [[ ! -x /usr/bin/python3 ]]; then options+=(-o DPkg::Lock::Timeout=120); fi
  fi
  # APT can suspend its dpkg child when sudo gives it terminal input but
  # output goes to a pipe. Keep this noninteractive job off stdin. sudo
  # still reads its password from the controlling terminal.
  if apt_admin "$step" env DEBIAN_FRONTEND=noninteractive LC_ALL=C COLUMNS=200 "$@" "${options[@]}" </dev/null 2>&1 |
      stdbuf -o0 tr '\r' '\n' |
      sed -u -E 's/\x1b\[[0-9;?]*[[:alpha:]]//g; s/[[:cntrl:]]/ /g; s/ +$//; s/  +/ /g;
                 s#(://)[^/[:space:]]+@#\1[redacted]@#g;
                 s#(://[^?[:space:]]*)\?[^[:space:]]+#\1?[redacted]#g' |
      apt_progress "$step"; then
    apt_line "DONE $step finished in $((SECONDS - start))s."
  else
    result=("${PIPESTATUS[@]}")
    if [[ ${result[*]} == "100 0 0 75" && $step == "apt-get install" ]]; then return 75; fi
    if [[ ${result[*]} == "100 0 0 76" || ${result[*]} == "100 0 0 77" ]]; then return "${result[3]}"; fi
    if (( result[0] == 0 )); then
      apt_line "ERROR Could not read progress from $step."
    else
      apt_line "ERROR $step failed (exit ${result[0]})."
    fi
    return 1
  fi
}

apt_wait() {
  local status=0
  if [[ ! -x /usr/bin/python3 ]]; then
    apt_line "WARN No system Python. Use APT's own lock wait. Cancellation unavailable."
    return 0
  fi
  apt_line "CHECK Read package lock owners from /proc/locks."
  /usr/bin/python3 -ISB "$ROOT/assets/apt_guard.py" "$SELF" || status=$?
  case $status in
    0) ;;
    10|11) need_check=1 ;;
    *) return 1 ;;
  esac
}

apt_verify() {
  local audit answer
  apt_line "CHECK Run dpkg --audit."
  audit="$(apt_admin "package check" env LC_ALL=C dpkg --audit)" || return 1
  if [[ -n $audit || $1 == 76 ]]; then
    if ! can_ask; then
      apt_line "STOP Package setup is incomplete. Run the launcher in a terminal to review the repair."
      return 1
    fi
    apt_line "ACTION REQUIRED Package setup is incomplete. Type REPAIR and press Enter to configure all pending packages. Press Enter alone to quit."
    if ! read -r answer || [[ $answer != REPAIR ]]; then
      apt_line "STOP No package repair requested. Check sudo dpkg --audit before retrying."
      return 1
    fi
    apt_wait || return 1
    apt_line "RUN dpkg --configure --pending"
    apt_run "dpkg --configure --pending" dpkg --configure --pending || return 1
    apt_line "CHECK Run dpkg --audit again."
    audit="$(apt_admin "package check" env LC_ALL=C dpkg --audit)" || return 1
    if [[ -n $audit ]]; then
      apt_line "ERROR Packages still need attention. Check sudo dpkg --audit."
      return 1
    fi
  fi
  apt_line "CHECK Verify package dependencies."
  apt_run "apt-get check" apt-get check || {
    apt_line "ERROR Review the package errors above before restarting setup."
    return 1
  }
}

apt_step() {
  local need_check=0 status=0 attempt
  for ((attempt=1; attempt<=2; attempt++)); do
    apt_wait || return 1
    if (( need_check )); then apt_verify "$status" || return 1; fi
    apt_line "RUN apt-get $*"
    apt_run "apt-get $1" apt-get "$@" && return 0
    status=$?
    if (( status != 76 && status != 77 )); then return "$status"; fi
    need_check=1
  done
  apt_line "ERROR APT is still busy or interrupted. Check the package manager before retrying."
  return 1
}

# Ask APT for the files still missing from its cache. Use the original index
# and SHA-256. Never send a private repository URL or credentials to a mirror.
apt_recover() {
  local plan cache uri file size digest extra target src dst
  local -a urls=() files=() hashes=()
  local origin='^https?://(([a-z]{2}\.)?archive|security)\.ubuntu\.com/ubuntu/(pool/[A-Za-z0-9_+~%./-]+\.deb)$'
  local name='^[a-z0-9][a-z0-9.+-]*_[A-Za-z0-9+~%.:-]+_[a-z0-9-]+\.deb$'
  apt_line "CHECK Read the remaining downloads and SHA-256 checksums from APT."
  plan="$(apt_admin "APT download list" env LC_ALL=C apt-get --print-uris --download-only \
    -o Acquire::ForceHash=SHA256 install "$@" 2>/dev/null)" || {
    apt_line "ERROR APT could not list the missing packages."
    return 1
  }
  while read -r uri file size digest extra; do
    [[ $uri == \'*\' ]] || continue
    uri=${uri:1:-1}
    if [[ ! $file =~ $name || ! $size =~ ^[0-9]+$ || ! $digest =~ ^SHA256:[a-fA-F0-9]{64}$ || -n $extra ]]; then
      apt_line "ERROR APT did not supply a valid package name, size and SHA-256 checksum."
      return 1
    fi
    if [[ $uri == *'..'* || ! $uri =~ $origin ]]; then
      apt_line "SKIP Automatic retry is available only for Ubuntu archive packages."
      return 1
    fi
    target=archive.ubuntu.com
    if [[ ${BASH_REMATCH[1]} == archive ]]; then target=security.ubuntu.com; fi
    urls+=("https://$target/ubuntu/${BASH_REMATCH[3]}")
    files+=("$file")
    hashes+=("$digest")
  done <<<"$plan"
  (( ${#files[@]} )) || return 1
  apt_line "CHECK Read the configured APT archive directory."
  cache="$(apt_admin "APT cache location" apt-config shell ARCHIVES Dir::Cache::archives/d)" || return 1
  [[ $cache =~ ^ARCHIVES=\'(/[^\'[:cntrl:]]+/)\'$ ]] || return 1
  cache=${BASH_REMATCH[1]}
  local i
  for i in "${!files[@]}"; do
    dst="$cache${files[i]}"
    src="${cache}partial/${files[i]}"
    apt_line "RETRY Download $((i+1)) of ${#files[@]} from ${urls[i]} to $src"
    apt_run "Ubuntu mirror download" /usr/lib/apt/apt-helper -o Acquire::https::AllowRedirect=false download-file \
      "${urls[i]}" "$src" "${hashes[i]}" || return 1
    apt_line "VERIFY SHA-256 matched for $src"
    apt_line "MOVE $src to $dst"
    apt_admin "APT cache" mv -nT -- "$src" "$dst" || return 1
  done
}

apt_install() {
  local status=0
  apt_step install -y --no-remove "$@" || status=$?
  (( status == 0 )) && return 0
  (( status == 75 )) || return 1
  apt_line "WARN APT could not download a package. Checking for an Ubuntu mirror."
  if ! apt_recover -y --no-remove "$@"; then
    apt_line "ERROR No verified Ubuntu download was available. Check the network and the APT errors above."
    return 1
  fi
  apt_line "RETRY Run APT once with the verified packages."
  apt_step install -y --no-remove "$@" || { apt_line "ERROR APT failed again. Stopping."; return 1; }
}

install_apt_packages() {
  local remaining package
  local -a regular=()
  apt_line "CHECK Missing system packages ($#) $*"
  apt_line "UPDATE Refreshing package lists."
  apt_step update || return 1
  apt_line "INSTALL Downloading and installing the missing packages."
  for package in "$@"; do
    if [[ $package == openssh-sftp-server ]]; then
      # Lima needs the SFTP executable. The recommended SSH daemon is optional.
      apt_line "INSTALL SFTP support without the optional SSH server."
      apt_install --no-install-recommends "$package" || return 1
    else
      regular+=("$package")
    fi
  done
  if (( ${#regular[@]} )); then apt_install "${regular[@]}" || return 1; fi
  remaining="$(apt_missing "$@")"
  if [[ -n $remaining ]]; then
    apt_line "ERROR These packages are still missing after installation. $remaining"
    return 1
  fi
  apt_line "VERIFY Installed $*"
}

install_packages() {
  # bubblewrap: the sandbox for Claude Code engines (Claude Code itself is
  # installed from the web interface, only if you add a Claude engine).
  local base=(curl git ca-certificates build-essential tar gzip bubblewrap)
  local vm=()
  if [ $NO_DOCTOR -eq 0 ]; then
    case "$(uname -m)" in
      aarch64 | arm64) vm+=(qemu-system-arm) ;;
      *) vm+=(qemu-system-x86) ;;
    esac
    vm+=(qemu-utils openssh-client openssh-sftp-server)
  fi
  if have apt-get && have dpkg-query; then
    local missing
    missing="$(apt_missing "${base[@]}" "${vm[@]}")"
    if [ -n "$missing" ]; then
      if [ "$NO_DOCTOR" = 1 ] || [ "$SUDO" = __none__ ]; then
        say "ACTION REQUIRED Missing packages: $missing"
        if [ "$NO_DOCTOR" = 0 ] && [ "$(id -un)" = kodokuru ] && [ -x /usr/local/sbin/kodokuru-host ]; then
          # Only a fixed group can be requested. No package list crosses the socket.
          local group=vm-dependencies
          if [ -n "$(apt_missing "${base[@]}")" ]; then group=dependencies; fi
          say "REQUEST $group with /usr/local/sbin/kodokuru-host. A host administrator must approve."
          if /usr/local/sbin/kodokuru-host request "$group"; then
            die "Request recorded. Check the host terminal. Run $SELF again after installation."
          fi
        fi
        die "As an administrator, run apt-get update and apt-get install $missing. Then run $SELF again as $(id -un)."
      fi
      local log="$CACHE/apt-install.log" packages
      read -r -a packages <<<"$missing"
      say "WRITE Package log to $log"
      : >"$log" || die "Cannot write the package log to $log"
      install_apt_packages "${packages[@]}" | tee -a "$log" >&2 ||
        die "Package setup failed. Check $log"
    fi
  else
    for c in curl git cc tar; do
      have "$c" || die "missing '$c'. Install: ${base[*]} ${vm[*]} with your package manager, then run again."
    done
    if [ ${#vm[@]} -gt 0 ] && ! have qemu-img; then
      say "for VMs install with your package manager: QEMU, qemu-img, ssh, sftp-server"
    fi
  fi
}

# KVM access: join the kvm group and re-run under it without logging out.
ensure_kvm() {
  [ $NO_DOCTOR -eq 1 ] && return 0
  if [ ! -e /dev/kvm ]; then
    say "note: /dev/kvm is missing, so VM environments won't work."
    say "      On Proxmox: enable nested virtualization on the host and set this VM's CPU type to 'host' (see README)."
    return 0
  fi
  [ "$(id -u)" -eq 0 ] && return 0
  [ -r /dev/kvm ] && [ -w /dev/kvm ] && return 0
  if [ "$SUDO" = __none__ ]; then
    say "ACTION REQUIRED An administrator can grant $(id -un) access to /dev/kvm with the kvm group. Log in again after that change."
    return 0
  fi
  if ! id -nG "$USER" | tr ' ' '\n' | grep -x kvm >/dev/null; then
    say "adding $USER to the kvm group for VM access"
    as_root usermod -aG kvm "$USER"
  fi
  if [ -z "${KODOKURU_KVM_REEXEC:-}" ] && have sg && grep -q '^kvm:' /etc/group; then
    say "re-running with kvm group access (no logout needed)"
    export KODOKURU_KVM_REEXEC=1
    cd "$LAUNCH_DIR"
    exec sg kvm -c "$(printf '%q ' "$SELF" "${ORIG_ARGS[@]}")"
  fi
  say "note: log out and back in so the kvm group takes effect"
}

# ------------------------------------------------------------------- Rust
version_ge() { [ "$(printf '%s\n%s\n' "$2" "$1" | sort -V | head -n1)" = "$2" ]; }

ensure_rust() {
  if ! have cargo; then
    say "installing Rust (rustup, current user only)"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path
    export PATH="$HOME/.cargo/bin:$PATH"
  fi
  local v info
  # The presence of a rustup proxy does not mean a compiler is selected.
  if ! info="$(rustc --version 2>&1)"; then
    if ! have rustup || [ -n "${RUSTUP_TOOLCHAIN:-}" ] ||
       [[ "$info" != *"no default is configured"* && "$info" != *"no default toolchain"* ]]; then
      die "VERIFY $(command -v rustc || echo rustc) failed. $info"
    fi
    say "CHECK No default Rust toolchain. Checking stable for this launch."
    if ! rustup run stable rustc --version >/dev/null 2>&1; then
      say "INSTALL Stable Rust for $(id -un) under ${RUSTUP_HOME:-$HOME/.rustup}"
      rustup toolchain install stable --profile minimal --no-self-update || die "INSTALL stable Rust failed"
    fi
    export RUSTUP_TOOLCHAIN=stable
    info="$(rustc --version)" || die "VERIFY stable Rust failed"
    say "VERIFY $info"
  fi
  v="$(awk '{print $2}' <<<"$info")"
  if ! version_ge "$v" "$MIN_RUST"; then
    if have rustup; then
      say "updating Rust $v → stable (need $MIN_RUST+)"
      rustup update stable --no-self-update
    else
      die "Rust $v is too old (need $MIN_RUST+) and was not installed with rustup. Install rustup: https://rustup.rs"
    fi
  fi
}

# ------------------------------------------------------------------- Node
ensure_node() {
  if have node && have npm; then
    local v
    v="$(node --version | sed 's/^v//')"
    version_ge "$v" "20.0.0" && return 0
    say "system Node $v is too old (need 20+); installing Node $NODE_MAJOR into the cache"
  else
    say "installing Node $NODE_MAJOR into the cache ($CACHE/tools/node)"
  fi
  local arch
  case "$(uname -m)" in
    x86_64) arch=x64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *) die "no Node build for $(uname -m); install Node 20+ yourself" ;;
  esac
  local url="$NODE_MIRROR/latest-v${NODE_MAJOR}.x"
  local sums file sha tmp
  sums="$(curl -fsSL "$url/SHASUMS256.txt")" || die "cannot reach $url; install Node 20+ yourself (or set KODOKURU_NODE_MIRROR)"
  file="$(echo "$sums" | awk -v a="linux-$arch.tar.gz" '$2 ~ a"$" {print $2; exit}')"
  sha="$(echo "$sums" | awk -v f="$file" '$2 == f {print $1}')"
  [ -n "$file" ] || die "no Node download found for linux-$arch"
  tmp="$(mktemp -d)"
  curl -fsSL "$url/$file" -o "$tmp/$file"
  echo "$sha  $tmp/$file" | sha256sum -c --quiet - || { rm -rf "$tmp"; die "Node download checksum mismatch"; }
  rm -rf "$CACHE/tools/node.new" && mkdir -p "$CACHE/tools/node.new"
  tar -xzf "$tmp/$file" -C "$CACHE/tools/node.new" --strip-components=1
  rm -rf "$CACHE/tools/node" "$tmp" && mv "$CACHE/tools/node.new" "$CACHE/tools/node"
  export PATH="$CACHE/tools/node/bin:$PATH"
  say "installed $(node --version)"
}

# ----------------------------------------------------------------- update


UPDATE_CHECKED=0

# Is an update available? Says so (with the newest commits) and returns 0.
update_available() {
  [ $NO_UPDATE -eq 1 ] && return 1
  [ -d "$ROOT/.git" ] || return 1
  cd "$ROOT"
  git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1 || return 1
  if ! timeout 20 git fetch -q 2>/dev/null; then
    say "couldn't check for updates (offline?)"
    return 1
  fi
  UPDATE_CHECKED=1
  local behind
  behind="$(git rev-list --count 'HEAD..@{u}' 2>/dev/null || echo 0)"
  [ "$behind" -gt 0 ] || return 1
  say "an update is available: $behind new commit(s)"
  git log --oneline --no-decorate -5 'HEAD..@{u}' | sed 's/^/      /' >&2
  [ "$behind" -gt 5 ] && say "      …"
  return 0
}

can_ask() { [ -t 0 ] && [ -t 2 ]; }

# ask "question" → true on y/yes. Only call when can_ask.
ask() {
  local ans=""
  printf '%skodokuru.sh:%s %s [y/N] ' "$C_Y" "$C_0" "$1" >&2
  read -r ans || ans=""
  case "$ans" in y | Y | yes | YES | Yes) return 0 ;; *) return 1 ;; esac
}

# Updating is always deliberate: look for an update, say so, and (when
# asking is possible and $1 is "ask") ask before pulling.
offer_update() {
  update_available || return 0
  if [ "$1" = "ask" ] && can_ask; then
    if ask "update now?"; then
      update_checkout
    else
      say "not updating; to update later: $0 --update"
    fi
  else
    say "to install it: $0 --update"
  fi
}

# ------------------------------------------------------------------ build
newer_than() { # newer_than TARGET PATH... → true if any file in PATHs is newer
  local target="$1"
  shift
  [ -e "$target" ] || return 0
  [ -n "$(find "$@" -newer "$target" -type f -print -quit 2>/dev/null)" ]
}

build_web() {
  local w="$ROOT/web" out="$ROOT/web/dist/index.html"
  if [[ "$KIDO_NATIVE" != --kido-web-build ]] && [ -f "$out" ] && ! grep -q "has not been built" "$out" &&
    ! newer_than "$out" "$w/src" "$w/index.html" "$w/package.json" "$w/package-lock.json" "$w/vite.config.ts"; then
    return 0
  fi
  ensure_node
  cd "$w"
  if [ ! -d node_modules ] || newer_than node_modules/.package-lock.json package-lock.json; then
    say "installing web dependencies"
    npm ci --no-audit --no-fund --loglevel=error
  fi
  say "building the web UI"
  npm run build --silent >/dev/null
}

build_rust() {
  ensure_rust
  cd "$ROOT"
  local built="${CARGO_TARGET_DIR:-$ROOT/target}/release/kodokuru" dir="$DATA/releases" id version temp
  id="$("$SELF" kido-source-id)"
  [[ "$id" =~ ^[[:xdigit:]]{64}$ && "$id" == "$BUILD_ID" ]] || die "Source changed during the build. Retry."
  say "BUILD KodoKuru from $ROOT. The first build can take several minutes."
  cargo build --locked --release -p kodokuru
  [[ -x "$built" && "$("$SELF" kido-source-id)" == "$id" ]] || die "Check the build output and source at $ROOT."
  REBUILT=1
  if [[ -n "${KODOKURU_BIN:-}" || "$KIDO_NATIVE" == --kido-web-build ]]; then return 0; fi
  version="$("$built" --version)"
  [[ "$version" == "kodokuru "* ]] || die "Cannot verify $built."
  (umask 077; mkdir -p "$dir")
  [[ -O "$DATA" && -O "$dir" && ! -L "$dir" && ! -L "$DATA" ]] || die "Check ownership at $dir."
  for temp in "$BIN" "$dir/SOURCE" "$dir/VERSION"; do
    [[ ! -L "$temp" && ( ! -e "$temp" || ( -f "$temp" && -O "$temp" ) ) ]] || die "Preserving unexpected path $temp."
  done
  # Do not replace the running executable with a byte-for-byte copy.
  if [[ -x "$BIN" && -f "$dir/SOURCE" && -f "$dir/VERSION" &&
        "$(<"$dir/SOURCE")" == "$id" && "$(<"$dir/VERSION")" == "${version#kodokuru }" ]] &&
     cmp -s "$built" "$BIN"; then
    say "KEEP $BIN is already up to date."
    return 0
  fi
  say "INSTALL $built in $dir"
  temp=$(mktemp "$dir/.install.XXXXXXXX")
  if ! install -m 0700 "$built" "$temp" || ! cmp -s "$built" "$temp" ||
     ! mv -fT "$temp" "$BIN"; then
    unlink "$temp"
    die "Could not install $BIN."
  fi
  temp=$(mktemp "$dir/.version.XXXXXXXX")
  printf '%s\n' "${version#kodokuru }" > "$temp"
  mv -fT "$temp" "$dir/VERSION"
  temp=$(mktemp "$dir/.source.XXXXXXXX")
  printf '%s\n' "$id" > "$temp"
  mv -fT "$temp" "$dir/SOURCE"
  say "VERIFY Installed $version at $BIN from ${id:0:12}."
}

register_web_update() {
  [[ -z "${KODOKURU_BIN:-}" ]] || return 0
  python3 -I -B "$ROOT/assets/web_update.py" register "$DATA" "$ROOT" ||
    say "NOTICE Web updates are unavailable. Check the source checkout and $DATA/releases."
}

# -------------------------------------------------------------------- run
PULLED=0
REBUILT=0

is_running() { [ -x "$BIN" ] && "$BIN" "${GLOBAL[@]}" running >/dev/null 2>&1; }

# The binary's arguments with the subcommand replaced (or added).
with_cmd() {
  local out=("${PASS[@]}")
  if [ $CMD_POS -ge 0 ]; then out[$CMD_POS]="$1"; else out+=("$1"); fi
  exec "$BIN" "${out[@]}"
}

prepare() { # install what's missing and build what changed
  install_packages
  ensure_kvm
  BUILD_ID="$("$SELF" kido-source-id)"
  build_web
  build_rust
  register_web_update
  # Resolve a relative --home against the directory the user started in.
  cd "$LAUNCH_DIR"
}

# The Kido menu has already reviewed and confirmed this specific operation.
if [[ -n "$KIDO_NATIVE" ]]; then
  case "$KIDO_NATIVE" in
    --kido-web-build)
      BUILD_ID="$("$SELF" kido-source-id)"
      build_web
      build_rust
      exit 0;;
    --kido-prepare|--kido-activate)
      NO_UPDATE=0
      update_checkout
      prepare
      if [[ "$KIDO_NATIVE" == --kido-prepare ]]; then exit 0; fi
      with_cmd restart;;
    --kido-build) prepare; exit 0;;
    --kido-start|--kido-restart)
      [[ -x "$BIN" ]] || die "Install the application before starting."
      # A confirmed install already handled the system prerequisites.
      if [[ "$KIDO_NATIVE" == --kido-restart ]]; then with_cmd restart; fi
      with_cmd start;;
  esac
fi

if [ $HEAVY -eq 0 ]; then
  if [[ ! -x "$BIN" && -x "$ROOT/target/release/kodokuru" && -z "${KODOKURU_BIN:-}" ]]; then
    BIN="$ROOT/target/release/kodokuru"
  fi
  [ -x "$BIN" ] || { install_packages; BUILD_ID="$("$SELF" kido-source-id)"; build_web; build_rust; register_web_update; }
  cd "$LAUNCH_DIR"
  for a in "${PASS[@]}"; do
    if [ "$a" = "-h" ] || [ "$a" = "--help" ]; then
      cat <<USAGE
kodokuru.sh options (besides the kodokuru commands below):
  $0                   open the Kido application menu without making changes
  $0 --move-data       review and move the previous data home to ~/KodoKuruData
  $0 host              interactive host service menu (also available at startup)
  $0 --update          pull and build the newest version (the running one keeps running)
  $0 --force-restart   stop everything cleanly and start again
  $0 --update --force-restart   both

USAGE
      break
    fi
  done
  exec "$BIN" "${PASS[@]}"
fi

if [ $WANT_UPDATE -eq 1 ]; then
  update_checkout
fi

if [ $WANT_RESTART -eq 1 ]; then
  prepare
  with_cmd restart # says what it interrupts, stops cleanly, starts again
fi

if [ $WANT_UPDATE -eq 1 ]; then
  prepare
  if is_running; then
    if [ $PULLED -eq 1 ] || [ $REBUILT -eq 1 ]; then
      say "the update is built; the running KodoKuru keeps the previous version until you restart:"
    else
      say "already up to date."
    fi
    "$BIN" "${GLOBAL[@]}" status || true
    echo
    echo "To switch to the new version (stops agent work and VMs cleanly; agents carry on after the restart):"
    echo "  $0 --force-restart"
    exit 0
  fi
  with_cmd start
fi

# Plain start while KodoKuru is already running: say what it is doing, then
# ask whether to restart and whether to update, and do what was chosen.
# Without a terminal to ask on, change nothing and say what can be done.
if is_running; then
  if ! can_ask; then
    offer_update tell
    with_cmd start
  fi
  "$BIN" "${GLOBAL[@]}" status || true
  echo >&2
  if ask "restart KodoKuru now? (agent work and VMs stop cleanly and carry on after the restart)"; then
    WANT_RESTART=1
  fi
  if update_available; then
    if [ $WANT_RESTART -eq 1 ]; then
      ask "update first, so the restart runs the new version?" && WANT_UPDATE=1
    else
      ask "update now? (pulls and builds; the running KodoKuru keeps going until you restart)" && WANT_UPDATE=1
    fi
  elif [ $UPDATE_CHECKED -eq 1 ]; then
    say "no update available."
  fi
  if [ $WANT_UPDATE -eq 0 ] && [ $WANT_RESTART -eq 0 ]; then
    say "nothing changed; KodoKuru keeps running."
    exit 0
  fi
  # The answers survive the launcher restarting itself after an update.
  ORIG_ARGS=("${PASS[@]}")
  [ $WANT_UPDATE -eq 1 ] && ORIG_ARGS+=(--update)
  [ $WANT_RESTART -eq 1 ] && ORIG_ARGS+=(--force-restart)
  [ $WANT_UPDATE -eq 1 ] && update_checkout
  prepare
  [ $WANT_RESTART -eq 1 ] && with_cmd restart
  if [ $PULLED -eq 1 ] || [ $REBUILT -eq 1 ]; then
    say "the update is built; the running KodoKuru keeps the previous version until you restart ($0 --force-restart)."
  else
    say "already up to date; nothing to build."
  fi
  exit 0
fi
offer_update ask
prepare
with_cmd start

exit $?
    ;;
esac
# END NATIVE 1
set -eu
if ! command -v python3 >/dev/null; then
    printf '[%(%s)T] ERROR Install Python 3.10 or later to run Kido.\n' -1 >&2
    exit 1
fi
exec python3 -I -B /dev/fd/3 "$0" "$@" 4<<'KIDO_APP' 3<<'KIDO_ENGINE'
{
  "name": "KodoKuru",
  "id": "kodokuru",
  "version": "local",
  "entry": "target/release/kodokuru",
  "native": true,
  "packages": {
    "git": "git",
    "curl": "curl",
    "tar": "tar"
  }
}
KIDO_APP
# Kido engine API 1
VERSION = "0.1.0-dev.8"

import argparse
import contextlib
import fcntl
import hashlib
import io
import json
import os
import platform
import re
import select
import shlex
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
import zlib
from pathlib import Path

if sys.version_info < (3, 10) or not sys.platform.startswith("linux"):
    sys.exit("Kido needs Linux and Python 3.10 or later.")

os.umask(0o077)
SCRIPT = Path(sys.argv.pop(1)).resolve()
SRC = SCRIPT.parent
with open(4, "rb") as stream:
    APP_BYTES = stream.read()
SEPARATOR = b"\nKIDO_APP\n"
BEGIN = b" 4<<'KIDO_APP' 3<<'KIDO_ENGINE'\n"
END = b"\nKIDO_ENGINE\n"
ENGINE = b"# Kido engine API 1\n"
SLUG = r"[a-z][a-z0-9_-]{0,47}"
SEMVER = r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(?:-dev\.(0|[1-9][0-9]*))?"


class Problem(Exception):
    pass


class Back(Exception):
    pass


class Quit(Exception):
    pass


def require(ok, message):
    if not ok:
        raise Problem(message)


def clean(value):
    return "".join(c if c.isprintable() else ascii(c)[1:-1] for c in str(value))


def log(message):
    print(f"[{int(time.time())}] {clean(message)}", flush=True)


def ask(prompt):
    log("ACTION REQUIRED " + prompt)
    try:
        return input("> ").strip()
    except EOFError:
        raise Quit from None


def choice(prompt="Choose an option and press Enter."):
    key = ask(prompt).lower()
    if key == "q":
        raise Quit
    if key in ("", "b"):
        raise Back
    return key


def confirm(title, yes=False, phrase=None):
    if phrase:
        if ask(f"Type {phrase} to continue. Enter cancels.") != phrase:
            raise Back
    elif not yes and ask(title + " [y/N]").lower() not in ("y", "yes"):
        raise Back


def run(cmd, **kwargs):
    log("RUN " + shlex.join([str(x) for x in cmd]))
    p = subprocess.run(cmd, check=False, **kwargs)
    require(p.returncode == 0, f"{cmd[0]} exited with status {p.returncode}")
    return p


def version_key(text):
    m = re.fullmatch(SEMVER, text)
    require(m, f"Invalid version {text}")
    return tuple(int(x) for x in m.groups()[:3]) + (m[4] is None, int(m[4] or 0))


def digest(data):
    return hashlib.sha256(data).hexdigest()


def safe_relative(value):
    require(isinstance(value, str) and value and value.isprintable() and
            not Path(value).is_absolute() and ".." not in Path(value).parts
            and str(Path(value)) == value and value != ".", f"Invalid relative path {value}")
    return value


def array(value, label):
    require(isinstance(value, list) and all(isinstance(s, str) and s.isprintable()
            for s in value), f"Use an array of strings for {label}")
    return value


def config(raw):
    data = json.loads(raw)
    require(isinstance(data, dict), "The app settings must be a JSON object.")
    if not data:
        return data
    known = {"name", "id", "version", "entry", "arguments", "build", "packages",
             "check", "url", "data", "install", "timeout", "update_key", "native", "service_args",
             "zip_update"}
    require(not data.keys() - known, f"Unknown settings {sorted(data.keys()-known)}")
    for key in ("name", "id", "version", "entry"):
        require(isinstance(data.get(key), str) and data[key].strip() and data[key].isprintable(),
                f"Set {key} in the app settings.")
    require(re.fullmatch(SLUG, data["id"]), "Use a short lowercase app ID with letters, digits, - or _.")
    require(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9 ._-]{0,79}", data["name"]), "Invalid app name.")
    safe_relative(data["entry"])
    for field in ("arguments", "check", "service_args"):
        array(data.get(field, []), field)
    require(isinstance(data.get("build", []), list), "Use an array of commands for build.")
    for command in data.get("build", []):
        require(array(command, "build") and command[0], "Empty build command.")
    packages = data.get("packages", {})
    require(isinstance(packages, dict) and all(re.fullmatch(r"[\w+.-]+", cmd)
            and isinstance(pkg, str) and re.fullmatch(r"[a-z0-9][a-z0-9+.-]+", pkg)
            for cmd, pkg in packages.items()), "Map each required command to an apt package.")
    for field in ("url", "install", "data", "update_key"):
        require(field not in data or (isinstance(data[field], str) and data[field].isprintable()),
                f"Invalid {field}.")
    for k in ("data", "install"):
        if k in data:
            require(Path(data[k]).expanduser().is_absolute(), f"Use an absolute path for {k}.")
    if "zip_update" in data:
        spec = data["zip_update"]
        require(isinstance(spec, dict) and {"inbox", "prefix"} <= spec.keys()
                and not spec.keys() - {"inbox", "prefix", "public_key"}, "Check the zip_update settings.")
        require(not data.get("native") and data["entry"] != "kido.json"
                and not set("\\:") & set(data["entry"]), "Choose a regular executable for local ZIP updates.")
        require(isinstance(spec["inbox"], str) and spec["inbox"].isprintable()
                and Path(spec["inbox"]).expanduser().is_absolute(), "Set an absolute ZIP inbox path.")
        require(isinstance(spec["prefix"], str) and re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,79}", spec["prefix"]),
                "Use a short ZIP prefix with letters, numbers, dots, dashes or underscores.")
        if "public_key" in spec:
            require(isinstance(spec["public_key"], str) and spec["public_key"].strip(), "Set the ZIP public key.")
        version_key(data["version"])
    timeout = data.get("timeout", 15)
    require(type(timeout) is int and 1 <= timeout <= 300, "Use a timeout between 1 and 300 seconds.")
    return data


def split_script(blob):
    require(blob.startswith(b"#!/usr/bin/env bash\n") and blob.count(BEGIN) == 1 and
            blob.count(SEPARATOR) == 1 and blob.endswith(END), "Unrecognised Kido file.")
    start, tail = blob.split(BEGIN)
    block, body = tail.split(SEPARATOR)
    require(body.startswith(ENGINE), "Incompatible Kido engine. Review the update manually.")
    config(block)
    match = re.match(rb'VERSION = "([^"]+)"\n', body[len(ENGINE):])
    require(match, "Missing Kido version.")
    version = match[1].decode()
    version_key(version)
    compile(body[:-len(END)], "Kido", "exec")
    return start + BEGIN, block, SEPARATOR + body, version


AREAS = [(b"# KIDO NATIVE 1\n", b"# END NATIVE 1\n"),
         (b"# KIDO PROBE 1\n", b"# END PROBE 1\n")]


def area(blob, pair):
    start, end = pair
    require(blob.count(start) == blob.count(end) == 1, "Invalid Kido application boundary.")
    first, rest = blob.split(start)
    text, last = rest.split(end)
    return first + start, text, end + last


def keep_app(current, incoming):
    for pair in AREAS:
        start, empty, end = area(incoming, pair)
        require(empty == b"", "Choose an unconfigured Kido file.")
        incoming = start + area(current, pair)[1] + end
    return incoming


def write_file(path, content, mode=0o600, replace=False):
    log(f"WRITE {path}")
    fd, tmp = tempfile.mkstemp(prefix=".kido-", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(content)
            os.fchmod(handle.fileno(), mode)
            handle.flush()
            os.fsync(handle.fileno())
        if replace:
            os.replace(tmp, path)
        else:
            os.link(tmp, path)
    finally:
        Path(tmp).unlink(missing_ok=True)


# KIDO LOCAL ZIP 1
# Kept independent of App so a native adapter can supply its own package checks.
ZIP_LIMIT = 64 * 1024 * 1024


def read_local_file(path, limit=ZIP_LIMIT):
    log(f"READ {path}")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as src:
        meta = os.fstat(fd)
        require(stat.S_ISREG(meta.st_mode) and 0 < meta.st_size <= limit,
                f"Expected a regular file up to {limit} bytes at {path}.")
        content = src.read(limit + 1)
        require(len(content) == meta.st_size, f"Size changed while reading {path}. Retry when the copy finishes.")
        return content


def zip_entries(archive):
    items = archive.infolist()
    require(0 < len(items) <= 512 and sum(i.file_size for i in items) <= ZIP_LIMIT,
            "Archive exceeds the local update limits.")
    names = set()
    for item in items:
        name = item.filename
        require(name == item.orig_filename and name not in names and "\\" not in name and ":" not in name
                and name.isprintable() and all(x not in ("", ".", "..") for x in name.split("/")),
                "Duplicate or invalid ZIP path.")
        require(stat.S_IFMT(item.external_attr >> 16) in (0, stat.S_IFREG)
                and not (item.flag_bits & 1) and item.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED),
                "Unsupported ZIP entry. Use regular files without directory entries.")
        names.add(name)
    return names


def zip_contents(data, expected):
    # The installed app declares the entire inventory. Never extract archive paths.
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        require(zip_entries(archive) == set(expected), "The ZIP contents do not match this application.")
        return {name: archive.read(name) for name in expected}


def select_local_zip(inbox, prefix, installed, validate, local=None):
    """Return (path, version, checked payload), or None if there is no newer release.

    validate(path, version, bytes) must inspect data only. An optional local
    candidate is a tuple of (directory, version, reader) for manual upgrades.
    """
    current = version_key(installed)
    pattern = re.compile(re.escape(prefix) + r"-([0-9]+\.[0-9]+\.[0-9]+)(?: \([0-9]+\))?\.zip",
                         re.ASCII | re.IGNORECASE)
    log(f"SCAN {inbox} for {prefix}-X.Y.Z.zip")
    require(inbox.is_absolute() and inbox.resolve() == inbox and not inbox.is_symlink(),
            f"Use an absolute ZIP inbox without symbolic links at {inbox}.")
    candidates = {}
    failed = False
    if not inbox.exists():
        log(f"SKIP Missing ZIP inbox at {inbox}.")
    else:
        require(inbox.is_dir() and inbox.stat().st_uid == os.getuid(), f"Check the ZIP inbox owner at {inbox}.")
        for path in sorted(inbox.iterdir()):
            match = pattern.fullmatch(path.name)
            if not match:
                continue
            version = match[1]
            try:
                rank = version_key(version)
            except (Problem, ValueError) as exc:
                log(f"SKIP {path}   {exc}")
                failed = True
                continue
            if rank <= current:
                log(f"SKIP {path}   Already installed or older.")
                continue
            candidates.setdefault(rank, []).append((path, version, None))
    if local and version_key(local[1]) > current:
        candidates.setdefault(version_key(local[1]), []).append(local)
    for rank in sorted(candidates, reverse=True):
        winner = None
        for path, version, reader in candidates[rank]:
            try:
                payload = reader() if reader else validate(path, version, read_local_file(path))
            except (Problem, OSError, ValueError, RuntimeError, EOFError, OverflowError, zipfile.BadZipFile,
                    zlib.error, struct.error, subprocess.SubprocessError) as exc:
                failed = True
                log(f"SKIP Unusable package {path}. {exc}")
                continue
            if winner is None:
                winner = (path, version, payload)
            else:
                require(winner[2] == payload,
                        f"Different copies of {version} at {winner[0]} and {path}. Keep the trusted one and retry.")
                log(f"SKIP Duplicate release {path}.")
        if winner:
            return winner
    require(not failed, "No usable update found. Check the skipped files. The installation is unchanged.")
    return None


def apply_local_files(files, running, stop, start, verify, stop_failed):
    """Use explicitly approved targets and the app's existing process controls."""
    saved = {}
    for target, _, _ in files:
        require(not target.is_symlink(), f"Refusing to replace link {target}.")
        if target.exists():
            meta = target.stat()
            require(stat.S_ISREG(meta.st_mode) and meta.st_uid == os.getuid() and meta.st_nlink == 1,
                    f"Check the file type, owner and links at {target}.")
            log(f"READ {target} for recovery in memory.")
            saved[target] = (target.read_bytes(), stat.S_IMODE(meta.st_mode) & 0o777)
    if running:
        stop()
    changed = []
    starting = False
    try:
        for target, content, mode in files:
            if saved.get(target) == (content, mode):
                continue
            write_file(target, content, mode, target in saved)
            changed.append(target)
        for target, content, _ in files:
            require(target.read_bytes() == content, f"Read-back verification failed at {target}.")
        verify()
        if running:
            starting = True
            start()
    except (Exception, KeyboardInterrupt) as exc:
        log(f"RECOVER Prior program files after {exc or 'interruption'}.")
        cleanup_error = None
        if starting:
            try:
                stop_failed()
            except (Exception, KeyboardInterrupt) as failure:
                cleanup_error = failure
                log("WARNING Could not confirm shutdown. Restore files without starting another process.")
        for target in reversed(changed):
            if target in saved:
                data, mode = saved[target]
                write_file(target, data, mode, True)
            else:
                log(f"REMOVE {target}")
                target.unlink(missing_ok=True)
        if cleanup_error is not None:
            raise Problem("Previous files restored. Check process status before restarting.") from cleanup_error
        if running:
            start()
        log("RECOVERED Previous program files and running state.")
        raise

# END LOCAL ZIP 1


def generate(name, app_id, entry, output=None, version="local", yes=False):
    app_id = app_id or re.sub("[^a-z0-9_-]", "", name.lower())
    block = json.dumps({"name": name, "id": app_id, "version": version, "entry": entry,
                        "arguments": [], "build": [], "packages": {}, "check": [], "url": ""},
                       indent=2).encode()
    config(block)
    target = Path(output or (app_id + ".sh")).absolute()
    require(not os.path.lexists(target), f"{target} already exists. Choose another file.")
    head, _, body, _ = split_script(SCRIPT.read_bytes())
    log(f"PLAN Create {target} for {name}. The program is {target.parent / entry}.")
    confirm("Create this launcher?", yes)
    write_file(target, head + block + body, 0o755)
    log(f"VERIFY Created {target}. Review the app settings before installing.")

# Update only Kido's engine. Never run a candidate during verification.
UPSTREAM = "effishen/Kido"


def download(url, limit):
    log(f"READ {url}")
    req = urllib.request.Request(url, headers={"User-Agent": "Kido/" + VERSION})
    with urllib.request.urlopen(req, timeout=8) as response:
        require(response.url.startswith("https://"), "Refused an insecure download.")
        blob = response.read(limit + 1)
    require(0 < len(blob) <= limit, f"Invalid download size from {url}")
    return blob


def latest():
    try:
        data = json.loads(download(f"https://api.github.com/repos/{UPSTREAM}/releases/latest", 1048576))
    except urllib.error.HTTPError as exc:
        if exc.code == 404:
            raise Problem("No published Kido release is available. Keeping the local launcher.") from None
        raise
    tag = data.get("tag_name", "")
    require(not data.get("prerelease") and not data.get("draft") and
            re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag), "Expected a stable Kido release.")
    log(f"CHECK Kido {VERSION} installed. Latest release {tag}.")
    return tag[1:]


def verify_signature(payload, signature, public_key, label="Kido release"):
    import base64
    require(shutil.which("openssl"), "Install OpenSSL with ML-DSA-65 support.")
    key = base64.b64decode(public_key, validate=True)
    with contextlib.ExitStack() as stack:
        def memory_file(data):
            handle = stack.enter_context(os.fdopen(os.memfd_create("kido"), "w+b"))
            handle.write(data)
            handle.seek(0)
            return handle.fileno()
        pub, sig, msg = [memory_file(x) for x in (key, signature, payload)]
        key_info = subprocess.check_output(
            ["openssl", "pkey", "-pubin", "-inform", "DER", "-in", f"/proc/self/fd/{pub}",
             "-text_pub", "-noout"], pass_fds=(pub,), timeout=10)
        require(b"ML-DSA-65" in key_info.upper(), "Expected an ML-DSA-65 public key.")
        log(f"VERIFY {label} with the pinned ML-DSA-65 public key.")
        checked = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-pubin", "-keyform", "DER",
             "-inkey", f"/proc/self/fd/{pub}", "-rawin", "-in", f"/proc/self/fd/{msg}",
             "-sigfile", f"/proc/self/fd/{sig}"], pass_fds=(pub, sig, msg), timeout=15, check=False)
        require(checked.returncode == 0, f"{label} signature verification failed.")


def upstream_main():
    """Resolve a reviewed GitHub merge once, then fetch the file by commit ID."""
    root = f"https://api.github.com/repos/{UPSTREAM}"
    metadata = json.loads(download(root + "/commits/main", 4194304))
    author = (metadata.get("author") or {}).get("login")
    committer = (metadata.get("committer") or {}).get("login")
    verified = metadata.get("commit", {}).get("verification", {}).get("verified")
    commit = metadata.get("sha", "")
    require(verified is True and committer == "web-flow" and author == "effishen"
            and re.fullmatch("[a-f0-9]{40}", commit),
            "Cannot verify the Kido main commit and owner on GitHub. Keeping the local launcher.")
    doc = json.loads(download(f"{root}/contents/kido.sh?ref={commit}", 2097152))
    import base64
    require(doc.get("type") == "file" and doc.get("encoding") == "base64", "Missing Kido file.")
    blob = base64.b64decode(doc["content"])
    require(len(blob) == doc.get("size") and 0 < len(blob) <= 1048576, "Incomplete Kido download.")
    obj = hashlib.sha1(b"blob " + str(len(blob)).encode() + b"\x00" + blob, usedforsecurity=False)
    require(obj.hexdigest() == doc.get("sha"), "Unexpected Git file identity.")
    log(f"VERIFY GitHub reports a verified owner commit {commit}. SHA-256 {digest(blob)}")
    return blob


def sync_engine(settings, source=None, sha256=None, yes=False, check=False, release=False):
    current = SCRIPT.read_bytes()
    _, block, _, version = split_script(current)
    require(SCRIPT.stat().st_nlink == 1 and version == VERSION and block + b"\n" == APP_BYTES,
            "Use an unchanged, regular launcher file.")
    key = settings.get("update_key")
    new = None
    official_main = False
    if source:
        item = Path(source).absolute()
        require(item.is_file() and item.stat().st_size <= 1048576, "Invalid Kido source file.")
        log(f"READ {item}")
        blob = item.read_bytes()
    elif release or key:
        new = latest()
        if version_key(new) <= version_key(version):
            log("KEEP The launcher is up to date.")
            return
        if check and not key and not sha256:
            log("AVAILABLE Supply a trusted SHA-256 with --release to apply the update.")
            return
        url = f"https://github.com/{UPSTREAM}/releases/download/v{new}/kido.sh"
        blob = download(url, 1048576)
    else:
        blob = upstream_main()
        official_main = True
    if key:
        signature = Path(str(item) + ".sig").read_bytes() if source else download(url + ".sig", 16384)
        verify_signature(blob, signature, key)
    if sha256:
        require(re.fullmatch("[0-9a-fA-F]{64}", sha256) and digest(blob) == sha256.lower(),
                "SHA-256 does not match the approved file.")
        log("VERIFY Kido matches the supplied SHA-256.")
    require(official_main or key or sha256, "Set update_key or supply --sha256 from a trusted source. No file changed.")
    head, upstream, body, candidate = split_script(blob)
    require(json.loads(upstream) == {} and (new is None or new == candidate),
            "Use the original Kido file with the matching release version.")
    if not source and version_key(candidate) <= version_key(version):
        log("KEEP No newer Kido version is available.")
        return
    require(version_key(candidate) > version_key(version), "The candidate must be newer.")
    merged = keep_app(current, head + block + body)
    require(split_script(merged)[1] == block, "App settings changed unexpectedly.")
    require(subprocess.run(["bash", "-n"], input=merged, check=False).returncode == 0, "Invalid Bash syntax.")
    log(f"PLAN Update Kido {VERSION} to {candidate} in {SCRIPT}. Preserve app settings and runtime.")
    if check:
        return
    if (SRC / ".git").exists():
        status = subprocess.check_output(["git", "--no-optional-locks", "-C", str(SRC), "status",
                                          "--porcelain", "--", SCRIPT.name], timeout=8)
        require(not status,
                "Commit or discard your own launcher edits before updating it.")
        if not yes:
            log("NOTICE This edits a tracked file. Prefer an application update to keep the checkout clean.")
    confirm("Replace this launcher?", yes)
    with lock(SCRIPT.parent):
        require(SCRIPT.read_bytes() == current and not SCRIPT.is_symlink(),
                "The launcher changed. Run the command again.")
        write_file(SCRIPT, merged, SCRIPT.stat().st_mode & 0o777, True)
        require(SCRIPT.read_bytes() == merged, "Read-back verification failed.")
    log(f"VERIFY Updated {SCRIPT}. Run it again for Kido {candidate}.")


@contextlib.contextmanager
def lock(folder):
    # Use the directory inode itself. Even a dry run needs no lock file.
    fd = os.open(folder, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW)
    try:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Problem(f"Another operation holds {folder}. Wait and retry.") from None
        yield
    finally:
        os.close(fd)


def create_folder(path):
    if not path.is_dir():
        log(f"CREATE {path}")
        path.mkdir(parents=True, mode=0o700, exist_ok=True)


def owned_file(path, limit=65536):
    meta = path.lstat()
    require(stat.S_ISREG(meta.st_mode) and meta.st_uid == os.getuid() and meta.st_size <= limit,
            f"Unexpected file at {path}")
    return path.read_bytes()


def fingerprint(path):
    try:
        meta = path.lstat()
        return (meta.st_dev, meta.st_ino, meta.st_ctime_ns)
    except FileNotFoundError:
        return None


def overlaps(first, second):
    return first == second or first in second.parents or second in first.parents


def check_location(path, purpose):
    require(path.is_absolute() and str(path).isprintable() and ".." not in path.parts and
            path.resolve() == path, f"Use a full path without symbolic links for {purpose} at {path}")
    require(len(path.parts) >= 3 and path != Path.home() and path not in Path.home().parents,
            f"Unsafe {purpose} path {path}")
    if path.exists():
        require(path.is_dir() and path.stat().st_uid == os.getuid(), f"Check ownership of {path}")


def remove_tree(path):
    require(not path.is_symlink() and shutil.rmtree.avoids_symlink_attacks, f"Unsafe deletion at {path}")
    log(f"DELETE {path}")
    shutil.rmtree(path)


def proc_state(pid):
    # Field 22 is starttime. A comm field can contain spaces and parentheses.
    try:
        fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
        if fields[0] in ("Z", "X"):
            return None
        return fields[19]
    except (FileNotFoundError, ProcessLookupError):
        return None


def boot_id():
    return Path("/proc/sys/kernel/random/boot_id").read_text().strip()


def unit_quote(value, argument=False):
    val = str(value).replace("\\", "\\\\").replace('"', '\\"').replace("%", "%%")
    return '"' + (val.replace("$", "$$") if argument else val) + '"'

def read_text(path, limit=4096):
    if not path.is_file():
        return ""
    with path.open("rb") as f:
        return f.read(limit).decode(errors="replace").strip()


def capture(cmd, timeout=6):
    result = subprocess.run(cmd, check=False, capture_output=True, text=True, timeout=timeout,
                            stdin=subprocess.DEVNULL, errors="replace")
    return result.stdout.strip() if result.returncode == 0 else ""


def fetch_marker(record=None):
    """Identify a Git fetch in this menu process without saving launcher state."""
    try:
        if record is None:
            path = capture(["git", "--no-optional-locks", "-C", str(SRC),
                            "rev-parse", "--git-path", "FETCH_HEAD"])
            if not path:
                return ""
            record = SRC / path
        stamp = fingerprint(record)
        return f"{os.getpid()}:{stamp}" if stamp else ""
    except (OSError, subprocess.TimeoutExpired):
        return ""


def last_fetch(git, branch, marker):
    """Only display the fetch made by a successful update in this session."""
    try:
        head, upstream, path = capture([*git, "rev-parse", "HEAD", "@{u}",
                                        "--git-path", "FETCH_HEAD"]).splitlines()
        record = SRC / path
        if record.is_symlink() or not record.is_file() or fetch_marker(record) != marker:
            return None
        with record.open("rb") as stream:
            entry = stream.readline(8192).decode().rstrip("\n")
            checked = os.fstat(stream.fileno()).st_mtime
        # Git can fetch other refs, or another remote with the same commit.
        # Only use the merge candidate for the configured tracking branch.
        commit, flag, description = entry.split("\t", 2)
        if flag or commit != upstream or checked > time.time() + 60:
            return None
        remote, ref = capture([*git, "for-each-ref", "refs/heads/" + branch,
                               "--format=%(upstream:remotename)%09%(upstream:remoteref)"]).split("\t")
        if not ref.startswith("refs/heads/") or remote in ("", "."):
            return None
        url = capture([*git, "remote", "get-url", remote]).rstrip("/").removesuffix(".git")
        # FETCH_HEAD can omit the user name. Never display a remote URL.
        anonymous = re.sub(r"^([a-zA-Z]+://)?[^/@]+@", r"\1", url)
        prefix = f"branch '{ref.removeprefix('refs/heads/')}' of "
        if not url or description not in (prefix + url, prefix + anonymous):
            return None
        if head != upstream:
            relation = subprocess.run([*git, "merge-base", "--is-ancestor", head, upstream],
                                      env=dict(os.environ, GIT_NO_LAZY_FETCH="1"),
                                      capture_output=True, timeout=3)
            if relation.returncode:
                return None  # Local commits or unrelated histories.
        return head == upstream, time.strftime("%Y-%m-%d %H:%M %Z", time.localtime(checked))
    except (OSError, ValueError, OverflowError, subprocess.TimeoutExpired):
        return None


def find_process(marker):
    for folder in Path("/proc").glob("[0-9]*"):
        try:
            if folder.stat().st_uid != os.getuid():
                continue
            if os.getsid(int(folder.name)) != int(folder.name):
                continue
            if marker in (folder / "environ").read_bytes().split(b"\0"):
                return int(folder.name)
        except (OSError, ValueError):
            continue
    return 0


def check_binary(path):
    return path.is_file() and os.access(path, os.X_OK)


def replace_binary(source, target, existing=False):
    require(source.is_file() and not source.is_symlink(), f"Missing application file {source}")
    require(not target.is_symlink(), f"Refusing to replace link {target}")
    require(existing or not target.exists(), f"Preserving existing file {target}")
    log(f"COPY {source} to {target}")
    fd, tmp = tempfile.mkstemp(dir=target.parent)
    try:
        with os.fdopen(fd, "wb") as out, source.open("rb") as src:
            shutil.copyfileobj(src, out)
            os.fchmod(fd, 0o755)
            os.fsync(fd)
        if existing:
            os.replace(tmp, target)
        else:
            os.link(tmp, target)
    finally:
        Path(tmp).unlink(missing_ok=True)


class App:
    def __init__(self, settings):
        self.cfg = settings
        self.name = settings["name"]
        self.slug = settings["id"]
        self.home = Path.home()
        self.source = SRC / settings["entry"]
        self.binary = Path(settings["install"]).expanduser() if settings.get("install") else self.source
        self.data = Path(settings.get("data") or self.home / (self.name + "Data")).expanduser()
        self.version = settings["version"]
        self.url = settings.get("url", "")
        self.service_binary = self.binary
        self.unit = self.slug + ".service"
        self.unit_file = self.home / ".config/systemd/user" / self.unit
        self.ctl = ["systemctl", "--user"]
        self.system = False
        self.boot = "Disabled"
        self.active = False
        self.service_pid = 0
        self.invocation = ""
        self.pid = 0
        self.instance = None
        self.marker = ("KIDO_PROGRAM=" + str(self.binary)).encode()
        self.extra = ""
        self.transient_targets = []
        self.logfile = None
        self.hooks = {}
        self.binaries = []
        self.reason = ""
        self.resume = []
        self.recovery = ""
        self.purge_marker = None
        self.can_backup = True
        self.stale_path = None
        self.build_dir = None
        self.prepared_dir = None
        self.required_upstream = None
        self.service_issue = ""
        self.upstream = ""
        self.source_issue = ""
        self.update_note = ""
        self.update_if_needed = False
        self.build_state = "Source up to date"
        self.missing = [cmd for cmd in settings.get("packages", {}) if not shutil.which(cmd)]
        self.timeout = settings.get("timeout", 15)
        self.is_native = bool(settings.get("native"))
        if self.is_native:
            probe = globals().get("inspect_app")
            require(callable(probe), "Missing app probe.")
            probe(self)
        else:
            self.pid = find_process(self.marker)
            if self.binary != self.source:
                self.binaries = [self.binary]
        self.saved_boot = None
        if self.is_native and not self.reason:
            try:
                self.saved_boot = self.load_preference()
            except Problem as exc:
                self.reason = str(exc)
        self.service = os.path.lexists(self.unit_file)
        self.installed = check_binary(self.binary)
        if self.service and not shutil.which("systemctl"):
            self.reason = f"Cannot check {self.unit_file}. Install systemctl first."
        else:
            self.load_unit()
        if os.getuid() == 0 and not self.reason:
            self.reason = "Run this launcher as the regular application user."
        if self.pid:
            stamp = proc_state(self.pid)
            if stamp is not None:
                self.instance = (self.pid, stamp)
            else:
                self.pid = 0
        if self.active and self.pid and self.pid != self.service_pid:
            self.reason = "Two different processes were detected. Check the service and manual instance."
        self.running = bool(self.pid or self.active)
        if self.service and not self.installed and not self.recovery:
            self.recovery = f"Missing executable {self.binary}."
        self.can_move = "move-data" in self.hooks and not (self.reason or self.recovery)
        self.targets = [p for p in self.binaries if os.path.lexists(p)] + self.transient_targets
        self.identity = (self.saved_boot, self.pid, self.instance, self.service_pid, self.invocation, self.active,
                         self.service, self.boot, fingerprint(self.unit_file), self.data,
                         self.data.resolve(), self.binary, fingerprint(self.binary),
                         [(p, fingerprint(p)) for p in self.targets], self.reason, self.recovery)

    def can_register(self):
        if self.reason or self.recovery or self.service_issue or not shutil.which("systemctl"):
            return False
        try:
            return bool(capture([*self.ctl, "show", "--property=Version", "--value"], timeout=3))
        except (OSError, subprocess.TimeoutExpired):
            return False

    def inspect_source(self, marker=""):
        # Use only local Git metadata. Do not fetch or refresh the index on startup.
        if not (SRC / ".git").exists() or not shutil.which("git"):
            self.source_issue = "Source updates need Git and a clone with a tracking branch."
            return
        git = ["git", "--no-optional-locks", "-C", str(SRC)]
        try:
            branch = capture([*git, "branch", "--show-current"])
            upstream = capture([*git, "rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])
            if not upstream or not branch:
                self.source_issue = "Source updates need a local branch with an upstream."
            elif self.required_upstream and self.required_upstream != (branch, upstream):
                self.source_issue = "Use main tracking origin/main for source updates."
            else:
                status = subprocess.run([*git, "status", "--porcelain",
                                         "--untracked-files=normal" if self.system else "--untracked-files=no"],
                                        capture_output=True, timeout=6)
                if status.returncode or status.stdout:
                    self.source_issue = f"Check local changes at {SRC} before updating the source."
                else:
                    self.upstream = upstream
                    if marker:
                        result = last_fetch(git, branch, marker)
                        if result:
                            matches, when = result
                            note = self.build_state if matches else "Newer source found"
                            self.update_note = f"<{note} (checked {when})>"
        except (OSError, subprocess.TimeoutExpired):
            self.source_issue = f"Cannot check Git status at {SRC}. Refresh to try again."

    def verify_source_choice(self):
        selected = self.upstream
        self.upstream = ""
        self.inspect_source()
        require(self.upstream == selected, self.source_issue or "Upstream changed. Review the update again.")

    def preference_path(self):
        return self.data / ("config/kido-service.json" if self.system else "kido-service.json")

    def load_preference(self):
        path = self.preference_path()
        if not os.path.lexists(path):
            return None
        try:
            cfg = json.loads(owned_file(path, 4096))
            if (isinstance(cfg, dict) and set(cfg) == {"app", "start_at_boot"}
                    and cfg["app"] == self.slug and type(cfg["start_at_boot"]) is bool):
                return cfg["start_at_boot"]
        except (OSError, ValueError, Problem):
            pass
        raise Problem(f"Invalid service preference at {path}. Keep the file and check its contents.")

    def save_preference(self, enabled):
        path = self.preference_path()
        if not path.parent.is_dir():
            log("KEEP The data folder has not been set up yet. No service preference saved.")
            return
        check_location(path.parent, "data")
        self.load_preference()
        value = json.dumps({"app": self.slug, "start_at_boot": enabled}, indent=2)
        write_file(path, (value + "\n").encode(), replace=True)

    def forget_preference(self):
        if self.load_preference() is not None:
            path = self.preference_path()
            log(f"DELETE {path}")
            path.unlink()

    def offer(self):
        if self.reason:
            return
        if self.recovery:
            if self.running and not self.system and not self.stale_path:
                log("NEXT Select 5 to stop the service before repair.")
            elif not self.stale_path:
                log("NEXT Select 9 to check repair options.")
            return
        if self.can_move:
            log("NEXT Select 8 then 3 to move the existing installation without reinstalling.")
        elif not self.service and self.service_available and self.saved_boot is not None:
            state = "enabled" if self.saved_boot else "disabled"
            log(f"FOUND Saved service settings. Select 7 then 5 to register here with start at boot {state}.")
        elif not self.installed:
            if self.running:
                log("NEXT Select 5 to stop the previous program before installation.")
            elif self.data.is_dir():
                log(f"FOUND Existing data at {self.data}. Select 1 to install and reuse it.")
            else:
                log("NEXT Select 1 to install.")
        if self.source_issue:
            log("INFO " + self.source_issue)
        if not self.service_available:
            manager = "systemd" if self.system else "the systemd user manager"
            log("INFO " + (self.service_issue or f"Cannot reach {manager}. Service setup is unavailable."))
        if self.running and self.can_backup and self.data.is_dir() and not overlaps(self.data, SRC):
            log("INFO To back up data, select 5 to stop, then 8 for data management.")

    def unit_text(self):
        args = self.cfg.get("service_args", self.cfg.get("arguments", []))
        line = " ".join(unit_quote(s, True) for s in [self.service_binary, *args])
        return (f"# Kido user service {self.slug}\n[Unit]\nDescription={self.name}\n"
                "After=network.target\n\n[Service]\nType=exec\n"
                f"WorkingDirectory={self.home}\n"
                f"Environment={unit_quote('KIDO_DATA=' + str(self.data))}\n"
                f"ExecStart={line}\nRestart=on-failure\nRestartSec=5\n"
                f"TimeoutStopSec={max(self.timeout, 90)}\n\n[Install]\nWantedBy=default.target\n")

    def load_unit(self):
        if not self.service:
            if not self.system and (Path("/usr/lib/systemd/user") / self.unit).exists():
                self.reason = f"A system-provided user unit named {self.unit} exists. Check service ownership."
            return
        if self.unit_file.is_symlink() or not self.unit_file.is_file():
            self.reason = f"Unknown registration {self.unit_file}. No changes allowed."
            return
        if not self.system:
            existing = owned_file(self.unit_file)
            expected = self.unit_text().encode()
            if existing != expected:
                old = re.search(rb'^ExecStart="(/[a-zA-Z0-9._ /-]+)"', existing, re.MULTILINE)
                previous = Path(os.fsdecode(old[1])) if old else None
                if (previous and self.is_native and str(previous).endswith("/" + self.cfg["entry"])
                        and (not previous.exists() or previous == self.source) and existing == expected.replace(
                            unit_quote(self.service_binary, True).encode(), unit_quote(previous, True).encode(), 1)):
                    self.stale_path = previous
                    self.recovery = f"Old service path {previous}. Choose 9 then 2 to update it."
                else:
                    self.reason = f"Unrecognised user service {self.unit_file}. Check its contents."
                    return
        raw = capture([*self.ctl, "show", self.unit, "--no-pager",
                       "--property=ActiveState,SubState,MainPID,FragmentPath,UnitFileState,InvocationID"])
        info = dict(s.split("=", 1) for s in raw.splitlines() if "=" in s)
        self.boot = info.get("UnitFileState", "unknown").capitalize()
        if info.get("FragmentPath") != str(self.unit_file) or not info.get("ActiveState"):
            self.reason = f"Cannot verify {self.unit_file} with systemd. Check the service manager."
            return
        self.service_pid = int(info.get("MainPID", 0))
        self.invocation = info.get("InvocationID", "")
        state = info["ActiveState"]
        self.active = state in ("active", "activating", "reloading", "deactivating")
        if self.stale_path and self.active:
            self.recovery = f"Old service path {self.stale_path}. Choose 5 to stop, then 9 then 2 to repair."
        if self.active and not self.service_pid:
            self.recovery = self.recovery or f"The service is {state} ({info.get('SubState', 'unknown')})."
        if not self.system and self.boot == "Enabled":
            linger = capture(["loginctl", "show-user", str(os.getuid()), "-p", "Linger", "--value"])
            if linger != "yes":
                self.boot = "Login only" if linger == "no" else "Unknown"

    def show(self, marker=""):
        # Do not probe Git or the service manager on every readiness poll.
        self.service_available = self.service or self.can_register()
        print(f"\n  {self.name}\n")
        distro = platform.freedesktop_os_release().get("PRETTY_NAME", "Linux") if Path("/etc/os-release").exists() else "Linux"
        rows = [
            ("System", f"{platform.node()}  |  {distro}  |  {platform.machine()}"),
            ("Installation", "Incomplete" if self.recovery else "Installed" if self.installed else "Not installed"),
            ("Version", self.version),
            ("Application", "Unknown" if self.reason else "Running" if self.running else "Stopped" if self.installed else "Unavailable"),
            ("Service", "Registered" if self.service else "Not registered"),
            ("Start at boot", self.boot if self.service else "Unavailable"),
            ("Dependencies", "Missing " + ", ".join(self.missing) if self.missing else "Basic checks passed"),
            ("Source", SRC), ("Executable", self.binary), ("Data", self.data)]
        if self.build_dir is not None:
            source, built, pending, advice = self.compare_build()
            rows[2:3] = [("Source version", source), ("Installed version", built)]
            if pending:
                rows.insert(4, ("Prepared version", pending))
        if self.is_native and not (self.reason or self.recovery):
            self.inspect_source(marker)
        if self.url and self.running and not self.reason:
            rows.append(("Access", self.url))
        for label, value in rows:
            print(f"  {label:<17} {clean(value)}")
        if self.extra:
            print(f"  {clean(self.extra)}")
        if self.reason or self.recovery:
            log("ATTENTION " + (self.reason or self.recovery))
        self.offer()
        if self.build_dir is not None and advice and not (self.reason or self.recovery or self.can_move):
            log("RECOMMEND " + advice)

    def compare_build(self):
        # Never execute a program from a copied data folder to inspect its version.
        source = cargo_version()
        current = source_id()
        def describe(folder, fallback="Unknown"):
            stamp = read_text(folder / "SOURCE", 80)
            version = read_text(folder / "VERSION", 96) or fallback
            return version + ("  " + stamp[:12] if stamp else ""), stamp, version
        label = source + ("  " + current[:12] if current else "")
        if not self.installed:
            return label, "None", "", ""
        built, stamp, version = describe(self.build_dir, self.version)
        pending, advice = "", ""
        if self.prepared_dir:
            pending, ready, queued_version = describe(self.prepared_dir)
            if current and ready == current and queued_version == source:
                self.build_state = "Restart needed" if self.running else "Update ready to start"
                return label, built, pending, ("The update is ready. Select 6 to restart." if self.running
                                                else "The update is ready. Select 4 to start it.")
        if source != "Unknown" and (source != version or current != stamp or not stamp or pending):
            self.build_state = "Rebuild needed"
            why = "Source and installed program differ." if stamp or version not in (source, "Unknown") else "This older build has no source ID."
            advice = why + (" Select 3 then 4 to rebuild from local source." if "rebuild" in self.hooks else "")
        elif source != "Unknown" and current:
            self.build_state = "Up to date"
            if self.running:
                try:
                    if not self.binary.samefile(f"/proc/{self.pid or self.service_pid}/exe"):
                        self.build_state = "Restart needed"
                        advice = "An older program is running. Select 6 to restart."
                except OSError:
                    # A system service can run as a different user.
                    self.build_state = "Installed version up to date"
        return label, built, pending, advice

    def hook(self, action):
        cmd = self.hooks[action]
        run([str(SCRIPT), *cmd], cwd=SRC, env=dict(os.environ, KIDO_ACTION=action))

    def service_command(self, *args):
        run((["sudo"] if self.system else []) + self.ctl + list(args))

    def check_changes(self):
        current = App(self.cfg)
        require(not current.reason and self.identity == current.identity,
                "State changed during review. Refresh and review the action again.")

    def prepare(self):
        if "install" in self.hooks:
            self.hook("install")
            return
        if self.missing:
            packages = sorted({self.cfg["packages"][cmd] for cmd in self.missing})
            run(["sudo", "apt-get", "install", "--no-remove", "--no-install-recommends", "-y", *packages])
            require(all(shutil.which(cmd) for cmd in self.missing), "Dependencies are still missing.")
        for cmd in self.cfg.get("build", []):
            run(cmd, cwd=SRC)
        require(check_binary(self.source), f"Missing executable {self.source}")
        if self.binary != self.source:
            require(self.binary.is_absolute(), "Set install to an absolute executable path.")
            if self.binary.exists():
                require(self.binary.samefile(self.source) or
                        self.binary.read_bytes() == self.source.read_bytes(),
                        f"Different file at {self.binary}. Preserve it or uninstall first.")
            else:
                replace_binary(self.source, self.binary)

    def manual_start(self):
        if "start" in self.hooks:
            self.hook("start")
            return
        require(check_binary(self.binary), "Install the application first.")
        log(f"START {self.binary}")
        env = dict(os.environ, KIDO_DATA=str(self.data), KIDO_PROGRAM=str(self.binary))
        p = subprocess.Popen([self.binary, *self.cfg.get("arguments", [])], cwd=self.binary.parent,
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, env=env, start_new_session=True)
        time.sleep(0.35)
        require(p.poll() is None, f"{self.binary} exited during startup. Check the foreground command.")

    def stop(self):
        if self.service and self.active:
            self.service_command("stop", self.unit)
        elif self.pid:
            require(self.instance and self.pid > 1 and self.pid != os.getpid(), "Cannot identify this process.")
            fd = os.pidfd_open(self.pid)
            try:
                require(proc_state(self.pid) == self.instance[1], "The process changed.")
                self.check_changes()
                log(f"STOP {self.name} PID {self.pid}")
                signal.pidfd_send_signal(fd, signal.SIGTERM)
                poll = select.poll()
                poll.register(fd, select.POLLIN)
                require(poll.poll(self.timeout * 1000), "Shutdown timed out. No files were removed.")
            finally:
                os.close(fd)
        require(not App(self.cfg).running, "The application is still running.")

    def start(self):
        require(not self.reason, self.reason)
        require(not self.running, "The application is already running.")
        if self.service:
            if "start_service" in self.hooks:
                self.hook("start_service")
            else:
                self.service_command("start", self.unit)
        else:
            self.manual_start()
        self.wait_started()

    def wait_started(self):
        deadline = time.monotonic() + min(self.timeout, 45)
        while True:
            now = App(self.cfg)
            ready = now.running and not now.reason and (not now.service or now.service_pid > 0)
            if now.service and now.is_native and not now.system:
                ready = ready and now.pid == now.service_pid
            if ready and self.cfg.get("check"):
                ready = subprocess.run(self.cfg["check"], cwd=SRC, check=False, timeout=5,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0
            if ready:
                return
            require(time.monotonic() < deadline, "Start could not be verified. Check Logs.")
            time.sleep(0.3)

    def add_service(self, boot=True):
        require(not self.service, "The service is already registered.")
        if "service-install" in self.hooks:
            if not self.installed:
                self.prepare()
            if not self.running:
                App(self.cfg).start()
            App(self.cfg).hook("service-install")
            if not boot:
                self.service_command("disable", self.unit)
        else:
            require(not self.system, "Use the system installer for this service.")
            if not self.installed:
                self.prepare()
            require(check_binary(self.binary), f"Missing executable {self.binary}")
            require(not capture([*self.ctl, "show", self.unit, "--value", "-p", "FragmentPath"]),
                    f"Another {self.unit} already exists.")
            run([*self.ctl, "show-environment"], stdout=subprocess.DEVNULL)
            create_folder(self.unit_file.parent)
            write_file(self.unit_file, self.unit_text().encode())
            try:
                self.service_command("daemon-reload")
                if boot:
                    self.service_command("enable", self.unit)
                    run(["loginctl", "enable-linger", str(os.getuid())])
                if self.pid:
                    current = App(self.cfg)
                    require(current.instance == self.instance, "The running process changed.")
                    current.stop()
                self.service_command("start", self.unit)
            except Exception:
                log("CHECK Registration did not finish. Check service management before retrying.")
                raise
        self.wait_started()
        now = App(self.cfg)
        require(now.service and now.active and now.boot == ("Enabled" if boot else "Disabled"),
                "Could not verify automatic startup. Check service management.")
        if self.is_native:
            now.save_preference(boot)

    def remove_service(self):
        if "service-remove" in self.hooks:
            self.hook("service-remove")
        else:
            require(self.service and not self.system and owned_file(self.unit_file) == self.unit_text().encode(),
                    "The service file changed. Refresh the menu.")
            self.service_command("disable", "--now", self.unit)
            require(not App(self.cfg).active, "The service is still active.")
            log(f"DELETE {self.unit_file}")
            self.unit_file.unlink()
            self.service_command("daemon-reload")
        require(not os.path.lexists(self.unit_file), "The service is still registered.")

    def uninstall(self, purge):
        if self.service:
            self.remove_service()
        elif self.running:
            self.stop()
        current = App(self.cfg)
        require(not current.running and not current.reason, "Shutdown could not be confirmed.")
        for path in self.targets:
            if not os.path.lexists(path):
                continue
            self.check_target(path)
            if path.is_dir():
                remove_tree(path)
            else:
                log(f"DELETE {path}")
                path.unlink()
        if purge:
            self.check_data()
            remove_tree(self.data)
        require(not any(os.path.lexists(p) for p in self.targets), "Some installed files remain.")

    def check_target(self, path):
        if path in self.transient_targets and not os.path.lexists(path):
            return
        require(path.is_absolute() and path.resolve() == path and path != SCRIPT and
                path != SRC and path not in SRC.parents and path != self.home and
                path not in self.home.parents and path.stat().st_uid == os.getuid() and
                (path.is_dir() or path.is_file()) and path != self.data and path not in self.data.parents,
                f"Cannot safely remove {path}. Preserve it and check its owner and location.")
        if not self.is_native:
            require(path != self.source and self.source.is_file() and not path.samefile(self.source)
                    and path.read_bytes() == self.source.read_bytes(), f"Preserving unrelated file {path}.")

    def check_data(self):
        check_location(self.data, "data")
        require(self.purge_marker and self.purge_marker.is_file() and not self.purge_marker.is_symlink()
                and not overlaps(self.data, SRC) and not self.data.is_mount(),
                f"Cannot verify a dedicated app data folder at {self.data}. Keep the data.")

    def plan(self, action):
        if action in ("install", "install-start", "service-install", "service-restore", "repair", "rebuild-service", "rebuild"):
            using_installed = self.installed and action in ("service-install", "service-restore") and not self.system
            if using_installed:
                log(f"PLAN Register the installed copy of {self.name}.")
            else:
                log(f"PLAN Check dependencies and install {self.name} from {SRC}.")
            log(f"USE Executable {self.binary}. Keep existing data at {self.data}.")
            if action == "rebuild":
                log("PLAN Build the local source without pulling changes. " +
                    ("Restart the app. This interrupts active work." if self.running else "Leave the app stopped."))
            if action == "rebuild-service":
                if self.stale_path:
                    log(f"REPLACE {self.stale_path} with {self.binary} in {self.unit_file}.")
                log(f"START Rebuilt service {self.unit}.")
            if self.missing:
                log("CHECK Missing commands " + ", ".join(self.missing))
            if (self.is_native or self.missing) and not using_installed:
                log("NOTICE Setup can install missing tools and packages. It may ask for sudo.")
        if action in ("stop", "restart", "uninstall", "purge", "service-remove", "service-install",
                      "rollback", "service-restore", "update-restart", "repair-service", "fresh-service") and self.running:
            if action == "update-restart" and self.update_if_needed:
                log(f"NOTICE If a restart is needed, it will briefly interrupt {self.name}.")
            else:
                log(f"NOTICE This will interrupt {self.name}.")
        if action in ("service-install", "service-restore"):
            boot = action == "service-install" or self.saved_boot
            log(f"CREATE {self.unit_file}. Start the service. Start at boot will be " + ("enabled." if boot else "disabled."))
            if self.is_native:
                log(f"SAVE Service preference at {self.preference_path()}.")
            if not self.system:
                if boot:
                    log("ENABLE User lingering so services can start before login. This affects the entire account.")
                if self.service_binary.is_relative_to(SRC):
                    log(f"NOTICE This service runs from {self.service_binary}. Rebuild after replacing the checkout.")
        elif action in ("enable", "disable"):
            if self.is_native:
                log(f"SAVE Service preference at {self.preference_path()}.")
            log(f"PLAN {action.capitalize()} automatic startup for {self.unit}. Keep the current process state.")
            if not self.system and action == "enable":
                log("ENABLE User lingering for this account.")
        if action in ("uninstall", "purge", "service-remove"):
            if self.service:
                log(f"REMOVE Service registration {self.unit_file}.")
                if action == "service-remove" and self.saved_boot is not None:
                    log(f"REMOVE Service preference {self.preference_path()}.")
            if action != "service-remove":
                require(self.targets or self.service, "No installed files to remove. Keep the source.")
                for p in self.targets:
                    self.check_target(p)
                    log(f"REMOVE {p}")
            if action == "purge":
                self.check_data()
                log(f"PERMANENTLY DELETE {self.data} and everything inside it.")
            else:
                log(f"KEEP Data {self.data}")
            log(f"KEEP Source {SRC}, shared packages and external storage.")
        if action in ("source-update", "update", "update-restart"):
            log(f"PLAN Update {SRC} from {self.upstream}, including any launcher changes.")
            if action == "source-update":
                log("KEEP Installed program, data and running state. Skip the build.")
            elif self.update_if_needed:
                log(f"PLAN Check {self.binary}. Build only if needed. Setup can install missing dependencies.")
                if action == "update-restart":
                    log("KEEP If the running program is current, leave it running.")
                else:
                    log("KEEP Leave the app running." if self.running else "KEEP Leave the app stopped.")
            else:
                log(f"PLAN Build the update in {self.build_dir or self.binary.parent}. Setup can install dependencies.")
                if action == "update":
                    log("KEEP The current process will run until you restart it." if self.running
                        else "KEEP The app will stay stopped. Select 4 to start the new version.")
                else:
                    log("RESTART Load the new version after the build succeeds.")
        if action in ("start", "restart") and self.prepared_dir:
            log(f"USE The next start will load the update at {self.prepared_dir}.")
        if action == "rollback":
            log("PLAN Switch to the previous program and restart. Keep the current data.")
        if action in ("stop", "restart", "start"):
            log(f"PLAN {action.capitalize()} {self.name}. Keep the current start-at-boot setting.")
        if action == "install-start":
            log("START The manual process will run after installation. Automatic startup stays off.")
        if action == "fresh-service":
            log("NOTICE Recreate the registration with a fresh installation in an empty workspace.")
        if action == "repair-service":
            log("PLAN Repair the existing service with its saved settings.")

    def mutate(self, action, yes=False):
        require(not self.reason, self.reason)
        require(os.getuid() != 0, "Run Kido as the regular application user.")
        if action in ("stop", "restart"):
            require(self.running, "The application is stopped.")
        if action in ("start", "install-start"):
            require(not self.running, "The application is already running.")
        if action in ("service-remove", "disable", "enable"):
            require(self.service, "No service is registered.")
        if action in ("start", "restart", "update", "update-restart", "install", "install-start"):
            require(not self.recovery, "Check diagnostics and repair first.")
        if action == "start":
            require(self.installed, "Install the application first.")
            if not self.service:
                log("PLAN Start manually. Start at boot stays off.")
        if action == "service-remove" and self.service and self.pid and not self.active:
            raise Problem("Stop the manual process first.")
        if action in ("rollback", "fresh-service", "repair-service", "update", "update-restart"):
            require(action in self.hooks, "This application does not support that operation.")
        if action == "service-install":
            require(not self.service, "The service is already installed.")
        if action in ("source-update", "update", "update-restart"):
            require(self.upstream and action in self.hooks, self.source_issue or "Check the source checkout.")
            require(action == "source-update" or self.installed, "Install the application first.")
            require(action != "update-restart" or self.running, "The app stopped. Review the update options.")
        if action == "rebuild":
            require("rebuild" in self.hooks and not self.recovery, "Check diagnostics and repair first.")
        self.plan(action)
        name = {"source-update": "Update source code only for", "update-restart": "Update and restart",
                "service-remove": "Remove service registration for", "service-install": "Install service for",
                "service-restore": "Restore service settings for", "install-start": "Install and start",
                "rebuild-service": "Rebuild and start service for", "enable": "Enable start at boot for",
                "disable": "Disable start at boot for"}.get(action, action.replace("-", " ").capitalize())
        question = f"{name} {self.name}?"
        if action == "update-restart" and self.update_if_needed:
            question = f"Update {self.name} and restart if needed?"
        confirm(question, yes, f"DELETE {self.name}" if action == "purge" else None)
        with lock(self.home):
            self.check_changes()
            if action in ("source-update", "update", "update-restart"):
                self.verify_source_choice()
            if action in ("install", "install-start", "repair", "rebuild-service"):
                self.prepare()
                require(App(self.cfg).installed, "The build did not produce an executable.")
                if action == "rebuild-service" and self.stale_path:
                    current = App(self.cfg)
                    require(current.stale_path == self.stale_path and not current.active and
                            not current.reason, "Service changed during the build. Review it again.")
                    write_file(self.unit_file, self.unit_text().encode(), replace=True)
                    self.service_command("daemon-reload")
                if action in ("install-start", "rebuild-service"):
                    App(self.cfg).start()
            elif action == "rebuild":
                self.hook(action)
                now = App(self.cfg)
                require(now.installed and not now.reason and self.service == now.service and
                        self.instance == now.instance and self.invocation == now.invocation and
                        self.running == now.running, "State changed during the build. Check status before restarting.")
                if self.running:
                    if "restart" in now.hooks:
                        now.hook("restart")
                    elif now.service:
                        now.service_command("restart", now.unit)
                    else:
                        now.stop()
                        new = App(self.cfg)
                        if self.resume:
                            new.hooks["start"] = self.resume
                        new.start()
                    self.wait_started()
            elif action == "start":
                self.start()
            elif action == "stop":
                self.stop()
            elif action == "restart" or (action == "update-restart" and not self.system):
                if action == "update-restart":
                    self.hook("update")
                    current = App(self.cfg)
                    require(not current.reason and self.instance == current.instance and self.invocation == current.invocation,
                            "Application changed during the build. Review it before restarting.")
                if "restart" in self.hooks:
                    self.hook("restart")
                elif self.service:
                    self.service_command("restart", self.unit)
                else:
                    App(self.cfg).stop()
                    replacement = App(self.cfg)
                    if self.resume:
                        replacement.hooks["start"] = self.resume
                    replacement.start()
                self.wait_started()
            elif action in ("service-install", "service-restore"):
                require(action == "service-install" or self.saved_boot is not None, "No saved service preference.")
                self.add_service(action == "service-install" or self.saved_boot)
            elif action == "service-remove":
                self.remove_service()
                if self.is_native:
                    self.forget_preference()
            elif action in ("enable", "disable"):
                if action == "enable" and not self.system:
                    run(["loginctl", "enable-linger", str(os.getuid())])
                self.service_command(action, self.unit)
                require(App(self.cfg).boot == action.capitalize() + "d", "Boot setting did not change.")
                if self.is_native:
                    self.save_preference(action == "enable")
            elif action in ("uninstall", "purge"):
                self.uninstall(action == "purge")
            elif action in self.hooks:
                self.hook(action)
                after = App(self.cfg)
                if action in ("repair-service", "fresh-service"):
                    require(after.service and not after.recovery, "Service still needs repair.")
                    after.save_preference(after.boot == "Enabled")
            else:
                raise Problem("Unsupported command.")
        log(f"CHECK Finished the selected action for {self.name}.")


def cargo_version():
    match = re.search(r'^version\s*=\s*"([^"]+)"', read_text(SRC / "Cargo.toml"), re.MULTILINE)
    return match[1] if match else "Unknown"


def source_id():
    """Hash build inputs, independent of checkout location, timestamps and Git history."""
    if not (SRC / "Cargo.toml").is_file():
        return ""
    inputs = [SRC / name for name in ("Cargo.toml", "Cargo.lock", "build.rs")]
    for name in ("src", "crates", "assets", "web/src", "web/public"):
        tree = SRC / name
        inputs.extend(p for p in tree.rglob("*") if "__pycache__" not in p.parts and
                      p.name != "apt_guard.py")
    inputs.extend(p for p in (SRC / "web").glob("*") if p.suffix in (".html", ".json", ".ts", ".js"))
    hasher = hashlib.sha256()
    for path in sorted(inputs):
        if path.is_file() and not path.is_symlink():
            hasher.update(os.fsencode(path.relative_to(SRC)) + b"\0")
            hasher.update(hashlib.sha256(path.read_bytes()).digest())
    return hasher.hexdigest()


# KIDO PROBE 1
def web_service_args(data):
    args = ["--home", str(data), "--no-doctor", "--no-update", "start", "--foreground"]
    if os.getenv("USER") == "kodokuru":
        args += ["--bind", "127.0.0.1"]
    return args


def inspect_app(app):
    old = Path(os.environ.get("XDG_DATA_HOME") or app.home / ".local/share") / "kodokuru"
    target = app.home / "KodoKuruData"
    if os.environ.get("KODOKURU_HOME"):
        app.data = Path(os.environ["KODOKURU_HOME"]).absolute()
    elif os.path.lexists(old / "kodokuru.toml"):
        if os.path.lexists(app.data):
            app.reason = f"Two data locations. Check {old} and {app.data}."
        else:
            app.data = old
            marker = old / "kodokuru.toml"
            if (not old.is_absolute() or old.resolve() != old or not marker.is_file()
                    or marker.is_symlink() or marker.stat().st_uid != os.getuid()
                    or old.stat().st_uid != os.getuid()):
                app.reason = f"Check the previous data folder and settings file at {marker}."
    if app.data.is_symlink():
        app.reason = f"Check the data link {app.data} before starting."
    app.purge_marker = app.data / "kodokuru.toml" if app.data == app.home / "KodoKuruData" else None
    app.logfile = app.data / "logs/kodokuru.log"
    app.timeout = 245
    app.extra = "Host helper      " + ("Installed" if check_binary(Path("/usr/local/sbin/kodokuru-host")) else "Not installed")
    app.hooks = {"source-update": ["--kido-source"],
                 "host": ["host"] if os.getuid() == 0 else ["host", "status"],
                 "install": ["--kido-build"], "start": ["--kido-start"],
                 "update": ["--kido-prepare"], "update-restart": ["--kido-activate"]}
    if app.data == old and not os.environ.get("KODOKURU_HOME") and not app.reason:
        app.hooks["move-data"] = ["--move-data"]
        app.extra += f"   Move data to {target}."
    if os.getuid() == 0:
        app.reason = "Run the web app as a regular user. Select 7 then H for Host management."
    if os.getenv("KODOKURU_BIN"):
        # The operator owns the external binary. A checkout build cannot replace it.
        for action in ("update", "update-restart"):
            del app.hooks[action]
        app.binary = Path(os.environ["KODOKURU_BIN"]).absolute()
        app.service_binary = app.binary
    else:
        releases = app.data / "releases"
        app.binary = app.service_binary = releases / "kodokuru"
        app.build_dir = releases
        app.version = "Unknown"
        app.hooks["rebuild"] = ["--kido-build"]
        app.binaries = [app.binary, releases / "SOURCE", releases / "VERSION"]
        # Include only known installer files when removing the application.
        # Preserve all workspace data and unrelated files in this directory.
        web_state = releases / "web-update.json"
        if web_state.is_file() and not web_state.is_symlink():
            try:
                record = json.loads(owned_file(web_state))
                if isinstance(record, dict) and record.get("schema") == 1:
                    app.binaries.append(web_state)
                    job = record.get("job", "")
                    if (isinstance(job, str) and re.fullmatch("[0-9a-f]{32}", job)
                            and (releases / (".web-update-" + job)).is_file()):
                        app.binaries.append(releases / (".web-update-" + job))
                    if "previous" in record and (releases / "kodokuru.prev").is_file():
                        app.binaries.append(releases / "kodokuru.prev")
            except (OSError, ValueError, Problem):
                pass
        if releases.is_symlink() or any(p.is_symlink() for p in app.binaries):
            app.reason = f"Check the program links in {releases}."
        if not app.binary.exists() and app.source.is_file() and "move-data" not in app.hooks:
            app.extra += "   Select 1 to install the program in " + str(releases) + "."
    app.cfg["service_args"] = web_service_args(app.data)
    lockfile = app.data / "run/kodokuru.lock"
    if (lockfile.parent.is_symlink() or lockfile.is_symlink() or
            (lockfile.exists() and (not lockfile.is_file() or lockfile.stat().st_uid != os.getuid()))):
        app.reason = f"Check the application lock at {lockfile}."
    elif lockfile.exists():
        with lockfile.open("rb") as handle:
            try:
                fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                info_file = app.data / "run/info.json"
                try:
                    info = json.loads(owned_file(info_file))
                    pid = info["pid"]
                    require(type(pid) is int and pid > 1, "Invalid PID.")
                    exe = Path(os.readlink(f"/proc/{pid}/exe").removesuffix(" (deleted)"))
                    require(exe in (app.binary, app.service_binary, app.source) and
                            Path(f"/proc/{pid}").stat().st_uid == os.getuid(), "Wrong executable.")
                    app.pid = pid
                    app.version = str(info.get("version", "Unknown"))
                    app.url = str(info.get("url", ""))
                    app.resume = ["--kido-resume"]
                    if info.get("bind"):
                        app.resume.extend(["--bind", str(info["bind"])])
                    if info.get("port"):
                        app.resume.extend(["--port", str(info["port"])])
                    if info.get("tls") is False:
                        app.resume.append("--no-tls")
                except (OSError, Problem, ValueError, KeyError, TypeError):
                    app.reason = f"Application lock held. Cannot verify {info_file}. Wait and refresh."
    if "move-data" in app.hooks and app.pid and not check_binary(app.binary):
        del app.hooks["move-data"]
        app.extra += " Stop the old program with 5 before moving."
    if not app.pid and app.build_dir is None:
        app.version = cargo_version() + " (source)"
    if app.unit_file.is_file() and not app.pid and not app.reason:
        app.binary = app.service_binary


def move_no_replace(source, target):
    # Like the Rust startup offer, use Linux RENAME_NOREPLACE. Even an
    # empty directory created during the confirmation must survive.
    import ctypes
    rename = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    require(rename, "This system cannot move the folder without risking an overwrite.")
    log(f"MOVE {source} to {target}")
    if rename(-100, os.fsencode(source), -100, os.fsencode(target), 1):
        raise Problem(f"Cannot move {source} to {target}. {os.strerror(ctypes.get_errno())}.")


@contextlib.contextmanager
def stopped_home(root):
    # The monitor receiver shares the directory lock. The daemon holds
    # run/kodokuru.lock. No application or receiver may write during a move.
    path = root / "run/kodokuru.lock"
    if not os.path.lexists(path):
        yield
        return
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        meta = os.fstat(fd)
        require(stat.S_ISREG(meta.st_mode) and meta.st_uid == os.getuid(),
                f"Check the application lock at {path}.")
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise Problem(f"KodoKuru still holds {path}. Stop it before moving.") from None
        require(os.path.samestat(meta, path.lstat()), f"The lock changed at {path}. Try again.")
        yield
    finally:
        os.close(fd)


def move_installation(app):
    import copy
    require(app.can_move, app.reason or app.recovery or
            "No previous default home to move. Check KODOKURU_HOME and the data path.")
    require(sys.stdin.isatty() and sys.stdout.isatty(), "Run ./kodokuru.sh --move-data in a terminal.")
    old = app.data
    target = app.home / "KodoKuruData"
    marker = old / "kodokuru.toml"
    check_location(old, "previous data")
    check_location(target, "new data")
    require(not overlaps(old, target) and not overlaps(old, SRC) and not overlaps(target, SRC),
            f"Keep {old}, {target} and the checkout at {SRC} separate.")
    require(not os.path.lexists(target), f"Preserving existing {target}.")
    require(not os.getenv("KODOKURU_BIN") or not overlaps(old, app.binary.resolve()),
            "Unset KODOKURU_BIN before moving the installed program.")
    require(not app.running or (app.installed and app.pid and app.service == app.active),
            "Stop the application with 5 before moving this installation.")
    original = old.lstat()
    settings = fingerprint(marker)
    require(original.st_dev == target.parent.stat().st_dev,
            f"{old} and {target} must be on the same file system.")
    unit = app.unit_file
    log(f"CHECK Settings at {marker}. Stop any separate monitoring receiver before the move.")
    log(f"PLAN Move the entire folder from {old} to {target}, including workspaces, keys and releases.")
    if app.service:
        # Only a byte-for-byte match to our known unit can be rewritten.
        before = app.unit_text().encode()
        require(owned_file(unit) == before, f"Check the registration at {unit}.")
        moved = copy.copy(app)
        moved.data = target
        moved.cfg = dict(app.cfg, service_args=web_service_args(target))
        if app.build_dir:
            moved.service_binary = target / "releases/kodokuru"
        after = moved.unit_text().encode()
        log(f"PLAN Update {unit}. Keep the current start-at-boot setting.")
    if app.running:
        log("PLAN Stop KodoKuru and its VMs before the move. Restart KodoKuru afterwards.")
    else:
        log("KEEP KodoKuru will stay stopped.")
    confirm("Move this installation? Enter cancels.")
    app.check_changes()

    def check_source():
        require(os.path.samestat(original, old.lstat()) and fingerprint(marker) == settings
                and old.resolve() == old and not os.path.lexists(target),
                f"The folders or settings changed. Check {old} and {target} before retrying.")

    check_source()
    log(f"CHECK Exclusive access to {old}. A separate monitoring receiver must be stopped.")
    with lock(old):
        check_source()
        if app.running:
            app.stop()
        stopped = App(dict(app.cfg))
        require(stopped.can_move and not stopped.running and stopped.data == old and
                stopped.service == app.service and stopped.boot == app.boot,
                "Installation status changed. Refresh and check the service before moving.")
        with stopped_home(old):
            check_source()
            move_no_replace(old, target)
            try:
                require(os.path.samestat(original, target.lstat()) and
                        fingerprint(target / marker.name) == settings,
                        f"Check the moved data at {target}.")
                if app.service:
                    require(owned_file(unit) == before, f"The registration changed at {unit}.")
                    write_file(unit, after, replace=True)
                    app.service_command("daemon-reload")
                    require(owned_file(unit) == after, f"Cannot verify {unit}.")
            except (Problem, OSError, subprocess.SubprocessError, KeyboardInterrupt):
                if os.path.samestat(original, target.lstat()):
                    log("RECOVER The move did not finish. Restore the previous location.")
                    move_no_replace(target, old)
                    if app.service and owned_file(unit) == after:
                        write_file(unit, before, replace=True)
                        app.service_command("daemon-reload")
                raise
    current = App(dict(app.cfg))
    require(current.data == target and not current.reason and not current.recovery
            and current.installed == app.installed and current.boot == app.boot
            and current.service == app.service, f"Data moved to {target}. Check installation status.")
    log(f"VERIFY Moved {old} to {target}.")
    if app.running:
        if not app.service:
            current.hooks["start"] = app.resume
        current.start()
        log(f"VERIFY KodoKuru is running from {target}.")
    elif not current.installed:
        log(f"NEXT Choose 1 to install the program at {current.binary}.")


# Both Kido menu entries call this hook with the home lock already held.
# The direct command takes the same lock. Keep this in the application
# section so updates to the shared Kido engine preserve the operation.
if sys.argv[1:2] == ["--move-data"]:
    try:
        require(len(sys.argv) == 2 and os.getuid() != 0,
                "Run ./kodokuru.sh --move-data as the regular application user without other options.")
        menu = os.environ.get("KIDO_ACTION") == "move-data"
        with contextlib.nullcontext() if menu else lock(Path.home()):
            move_installation(App(config(APP_BYTES)))
    except (Back, Quit):
        log("CANCEL Data and service unchanged.")
    except KeyboardInterrupt:
        log("CANCEL Interrupted. Check installation status before retrying.")
        sys.exit(130)
    except (Problem, OSError, ValueError, subprocess.SubprocessError) as exc:
        log(f"ERROR {exc}")
        sys.exit(1)
    sys.exit(0)
# END PROBE 1

def transfer(app, action, archive, yes=False):
    require(not app.running and not app.reason, "Stop the application and verify its status first.")
    root = app.data.resolve()
    archive = Path(archive).expanduser().absolute()
    check_location(root, "data")
    require(not overlaps(root, archive.resolve()) and not overlaps(root, SRC),
            "Use a separate data folder and keep the backup outside it.")
    require(hasattr(tarfile, "data_filter"), "Update Python to a version with safe tar extraction.")
    if action == "backup":
        require(root.is_dir() and app.can_backup, f"Choose the app's dedicated data folder first. Check {root}")
        require(not os.path.lexists(archive), f"Preserving existing {archive}")
        log(f"PLAN Back up {root} to {archive}. The archive includes private data and keys.")
    else:
        require(archive.is_file() and not archive.is_symlink(), f"Cannot read {archive}")
        require(not os.path.lexists(app.data) and root == app.data and not app.service,
                "Restore to a missing data directory with no service registration. Preserve your existing copy.")
        log(f"PLAN Restore {archive} to {root}. Existing folders are never overwritten.")
    confirm(f"{action.capitalize()} {app.name}?", yes)
    with lock(app.home):
        app.check_changes()
        if action == "backup":
            def include(info):
                if info.issym():
                    dest = Path(info.linkname)
                    require(not dest.is_absolute() and
                            (root / Path(info.name).relative_to(app.slug).parent / dest).resolve().is_relative_to(root),
                            f"External link {info.name}. Check the data folder first.")
                require(info.isdir() or info.isfile() or info.issym(), f"Unsupported file {info.name}")
                return info
            with tempfile.NamedTemporaryFile(dir=archive.parent) as tmp:
                with tarfile.open(fileobj=tmp, mode="w:gz") as tar:
                    tar.add(root, arcname=app.slug, filter=include)
                tmp.flush()
                os.fsync(tmp.fileno())
                with tarfile.open(tmp.name, "r:gz") as check:
                    for item in check:
                        require(item.name.split("/")[0] == app.slug, "Archive verification failed.")
                os.link(tmp.name, archive)
            log(f"VERIFY Wrote {archive} ({archive.stat().st_size} bytes).")
        else:
            with tempfile.TemporaryDirectory(dir=root.parent) as tmp:
                folder = Path(tmp) / app.slug
                with tarfile.open(archive, "r:gz") as tar:
                    for member in tar:
                        parts = Path(member.name).parts
                        require(parts and parts[0] == app.slug and ".." not in parts and
                                (member.isdir() or member.isfile() or member.issym()),
                                f"Invalid archive entry {member.name}")
                        tar.extract(member, tmp, filter="data")
                require(folder.is_dir() and not folder.is_symlink(), "This archive has no app folder.")
                for link in folder.rglob("*"):
                    if link.is_symlink():
                        require(link.resolve().is_relative_to(folder), f"Unsafe link {link.name}")
                require(not os.path.lexists(root), f"Preserving existing {root}")
                folder.rename(root)
            log(f"VERIFY Restored {root}. Review the files before starting the app.")


def logs(app):
    if app.service:
        cmd = ["journalctl"] + ([] if app.system else ["--user"]) + ["-u", app.unit, "--no-pager", "-n", "60"]
        run(cmd)
    elif app.logfile and app.logfile.is_file():
        run(["tail", "-n", "60", "--", app.logfile])
    else:
        log("CHECK No application log is available.")


def menu_options(app):
    # The same entries drive the screen and the input handler. Keep the numbers
    # stable when an action is unavailable, including on the first run.
    sections = {key: {} for key in "123789"}
    def add(group, key, title, action, enabled=True):
        if enabled:
            sections[group][key] = (title, action)

    safe = not app.reason and os.getuid() != 0
    ready = safe and not app.recovery
    installed = ready and app.installed
    fresh = ready and not app.installed and not app.service and not app.running
    service = ready and app.service
    register = ready and not app.service and app.service_available
    moving = app.can_move and safe
    add("1", "1", "Install and start manually", "install-start", fresh)
    add("1", "2", "Install as a service and start at boot", "service-install", fresh and register)
    add("1", "3", "Install without starting", "install", fresh)
    add("1", "4", "Move existing installation", "move-data", moving)

    removable = ready and bool(app.targets or (app.service and app.is_native))
    if removable:
        add("2", "1", "Uninstall and keep user data", "uninstall")
        try:
            app.check_data()
        except (OSError, Problem):
            pass  # Custom or unverified storage must stay in place.
        else:
            add("2", "2", "Uninstall and delete user data", "purge")

    tracked = ready and bool(app.upstream)
    add("3", "1", "Update source code only", "source-update", tracked and "source-update" in app.hooks)
    add("3", "2", "Update application" + (" without restarting" if app.running else " and keep it stopped"),
        "update", tracked and installed and "update" in app.hooks)
    add("3", "3", "Update application and restart" + (" if needed" if app.update_if_needed else ""), "update-restart",
        tracked and installed and app.running and "update-restart" in app.hooks)
    add("3", "4", "Rebuild from local source" + (" and restart" if app.running else ""),
        "rebuild", installed and "rebuild" in app.hooks)
    add("3", "5", "Roll back application and restart", "rollback",
        installed and app.running and "rollback" in app.hooks)

    add("7", "1", "Install service and start at boot", "service-install", register and installed)
    add("7", "2", ("Stop and remove service" if app.active else "Remove service") + ". Keep the application",
        "service-remove", service and not (app.pid and not app.active))
    add("7", "3", "Enable start at boot", "enable", service and app.boot in ("Disabled", "Login only"))
    add("7", "4", "Disable automatic startup", "disable", service and app.boot in ("Enabled", "Login only"))
    add("7", "5", "Restore saved service settings and start", "service-restore",
        register and app.saved_boot is not None)
    add("7", "h", "Manage Host helper" if os.getuid() == 0 else "Check Host helper status",
        "host", "host" in app.hooks)

    if safe and not app.running and hasattr(tarfile, "data_filter"):
        root = app.data.resolve()
        try:
            check_location(root, "data")
        except (OSError, Problem):
            pass
        else:
            if not overlaps(root, SRC):
                add("8", "1", "Create a backup", "backup", app.can_backup and root.is_dir())
                add("8", "2", "Restore a backup", "restore",
                    not app.service and not os.path.lexists(app.data) and root == app.data)
    add("8", "3", "Move existing installation", "move-data", moving)
    add("9", "1", "Check dependencies and installation", "doctor")
    if safe and app.recovery:
        add("9", "2", "Rebuild and start the service", "rebuild-service",
            not app.system and app.service and not app.running)
        add("9", "3", "Repair service with existing data", "repair-service", "repair-service" in app.hooks)
        add("9", "4", "Remove the broken service registration", "service-remove",
            app.service and not app.stale_path and not (app.pid and not app.active))
        add("9", "5", "Install a fresh service in an empty workspace", "fresh-service",
            "fresh-service" in app.hooks)
    elif installed and not app.running and not app.can_move:
        if "rebuild" in app.hooks:
            add("9", "2", "Rebuild the installed program from local source", "rebuild")
        elif not app.is_native:
            add("9", "2", "Repair the installation", "repair", app.cfg.get("build") or app.missing)

    items = {}
    titles = {"1": "Install" if fresh else "Move installation", "2": "Uninstall", "3": "Update",
              "7": "Service management", "8": "Data management", "9": "Diagnostics and repair"}
    if app.update_note:
        titles["3"] += " " + app.update_note
    if set(sections["7"]) == {"h"}:
        titles["7"] = "Host helper"
    for key in "123456789":
        if key == "3" and installed and app.cfg.get("zip_update"):
            items[key] = ("Update", "zip-update")
        elif sections.get(key):
            items[key] = (titles[key], sections[key])
        elif key == "4" and installed and not app.running:
            items[key] = ("Start", "start")
        elif key == "5" and safe and app.running:
            items[key] = ("Stop", "stop")
        elif key == "6" and installed and app.running:
            items[key] = ("Restart", "restart")
    if (app.service and shutil.which("journalctl")) or (not app.service and app.logfile and app.logfile.is_file()):
        items["l"] = ("View logs", "logs")
    items["r"] = ("Refresh status", "refresh")
    return items


def select_action(items):
    for key, (label, _) in items.items():
        if key.isdigit():
            print(f"  [{key}] {clean(label)}")
    footer = [f"[{key.upper()}] {label}" for key, (label, _) in items.items() if key.isalpha()]
    print("\n  " + "   ".join(footer + ["[Q] Quit"]))
    key = ask("Select an option. Press Enter to quit without changes.").lower()
    if key in ("q", ""):
        raise Quit
    if key not in items:
        log("Choose an option shown for the current installation.")
        return "refresh"
    title, action = items[key]
    if isinstance(action, dict):
        print(f"\n  {clean(title)}\n")
        for number, (label, _) in action.items():
            print(f"  [{number.upper()}] {label}")
        print("\n  [B] Back   [Q] Quit")
        while True:
            selected = choice("Choose an option. Press Enter to go back.")
            if selected in action:
                return action[selected][1]
            log("Choose an option shown above.")
    return action


def update_local_app(app, yes=False):
    spec = app.cfg.get("zip_update")
    require(spec and not app.is_native, "Configure local ZIP updates for this launcher first.")
    require(not app.reason and not app.recovery, app.reason or app.recovery)
    require(app.installed and app.binary != SCRIPT and app.binary.resolve() == app.binary,
            "Install a regular executable before using local ZIP updates.")
    require(not (app.service and app.pid and not app.active),
            "Stop the manual instance before updating a registered service.")
    current = SCRIPT.read_bytes()
    head, block, body, engine = split_script(current)
    require(engine == VERSION and config(block) == app.cfg, "Launcher changed. Open the menu again.")
    inbox = Path(spec["inbox"]).expanduser()
    entry = app.cfg["entry"]

    def validate(path, version, data):
        if "public_key" in spec:
            signature = read_local_file(Path(str(path) + ".sig"), 16384)
            verify_signature(data, signature, spec["public_key"], "application ZIP")
        files = zip_contents(data, ("kido.json", entry))
        require(len(files["kido.json"]) <= 4096 and files[entry], "Check the manifest and executable.")
        require(json.loads(files["kido.json"]) == {"id": app.slug, "version": version},
                "The manifest must match the app ID and release version.")
        return files[entry]

    def select_release():
        return select_local_zip(inbox, spec["prefix"], app.version, validate)

    selected = select_release()
    if not selected:
        log(f"NO UPDATE Installed {app.version}. No newer ZIP found.")
        return
    path, version, program = selected
    updated = dict(app.cfg, version=version)
    launcher = head + json.dumps(updated, indent=2).encode() + body

    def verify():
        require(check_binary(app.binary) and config(split_script(SCRIPT.read_bytes())[1]) == updated,
                "Could not verify the new executable and launcher version.")

    def stop_failed():
        now = App(updated)
        if now.service:
            now.service_command("stop", now.unit)
        elif now.running:
            now.stop()

    log(f"PLAN Update {app.name} {app.version} -> {version} from {path}.")
    log(f"PLAN Replace {app.binary} and record the version in {SCRIPT}.")
    log("PLAN Stop and restart the application." if app.running else "PLAN Leave the application stopped.")
    confirm("Trust this local package and apply the update?", yes)
    with lock(app.home):
        require(select_release() == selected, "The update source changed. Review the update again.")
        app.check_changes()
        require(SCRIPT.read_bytes() == current, "Launcher changed. Open the menu again.")
        files = [(target, data, target.stat().st_mode & 0o777)
                 for target, data in ((app.binary, program), (SCRIPT, launcher))]
        apply_local_files(files, app.running, app.stop, lambda: App(app.cfg).start(), verify, stop_failed)
    log(f"VERIFIED Installed {app.name} {version}.")
    return updated



def dispatch(app, action, yes=False, archive=None):
    if action in ("refresh", "status"):
        return
    if action == "zip-update":
        return update_local_app(app, yes)
    if action == "logs":
        logs(app)
    elif action == "doctor":
        log(f"CHECK Executable {app.binary} " + ("available" if app.installed else "missing"))
        log(f"CHECK Service file {app.unit_file} " + ("present" if app.service else "absent"))
        require(not (app.reason or app.recovery), app.reason or app.recovery)
        require(not app.missing, "Missing commands " + ", ".join(app.missing))
    elif action == "host" and "host" in app.hooks:
        app.hook("host")
    elif action == "move-data":
        require(app.can_move and os.getuid() != 0, "Check installation status before moving.")
        with lock(app.home):
            app.check_changes()
            # The app displays its paths and asks once, immediately before the move.
            app.hook(action)
    elif action in ("backup", "restore"):
        path = archive or ask(("Enter a new backup file path" if action == "backup" else "Enter the backup file to restore")
                              + ". Press Enter to go back or Q to quit.")
        if not archive and path.lower() == "q":
            raise Quit
        if not path or (not archive and path.lower() == "b"):
            raise Back
        transfer(app, action, path, yes)
    elif action in ("launcher-update", "launcher-check"):
        sync_engine(app.cfg, check=action == "launcher-check")
    else:
        require(action, "Choose an available action.")
        app.mutate(action, yes)


def manager(settings):
    # A launcher update can replace this process with exec. Consume the marker
    # once so it stays in this menu and never passes to apps or other scripts.
    marker = os.environ.pop("_KIDO_MENU_FETCH", "")
    while True:
        updating = False
        try:
            app = App(settings)
            app.show(marker)
            print()
            action = select_action(menu_options(app))
            updating = action in ("source-update", "update", "update-restart")
            if updating:
                launcher = fingerprint(SCRIPT)
                before = fetch_marker()
            result = dispatch(app, action)
            if action == "zip-update" and result:
                settings = result
            if updating:
                marker = fetch_marker()
                if marker == before:
                    marker = ""
                if fingerprint(SCRIPT) != launcher:
                    log(f"READ Reload the updated menu from {SCRIPT}.")
                    os.execve(SCRIPT, [str(SCRIPT), "menu"], dict(os.environ, _KIDO_MENU_FETCH=marker))
        except Quit:
            return
        except Back:
            log("CANCEL No action taken.")
        except ERRORS as exc:
            if updating:
                marker = ""
            log(f"ERROR {exc}")
            if ask("Press Enter to return to the menu or Q to quit.").lower() != "q":
                continue
            return


def setup_menu():
    print(f"\n  Kido {VERSION}    Linux application launcher\n")
    print("  [1] Create an app launcher\n  [Q] Quit\n")
    key = choice()
    if key == "1":
        name = ask("Enter the application name.")
        entry = ask("Enter the executable path relative to the new launcher.")
        generate(name, None, entry)
    else:
        raise Problem("Choose 1 or Q.")


def main():
    cfg = config(APP_BYTES)
    if cfg and len(sys.argv) > 1:
        aliases = {"--menu": "menu", "--install-service": "service-install",
                   "--uninstall-service": "service-remove"}
        sys.argv[1] = aliases.get(sys.argv[1], sys.argv[1])
    parser = argparse.ArgumentParser(description="Kido Linux launcher.")
    parser.add_argument("--version", action="version", version="Kido " + VERSION)
    sub = parser.add_subparsers(dest="cmd")
    sub.add_parser("kido-version")
    sub.add_parser("kido-source-id")
    sub.add_parser("launcher-check")
    update = sub.add_parser("launcher-update")
    update.add_argument("--from", dest="source")
    update.add_argument("--sha256")
    update.add_argument("--release", action="store_true")
    update.add_argument("--yes", action="store_true")
    update.add_argument("--check", action="store_true")
    if not cfg:
        init = sub.add_parser("init", help="Create a launcher without overwriting any file.")
        init.add_argument("name")
        init.add_argument("--entry", required=True)
        init.add_argument("--id")
        init.add_argument("--output")
        init.add_argument("--app-version", default="local")
        init.add_argument("--yes", action="store_true")
    else:
        sub.add_parser("menu")
        if cfg.get("zip_update"):
            sub.add_parser("zip-update").add_argument("--yes", action="store_true")
        sub.add_parser("kido-status", aliases=["status"])
        for action in ("install", "install-start", "uninstall", "purge", "service-install", "service-remove",
                       "enable", "disable", "start", "stop", "restart", "doctor", "logs", "backup", "restore"):
            cmd = sub.add_parser(action)
            if action in ("backup", "restore"):
                cmd.add_argument("archive")
            cmd.add_argument("--yes", action="store_true")
    args = parser.parse_args()
    if args.cmd == "kido-version":
        print("Kido " + VERSION)
    elif args.cmd == "kido-source-id":
        print(source_id())
    elif args.cmd == "init":
        generate(args.name, args.id, args.entry, args.output, args.app_version, args.yes)
    elif args.cmd == "launcher-check":
        sync_engine(cfg, check=True)
    elif args.cmd == "launcher-update":
        sync_engine(cfg, args.source, args.sha256, args.yes, args.check, args.release)
    elif not cfg:
        setup_menu()
    elif args.cmd in (None, "menu", "--menu"):
        manager(cfg)
    elif args.cmd in ("status", "kido-status"):
        app = App(cfg)
        app.show()
        return int(bool(app.reason or app.recovery))
    else:
        dispatch(App(cfg), args.cmd, args.yes, getattr(args, "archive", None))


ERRORS = (Problem, OSError, ValueError, subprocess.SubprocessError, tarfile.TarError, SyntaxError)
try:
    sys.exit(main())
except (Back, Quit):
    log("CANCEL No further action.")
except KeyboardInterrupt:
    log("CANCEL Interrupted. Refresh status before retrying.")
    sys.exit(130)
except ERRORS as error:
    log(f"ERROR {error}")
    sys.exit(1)
KIDO_ENGINE
