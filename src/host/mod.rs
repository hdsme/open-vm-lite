//! Host operations implemented with native Windows APIs. No shell or scripts.
use crate::hcs::network::Network;
use anyhow::{bail, Result};

mod system;
#[cfg(windows)]
pub use system::preflight;
pub use system::{preflight_deferred, prepare_runtime};

#[cfg(windows)]
mod ip;
#[cfg(windows)]
mod legacy;
#[cfg(windows)]
mod windows_host;
#[cfg(windows)]
mod wmi;
#[cfg(windows)]
pub(crate) mod worker;
#[cfg(windows)]
pub(crate) use legacy::{owned_network as legacy_network, worker as legacy_worker};
#[cfg(windows)]
pub use windows_host::{
    allocate_network, doctor, network_cleanup, network_diagnostics, network_host,
    network_preflight, share, ssh_preflight, unshare,
};

#[cfg(windows)]
pub(crate) use windows_host::nat_worker;

#[cfg(not(windows))]
mod unsupported {
    use super::*;
    pub fn allocate_network(_: &mut Network, _: bool) -> Result<()> {
        bail!("Host networking requires Windows")
    }
    pub fn network_diagnostics() -> Result<serde_json::Value> {
        bail!("Host networking requires Windows")
    }
    pub fn doctor() -> Result<String> {
        bail!("Host diagnostics require Windows")
    }
    pub fn ssh_preflight() -> Result<()> {
        bail!("OpenSSH preflight requires Windows")
    }
    pub fn network_preflight(_: &Network, _: &str) -> Result<()> {
        bail!("Host networking requires Windows")
    }
    pub fn network_host(_: &Network, _: &str) -> Result<()> {
        bail!("Host networking requires Windows")
    }
    pub fn network_cleanup(_: &Network) -> Result<()> {
        bail!("Host networking requires Windows")
    }
    pub fn share(_: &Network, _: &str, _: &str, _: &str, _: &str, _: bool) -> Result<()> {
        bail!("SMB requires Windows")
    }
    pub fn unshare(_: &Network, _: &str) -> Result<()> {
        bail!("SMB requires Windows")
    }
}
#[cfg(not(windows))]
pub use unsupported::*;

#[cfg(any(windows, test))]
fn prefix_overlap(
    base: std::net::Ipv4Addr,
    address: std::net::Ipv4Addr,
    length: u8,
) -> Result<bool> {
    if length > 32 {
        bail!("Invalid IPv4 route prefix length");
    }
    if length == 0 {
        return Ok(false);
    }
    let mask = u32::MAX << (32 - length.min(24));
    Ok(u32::from(address) & mask == u32::from(base) & mask)
}

#[cfg(any(windows, test))]
fn route_conflicts(
    base: std::net::Ipv4Addr,
    address: std::net::Ipv4Addr,
    length: u8,
    index: u32,
    owned: Option<u32>,
) -> Result<bool> {
    Ok(Some(index) != owned && prefix_overlap(base, address, length)?)
}

#[cfg(any(windows, test))]
fn parse_prefix(text: &str) -> Result<Option<(std::net::Ipv4Addr, u8)>> {
    use anyhow::Context;
    let (address, length) = text.split_once('/').context("Malformed network CIDR")?;
    let ip: std::net::IpAddr = address.parse()?;
    let length: u8 = length.parse()?;
    match ip {
        std::net::IpAddr::V4(ip) if (1..=32).contains(&length) => Ok(Some((ip, length))),
        std::net::IpAddr::V6(_) if length <= 128 => Ok(None),
        _ => bail!("Invalid network prefix: {text}"),
    }
}

#[cfg(any(windows, test))]
fn network_prefixes(rows: &[serde_json::Value]) -> Result<Vec<(std::net::Ipv4Addr, u8)>> {
    use anyhow::Context;
    let mut result = Vec::new();
    for row in rows {
        for subnets in row["Ipams"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|ipam| &ipam["Subnets"])
            .chain(std::iter::once(&row["Subnets"]))
        {
            if subnets.is_null() {
                continue;
            }
            for subnet in subnets.as_array().context("Invalid HCN subnet array")? {
                let prefix = subnet["IpAddressPrefix"]
                    .as_str()
                    .or_else(|| subnet["AddressPrefix"].as_str())
                    .context("Missing HCN subnet prefix")?;
                if let Some(prefix) = parse_prefix(prefix)? {
                    result.push(prefix);
                }
            }
        }
    }
    Ok(result)
}

