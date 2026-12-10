#!/usr/bin/env python3
"""Exercise the production firstboot script with fake dpkg/git, no root or network."""
import os
import pathlib
import subprocess
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]

def run_case(name, *, missing=False, install_error=False, audit_error=False):
    with tempfile.TemporaryDirectory(prefix="ovml-firstboot-") as tmp:
        root = pathlib.Path(tmp)
        packages = root / "packages"
        packages.mkdir()
        if not missing:
            for package in ("cifs-utils.deb", "git.deb", "perl.deb"):
                (packages / package).touch()
        state = root / "state"
        marker = state / "packages-ready"
        bin_dir = root / "bin"
        bin_dir.mkdir()
        log = root / "install.log"
        def executable(path, content):
            path.write_text("#!/bin/sh\n" + content + "\n")
            path.chmod(0o755)
        executable(bin_dir / "dpkg", """case "$1" in
  --install)
    shift
    for path do
      case "$path" in /*) ;; *) exit 9;; esac
      [ -f "$path" ] || exit 10
      printf '%s\\n' "$path" >> "$OVML_LOG"
    done
    [ "$OVML_INSTALL_FAIL" = 0 ] ;;
  --audit)
    if [ "$OVML_AUDIT_FAIL" = 1 ]; then echo 'unconfigured package'; fi ;;
  *) exit 11 ;;
esac""")
        executable(bin_dir / "git", "exit 0")
        executable(bin_dir / "mount.cifs", "exit 0")
        script = (ROOT / "guest/firstboot.sh").read_text()
        script = script.replace("/usr/local/share/codesandbox/packages", str(packages))
        script = script.replace("/var/lib/codesandbox", str(state))
        script = script.replace("/sbin/mount.cifs", str(bin_dir / "mount.cifs"))
        local = root / "firstboot.sh"
        local.write_text(script)
        env = dict(os.environ, PATH=str(bin_dir)+os.pathsep+os.environ["PATH"],
                   OVML_LOG=str(log), OVML_INSTALL_FAIL=str(int(install_error)),
                   OVML_AUDIT_FAIL=str(int(audit_error)))
        result = subprocess.run(["sh", str(local)], env=env, capture_output=True, text=True)
        success = not (missing or install_error or audit_error)
        assert (result.returncode == 0) == success, (name, result)
        assert marker.exists() == success, name
        if success:
            installed = log.read_text().splitlines()
            assert len(installed) == 3 and all(pathlib.Path(p).is_absolute() for p in installed)
            subprocess.run(["sh", str(local)], env=env, check=True)
            assert log.read_text().splitlines() == installed, "repeat installation not idempotent"
        print(f"PASS: {name}")

if __name__ == "__main__":
    run_case("successful offline install + idempotent second boot")
    run_case("missing archives rejected", missing=True)
    run_case("dpkg failure does not mark ready", install_error=True)
    run_case("dpkg audit failure does not mark ready", audit_error=True)
