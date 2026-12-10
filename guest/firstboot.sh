#!/bin/sh
set -eu
dir=/usr/local/share/codesandbox/packages
marker=/var/lib/codesandbox/packages-ready
[ ! -f "$marker" ] || exit 0
export DEBIAN_FRONTEND=noninteractive

# The staged packages and their dependencies were verified at image build.
# Bookworm APT --no-download can lose the absolute local archive pathname.
# dpkg installs directly from the absolute paths and never downloads packages.
set -- "$dir"/*.deb
[ -f "$1" ] || { echo "No staged Debian packages in $dir" >&2; exit 1; }
dpkg --install "$@"
audit=$(dpkg --audit)
[ -z "$audit" ] || { printf '%s\n' "$audit" >&2; exit 1; }
command -v git >/dev/null
test -x /sbin/mount.cifs
mkdir -p /var/lib/codesandbox
touch "$marker"
