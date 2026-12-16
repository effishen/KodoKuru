#!/usr/bin/env bash
# KodoKuru launcher: installs what's missing, keeps the checkout and build up
# to date, then runs the kodokuru binary with the arguments you gave.
#
#   ./kodokuru.sh                  start; if KodoKuru is already running, show
#                                  what it is doing, then ask whether to
#                                  restart and whether to update
#   ./kodokuru.sh --install-service    start at boot under your account
#   ./kodokuru.sh --uninstall-service  stop and remove the service, keeping data
#   ./kodokuru.sh --update             update and build without a restart
#   ./kodokuru.sh --force-restart      restart the running instance
#   ./kodokuru.sh --update --force-restart
#   ./kodokuru.sh stop | status | logs -f | doctor --fix
#   ./kodokuru.sh --help
#
# Tip: put it on your PATH: ln -s "$PWD/kodokuru.sh" ~/.local/bin/kodokuru

set -euo pipefail

SELF="$(readlink -f "${BASH_SOURCE[0]}")"
ROOT="$(dirname "$SELF")"
INVOCATION="$PWD"
BIN="$(realpath -m -- "${KODOKURU_BIN:-$ROOT/target/release/kodokuru}")"
MIN_RUST="1.89"
NODE_MAJOR="22"
NODE_MIRROR="${KODOKURU_NODE_MIRROR:-https://nodejs.org/dist}"
ORIG_ARGS=("$@")
UNIT=kodokuru.service
REGISTRATION=/etc/systemd/system/$UNIT
BOOT_LINK=/etc/systemd/system/multi-user.target.wants/$UNIT
MANAGED=0

say() { printf '[%s] %s\n' "$(date +%s)" "$*" >&2; }
die() { say "ERROR $*"; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }
can_ask() { [ -t 0 ] && [ -t 2 ]; }
ask() {
  local ans=""
  can_ask || return 1
  say "ACTION REQUIRED $1 Type y and press Enter to confirm. Press Enter alone for no."
  read -r ans || return 1
  case "$ans" in y | Y | yes | YES | Yes) return 0 ;; *) return 1 ;; esac
}

# Resolve locations before a build or git command can change directories.
CMD=""
CMD_POS=-1
NO_UPDATE=0
NO_DOCTOR=0
INFO_ONLY=0
WANT_UPDATE=0
WANT_RESTART=0
SERVICE_ACTION=""
HOME_ARG="${KODOKURU_HOME:-}"
CACHE_ARG="${KODOKURU_CACHE:-}"
PASS=()
LISTENER=()
EXTRA=0
while (($#)); do
  a=$1
  shift
  case "$a" in
    --install-service | --uninstall-service)
      [[ -z "$SERVICE_ACTION" ]] || die "Select one service action."
      SERVICE_ACTION=$a
      continue ;;
    --update) WANT_UPDATE=1; continue ;;
    --force-restart) WANT_RESTART=1; continue ;;
    --no-update) NO_UPDATE=1 ;;
    --no-doctor) NO_DOCTOR=1 ;;
    --cache | --home | --port | --bind)
      [[ -n "${1:-}" && "$1" != -* ]] || die "Supply a value for $a."
      a="$a=$1"
      shift
      case "$a" in
        --home=*) HOME_ARG=${a#*=}; continue ;;
        --cache=*) CACHE_ARG=${a#*=}; continue ;;
        *) LISTENER+=("$a") ;;
      esac ;;
    --home=*) HOME_ARG=${a#*=}; [[ -n "$HOME_ARG" ]] || die "Supply a home folder."; continue ;;
    --cache=*) CACHE_ARG=${a#*=}; [[ -n "$CACHE_ARG" ]] || die "Supply a cache folder."; continue ;;
    --port=* | --bind=* | --no-tls) LISTENER+=("$a") ;;
    -h | --help | -V | --version) INFO_ONLY=1 ;;
    -*) EXTRA=1 ;;
    *)
      if [[ -z "$CMD" ]]; then CMD=$a; CMD_POS=${#PASS[@]}; else EXTRA=1; fi ;;
  esac
  PASS+=("$a")
done

if ((INFO_ONLY)); then
  for a in "${PASS[@]}"; do
    if [[ "$a" == -h || "$a" == --help ]]; then
      cat <<USAGE
KodoKuru launcher
  $0                         Start or show current work and offer a restart and update.
  $0 --install-service       Enable the systemd service at boot and start it now.
  $0 --uninstall-service     Stop and remove the service. Keep the data.
  $0 --update                Get and build updates. Leave a running instance alone.
  $0 --force-restart         Restart now. Add --update to update first.
  $0 status | stop | logs -f
  Use --home DIR and --cache DIR to select the data and cache when you install.
  Run as your normal user. The launcher asks for sudo when needed.

USAGE
      [[ -x "$BIN" ]] || exit 0
      break
    fi
  done
  SERVICE_ACTION=""
fi
case "$CMD" in
  restart) WANT_RESTART=1 ;;
  update) [[ -d "$ROOT/.git" || -f "$ROOT/.git" ]] && WANT_UPDATE=1 ;;
