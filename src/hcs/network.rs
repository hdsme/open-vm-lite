//! Dedicated HCN network settings (schema 2.0, no shared WSL/Docker switch).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::net::Ipv4Addr;

pub const SUBNET: &str = "192.168.230.0/24";
#[cfg(test)]
pub const GUEST: &str = "192.168.230.2";
pub const MAC: &str = "00-15-5D-7A-23-02";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Network {
    pub network_id: String,
    pub endpoint_id: String,
    pub name: String,
    pub internet: bool,
    #[serde(default)]
    pub hns_nat: bool,
    #[serde(default = "legacy_subnet")]
    pub subnet: String,
}

pub fn legacy_subnet() -> String {
    SUBNET.into()
}

/// A persisted canonical RFC1918 /24. Host and guest addresses are derived,
/// never independently trusted from a state file.
pub fn subnet_base(text: &str) -> Option<Ipv4Addr> {
    let (ip, bits) = text.split_once('/')?;
    let ip: Ipv4Addr = ip.parse().ok()?;
    (bits == "24" && ip.is_private() && ip.octets()[3] == 0 && text == format!("{ip}/24"))
        .then_some(ip)
}

pub fn valid_guid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
// Older HNS responses may use VirtualNetwork instead of HostComputeNetwork.
// Never accept an absent, invalid, or contradictory network identifier.
#[cfg(any(windows, test))]
fn verify_endpoint_network(v: &Value, expected: &str) -> anyhow::Result<()> {
    use anyhow::bail;
    let mut found = false;
    for key in ["HostComputeNetwork", "VirtualNetwork"] {
        if let Some(value) = v.get(key) {
            if value.is_null() || value.as_str() == Some("") {
                continue;
            }
            let actual = value.as_str().unwrap_or("").trim_matches(['{', '}']);
            if !valid_guid(actual) || !actual.eq_ignore_ascii_case(expected) {
                bail!("HCN endpoint network mismatch: expected {expected}, {key}={value}; endpoint properties={v}");
            }
            found = true;
        }
    }
    if !found {
        bail!("HCN endpoint network ID missing: expected {expected}; endpoint properties={v}");
    }
    Ok(())
}
#[cfg(any(windows, test))]
fn verify_owned_endpoint(v: &Value, n: &Network) -> anyhow::Result<()> {
    use anyhow::bail;
    let id = v["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
    if !id.eq_ignore_ascii_case(&n.endpoint_id)
        || v["Name"] != format!("{}-endpoint", n.name)
        || v["Owner"] != n.name
    {
        bail!("Refusing to delete endpoint with mismatched ID, name or owner: {v}");
    }
    verify_endpoint_network(v, &n.network_id)
}

#[cfg(any(windows, test))]
fn query_schema() -> &'static str {
    r#"{"SchemaVersion":{"Major":2,"Minor":0},"Flags":1}"#
}

