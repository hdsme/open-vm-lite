//! IP Helper API: resolve by GUID, check routes, and configure only our adapter.
use anyhow::{bail, Context, Result};
use std::{net::Ipv4Addr, ptr, thread, time::Duration};
use windows_sys::{
    core::GUID,
    Win32::{
        NetworkManagement::{IpHelper::*, Ndis::NET_LUID_LH},
        Networking::WinSock::*,
    },
};

fn check(code: u32, operation: &str) -> Result<()> {
    if code != 0 {
        return Err(std::io::Error::from_raw_os_error(code as i32)).context(operation.to_owned());
    }
    Ok(())
}

fn guid(text: &str) -> Result<GUID> {
    if !crate::hcs::network::valid_guid(text) {
        bail!("Invalid management interface GUID");
    }
    let value = u128::from_str_radix(&text.replace('-', ""), 16)?;
    Ok(GUID::from_u128(value))
}

pub struct Adapter {
    luid: NET_LUID_LH,
    pub index: u32,
    pub alias: String,
}

pub fn adapter(guid_text: &str) -> Result<Adapter> {
    let guid = guid(guid_text)?;
    let mut last = 0;
    for _ in 0..40 {
        let mut luid = NET_LUID_LH::default();
        let mut index = 0;
        let mut alias = [0u16; 257];
        let status = unsafe { ConvertInterfaceGuidToLuid(&guid, &mut luid) };
        if status == 0 {
            check(
                unsafe { ConvertInterfaceLuidToIndex(&luid, &mut index) },
                "ConvertInterfaceLuidToIndex",
            )?;
            check(
                unsafe { ConvertInterfaceLuidToAlias(&luid, alias.as_mut_ptr(), alias.len()) },
                "ConvertInterfaceLuidToAlias",
            )?;
            let len = alias
                .iter()
                .position(|v| *v == 0)
                .context("Unterminated adapter alias")?;
            return Ok(Adapter {
                luid,
                index,
                alias: String::from_utf16(&alias[..len])?,
            });
        }
        last = status;
        // Not found or not yet allocated: bounded retry.
        thread::sleep(Duration::from_millis(250));
    }
    check(
        last,
        &format!("Resolve HCN management interface {guid_text}"),
    )?;
    unreachable!()
}

struct Table(*const core::ffi::c_void);
impl Drop for Table {
    fn drop(&mut self) {
        unsafe { FreeMibTable(self.0) }
    }
}

fn ipv4(addr: &SOCKADDR_INET) -> Result<Ipv4Addr> {
    if unsafe { addr.si_family } != AF_INET {
        bail!("Unexpected non-IPv4 route");
    }
    Ok(Ipv4Addr::from(
        unsafe { addr.Ipv4.sin_addr.S_un.S_addr }.to_ne_bytes(),
    ))
}

pub fn routes() -> Result<Vec<(Ipv4Addr, u8, u32)>> {
    let mut table = ptr::null_mut();
    check(
        unsafe { GetIpForwardTable2(AF_INET, &mut table) },
        "GetIpForwardTable2",
    )?;
    if table.is_null() {
        bail!("Missing route table");
    }
    let _guard = Table(table.cast());
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    rows.iter()
        .map(|row| {
            Ok((
                ipv4(&row.DestinationPrefix.Prefix)?,
                row.DestinationPrefix.PrefixLength,
                row.InterfaceIndex,
            ))
        })
        .collect()
}

/// Also inspect assigned addresses, including interfaces without an active route.
pub fn occupied_prefixes() -> Result<Vec<(Ipv4Addr, u8, u32)>> {
    let mut prefixes = routes()?;
    let mut table = ptr::null_mut();
    check(
        unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) },
        "GetUnicastIpAddressTable",
    )?;
    if table.is_null() {
        bail!("Missing address table");
    }
    let _guard = Table(table.cast());
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*table).NumEntries as usize,
        )
    };
    for row in rows {
        let address = ipv4(&row.Address)?;
        if !address.is_unspecified() {
            prefixes.push((
                address,
                if row.OnLinkPrefixLength == 0 {
                    32
                } else {
                    row.OnLinkPrefixLength
                },
                row.InterfaceIndex,
            ));
        }
    }
    Ok(prefixes)
}

