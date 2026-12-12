//! Host operations implemented with native Windows APIs. No shell or scripts.
use crate::hcs::network::Network;
use anyhow::{bail, Result};

mod system;
pub use system::preflight;

#[cfg(windows)]
mod ip;
#[cfg(windows)]
mod legacy;
#[cfg(windows)]
mod windows_host;
#[cfg(windows)]
mod wmi;
#[cfg(windows)]
pub(crate) use legacy::owned_network as legacy_network;
#[cfg(windows)]
pub use windows_host::{
    doctor, network_cleanup, network_host, network_preflight, share, ssh_preflight, unshare,
};

#[cfg(not(windows))]
mod unsupported {
    use super::*;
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
fn prefix_overlap(address: std::net::Ipv4Addr, length: u8) -> Result<bool> {
    if length > 32 {
        bail!("Invalid IPv4 route prefix length");
    }
    if length == 0 {
        return Ok(false);
    }
    let mask = u32::MAX << (32 - length.min(24));
    Ok(u32::from(address) & mask == u32::from(std::net::Ipv4Addr::new(192, 168, 230, 0)) & mask)
}

#[cfg(any(windows, test))]
fn route_conflicts(
    address: std::net::Ipv4Addr,
    length: u8,
    index: u32,
    owned: Option<u32>,
) -> Result<bool> {
    Ok(Some(index) != owned && prefix_overlap(address, length)?)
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
#[derive(Debug)]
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
        if nat.prefix != crate::hcs::network::SUBNET
            || nat.name.is_empty()
            || !(nat.name == n.name || legacy_nat_name == Some(nat.name.as_str()))
            || owned.is_some()
        {
            bail!("Foreign, duplicate or mismatched NAT configuration: {} [{}]. Refusing to alter it.", nat.name, nat.prefix);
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
                prefix_overlap(addr.parse().unwrap(), len).unwrap(),
                expected
            );
        }
        assert!(prefix_overlap("0.0.0.0".parse().unwrap(), 33).is_err());
    }
    #[test]
    fn only_owned_interface_routes_are_exempt() {
        let ip = "192.168.230.0".parse().unwrap();
        assert!(!route_conflicts(ip, 24, 42, Some(42)).unwrap());
        assert!(route_conflicts(ip, 24, 99, Some(42)).unwrap());
        assert!(route_conflicts(ip, 24, 42, None).unwrap());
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
