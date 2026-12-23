#!/usr/bin/env bash
# KodoKuru launcher: installs what's missing, keeps the checkout and build up
# to date, then runs the kodokuru binary with the arguments you gave.
#
#   ./kodokuru.sh                  interactive menu, then continue to start
#   ./kodokuru.sh host             manage the optional host service
#   ./kodokuru.sh start            start; if KodoKuru is already running, show
#                                  what it is doing, then ask whether to
#                                  restart and whether to update
#   ./kodokuru.sh --update         pull and build the newest version (the
#                                  running KodoKuru keeps running)
#   ./kodokuru.sh --force-restart  stop everything cleanly and start again
#   ./kodokuru.sh --update --force-restart   both
#   ./kodokuru.sh stop | status | logs -f | doctor --fix
#   ./kodokuru.sh --help           all commands and options
#
# host, --update and --force-restart belong to this script. Every other option
# belongs to the kodokuru binary and is passed through unchanged. The script
# also honours two of those itself:
#   --no-update   don't `git pull` (the binary skips its release check too)
#   --no-doctor   don't install system packages / VM prerequisites
# and reads --home / --cache to know where things live.
#
# Tip: put it on your PATH:  ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru

set -euo pipefail
if (( EUID == 0 )); then export PATH=/usr/sbin:/usr/bin:/sbin:/bin; fi

SELF="$(readlink -f "${BASH_SOURCE[0]}")"
ROOT="$(dirname "$SELF")"
LAUNCH_DIR="$PWD"
BIN="${KODOKURU_BIN:-$ROOT/target/release/kodokuru}"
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
if (( $# == 0 )); then
  if (( EUID == 0 )); then
    say "Administrator console. Start the application separately as kodokuru."
    host_menu
  fi
  if [[ -t 0 && -t 2 ]]; then
    if [[ -x /usr/local/sbin/kodokuru-host ]]; then
      say "Host service installed. Use Host management to check its status."
    else
      say "Host service not installed. Basic monitoring is available without it."
    fi
    read -rp "[Enter] Continue with KodoKuru   [H] Host management   [Q] Quit > " answer || exit 0
    case "$answer" in
      h|H) host_menu ;;
      "") ;;
      *) exit 0 ;;
    esac
  fi
  if [[ "$(id -un)" == kodokuru ]]; then
    say "Dedicated account. Start on loopback. Use an explicit start command for a different address."
    set -- start --bind 127.0.0.1
    if [[ ! -e /dev/kvm ]]; then
      say "No /dev/kvm. Skip VM setup. Host monitoring remains available."
      set -- --no-doctor "$@"
    fi
    ORIG_ARGS=("$@")
  fi
fi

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
    --home) GLOBAL+=("$a" "${args[$((i + 1))]:-}"); PASS+=("$a"); i=$((i + 1)); a="${args[$i]:-}" ;;
    --home=*) GLOBAL+=("$a") ;;
    -h | --help | -V | --version) INFO_ONLY=1 ;;
    -*) ;;
    *) [ -z "$CMD" ] && CMD="$a" && CMD_POS=${#PASS[@]} ;;
  esac
  PASS+=("$a")
  i=$((i + 1))
done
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

if [ "$(id -u)" -eq 0 ]; then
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
update_checkout() {
  [ $NO_UPDATE -eq 1 ] && return 0
  [ -d "$ROOT/.git" ] || return 0
  cd "$ROOT"
  if ! git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then
    return 0 # no upstream branch to pull from
  fi
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    say "local changes in the checkout — skipping git pull"
    return 0
  fi
  local before after
  before="$(git rev-parse HEAD)"
  if ! git pull --ff-only -q 2>/dev/null; then
    say "git pull failed (offline or diverged) — continuing with the current version"
    return 0
  fi
  after="$(git rev-parse HEAD)"
  if [ "$before" != "$after" ]; then
    PULLED=1
    say "updated $(git log --oneline "$before..$after" | wc -l | tr -d ' ') commit(s)"
    if ! git diff --quiet "$before" "$after" -- kodokuru.sh; then
      say "the launcher itself changed; restarting it"
      cd "$LAUNCH_DIR"
      exec "$SELF" "${ORIG_ARGS[@]}"
    fi
  fi
}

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
  if [ -f "$out" ] && ! grep -q "has not been built" "$out" &&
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
  if [ ! -x "$BIN" ]; then
    say "building KodoKuru (the first build takes a few minutes)"
    cargo build --release -p kodokuru
    REBUILT=1
  elif newer_than "$BIN" crates assets web/dist Cargo.toml Cargo.lock; then
    say "rebuilding KodoKuru"
    cargo build --release -p kodokuru
    REBUILT=1
  fi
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
  build_web
  build_rust
  # Resolve a relative --home against the directory the user started in.
  cd "$LAUNCH_DIR"
}

if [ $HEAVY -eq 0 ]; then
  [ -x "$BIN" ] || { install_packages; build_web; build_rust; }
  cd "$LAUNCH_DIR"
  for a in "${PASS[@]}"; do
    if [ "$a" = "-h" ] || [ "$a" = "--help" ]; then
      cat <<USAGE
kodokuru.sh options (besides the kodokuru commands below):
  $0                   start; if KodoKuru is already running, show what it is doing
                       and ask whether to restart and whether to update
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