pub fn assert_routes(n: &crate::hcs::network::Network, adapter: Option<&Adapter>) -> Result<()> {
    for (prefix, length, index) in occupied_prefixes()? {
        if super::route_conflicts(n.base(), prefix, length, index, adapter.map(|a| a.index))? {
            bail!("Sandbox subnet {} overlaps existing route/address {prefix}/{length} on interface {index}. Refusing to change it.",n.subnet);
        }
    }
    Ok(())
}

fn gateway(adapter: &Adapter, host: Ipv4Addr) -> Result<Option<MIB_UNICASTIPADDRESS_ROW>> {
    let mut table = ptr::null_mut();
    check(
        unsafe { GetUnicastIpAddressTable(AF_INET, &mut table) },
        "GetUnicastIpAddressTable",
    )?;
    if table.is_null() {
        bail!("Missing address table");
    }
    let _guard = Table(table.cast());
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_UNICASTIPADDRESS_ROW>(),
            (*table).NumEntries as usize,
        )
    };
    let mut found = None;
    for row in rows {
        if ipv4(&row.Address)? != host {
            continue;
        }
        if row.InterfaceIndex != adapter.index || row.OnLinkPrefixLength != 24 || found.is_some() {
            bail!("Host gateway address is assigned on a different interface or has an unexpected prefix");
        }
        found = Some(*row);
    }
    Ok(found)
}

pub fn ensure_gateway(adapter: &Adapter, n: &crate::hcs::network::Network) -> Result<()> {
    let host = n.host_ip();
    if gateway(adapter, host)?.is_none() && !n.hns_nat {
        let mut row = MIB_UNICASTIPADDRESS_ROW::default();
        unsafe { InitializeUnicastIpAddressEntry(&mut row) };
        row.InterfaceLuid = adapter.luid;
        row.Address = SOCKADDR_INET {
            Ipv4: SOCKADDR_IN {
                sin_family: AF_INET,
                sin_addr: IN_ADDR {
                    S_un: IN_ADDR_0 {
                        S_addr: u32::from_ne_bytes(host.octets()),
                    },
                },
                ..Default::default()
            },
        };
        row.OnLinkPrefixLength = 24;
        row.PrefixOrigin = IpPrefixOriginManual;
        row.SuffixOrigin = IpSuffixOriginManual;
        row.ValidLifetime = u32::MAX;
        row.PreferredLifetime = u32::MAX;
        check(
            unsafe { CreateUnicastIpAddressEntry(&row) },
            "CreateUnicastIpAddressEntry",
        )?;
    }
    for _ in 0..40 {
        if let Some(row) = gateway(adapter, host)? {
            if row.DadState == IpDadStatePreferred {
                return Ok(());
            }
            if row.DadState == IpDadStateDuplicate {
                bail!("Duplicate host gateway address");
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    bail!("No usable {host}/24 gateway on verified interface; HNS NAT addresses are never changed manually")
}

#[cfg(test)]
#[test]
fn native_guid_and_address_encoding() {
    let id = guid("ff4873bb-2079-469a-b200-6b23bf8d0905").unwrap();
    assert_eq!(id.data1, 0xff4873bb);
    assert_eq!(id.data2, 0x2079);
    assert_eq!(id.data3, 0x469a);
    assert_eq!(id.data4, [0xb2, 0, 0x6b, 0x23, 0xbf, 0x8d, 0x09, 0x05]);
    let address = SOCKADDR_INET {
        Ipv4: SOCKADDR_IN {
            sin_family: AF_INET,
            sin_addr: IN_ADDR {
                S_un: IN_ADDR_0 {
                    S_addr: u32::from_ne_bytes([192, 168, 230, 1]),
                },
            },
            ..Default::default()
        },
    };
    assert_eq!(ipv4(&address).unwrap(), Ipv4Addr::new(192, 168, 230, 1));
    assert!(guid("bad").is_err());
}

#[cfg(test)]
#[test]
fn native_route_table_read_without_mutation() {
    // A normal CI runner does not need our sandbox or a hypervisor.
    let mut table = ptr::null_mut();
    check(
        unsafe { GetIpForwardTable2(AF_INET, &mut table) },
        "GetIpForwardTable2",
    )
    .unwrap();
    assert!(!table.is_null());
    let _guard = Table(table.cast());
    let rows = unsafe {
        std::slice::from_raw_parts(
            ptr::addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        )
    };
    for row in rows {
        assert!(row.DestinationPrefix.PrefixLength <= 32);
        ipv4(&row.DestinationPrefix.Prefix).unwrap();
    }
}
