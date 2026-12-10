#!/usr/bin/env bash
# Offline release preparation on a Linux build machine; NOT a Windows runtime dependency.
# Requires qemu-img, virt-customize and a verified Debian 12 genericcloud qcow2.
set -euo pipefail
if [ "$#" -ne 2 ]; then echo "usage: $0 VERIFIED_INPUT.qcow2 OUTPUT.vhdx" >&2; exit 2; fi
input=$1
output=$2
test -f "$input"
test ! -e "$output"
tmp=$(mktemp --suffix=.qcow2)
trap 'rm -f "$tmp"' EXIT
cp --sparse=always "$input" "$tmp"
# Generic (not genericcloud) kernel provides a broader driver set; ensure Hyper-V drivers.
virt-customize -a "$tmp" --install linux-image-amd64,openssh-server,sudo,cifs-utils,git,curl,wget,ca-certificates,tar,gzip,libstdc++6,dbus --run-command 'mkdir -p /etc/cloud/cloud.cfg.d; printf "datasource_list: [ NoCloud ]\n" > /etc/cloud/cloud.cfg.d/90-sandbox.cfg; printf "hv_vmbus\nhv_storvsc\nhv_netvsc\n" >> /etc/initramfs-tools/modules; update-initramfs -u -k all; systemctl enable ssh; cloud-init clean --logs'
qemu-img convert -f qcow2 -O vhdx -o subformat=dynamic "$tmp" "$output"