#[cfg(any(windows, test))]
fn assert_network_prefixes(n: &Network, rows: &[serde_json::Value]) -> Result<()> {
    for row in rows {
        let id = row["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
        if !crate::hcs::network::valid_guid(id) {
            bail!("Invalid HCN network ID during prefix check");
        }
        if id.eq_ignore_ascii_case(&n.network_id) {
            if row["Name"] != n.name || row["Owner"] != n.name {
                bail!("HCN network ownership mismatch");
            }
            continue;
        }
        for (ip, bits) in network_prefixes(std::slice::from_ref(row))? {
            if prefix_overlap(n.base(), ip, bits)? {
                bail!(
                    "Sandbox subnet {} overlaps HCN network {} ({ip}/{bits})",
                    n.subnet,
                    row["Name"]
                );
            }
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn choose_subnet(occupied: &[(std::net::Ipv4Addr, u8)], seed: u32) -> Result<String> {
    use std::net::Ipv4Addr;
    // Keep the old default when free. Rotate private /24 candidates using the
    // randomly generated network ID, then check every candidate for overlap.
    let legacy = Ipv4Addr::new(192, 168, 230, 0);
    let candidates = std::iter::once(legacy)
        .chain((0..4096u32).map(|i| Ipv4Addr::from(0xac100000 + (((seed % 4096 + i) % 4096) << 8))))
        .chain((0..256u32).map(|i| Ipv4Addr::from(0xc0a80000 + (((seed % 256 + i) % 256) << 8))))
        .chain(
            (0..65536u32).map(|i| Ipv4Addr::from(0x0a000000 + (((seed % 65536 + i) % 65536) << 8))),
        );
    for base in candidates {
        let mut conflict = false;
        for &(addr, len) in occupied {
            if prefix_overlap(base, addr, len)? {
                conflict = true;
                break;
            }
        }
        if !conflict {
            return Ok(format!("{base}/24"));
        }
    }
    bail!("No conflict-free RFC1918 /24 found; inspect host LAN, VPN, HCN and NAT prefixes")
}

#[cfg(any(windows, test))]
fn decode_legacy_networks(text: &str) -> Result<Vec<serde_json::Value>> {
    use anyhow::Context;
    use serde_json::Value;
    let result: Value = serde_json::from_str(text).context("Decode HNS response")?;
    if result["Success"] != true {
        bail!("HNS enumeration failed: {result}");
    }
    let output = result.get("Output").context("Missing HNS output")?;
    let rows = if let Some(s) = output.as_str() {
        serde_json::from_str::<Value>(s)?
    } else {
        output.clone()
    };
    if rows.is_null() {
        return Ok(vec![]);
    }
    let rows = rows.as_array().context("Invalid HNS network array")?;
    for row in rows {
        let id = row["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
        if !crate::hcs::network::valid_guid(id) || row["Name"].as_str().is_none_or(str::is_empty) {
            bail!("Invalid HNS network identity: {row}");
        }
    }
    Ok(rows.clone())
}

#[cfg(any(windows, test))]
fn select_legacy_network(
    n: &Network,
    rows: Vec<serde_json::Value>,
    nat: bool,
) -> Result<Option<serde_json::Value>> {
    let mut owned = None;
    for row in rows {
        let id = row["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
        let kind = row["Type"].as_str().unwrap_or("");
        if id.eq_ignore_ascii_case(&n.network_id) {
            if row["Name"] != n.name
                || owned.is_some()
                || (nat && !kind.eq_ignore_ascii_case("NAT"))
            {
                bail!("Legacy HNS network ID/name/type mismatch");
            }
            owned = Some(row);
        } else if nat
            && (kind.is_empty()
                || ["NAT", "ICS", "ConstrainedICS"]
                    .iter()
                    .any(|t| kind.eq_ignore_ascii_case(t)))
        {
            bail!(
                "Foreign HNS NAT/ICS network exists: {}. Refusing to create or share it.",
                row["Name"]
            );
        }
    }
    Ok(owned)
}

/// HCN v2 is authoritative for NAT/ICS discovery. NAT is zero-valued
/// and may be omitted by the Windows serializer. Unknown types fail closed.
#[cfg(any(windows, test))]
fn select_hcn_nat(n: &Network, rows: &[serde_json::Value]) -> Result<Option<serde_json::Value>> {
    let mut owned = None;
    for row in rows {
        let id = row["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
        if !crate::hcs::network::valid_guid(id) {
            bail!("Invalid HCN network identity");
        }
        let kind = row.get("Type");
        let nat = kind.is_none()
            || kind
                .and_then(serde_json::Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("NAT"))
            || kind.and_then(serde_json::Value::as_u64) == Some(0);
        let known_non_nat = kind.and_then(serde_json::Value::as_str).is_some_and(|s| {
            [
                "Internal",
                "Transparent",
                "L2Bridge",
                "L2Tunnel",
                "Overlay",
                "Private",
            ]
            .iter()
            .any(|t| s.eq_ignore_ascii_case(t))
        });
        if id.eq_ignore_ascii_case(&n.network_id) {
            if row["Name"] != n.name || row["Owner"] != n.name || !nat || owned.is_some() {
                bail!("HCN NAT ownership/type mismatch");
            }
            owned = Some(row.clone());
        } else if !known_non_nat {
            bail!("Foreign or unrecognized HCN NAT/ICS network: {}. Stop/down its owning sandbox before retrying; no foreign resources changed.",row["Name"]);
        }
    }
    Ok(owned)
}

#[cfg(any(windows, test))]
fn tolerated_nat_provider_error(hr: u32) -> bool {
    hr == 0x80041013
}

#[cfg(any(windows, test))]
fn validate_share(n: &Network, name: &str) -> Result<()> {
    if !n.valid()
        || !name
            .strip_prefix(&format!("{}-", n.name))
            .is_some_and(|s| s.parse::<u32>().is_ok() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        bail!("Invalid managed share name");
    }
    Ok(())
}

#[cfg(any(windows, test))]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Nat {
    name: String,
    prefix: String,
    path: String,
}

#[cfg(any(windows, test))]
fn validate_nats<'a>(
    n: &Network,
    nats: &'a [Nat],
    legacy_nat_name: Option<&str>,
) -> Result<Option<&'a Nat>> {
    let mut owned = None;
    for nat in nats {
        if nat.prefix != n.subnet
            || nat.name.is_empty()
            || !(nat.name == n.name || legacy_nat_name == Some(nat.name.as_str()))
            || owned.is_some()
        {
            bail!("Foreign, duplicate or mismatched NAT configuration: {} [{}]. Windows supports a single standalone NAT prefix. Stop/down the owning sandbox using its original --home (or run network-doctor if owner is unknown). Refusing to alter it.", nat.name, nat.prefix);
        }
        owned = Some(nat);
    }
    Ok(owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn network() -> Network {
        Network {
            network_id: "87442d4d-0000-4000-8000-000000000001".into(),
            endpoint_id: "87442d4d-0000-4000-8000-000000000002".into(),
            name: "OpenVMLite-87442d4d".into(),
            internet: true,
            hns_nat: false,
            subnet: crate::hcs::network::legacy_subnet(),
        }
    }
    #[test]
    fn overlapping_routes_and_default() {
        for (addr, len, expected) in [
            ("0.0.0.0", 0, false),
            ("192.168.0.0", 16, true),
            ("192.168.230.0", 24, true),
            ("192.168.230.2", 32, true),
            ("192.168.231.0", 24, false),
            ("10.0.0.0", 8, false),
        ] {
            assert_eq!(
                prefix_overlap("192.168.230.0".parse().unwrap(), addr.parse().unwrap(), len)
                    .unwrap(),
                expected
            );
        }
        assert!(prefix_overlap(
            "192.168.230.0".parse().unwrap(),
            "0.0.0.0".parse().unwrap(),
            33
        )
        .is_err());
    }
    #[test]
    fn allocator_avoids_host_vpn_and_hcn_subnets() {
        let occupied = vec![
            ("192.168.230.0".parse().unwrap(), 24),
            ("172.16.0.0".parse().unwrap(), 12),
        ];
        let selected = choose_subnet(&occupied, 7).unwrap();
        assert_ne!(selected, crate::hcs::network::SUBNET);
        let base = crate::hcs::network::subnet_base(&selected).unwrap();
        for (ip, bits) in occupied {
            assert!(!prefix_overlap(base, ip, bits).unwrap());
        }
        let rows = [
            serde_json::json!({"Ipams":[{"Subnets":[{"IpAddressPrefix":"192.168.7.0/24"},{"IpAddressPrefix":"fd00::/64"}]}]}),
        ];
        assert_eq!(
            network_prefixes(&rows).unwrap(),
            vec![("192.168.7.0".parse().unwrap(), 24)]
        );
        assert!(choose_subnet(
            &[
                ("192.168.0.0".parse().unwrap(), 16),
                ("172.16.0.0".parse().unwrap(), 12),
                ("10.0.0.0".parse().unwrap(), 8)
            ],
            0
        )
        .is_err());
    }
    #[test]
    fn dormant_hcn_network_conflict_is_rejected() {
        let n = network();
        let owned = serde_json::json!({"ID":n.network_id,"Name":n.name,"Owner":n.name,"Ipams":[{"Subnets":[{"IpAddressPrefix":n.subnet}]}]});
        assert!(assert_network_prefixes(&n, std::slice::from_ref(&owned)).is_ok());
        let mut foreign = owned.clone();
        foreign["ID"] = "11111111-1111-4111-8111-111111111111".into();
        assert!(assert_network_prefixes(&n, &[foreign]).is_err());
        let mut forged = owned.clone();
        forged["Owner"] = "other".into();
        assert!(assert_network_prefixes(&n, &[forged]).is_err());
    }
    #[test]
    fn only_owned_interface_routes_are_exempt() {
        let ip = "192.168.230.0".parse().unwrap();
        assert!(!route_conflicts(ip, ip, 24, 42, Some(42)).unwrap());
        assert!(route_conflicts(ip, ip, 24, 99, Some(42)).unwrap());
        assert!(route_conflicts(ip, ip, 24, 42, None).unwrap());
    }
    #[test]
    fn legacy_hns_response_and_ownership_guards() {
        use serde_json::json;
        let n = network();
        let owned = json!({"ID":n.network_id,"Name":n.name,"Type":"NAT","NatName":"Managed-Nat"});
        let foreign =
            json!({"ID":"11111111-1111-4111-8111-111111111111","Name":"Other","Type":"ICS"});
        let decode = |rows: serde_json::Value| {
            decode_legacy_networks(&json!({"Success":true,"Output":rows}).to_string())
        };
        let rows = decode(json!([owned.clone()])).unwrap();
        assert_eq!(
            select_legacy_network(&n, rows, true).unwrap().unwrap()["NatName"],
            "Managed-Nat"
        );
        assert!(
            select_legacy_network(&n, decode(json!([owned.clone(), foreign])).unwrap(), true)
                .is_err()
        );
        assert!(select_legacy_network(
            &n,
            decode(json!([owned.clone(), owned.clone()])).unwrap(),
            false
        )
        .is_err());
        let mut wrong = owned.clone();
        wrong["Name"] = "wrong".into();
        assert!(select_legacy_network(&n, decode(json!([wrong])).unwrap(), false).is_err());
        assert!(decode(json!([{"ID":"bad","Name":"bad"}])).is_err());
        assert!(decode_legacy_networks(r#"{"Success":false,"Output":[]}"#).is_err());
        assert!(decode_legacy_networks(r#"{"Success":true}"#).is_err());
        assert_eq!(decode(json!(null)).unwrap().len(), 0);
        assert_eq!(decode(json!([owned]).to_string().into()).unwrap().len(), 1);
        assert!(tolerated_nat_provider_error(0x80041013));
        assert!(!tolerated_nat_provider_error(0x80070005));
    }
    #[test]
    fn hcn_nat_guard_does_not_require_legacy_hns() {
        let n = network();
        let owned = serde_json::json!({"ID":n.network_id,"Name":n.name,"Owner":n.name});
        assert!(select_hcn_nat(&n, &[]).unwrap().is_none());
        assert!(select_hcn_nat(&n, std::slice::from_ref(&owned))
            .unwrap()
            .is_some());
        let mut foreign = serde_json::json!({"ID":"11111111-1111-4111-8111-111111111111","Name":"Foreign","Type":"Internal"});
        assert!(select_hcn_nat(&n, &[foreign.clone()]).unwrap().is_none());
        for kind in [
            serde_json::json!("NAT"),
            serde_json::json!("ICS"),
            serde_json::json!("Unknown"),
            serde_json::json!(null),
        ] {
            foreign["Type"] = kind;
            assert!(select_hcn_nat(&n, &[foreign.clone()]).is_err());
        }
        foreign.as_object_mut().unwrap().remove("Type");
        assert!(select_hcn_nat(&n, &[foreign]).is_err());
        let mut bad = owned.clone();
        bad["Owner"] = "Other".into();
        assert!(select_hcn_nat(&n, &[bad]).is_err());
    }
    #[test]
    fn foreign_nat_and_share_are_rejected() {
        let n = network();
        assert!(validate_share(&n, "OpenVMLite-87442d4d-1").is_ok());
        assert!(validate_share(&n, "OpenVMLite-87442d4d-other").is_err());
        assert!(validate_share(&n, "Other-1").is_err());
        let mut nat = Nat {
            name: n.name.clone(),
            prefix: crate::hcs::network::SUBNET.into(),
            path: "owned".into(),
        };
        assert_eq!(
            validate_nats(&n, std::slice::from_ref(&nat), None)
                .unwrap()
                .unwrap()
                .path,
            "owned"
        );
        nat.name = "Foreign".into();
        assert!(validate_nats(&n, std::slice::from_ref(&nat), None).is_err());
        nat.name = n.name.clone();
        nat.prefix = "10.0.0.0/24".into();
        assert!(validate_nats(&n, std::slice::from_ref(&nat), None).is_err());
    }
}