// HCN detailed responses and HNS v1 responses expose the same host-port
// allocation at different paths. Never infer ownership from adapter aliases.
#[cfg(any(windows, test))]
fn verify_network(v: &Value, n: &Network, legacy: bool) -> anyhow::Result<()> {
    use anyhow::bail;
    let id = v["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
    let owner = v["Owner"].as_str().unwrap_or("");
    let kind = v["Type"].as_str();
    // HCN omits the zero-valued NAT network type (see Microsoft hcsshim).
    // HNS v1 supplies a textual Type; do not default its missing value.
    let matches_type = if n.hns_nat {
        kind.is_some_and(|t| t.eq_ignore_ascii_case("NAT"))
            || (!legacy && (v.get("Type").is_none() || v["Type"].as_u64() == Some(0)))
    } else {
        kind.is_some_and(|t| t.eq_ignore_ascii_case("Internal"))
    };
    if !id.eq_ignore_ascii_case(&n.network_id)
        || v["Name"] != n.name
        || ((!legacy || !owner.is_empty()) && owner != n.name)
        || !matches_type
    {
        bail!("HCN/HNS network ownership or type mismatch: {v}");
    }
    if let Some(ipams) = v.get("Ipams").and_then(Value::as_array) {
        let prefixes: Vec<_> = ipams
            .iter()
            .flat_map(|ipam| ipam["Subnets"].as_array().into_iter().flatten())
            .filter_map(|subnet| subnet["IpAddressPrefix"].as_str())
            .collect();
        if !prefixes.contains(&n.subnet.as_str()) {
            bail!("HCN network subnet mismatch: expected {}; {v}", n.subnet);
        }
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn management_interface(v: &Value, n: &Network) -> anyhow::Result<Option<String>> {
    verify_network(v, n, false)?;
    management_allocators(v, n)
}

#[cfg(any(windows, test))]
fn legacy_management_interface(v: &Value, n: &Network) -> anyhow::Result<Option<String>> {
    verify_network(v, n, true)?;
    management_allocators(v, n)
}

#[cfg(any(windows, test))]
fn management_allocators(v: &Value, n: &Network) -> anyhow::Result<Option<String>> {
    use anyhow::bail;
    let mut ids = Vec::new();
    let extra = v
        .pointer("/Health/Extra")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(serde_json::from_str::<Value>)
        .transpose()?;
    let arrays = [
        v.pointer("/Health/Extra/Resources/Allocators"),
        v.pointer("/Resources/Allocators"),
        extra
            .as_ref()
            .and_then(|v| v.pointer("/Resources/Allocators")),
    ];
    for allocators in arrays.into_iter().flatten().filter_map(Value::as_array) {
        for a in allocators {
            if a["ManagementPort"] != true || a["Tag"] != "Host Vnic" {
                continue;
            }
            if let Some(id) = a
                .get("NetworkId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                if !id
                    .trim_matches(['{', '}'])
                    .eq_ignore_ascii_case(&n.network_id)
                {
                    bail!("HCN management port network ID mismatch");
                }
            }
            let mut found = false;
            for key in ["InterfaceGuid", "AdapterNetCfgInstanceId"] {
                let Some(value) = a.get(key) else { continue };
                if value.is_null() || value.as_str() == Some("") {
                    continue;
                }
                let guid = value.as_str().unwrap_or("").trim_matches(['{', '}']);
                if !valid_guid(guid) {
                    bail!("Invalid HCN management interface {key}: {value}");
                }
                found = true;
                let normalized = guid.to_ascii_lowercase();
                if !ids.contains(&normalized) {
                    ids.push(normalized);
                }
            }
            if !found {
                bail!("HCN management port lacks an interface GUID");
            }
        }
    }
    match ids.len() {
        0 => Ok(None),
        1 => Ok(ids.pop()),
        _ => bail!("Multiple or contradictory HCN management interfaces; refusing ambiguous adapter selection"),
    }
}

impl Network {
    pub fn valid(&self) -> bool {
        valid_guid(&self.network_id)
            && valid_guid(&self.endpoint_id)
            && subnet_base(&self.subnet).is_some()
            && (!self.hns_nat || self.internet)
            && self.network_id != self.endpoint_id
            && self.name == format!("OpenVMLite-{}", &self.network_id[..8])
    }
    pub fn base(&self) -> Ipv4Addr {
        subnet_base(&self.subnet).expect("validated private /24")
    }
    pub fn host_ip(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.base()) + 1)
    }
    pub fn guest_ip(&self) -> Ipv4Addr {
        Ipv4Addr::from(u32::from(self.base()) + 2)
    }
    pub fn settings(&self) -> Value {
        json!({"Name":self.name,"Owner":self.name,"SchemaVersion":{"Major":2,"Minor":0},"Type":if self.hns_nat {"NAT"} else {"Internal"},
            "Ipams":[{"Type":"Static","Subnets":[{"IpAddressPrefix":self.subnet,
                "Routes":[{"NextHop":self.host_ip().to_string(),"DestinationPrefix":"0.0.0.0/0"}]}]}]})
    }

    pub fn endpoint(&self) -> Value {
        json!({"Name":format!("{}-endpoint",self.name),"Owner":self.name,"SchemaVersion":{"Major":2,"Minor":0},
            "HostComputeNetwork":self.network_id,"MacAddress":MAC,
            "IpConfigurations":[{"IpAddress":self.guest_ip().to_string(),"PrefixLength":24}],
            "Routes":[{"NextHop":self.host_ip().to_string(),"DestinationPrefix":"0.0.0.0/0"}]})
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use anyhow::{bail, Context, Result};
    use std::{
        ffi::{c_char, c_void},
        ptr,
    };

    type Handle = *mut c_void;
    type Hr = i32;
    type Error = *mut u16;
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Guid {
        a: u32,
        b: u16,
        c: u16,
        d: [u8; 8],
    }
    impl Guid {
        fn text(self) -> String {
            format!(
                "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
                self.a,
                self.b,
                self.c,
                self.d[0],
                self.d[1],
                self.d[2],
                self.d[3],
                self.d[4],
                self.d[5],
                self.d[6],
                self.d[7]
            )
        }
        fn parse(s: &str) -> Result<Self> {
            if s.len() != 36
                || !s.is_ascii()
                || ![8, 13, 18, 23].iter().all(|&i| s.as_bytes()[i] == b'-')
            {
                bail!("Invalid HCN GUID");
            }
            let n = s.replace('-', "");
            if n.len() != 32 || !n.bytes().all(|b| b.is_ascii_hexdigit()) {
                bail!("Invalid HCN GUID");
            }
            let mut d = [0; 8];
            for (i, b) in d.iter_mut().enumerate() {
                *b = u8::from_str_radix(&n[16 + i * 2..18 + i * 2], 16)?;
            }
            Ok(Self {
                a: u32::from_str_radix(&n[..8], 16)?,
                b: u16::from_str_radix(&n[8..12], 16)?,
                c: u16::from_str_radix(&n[12..16], 16)?,
                d,
            })
        }
        fn random() -> Result<Self> {
            let mut g = Self::default();
            let hr = unsafe { CoCreateGuid(&mut g) };
            if hr < 0 {
                bail!("CoCreateGuid: 0x{:08X}", hr as u32);
            }
            Ok(g)
        }
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoCreateGuid(g: *mut Guid) -> Hr;
        fn CoTaskMemFree(p: Handle);
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
        fn GetProcAddress(module: Handle, name: *const c_char) -> Handle;
        fn FreeLibrary(module: Handle) -> i32;
    }
    type Open = unsafe extern "system" fn(*const Guid, *mut Handle, *mut Error) -> Hr;
    type CreateNetwork =
        unsafe extern "system" fn(*const Guid, *const u16, *mut Handle, *mut Error) -> Hr;
    type CreateEndpoint =
        unsafe extern "system" fn(Handle, *const Guid, *const u16, *mut Handle, *mut Error) -> Hr;
    type Query = unsafe extern "system" fn(Handle, *const u16, *mut Error, *mut Error) -> Hr;
    type Close = unsafe extern "system" fn(Handle) -> Hr;
    type Delete = unsafe extern "system" fn(*const Guid, *mut Error) -> Hr;
    struct Dll(Handle);
    impl Drop for Dll {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    FreeLibrary(self.0);
                }
            }
        }
    }
    struct Guard {
        h: Handle,
        close: Close,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.h.is_null() {
                unsafe {
                    (self.close)(self.h);
                }
            }
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn take(p: Error) -> String {
        if p.is_null() {
            return String::new();
        }
        unsafe {
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            CoTaskMemFree(p.cast());
            s
        }
    }
    fn result(stage: &str, hr: Hr, error: Error) -> Result<()> {
        let detail = take(error);
        if hr < 0 {
            bail!("{stage}: HRESULT 0x{:08X}; {detail}", hr as u32);
        }
        Ok(())
    }
    struct Api {
        _dll: Dll,
        on: Open,
        oe: Open,
        cn: CreateNetwork,
        ce: CreateEndpoint,
        qn: Query,
        qe: Query,
        cln: Close,
        cle: Close,
        dn: Delete,
        de: Delete,
    }
    impl Api {
        fn load() -> Result<Self> {
            let dll = Dll(unsafe {
                LoadLibraryExW(wide("ComputeNetwork.dll").as_ptr(), ptr::null_mut(), 0x800)
            });
            if dll.0.is_null() {
                return Err(std::io::Error::last_os_error()).context("Load ComputeNetwork.dll");
            }
            macro_rules! sym {
                ($name:literal,$ty:ty) => {{
                    let p = unsafe { GetProcAddress(dll.0, concat!($name, "\0").as_ptr().cast()) };
                    if p.is_null() {
                        bail!("Missing HCN export {}", $name);
                    }
                    unsafe { std::mem::transmute::<Handle, $ty>(p) }
                }};
            }
            Ok(Self {
                on: sym!("HcnOpenNetwork", Open),
                oe: sym!("HcnOpenEndpoint", Open),
                cn: sym!("HcnCreateNetwork", CreateNetwork),
                ce: sym!("HcnCreateEndpoint", CreateEndpoint),
                qn: sym!("HcnQueryNetworkProperties", Query),
                qe: sym!("HcnQueryEndpointProperties", Query),
                cln: sym!("HcnCloseNetwork", Close),
                cle: sym!("HcnCloseEndpoint", Close),
                dn: sym!("HcnDeleteNetwork", Delete),
                de: sym!("HcnDeleteEndpoint", Delete),
                _dll: dll,
            })
        }
        fn open(&self, id: &Guid, endpoint: bool) -> Result<Option<Guard>> {
            let (open, close, missing) = if endpoint {
                (self.oe, self.cle, 0x803b0002)
            } else {
                (self.on, self.cln, 0x803b0001)
            };
            let mut h = Guard {
                h: ptr::null_mut(),
                close,
            };
            let mut e = ptr::null_mut();
            let hr = unsafe { open(id, &mut h.h, &mut e) };
            if hr as u32 == missing {
                take(e);
                return Ok(None);
            }
            result("HcnOpen", hr, e)?;
            if h.h.is_null() {
                bail!("HCN open returned null");
            }
            Ok(Some(h))
        }
        fn query(&self, h: &Guard, endpoint: bool) -> Result<Value> {
            let mut props = ptr::null_mut();
            let mut e = ptr::null_mut();
            let f = if endpoint { self.qe } else { self.qn };
            let hr = unsafe { f(h.h, wide(query_schema()).as_ptr(), &mut props, &mut e) };
            result("HcnQuery", hr, e)?;
            if props.is_null() {
                bail!("HcnQuery returned no properties");
            }
            serde_json::from_str(&take(props)).context("Decode HCN properties")
        }
        fn verify(&self, h: &Guard, name: &str, endpoint: bool, network_id: &str) -> Result<()> {
            let v = self.query(h, endpoint)?;
            if v["Name"].as_str() != Some(name) {
                bail!("HCN resource ownership mismatch: expected {name}; properties={v}");
            }
            if endpoint {
                verify_endpoint_network(&v, network_id)?;
            }
            Ok(())
        }
        fn delete(&self, id: &Guid, endpoint: bool) -> Result<()> {
            let mut e = ptr::null_mut();
            let f = if endpoint { self.de } else { self.dn };
            let hr = unsafe { f(id, &mut e) };
            let missing = if endpoint { 0x803b0002 } else { 0x803b0001 };
            if hr as u32 == missing {
                take(e);
                return Ok(());
            }
            result("HcnDelete", hr, e)
        }
    }
    fn all_networks_native() -> Result<Vec<Value>> {
        let a = Api::load()?;
        type Enumerate = unsafe extern "system" fn(*const u16, *mut Error, *mut Error) -> Hr;
        let p = unsafe { GetProcAddress(a._dll.0, c"HcnEnumerateNetworks".as_ptr()) };
        if p.is_null() {
            bail!("Missing HcnEnumerateNetworks");
        }
        let enumerate: Enumerate = unsafe { std::mem::transmute(p) };
        let mut output = ptr::null_mut();
        let mut error = ptr::null_mut();
        let hr = unsafe {
            enumerate(
                wide(r#"{"SchemaVersion":{"Major":2,"Minor":0},"Flags":0}"#).as_ptr(),
                &mut output,
                &mut error,
            )
        };
        result("HcnEnumerateNetworks", hr, error)?;
        if output.is_null() {
            bail!("HcnEnumerateNetworks returned no result");
        }
        let output = take(output);
        let ids: Vec<String> =
            serde_json::from_str(&output).context("Decode HCN network enumeration")?;
        let mut networks = Vec::with_capacity(ids.len());
        for id in ids {
            let guid = Guid::parse(id.trim_matches(['{', '}']))?;
            let handle = a
                .open(&guid, false)?
                .context("HCN network changed during enumeration; retry init")?;
            networks.push(a.query(&handle, false)?);
        }
        Ok(networks)
    }
    pub fn all_networks() -> Result<Vec<Value>> {
        crate::host::worker::query("internal-hcn-query", "HCN inventory", 30)
    }
    pub fn inventory_worker() -> Result<()> {
        crate::host::worker::disable_error_dialogs();
        eprintln!("[HCN] Enumerating networks");
        println!("{}", serde_json::to_string(&all_networks_native()?)?);
        Ok(())
    }
    pub fn new_network(internet: bool) -> Result<Network> {
        let network_id = Guid::random()?.text();
        let endpoint_id = Guid::random()?.text();
        let name = format!("OpenVMLite-{}", &network_id[..8]);
        Ok(Network {
            network_id,
            endpoint_id,
            name,
            internet,
            hns_nat: false,
            subnet: legacy_subnet(),
        })
    }
    pub fn new_id() -> Result<String> {
        Ok(format!("OpenVMLite-{}", Guid::random()?.text()))
    }
    pub fn exists(n: &Network) -> Result<bool> {
        let a = Api::load()?;
        match a.open(&Guid::parse(&n.network_id)?, false)? {
            Some(h) => {
                verify_network(&a.query(&h, false)?, n, false)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
    pub fn ensure(n: &Network) -> Result<()> {
        let a = Api::load()?;
        let nid = Guid::parse(&n.network_id)?;
        let eid = Guid::parse(&n.endpoint_id)?;
        let net = match a.open(&nid, false)? {
            Some(h) => h,
            None => {
                let mut h = Guard {
                    h: ptr::null_mut(),
                    close: a.cln,
                };
                let mut e = ptr::null_mut();
                let settings = wide(&n.settings().to_string());
                let hr = unsafe { (a.cn)(&nid, settings.as_ptr(), &mut h.h, &mut e) };
                result("HcnCreateNetwork", hr, e)?;
                if h.h.is_null() {
                    bail!("HCN network create returned null");
                }
                h
            }
        };
        verify_network(&a.query(&net, false)?, n, false)?;
        let endpoint = match a.open(&eid, true)? {
            Some(h) => h,
            None => {
                let mut h = Guard {
                    h: ptr::null_mut(),
                    close: a.cle,
                };
                let mut e = ptr::null_mut();
                let settings = wide(&n.endpoint().to_string());
                let hr = unsafe { (a.ce)(net.h, &eid, settings.as_ptr(), &mut h.h, &mut e) };
                result("HcnCreateEndpoint", hr, e)?;
                if h.h.is_null() {
                    bail!("HCN endpoint create returned null");
                }
                h
            }
        };
        a.verify(
            &endpoint,
            &format!("{}-endpoint", n.name),
            true,
            &n.network_id,
        )
    }
    // Only remove the exact endpoint recorded for our verified network.
    // Caller must first establish that its compute system is absent/stopped.
    pub fn remove_endpoint(n: &Network) -> Result<()> {
        let a = Api::load()?;
        let eid = Guid::parse(&n.endpoint_id)?;
        if let Some(h) = a.open(&eid, true)? {
            let v = a.query(&h, true)?;
            verify_owned_endpoint(&v, n)?;
            drop(h);
            a.delete(&eid, true).context("Delete owned HCN endpoint")?;
            for _ in 0..40 {
                if a.open(&eid, true)?.is_none() {
                    return Ok(());
                }
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            bail!("HCN endpoint {} still exists after deletion", n.endpoint_id);
        }
        Ok(())
    }
    pub fn fresh_endpoint(n: &Network) -> Result<Network> {
        let mut copy = n.clone();
        copy.endpoint_id = Guid::random()?.text();
        Ok(copy)
    }
    pub fn remove(n: &Network) -> Result<()> {
        let a = Api::load()?;
        let nid = Guid::parse(&n.network_id)?;
        remove_endpoint(n)?;
        if let Some(h) = a.open(&nid, false)? {
            verify_network(&a.query(&h, false)?, n, false)?;
            drop(h);
            a.delete(&nid, false)?;
        }
        Ok(())
    }
    pub fn host_interface(n: &Network) -> Result<Option<String>> {
        let a = Api::load()?;
        let Some(h) = a.open(&Guid::parse(&n.network_id)?, false)? else {
            return Ok(None);
        };
        // Request detailed properties, then try the read-only legacy HNS view.
        // Keep the failed response in the error: start may roll back the network.
        let mut last = Value::Null;
        for _ in 0..40 {
            last = a.query(&h, false)?;
            if let Some(guid) = management_interface(&last, n)? {
                return Ok(Some(guid));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let legacy = crate::host::legacy_network(n);
        match legacy {
            Ok(v) => {
                if !v.is_null() {
                    if let Some(guid) = legacy_management_interface(&v, n)? {
                        return Ok(Some(guid));
                    }
                }
                bail!("HCN network {} has no verified management interface; HCN={last}; HNS={v}", n.name);
            }
            Err(e) => bail!("HCN network {} has no verified management interface; HCN={last}; HNS query failed: {e}", n.name),
        }
    }

    pub fn inspect(n: &Network) -> Result<Value> {
        let a = Api::load()?;
        let network = a
            .open(&Guid::parse(&n.network_id)?, false)?
            .map(|h| a.query(&h, false))
            .transpose()?;
        let endpoint = a
            .open(&Guid::parse(&n.endpoint_id)?, true)?
            .map(|h| a.query(&h, true))
            .transpose()?;
        Ok(
            json!({"expected":n,"host_ip":n.host_ip(),"guest_ip":n.guest_ip(),"network":network,"endpoint":endpoint}),
        )
    }
    pub fn check() -> Result<()> {
        let _ = Api::load()?;
        Ok(())
    }
}
#[cfg(windows)]
pub use windows::{
    all_networks, check, ensure, exists, fresh_endpoint, host_interface, inspect, inventory_worker,
    new_id, new_network, remove, remove_endpoint,
};

#[cfg(test)]
mod tests {
    use super::*;
    const NID: &str = "abcdef12-3456-4789-8123-abcdef123456";
    fn fixture() -> (Network, Value) {
        let n = Network {
            network_id: NID.into(),
            endpoint_id: "faa0c1ae-a47c-4ade-bbb3-9c489df14182".into(),
            name: "OpenVMLite-abcdef12".into(),
            internet: false,
            hns_nat: false,
            subnet: legacy_subnet(),
        };
        let v = json!({"ID":NID,"Name":n.name,"Owner":n.name,"Type":"Internal","Health":{"Extra":{"Resources":{"Allocators":[
            {"ManagementPort":true,"Tag":"Host Vnic","NicFriendlyName":"OpenVMLite-abcd",
             "InterfaceGuid":"FF4873BB-2079-469A-B200-6B23BF8D0905"},
            {"ManagementPort":false,"Tag":"Guest Vnic","InterfaceGuid":"faa0c1ae-a47c-4ade-bbb3-9c489df14182"}
        ]}}}});
        (n, v)
    }
    #[test]
    fn serialized_hcn_health_and_port_network_identity() {
        let (n, mut v) = fixture();
        let extra = v["Health"]["Extra"].clone();
        v["Health"]["Extra"] = extra.to_string().into();
        assert!(management_interface(&v, &n).unwrap().is_some());
        let mut wrong = extra;
        wrong["Resources"]["Allocators"][0]["NetworkId"] =
            "11111111-1111-4111-8111-111111111111".into();
        v["Health"]["Extra"] = wrong.to_string().into();
        assert!(management_interface(&v, &n).is_err());
    }

    #[test]
    fn management_guid_ignores_truncated_adapter_name() {
        let (n, v) = fixture();
        assert_eq!(
            management_interface(&v, &n).unwrap().as_deref(),
            Some("ff4873bb-2079-469a-b200-6b23bf8d0905")
        );
    }
    #[test]
    fn management_guid_rejects_foreign_or_ambiguous_network() {
        let (n, mut v) = fixture();
        v["Owner"] = "WSL".into();
        assert!(management_interface(&v, &n).is_err());
        v["Owner"] = n.name.clone().into();
        v.pointer_mut("/Health/Extra/Resources/Allocators")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .push(json!({"ManagementPort":true,"Tag":"Host Vnic","InterfaceGuid":n.endpoint_id}));
        assert!(management_interface(&v, &n).is_err());
    }
    #[test]
    fn management_guid_absent_or_malformed_is_not_trusted() {
        let (n, mut v) = fixture();
        v["Health"]["Extra"]["Resources"]["Allocators"][0]["InterfaceGuid"] = "invalid".into();
        assert!(management_interface(&v, &n).is_err());
        v["Health"]["Extra"]["Resources"]["Allocators"] = json!([]);
        assert_eq!(management_interface(&v, &n).unwrap(), None);
    }
    #[test]
    fn endpoint_deletion_requires_id_owner_name_and_network() {
        let (n, _) = fixture();
        let mut v = json!({"ID":n.endpoint_id,"Name":format!("{}-endpoint",n.name),"Owner":n.name,"HostComputeNetwork":n.network_id});
        assert!(verify_owned_endpoint(&v, &n).is_ok());
        for (key, bad) in [
            ("ID", "other"),
            ("Owner", "WSL"),
            ("Name", "foreign"),
            ("HostComputeNetwork", "foreign"),
        ] {
            let old = v[key].clone();
            v[key] = bad.into();
            assert!(verify_owned_endpoint(&v, &n).is_err());
            v[key] = old;
        }
    }
    #[test]
    fn query_uses_explicit_hcn_v2() {
        let v: Value = serde_json::from_str(query_schema()).unwrap();
        assert_eq!(v["SchemaVersion"], json!({"Major":2,"Minor":0}));
        assert_eq!(v["Flags"], 1);
    }
    #[test]
    fn legacy_management_uses_owned_network_and_explicit_host_port() {
        let (n, v) = fixture();
        let mut legacy = json!({"ID": n.network_id, "Name": n.name, "Type": "internal",
            "Resources": v["Health"]["Extra"]["Resources"]});
        let port = &mut legacy["Resources"]["Allocators"][0];
        let guid = port["InterfaceGuid"].take();
        port["AdapterNetCfgInstanceId"] = guid;
        assert_eq!(
            legacy_management_interface(&legacy, &n).unwrap().as_deref(),
            Some("ff4873bb-2079-469a-b200-6b23bf8d0905")
        );
        legacy["Resources"]["Allocators"][0]["InterfaceGuid"] = n.endpoint_id.clone().into();
        assert!(legacy_management_interface(&legacy, &n).is_err());
        legacy["Name"] = "foreign".into();
        assert!(legacy_management_interface(&legacy, &n).is_err());
    }

    #[test]
    fn old_state_and_explicit_hns_nat_schema() {
        let (mut n, mut v) = fixture();
        let mut old = serde_json::to_value(&n).unwrap();
        old.as_object_mut().unwrap().remove("hns_nat");
        old.as_object_mut().unwrap().remove("subnet");
        assert_eq!(
            serde_json::from_value::<Network>(old.clone())
                .unwrap()
                .subnet,
            SUBNET
        );
        assert!(!serde_json::from_value::<Network>(old).unwrap().hns_nat);
        n.hns_nat = true;
        assert!(!n.valid());
        n.internet = true;
        assert!(n.valid());
        assert_eq!(n.settings()["Type"], "NAT");
        assert!(verify_network(&v, &n, false).is_err());
        v.as_object_mut().unwrap().remove("Type");
        assert!(verify_network(&v, &n, false).is_ok());
        assert!(verify_network(&v, &n, true).is_err());
        v["Type"] = "NAT".into();
        assert!(management_interface(&v, &n).unwrap().is_some());
    }
    #[test]
    fn endpoint_accepts_v2_and_legacy_network_keys() {
        for value in [
            json!({"HostComputeNetwork":NID}),
            json!({"VirtualNetwork":format!("{{{}}}", NID.to_uppercase())}),
            json!({"HostComputeNetwork":"","VirtualNetwork":NID}),
            json!({"HostComputeNetwork":NID,"VirtualNetwork":NID}),
        ] {
            assert!(verify_endpoint_network(&value, NID).is_ok());
        }
    }
    #[test]
    fn endpoint_rejects_missing_invalid_or_conflicting_network_ids() {
        let other = "00000000-0000-4000-8000-000000000001";
        for value in [
            json!({}),
            json!({"HostComputeNetwork":other}),
            json!({"VirtualNetwork":other}),
            json!({"HostComputeNetwork":NID,"VirtualNetwork":other}),
            json!({"HostComputeNetwork":"bad","VirtualNetwork":NID}),
            json!({"HostComputeNetwork":42}),
        ] {
            assert!(verify_endpoint_network(&value, NID).is_err());
        }
    }
    #[test]
    fn dynamic_subnet_updates_hcn_and_guest_address() {
        let (mut n, _) = fixture();
        n.subnet = "172.29.100.0/24".into();
        assert!(n.valid());
        assert_eq!(n.host_ip().to_string(), "172.29.100.1");
        assert_eq!(n.guest_ip().to_string(), "172.29.100.2");
        assert_eq!(
            n.settings()["Ipams"][0]["Subnets"][0]["IpAddressPrefix"],
            n.subnet
        );
        assert_eq!(
            n.endpoint()["IpConfigurations"][0]["IpAddress"],
            "172.29.100.2"
        );
        assert_eq!(n.endpoint()["Routes"][0]["NextHop"], "172.29.100.1");
        for invalid in [
            "8.8.8.0/24",
            "172.29.100.1/24",
            "172.29.100.0/28",
            "0.0.0.0/0",
        ] {
            n.subnet = invalid.into();
            assert!(!n.valid());
        }
    }
    #[test]
    fn dedicated_network_and_endpoint() {
        let n = Network {
            network_id: "network".into(),
            endpoint_id: "endpoint".into(),
            name: "OpenVMLite-test".into(),
            internet: false,
            hns_nat: false,
            subnet: legacy_subnet(),
        };
        assert_eq!(n.settings()["Type"], "Internal");
        assert_eq!(
            n.settings()["Ipams"][0]["Subnets"][0]["IpAddressPrefix"],
            SUBNET
        );
        assert_eq!(n.endpoint()["HostComputeNetwork"], "network");
        assert_eq!(n.endpoint()["IpConfigurations"][0]["IpAddress"], GUEST);
    }
}
