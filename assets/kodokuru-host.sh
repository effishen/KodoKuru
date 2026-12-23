#!/bin/bash
# Invoked by kodokuru.sh before the application changes PATH or creates a cache.
set -euo pipefail
export PATH=/usr/sbin:/usr/bin:/sbin:/bin LC_ALL=C SYSTEMD_PAGER=cat
unset CDPATH
root="$(dirname "$(dirname "$(readlink -f "$0")")")"
bin=/usr/local/sbin/kodokuru-host
units=/etc/systemd/system
service=kodokuru-host.service
socket=kodokuru-host.socket
output="$root/target/release/kodokuru-host"
say() { printf '[%s] %s\n' "$(date +%s)" "$*" >&2; }
die() { say "FAILED $*"; exit 1; }
usage() {
  say "Run ./kodokuru.sh for the menu or ./kodokuru.sh host COMMAND"
  say "Commands: setup, install, status, start, stop, remove"
  say "Setup builds and installs. Install uses a trusted, prebuilt helper."
}

# Only use an administrator's reviewed checkout. An application-writable
# launcher, build, directory or unit cannot be trusted by the root process.
trusted() {
  local path="$1"
  while [[ "$path" != / ]]; do
    [[ ! -L "$path" && $(stat -c %u "$path") == 0 && $((8#$(stat -c %a "$path") & 022)) == 0 ]] ||
      die "Use a root-owned path with no group or other write access. Check $path."
    path="$(dirname "$path")"
  done
}

check_installation() {
  local u
  for u in "$units/$socket" "$units/$service"; do
    if [[ -e "$u" || -L "$u" ]]; then
      trusted "$u"
      [[ -f "$u" ]] && grep -qxF '# Managed by KodoKuru' "$u" ||
        die "An unmanaged unit exists at $u. Nothing will replace it."
    fi
  done
  if [[ -e "$bin" || -L "$bin" ]]; then
    trusted "$bin"
    [[ -f "$bin" ]] && grep -aqF 'Usage: kodokuru-host actions' "$bin" ||
      die "Unrecognised file at $bin. Check it manually."
  fi
}

check_account() {
  if ! getent passwd kodokuru >/dev/null; then
    [[ ! -e /home/kodokuru && ! -L /home/kodokuru ]] || die "Check the existing /home/kodokuru first."
    say "CREATE locked kodokuru account and /home/kodokuru"
    adduser --disabled-password --gecos '' kodokuru
  fi
  [[ "$(id -u kodokuru)" != 0 && "$(id -gn kodokuru)" == kodokuru &&
     "$(passwd -S kodokuru | awk '{print $2}')" == L ]] ||
    die "The existing account needs a locked password, its own UID and primary group kodokuru."
  if id -nG kodokuru | grep -qwE 'sudo|admin|root|docker|lxd|disk'; then
    die "The existing kodokuru account belongs to a privileged group. Review it before setup."
  fi
  say "VERIFY locked password and groups for kodokuru. Keep SSH keys and sudo grants off this account."
}

build_helper() {
  local missing=() p
  for p in curl git ca-certificates build-essential tar gzip bubblewrap; do
    if ! dpkg-query -W -f='${Status}' "$p" 2>/dev/null | grep -qx 'install ok installed'; then
      missing+=("$p")
    fi
  done
  if (( ${#missing[@]} )); then
    say "INSTALL missing build packages ${missing[*]}"
    apt-get --error-on=any update
    DEBIAN_FRONTEND=noninteractive apt-get install --yes --no-remove --no-upgrade "${missing[@]}"
  fi
  cd "$root"
  for p in Cargo.lock Cargo.toml crates assets; do
    trusted "$root/$p"
    [[ -z "$(find "$p" \( ! -uid 0 -o -perm /022 -o -type l \) -print -quit)" ]] ||
      die "Check ownership, permissions and links in $p."
  done
  for p in "$root/target" "$root/target/release"; do
    if [[ ! -e "$p" ]]; then mkdir -m 0755 "$p"; fi
    trusted "$p"
  done
  staged="$(mktemp "$output.XXXXXX")"
  trap 'rm -f -- "$staged"' EXIT
  say "BUILD $output with a temporary unprivileged systemd user. The first build can take several minutes."
  # Only the binary goes to stdout. Never run a download or a Cargo build as
  # root. The private /tmp and the transient account disappear on exit.
  if ! tar -cf - Cargo.toml Cargo.lock crates assets |
      systemd-run --pipe --quiet --collect --wait -p DynamicUser=yes -p PrivateTmp=yes \
        -p NoNewPrivileges=yes -p ProtectHome=yes -p ProtectSystem=strict \
        -p PrivateDevices=yes -p CapabilityBoundingSet= \
        /bin/bash -euo pipefail -c '
          export HOME=/tmp CARGO_HOME=/tmp/.cargo RUSTUP_HOME=/tmp/.rustup
          export PATH=/tmp/.cargo/bin:/usr/bin:/bin
          mkdir /tmp/source
          cd /tmp/source
          tar --no-same-owner -xf -
          mkdir -p web/dist
          curl --proto "=https" --tlsv1.2 --fail --silent --show-error https://sh.rustup.rs |
            sh -s -- -y --profile minimal --no-modify-path >&2
          CARGO_PROFILE_RELEASE_LTO=false cargo build --locked --release --jobs 1 -p kodokuru --bin kodokuru-host >&2
          cat target/release/kodokuru-host
        ' > "$staged"; then
    rm -f -- "$staged"
    trap - EXIT
    die "Isolated build failed. The installed host service has not changed."
  fi
  [[ -s "$staged" ]] || die "The isolated build returned no binary."
  chmod 0755 "$staged"
  mv -fT "$staged" "$output"
  trap - EXIT
  say "VERIFY built $output"
}

summary() {
  if [[ ! -f "$bin" && ! -f "$units/$service" && ! -f "$units/$socket" ]]; then
    say "Host management is not installed."
  elif [[ ! -x "$bin" || ! -f "$units/$service" || ! -f "$units/$socket" ]]; then
    say "Host management is incomplete. Run setup to repair it."
  elif systemctl is-active --quiet "$service" && systemctl is-active --quiet "$socket"; then
    say "Host management is running."
  else
    say "Host management is installed and stopped or failed."
  fi
}

check_reply() {
  # The helper's detailed status includes pending maintenance requests.
  # The installer only needs to know whether the service responds.
  "$bin" status >/dev/null 2>&1 || die "No reply from the host service. Check journalctl -u $service."
}

status() {
  summary
  if [[ -f "$units/$service" ]]; then
    systemctl show "$service" -p ActiveState -p UnitFileState -p Result
    if systemctl is-active --quiet "$service"; then check_reply; fi
  fi
}

stop_units() {
  if [[ -f "$units/$service" ]]; then systemctl disable "$service"; fi
  local list=()
  if [[ -f "$units/$socket" ]]; then list+=("$socket"); fi
  if [[ -f "$units/$service" ]]; then list+=("$service"); fi
  if (( ${#list[@]} )); then systemctl stop "${list[@]}"; fi
}

start_units() {
  [[ -x "$bin" && -f "$units/$service" && -f "$units/$socket" ]] || die "Run setup first."
  say "ENABLE $service with its local socket"
  systemctl enable --now "$service"
  systemctl is-active --quiet "$socket"
  check_reply
}

manage() {
  case "$1" in
    help|-h|--help) usage; return ;;
    setup|install|start|stop|remove|status) ;;
    *) usage; die "Unknown host command" ;;
  esac
  if [[ "$1" != status ]]; then
    (( EUID == 0 )) || die "Use the root console and a trusted checkout for host management. Keep kodokuru out of sudo."
    trusted "$root/kodokuru.sh"
    trusted "$root/assets/kodokuru-host.sh"
  fi
  if (( EUID == 0 )); then check_installation; fi
  case "$1" in
    setup|install)
      [[ -d /run/systemd/system ]] || die "A running systemd host is required."
      trusted "$root/assets/$socket"
      trusted "$root/assets/$service"
      if [[ "$1" == install ]]; then
        [[ -x "$output" ]] || die "Missing $output. Use setup to build it."
        trusted "$output"
      fi
      check_account
      if [[ "$1" == setup ]]; then build_helper; fi
      grep -aqF 'Usage: kodokuru-host actions' "$output" || die "Invalid host helper."
      "$output" actions >/dev/null 2>&1 || die "The host helper failed its startup check."
      say "INSTALL $bin and the two systemd units. Pending requests will clear."
      stop_units
      install -o root -g root -m 0755 "$output" "$bin"
      install -o root -g root -m 0644 "$root/assets/$socket" "$root/assets/$service" "$units/"
      systemctl daemon-reload
      start_units
      say "COMPLETE Host service installed. Enable host monitoring in KodoKuru when ready."
      ;;
    status) status ;;
    start) start_units ;;
    stop) stop_units; say "STOP Host service and socket disabled. Pending requests cleared." ;;
    remove)
      say "REMOVE $bin, $units/$service and $units/$socket"
      stop_units
      rm -f -- "$units/$service" "$units/$socket" "$bin"
      systemctl daemon-reload
      [[ ! -S /run/kodokuru-host.sock ]] || die "Check the remaining host socket."
      say "COMPLETE Host service removed. Account, packages, builds and workspaces kept."
      ;;
  esac
}

menu() {
  local choice confirm cmd ready running listening enabled exists
  local -A actions
  while true; do
    summary
    actions=([2]=status)
    if (( EUID == 0 )); then
      exists=0 ready=0 running=0 listening=0 enabled=0
      if [[ -e "$bin" || -e "$units/$service" || -e "$units/$socket" ]]; then exists=1; fi
      if [[ -x "$bin" && -f "$units/$service" && -f "$units/$socket" ]]; then ready=1; fi
      if [[ -d /run/systemd/system ]]; then
        actions[1]=setup
        say "[1] Set up or update"
        if (( exists )); then
          if systemctl is-active --quiet "$service"; then running=1; fi
          if systemctl is-active --quiet "$socket"; then listening=1; fi
          if systemctl is-enabled --quiet "$service"; then enabled=1; fi
          if (( ready && (!running || !listening || !enabled) )); then
            actions[3]=start
          fi
          if (( running || listening || enabled )); then actions[4]=stop; fi
          actions[5]=remove
        fi
        if [[ -f "$output" && -x "$output" && ! -L "$output" ]]; then actions[6]=install; fi
      else
        say "INFO Start systemd to manage the Host service."
      fi
    else
      say "Use the root console and its own trusted checkout to manage the service."
    fi
    say "[2] Status"
    if [[ -v actions[3] ]]; then say "[3] Start and enable at boot"; fi
    if [[ -v actions[4] ]]; then say "[4] Stop and disable"; fi
    if [[ -v actions[5] ]]; then say "[5] Remove Host helper"; fi
    if [[ -v actions[6] ]]; then say "[6] Install a trusted prebuilt helper"; fi
    say "[Q] Quit"
    say "ACTION REQUIRED Choose an option. Press Enter to exit."
    read -r choice || return 0
    case "$choice" in
      ""|q|Q) return 0 ;;
      [1-6]) cmd="${actions[$choice]:-}" ;;
      *) cmd="" ;;
    esac
    if [[ -z "$cmd" ]]; then say "Choose one of the listed options."; continue; fi
    case "$cmd" in
      setup|install)
        say "Create a locked account if needed. Install and enable the host service. Pending requests will clear."
        if [[ "$cmd" == setup ]]; then
          say "Install missing build packages. Download Rust and build the helper in a private temporary directory."
        else
          say "Use the reviewed root-owned helper at $output."
        fi ;;
      start) say "START Enable $service and start it with $socket." ;;
      stop|remove)
        if [[ "$cmd" == remove ]]; then say "REMOVE $bin, $units/$service and $units/$socket"; fi
        say "Clear pending requests. Keep the account, app, packages and all workspaces." ;;
    esac
    case "$cmd" in
      setup|install|start|stop|remove)
        say "ACTION REQUIRED Confirm $cmd [y/N]. Press Enter to cancel."
        read -r confirm || return 0
        [[ "$confirm" =~ ^[yY]([eE][sS])?$ ]] || { say "Cancelled."; continue; }
        ;;
    esac
    # A separate invocation keeps errexit active inside each command.
    /bin/bash "$0" "$cmd" || say "The command did not complete. Check the messages above."
  done
}
(( $# <= 1 )) || die "Expected a single host command."
if (( $# )); then manage "$1"
elif [[ -t 0 && -t 2 ]]; then menu
else usage
fi