esac
case "$CMD" in
  "" | start | restart | update) HEAVY=1 ;;
  *) HEAVY=0 ;;
esac
((INFO_ONLY)) && HEAVY=0
((NO_UPDATE)) && WANT_UPDATE=0
if [[ -n "$SERVICE_ACTION" ]]; then
  [[ -z "$CMD" && "$EXTRA" == 0 ]] || die "Use $SERVICE_ACTION without a subcommand or foreground options."
  if [[ "$SERVICE_ACTION" == --uninstall-service ]]; then
    ((WANT_UPDATE + WANT_RESTART + ${#LISTENER[@]} == 0)) || die "Use --uninstall-service on its own."
  fi
  ((EUID != 0)) || die "Run $SELF as your normal account. The installer calls sudo when needed."
fi

KK_HOME="$(realpath -m -- "${HOME_ARG:-${XDG_DATA_HOME:-$HOME/.local/share}/kodokuru}")"
CACHE="$(realpath -m -- "${CACHE_ARG:-${XDG_CACHE_HOME:-$HOME/.cache}/kodokuru}")"

# Never source a unit as a shell script. Only operate on this user's unit
# from this checkout. Identify it even when its executable needs a rebuild.
our_unit() {
  [[ -f "$REGISTRATION" && ! -L "$REGISTRATION" ]] &&
    grep -Fqx '# KodoKuru launcher v1' "$REGISTRATION" &&
    grep -Fqx "# Launcher=$SELF" "$REGISTRATION" &&
    grep -Fqx "User=$EUID" "$REGISTRATION"
}

if ((!INFO_ONLY)) && [[ -e "$REGISTRATION" || -L "$REGISTRATION" ]]; then
  if our_unit; then
    saved_home=$(sed -n 's/^# Home=//p' "$REGISTRATION")
    saved_cache=$(sed -n 's/^# Cache=//p' "$REGISTRATION")
    saved_bin=$(sed -n 's/^# Binary=//p' "$REGISTRATION")
    [[ "$saved_home" == /* && "$saved_cache" == /* && "$saved_bin" == /* ]] ||
      die "Check the paths in $REGISTRATION."
    if [[ -n "$HOME_ARG" && "$KK_HOME" != "$saved_home" ]]; then
      [[ -z "$SERVICE_ACTION" ]] || die "The registered service uses $saved_home."
      say "Using a separate manual instance for $KK_HOME. The service uses $saved_home."
    else
      [[ -z "$CACHE_ARG" || "$CACHE" == "$saved_cache" ]] || die "The service uses $saved_cache."
      [[ -z "${KODOKURU_BIN:-}" || "$BIN" == "$saved_bin" ]] || die "The service uses $saved_bin."
      KK_HOME=$saved_home
      CACHE=$saved_cache
      BIN=$saved_bin
      MANAGED=1
    fi
  elif [[ -n "$SERVICE_ACTION" || -z "$HOME_ARG" ]]; then
    die "$REGISTRATION belongs to a different installation. Use its launcher and account."
  fi
fi
GLOBAL=(--home "$KK_HOME" --cache "$CACHE")
if ((MANAGED && HEAVY && (EXTRA || ${#LISTENER[@]}))); then
  die "The service has fixed start options. To change them, uninstall and install it again."
fi

# Only pause for an operator at a terminal, once per invocation. Status,
# logs, installation, help and the service's boot path never wait here.
if ((!MANAGED && HEAVY && !WANT_UPDATE)) && [[ -z "$SERVICE_ACTION" && -z "${KODOKURU_NOTICE_SHOWN:-}" ]]; then
  launcher=$0
  if [[ "$launcher" != */* ]]; then launcher=./"$launcher"; fi
  install_cmd=("$launcher" --install-service)
  [[ -z "$HOME_ARG" ]] || install_cmd+=(--home "$KK_HOME")
  [[ -z "$CACHE_ARG" ]] || install_cmd+=(--cache "$CACHE")
  install_cmd+=("${LISTENER[@]}")
  printf -v hint '%q ' "${install_cmd[@]}"
  say "Manual start. This run will not install KodoKuru as a service."
  say "To install it as a service, run ${hint% }"
  export KODOKURU_NOTICE_SHOWN=1
  if can_ask; then
    say "Continuing automatically in 3 seconds."
    sleep 3
  fi
fi

export PATH="$HOME/.cargo/bin:$PATH"
[ -x "$CACHE/tools/node/bin/node" ] && export PATH="$CACHE/tools/node/bin:$PATH"
export KODOKURU_LAUNCHER=1
export KODOKURU_LAUNCHER_CMD="$0"

[ "$(uname -s)" = "Linux" ] || say "warning: only Linux is supported so far ($(uname -s) detected)"

if [ "$(id -u)" -eq 0 ]; then
  SUDO=""
  [ $HEAVY -eq 1 ] && say "warning: running as root — VM environments need a normal user (Lima refuses root)"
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
    dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -q "install ok installed" || missing+=("$p")
  done
  echo "${missing[@]:-}"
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
      say "installing system packages: $missing"
      local log="$CACHE/apt-install.log"
      # shellcheck disable=SC2086
      if ! { as_root env DEBIAN_FRONTEND=noninteractive apt-get update -qq &&
        as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $missing; } >"$log" 2>&1; then
        tail -n 20 "$log" >&2
        die "package installation failed (full log: $log)"
      fi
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
  if ! id -nG "$USER" | tr ' ' '\n' | grep -qx kvm; then
    say "adding $USER to the kvm group for VM access"
    as_root usermod -aG kvm "$USER"
  fi
  if [ -z "${KODOKURU_KVM_REEXEC:-}" ] && have sg && grep -q '^kvm:' /etc/group; then
    say "re-running with kvm group access (no logout needed)"
    cd "$INVOCATION"
    export KODOKURU_KVM_REEXEC=1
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
  local v
  v="$(rustc --version | awk '{print $2}')"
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
  [[ -d "$ROOT/.git" || -f "$ROOT/.git" ]] || return 0
  cd "$ROOT"
  if ! git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1; then
    return 0 # no upstream branch to pull from
  fi
  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    die "Local changes in $ROOT. Commit or stash them before updating."
  fi
  local before after
  before="$(git rev-parse HEAD)"
  say "Update $ROOT with a fast-forward only."
  if ! GIT_TERMINAL_PROMPT=0 timeout 90 git pull --ff-only -q 2>/dev/null; then
    die "Update failed for $ROOT. Check network access and branch history. No restart requested from the server."
  fi
  after="$(git rev-parse HEAD)"
  if [ "$before" != "$after" ]; then
    PULLED=1
    say "updated $(git log --oneline "$before..$after" | wc -l | tr -d ' ') commit(s)"
    if ! git diff --quiet "$before" "$after" -- kodokuru.sh; then
      say "the launcher itself changed; restarting it"
      cd "$INVOCATION"
      exec "$SELF" "${ORIG_ARGS[@]}"
    fi
  fi
}

UPDATE_CHECKED=0

# Is an update available? Says so (with the newest commits) and returns 0.
update_available() {
  [ $NO_UPDATE -eq 1 ] && return 1
  [[ -d "$ROOT/.git" || -f "$ROOT/.git" ]] || return 1
  cd "$ROOT"
  git rev-parse --abbrev-ref --symbolic-full-name '@{u}' >/dev/null 2>&1 || return 1
  say "Check the upstream branch for $ROOT"
  if ! GIT_TERMINAL_PROMPT=0 timeout 20 git fetch -q 2>/dev/null; then
    say "couldn't check for updates (offline?)"
    return 1
  fi
  UPDATE_CHECKED=1
  local behind
  behind="$(git rev-list --count 'HEAD..@{u}' 2>/dev/null || echo 0)"
  [ "$behind" -gt 0 ] || return 1
  say "an update is available: $behind new commit(s)"
  while IFS= read -r line; do say "$line"; done < <(git log --oneline --no-decorate -5 'HEAD..@{u}')
  [ "$behind" -gt 5 ] && say "      …"
  return 0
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
  if [ $CMD_POS -ge 0 ]; then out[$CMD_POS]="$1"; else out=("$1" "${out[@]}"); fi
  exec "$BIN" "${GLOBAL[@]}" "${out[@]}"
}

prepare() { # install what's missing and build what changed
  if [[ ! -d "$CACHE/tools" ]]; then
    say "Create the tools folder $CACHE/tools"
    mkdir -p "$CACHE/tools"
  fi
  if ((!NO_DOCTOR)); then
    install_packages
    ensure_kvm
  fi
  build_web
  build_rust
}

# ------------------------------------------------------------- Linux service
# The unit runs the binary directly. Boot never fetches, builds or prompts.
# Read all state from systemd and KodoKuru's existing run directory.
read_service() {
  local data key value
  have systemctl || die "This option needs Linux with systemd."
  if ! data=$(systemctl show "$UNIT" -p LoadState -p FragmentPath -p ActiveState -p UnitFileState -p MainPID); then
    if [[ "$data" != *"LoadState=not-found"* ]]; then
      say "Cannot reach systemd. Check that this machine runs systemd."
      return 1
    fi
  fi
  LOAD="" FRAGMENT="" ACTIVE="" BOOT="" PID=0
  while IFS='=' read -r key value; do
    case "$key" in
      LoadState) LOAD=$value ;;
      FragmentPath) FRAGMENT=$value ;;
      ActiveState) ACTIVE=$value ;;
      UnitFileState) BOOT=$value ;;
      MainPID) PID=$value ;;
    esac
  done <<<"$data"
  if ((MANAGED)); then
    if ! our_unit || [[ "$FRAGMENT" != "$REGISTRATION" ]]; then
      say "systemd did not load $REGISTRATION. Check the unit before continuing."
      return 1
    fi
  fi
}

