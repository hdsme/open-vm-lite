#!/bin/sh
set -eu
dir=/usr/local/share/codesandbox/packages
marker=/var/lib/codesandbox/packages-ready
[ ! -f "$marker" ] || exit 0
export DEBIAN_FRONTEND=noninteractive
apt-get -o DPkg::Lock::Timeout=120 --no-download --no-install-recommends -y install "$dir"/*.deb
command -v git >/dev/null
test -x /sbin/mount.cifs
mkdir -p /var/lib/codesandbox
touch "$marker"
