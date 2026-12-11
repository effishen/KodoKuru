//! Confined command execution, enforced by the kernel rather than by
//! instructions to the model.
//!
//! A confined command runs in a private mount namespace where the given
//! folders (the workspace, the inputs) are re-mounted **read-only**, as the
//! unprivileged user with **no_new_privs** set, so `sudo` and setuid helpers
//! stop working and the confinement can't be undone from inside. Writable
//! scratch space stays available (`/tmp`, the user's home, VM-local
//! folders), so tests and builds can still run.
//!
//! Setting up the namespace needs root once (Lima VMs give the user
//! passwordless sudo); the command itself never has it.

/// The static part, run as root inside the new namespace. Positional
/// parameters: uid gid home workdir timeout command [read-only folders…].
const INNER: &str = r#"U=$1; G=$2; H=$3; WD=$4; SECS=$5; CMD=$6; shift 6
for r in "$@"; do
  [ -d "$r" ] || continue
  if ! { mount --bind "$r" "$r" && mount -o remount,bind,ro "$r"; }; then
    echo "KodoKuru: could not make $r read-only; not running the command" >&2
    exit 97
  fi
done
cd "$WD" || { echo "KodoKuru: no such folder $WD" >&2; exit 98; }
exec setpriv --reuid="$U" --regid="$G" --init-groups --no-new-privs env HOME="$H" timeout --kill-after=5 "$SECS" bash -lc "$CMD""#;

/// Arguments for `bash` that run `command` confined (see module docs).
/// `run_as`: uid/gid to drop to; `None` = whoever runs the script.
pub fn confined_args(
    command: &str,
    workdir: &str,
    read_only: &[&str],
    timeout_secs: u64,
    run_as: Option<(u32, u32)>,
) -> Vec<String> {
    let who = match run_as {
        Some((u, g)) => format!("U={u}; G={g}; H=/tmp"),
        None => "U=$(id -u); G=$(id -g); H=$HOME".to_string(),
    };
    let outer = format!(
        r#"{who}
if [ "$(id -u)" = 0 ]; then S=""; else S="sudo -n"; fi
exec $S unshare --mount --propagation private -- /bin/sh -c '{INNER}' kk "$U" "$G" "$H" "$@""#
    );
    let mut v = vec![
        "-c".to_string(),
        outer,
        "kk".to_string(),
        workdir.to_string(),
        timeout_secs.to_string(),
        command.to_string(),
    ];
    v.extend(read_only.iter().map(|s| s.to_string()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inner_script_has_no_single_quotes() {
        // It is embedded in single quotes.
        assert!(!INNER.contains('\''));
    }

    /// Real confinement on this machine: needs root (to create the mount
    /// namespace) and an unprivileged user to drop to. Skips otherwise.
    #[test]
    fn workspace_is_read_only_and_confinement_cannot_be_undone() {
        let root = unsafe { libc::geteuid() } == 0;
        let user = std::process::Command::new("id")
            .args(["-u", "claude"])
            .output()
            .ok()
            .filter(|o| o.status.success());
        let (Some(user), true) = (user, root) else {
            eprintln!("skipped: needs root and a 'claude' user");
            return;
        };
        let uid: u32 = String::from_utf8_lossy(&user.stdout)
            .trim()
            .parse()
            .unwrap();
        let gid: u32 = String::from_utf8_lossy(
            &std::process::Command::new("id")
                .args(["-g", "claude"])
                .output()
                .unwrap()
                .stdout,
        )
        .trim()
        .parse()
        .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path().join("workspace");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        std::fs::write(ws.join("src/a.txt"), "original").unwrap();
        // Let the user reach the folder at all.
        for p in [tmp.path(), ws.as_path(), &ws.join("src")] {
            std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(0o777))
                .unwrap();
        }
        std::fs::set_permissions(
            ws.join("src/a.txt"),
            std::os::unix::fs::PermissionsExt::from_mode(0o666),
        )
        .unwrap();
        let ws_s = ws.to_string_lossy().to_string();
        let run = |cmd: &str| {
            let o = std::process::Command::new("bash")
                .args(confined_args(
                    cmd,
                    &format!("{ws_s}/src"),
                    &[&ws_s],
                    20,
                    Some((uid, gid)),
                ))
                .output()
                .unwrap();
            (
                o.status.code(),
                String::from_utf8_lossy(&o.stdout).to_string()
                    + &String::from_utf8_lossy(&o.stderr),
            )
        };
        // Reading works, from the requested folder.
        let (code, out) = run("pwd; cat a.txt; id -u");
        assert_eq!(code, Some(0), "{out}");
        assert!(
            out.contains("/src") && out.contains("original") && out.contains(&uid.to_string()),
            "{out}"
        );
        // Writing to the workspace fails, even though the files are 0666/0777.
        let (code, out) = run("echo changed > a.txt");
        assert_ne!(code, Some(0));
        assert!(out.to_lowercase().contains("read-only"), "{out}");
        let (code, _) = run("touch new.txt");
        assert_ne!(code, Some(0));
        // Undoing it fails: no root, no privilege gain.
        let (code, out) = run("mount -o remount,rw . && echo REMOUNTED");
        assert!(code != Some(0) && !out.contains("REMOUNTED"), "{out}");
        // Scratch space outside the workspace is writable (tests can run).
        let (code, out) = run("echo ok > /tmp/kk-confine-test-$$ && cat /tmp/kk-confine-test-$$ && rm /tmp/kk-confine-test-$$");
        assert_eq!(code, Some(0), "{out}");
        // Nothing changed, and the host's own view is still writable.
        assert_eq!(
            std::fs::read_to_string(ws.join("src/a.txt")).unwrap(),
            "original"
        );
        assert!(!ws.join("src/new.txt").exists());
        std::fs::write(ws.join("src/a.txt"), "host can still write").unwrap();
    }
}