service_control() {
  say "Run systemctl $1 $UNIT"
  as_root systemctl "$1" "$UNIT"
}

show_service() {
  say "KodoKuru service $UNIT. State ${ACTIVE:-unknown}, boot ${BOOT:-unknown}, PID $PID."
  if [[ -x "$BIN" ]]; then
    "$BIN" "${GLOBAL[@]}" status
  else
    say "Missing executable $BIN. Run $0 --update to build it again."
  fi
}

# Quote each systemd argument separately. Escape specifiers and dollar
# expansion. The metadata comments must also fit on single lines.
unit_text() {
  local arg path
  for path in "$SELF" "$BIN" "$HOME" "$KK_HOME" "$CACHE"; do
    [[ "$path" == /* && "$path" != *[[:cntrl:]]* && "$path" != *\\* && "$path" != *\"* ]] ||
      die "Service paths must be absolute and free of control characters, backslashes and double quotes."
  done
  cat <<UNIT_HEADER
# KodoKuru launcher v1
# Launcher=$SELF
# Binary=$BIN
# Home=$KK_HOME
# Cache=$CACHE
[Unit]
Description=KodoKuru local agent server
Wants=network-online.target
After=network-online.target
RequiresMountsFor="${BIN//%/%%}" "${KK_HOME//%/%%}" "${CACHE//%/%%}"

[Service]
Type=notify
NotifyAccess=main
User=$EUID
WorkingDirectory=~
Environment="HOME=${HOME//%/%%}"
Environment="PATH=${CACHE//%/%%}/tools/node/bin:${HOME//%/%%}/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
UMask=0077
StandardOutput=null
StandardError=journal
KillMode=mixed
TimeoutStartSec=240
TimeoutStopSec=260
Restart=on-failure
RestartSec=5
UNIT_HEADER
  printf 'ExecStart='
  local sep=""
  for arg in "$BIN" "${GLOBAL[@]}" --no-update --no-doctor start --foreground "${LISTENER[@]}"; do
    arg=${arg//%/%%}
    arg=${arg//\$/\$\$}
    printf '%s"%s"' "$sep" "$arg"
    sep=" "
  done
  printf '\n\n[Install]\nWantedBy=multi-user.target\n'
}

service_start() {
  local action=$1
  if [[ "$ACTIVE" == inactive || "$ACTIVE" == failed ]] && is_running; then
    say "A manual instance uses $KK_HOME. Stop it before starting $UNIT."
    return 1
  fi
  say "Wait for the web server to listen. This can take up to four minutes."
  service_control "$action" || return 1
  read_service || return 1
  [[ "$ACTIVE" == active && "$PID" =~ ^[1-9][0-9]*$ ]] && is_running || return 1
  show_service
}

remove_unit() {
  our_unit || die "Refusing to remove a different service at $REGISTRATION."
  service_control stop || return 1
  say "Disable startup at boot and remove $BOOT_LINK"
  service_control disable || return 1
  our_unit || die "The service registration changed. Check $REGISTRATION."
  say "Remove $REGISTRATION"
  as_root rm -- "$REGISTRATION" || return 1
  say "Reload systemd"
  as_root systemctl daemon-reload || return 1
  MANAGED=0
  [[ ! -e "$REGISTRATION" && ! -L "$BOOT_LINK" ]]
}

install_service() {
  local text options="" manual=0 handoff=1
  ((EUID != 0)) || die "Run the launcher as your normal account."
  have sudo || die "Install sudo before installing the service."
  read_service
  if ((MANAGED)); then
    say "The service is already installed at $REGISTRATION."
    if [[ "$BOOT" != enabled ]]; then service_control enable; read_service; fi
    [[ "$BOOT" == enabled ]] || die "Could not enable $UNIT at boot."
    if ((WANT_UPDATE || PULLED)) || [[ ! -x "$BIN" ]]; then prepare; fi
    if [[ "$ACTIVE" == active ]]; then
      show_service
      if ((WANT_RESTART)); then service_start restart || die "Check journalctl -u $UNIT."; fi
    else
      service_start start || die "Check journalctl -u $UNIT."
    fi
    return
  fi
  [[ "$LOAD" == not-found && ! -L "$BOOT_LINK" && ! -e "$BOOT_LINK" ]] ||
    die "Another $UNIT registration exists. No files changed."
  prepare
  [[ -x "$BIN" ]] || die "Build failed. Cannot find $BIN."
  if is_running; then
    manual=1
    "$BIN" "${GLOBAL[@]}" status
    if ((!WANT_RESTART)) && ! ask "Stop this manual instance and start the service? This pauses agent work and stops VMs."; then
      say "Installation cancelled. The manual instance is still running."
      return
    fi
    options=$("$BIN" "${GLOBAL[@]}" running --start-options) ||
      die "Cannot read the current listener. The manual instance is unchanged."
    local opt
    while IFS= read -r opt; do
      [[ -n "$opt" ]] || continue
      case " ${LISTENER[*]} " in
        *" ${opt%%=*}="* | *" $opt "*) continue ;;
      esac
      LISTENER+=("$opt")
    done <<<"$options"
  fi
  local arg
  for arg in "${LISTENER[@]}"; do
    if [[ "$arg" =~ ^--port=([0-9]{1,5})$ ]]; then
      ((10#${BASH_REMATCH[1]} > 0 && 10#${BASH_REMATCH[1]} <= 65535)) || die "Use a port from 1 to 65535."
    elif [[ "$arg" != --no-tls && ! "$arg" =~ ^--bind=[0-9a-fA-F:.]+$ ]]; then
      die "Check the service bind address and port."
    fi
  done
  text=$(unit_text) || die "Cannot prepare $UNIT."
  if ((!NO_DOCTOR)); then
    say "Check VM prerequisites for $KK_HOME"
    "$BIN" "${GLOBAL[@]}" doctor --fix
  fi
  say "Install $BIN for account $(id -un). Home $KK_HOME. Cache $CACHE."
  say "Write $REGISTRATION and enable boot using $BOOT_LINK. sudo can ask for your password."
  # Fixed root command with noclobber. Unit data only goes to stdin.
  as_root sh -c 'set -C; umask 022; cat >"$1"' sh "$REGISTRATION" <<<"$text" ||
    die "Cannot create $REGISTRATION. Check permissions and existing units."
  MANAGED=1
  say "Reload systemd"
  if as_root systemctl daemon-reload && service_control enable && read_service; then
    if [[ "$LOAD" == loaded && "$BOOT" == enabled ]]; then
      if ((manual)); then
        say "Stop the manual instance before starting $UNIT."
        "$BIN" "${GLOBAL[@]}" stop || handoff=0
      fi
      if ((handoff)) && service_start start; then
        say "KodoKuru is ready. The service will start at boot."
        return
      fi
    fi
  fi
  say "Installation failed. Check journalctl -u $UNIT. Remove the new registration."
  remove_unit || die "Could not undo the installation. Check $REGISTRATION."
  if ((manual)) && ! is_running; then
    local previous=()
    if [[ -n "$options" ]]; then mapfile -t previous <<<"$options"; fi
    say "Start the manual instance again with its previous address."
    "$BIN" "${GLOBAL[@]}" --no-update --no-doctor start "${previous[@]}"
  fi
  die "The service was not installed."
}

case "$SERVICE_ACTION" in
  --uninstall-service)
    if ((!MANAGED)); then
      say "No KodoKuru service is installed by this launcher."
      exit 0
    fi
    read_service
    show_service || true
    remove_unit || die "Could not remove the service. Check $REGISTRATION."
    say "Removed $UNIT. Kept $KK_HOME and $CACHE."
    exit 0 ;;
  --install-service)
    if ((WANT_UPDATE)); then update_checkout; else offer_update ask; fi
    install_service
    exit 0 ;;
esac

if ((MANAGED && !INFO_ONLY)); then
  case "$CMD" in
    "" | start | stop | status | restart | update)
      read_service
      if [[ "$CMD" == status ]]; then
        show_service
        [[ "$ACTIVE" == active ]] && exit 0
        exit 1
      fi
      if [[ "$CMD" == stop ]]; then
        show_service || true
        service_control stop
        read_service
        [[ "$ACTIVE" == inactive ]] || die "Check $UNIT. State $ACTIVE."
        say "Stopped $UNIT."
        exit 0
      fi ;;
    logs)
      say "Read the service log $KK_HOME/logs/kodokuru.log"
      [[ -x "$BIN" ]] || die "Missing $BIN. Check journalctl -u $UNIT." ;;
  esac
fi

if ((!HEAVY)); then
  [[ -x "$BIN" ]] || prepare
  exec "$BIN" "${GLOBAL[@]}" "${PASS[@]}"
fi

# A managed home always goes through systemd. Never start a second daemon.
RUNNING=0
if ((MANAGED)); then
  if [[ "$ACTIVE" == active ]]; then
    RUNNING=1
  elif [[ "$ACTIVE" != inactive && "$ACTIVE" != failed ]]; then
    show_service || true
    die "Wait for the current service operation to finish, then check $0 status."
  fi
elif is_running; then
  RUNNING=1
fi

if ((RUNNING)); then
  if ((MANAGED)); then show_service; else "$BIN" "${GLOBAL[@]}" status; fi
  if ((!WANT_RESTART && !WANT_UPDATE)); then
    if ! can_ask; then
      offer_update tell
      say "Keeping KodoKuru running. Use $0 --force-restart to restart."
      exit 0
    fi
    if ask "Restart KodoKuru? This pauses agent work and shuts down VMs."; then
      WANT_RESTART=1
    fi
    if update_available; then
      if ((WANT_RESTART)); then
        ask "Update before restarting?" && WANT_UPDATE=1
      else
        ask "Update and build now? The current instance will keep running." && WANT_UPDATE=1
      fi
    elif ((UPDATE_CHECKED)); then
      say "No update available."
    fi
    if ((!WANT_UPDATE && !WANT_RESTART)); then
      say "Nothing changed. KodoKuru is still running."
      exit 0
    fi
    # Keep both answers if a pull or a change of group restarts the launcher.
    ORIG_ARGS=("${GLOBAL[@]}" "${PASS[@]}")
    if ((WANT_UPDATE)); then ORIG_ARGS+=(--update); fi
    if ((WANT_RESTART)); then ORIG_ARGS+=(--force-restart); fi
  fi
elif ((!WANT_UPDATE && !WANT_RESTART)); then
  if ((MANAGED)); then show_service; fi
  offer_update ask
fi

if ((WANT_UPDATE)); then update_checkout; fi
if ((!MANAGED || WANT_UPDATE || PULLED)) || [[ ! -x "$BIN" ]]; then
  prepare
fi

if ((WANT_RESTART)); then
  if ((MANAGED)); then
    service_start restart || die "Restart failed. Check journalctl -u $UNIT and $KK_HOME/logs/kodokuru.log."
    exit 0
  fi
  with_cmd restart
fi
if ((WANT_UPDATE && (RUNNING || MANAGED))); then
  if ((PULLED || REBUILT)); then
    say "Update built. Run $0 --force-restart to use the new version."
  else
    say "Already up to date."
  fi
  exit 0
fi
if ((MANAGED)); then
  service_start start || die "Start failed. Check journalctl -u $UNIT and $KK_HOME/logs/kodokuru.log."
  exit 0
fi
with_cmd start
