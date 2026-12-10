#!/bin/sh
# In-place migration for existing offline NoCloud guests. No key/seed reset.
set -eu
mac=00:15:5d:7a:23:02
gateway=192.168.230.1
address=192.168.230.2/24
device=
for path in /sys/class/net/*; do
    if [ "$(cat "$path/address")" = "$mac" ]; then
        [ -z "$device" ] || { echo 'Multiple sandbox NICs found' >&2; exit 1; }
        device=${path##*/}
    fi
done
[ -n "$device" ] || { echo 'Sandbox NIC not found' >&2; exit 1; }
ip -4 -o addr show dev "$device" | grep -Fq " $address " || {
    echo 'Expected sandbox IP not configured' >&2; exit 1;
}
systemctl is-active --quiet systemd-networkd
systemctl is-active --quiet systemd-resolved

# Use an earlier, exact-MAC networkd file than cloud-init's generated file.
# This is persistent across reboots, without rerunning cloud-init.
config=/etc/systemd/network/00-open-vm-lite-internet.network
if [ -e "$config" ] && ! grep -Fxq '# Managed by Open VM Lite' "$config"; then
    echo "Refusing to overwrite unmanaged $config" >&2
    exit 1
fi
tmp=$(mktemp /etc/systemd/network/.ovml-internet.XXXXXX)
trap 'rm -f "$tmp"' EXIT HUP INT TERM
cat >"$tmp" <<CONF
# Managed by Open VM Lite
[Match]
MACAddress=$mac

[Network]
Address=$address
Gateway=$gateway
DNS=1.1.1.1
DNS=9.9.9.9
DNSDefaultRoute=yes
DHCP=no
CONF
chmod 0644 "$tmp"
mv -f "$tmp" "$config"

# Apply immediately without restarting/reconfiguring the NIC carrying SSH.
# networkd will read the persistent configuration on the next VM boot.
ip -4 route replace default via "$gateway" dev "$device"
resolvectl dns "$device" 1.1.1.1 9.9.9.9
resolvectl default-route "$device" yes
echo "Internet configured on $device via $gateway (persistent across reboot)."
