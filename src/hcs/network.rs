//! Dedicated HCN network settings (schema 2.0, no shared WSL/Docker switch).
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const SUBNET: &str = "192.168.230.0/24";
pub const HOST: &str = "192.168.230.1";
pub const GUEST: &str = "192.168.230.2";
pub const MAC: &str = "00-15-5D-7A-23-02";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Network {
    pub network_id: String,
    pub endpoint_id: String,
    pub name: String,
    pub internet: bool,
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
    r#"{"SchemaVersion":{"Major":2,"Minor":0}}"#
}

// HCN owns the management port; Windows may truncate or rename its adapter.
#[cfg(any(windows, test))]
fn management_interface(v: &Value, n: &Network) -> anyhow::Result<Option<String>> {
    use anyhow::{bail, Context};
    let id = v["ID"].as_str().unwrap_or("").trim_matches(['{', '}']);
    if !id.eq_ignore_ascii_case(&n.network_id)
        || v["Name"] != n.name
        || v["Owner"] != n.name
        || v["Type"] != "Internal"
    {
        bail!("HCN management adapter: network ownership mismatch");
    }
    let Some(allocators) = v
        .pointer("/Health/Extra/Resources/Allocators")
        .and_then(Value::as_array)
    else {
        return Ok(None);
    };
    let mut ids = Vec::new();
    for a in allocators {
        if a["ManagementPort"] != true || a["Tag"] != "Host Vnic" {
            continue;
        }
        let guid = a["InterfaceGuid"]
            .as_str()
            .context("HCN management port lacks InterfaceGuid")?
            .trim_matches(['{', '}']);
        if !valid_guid(guid) {
            bail!("Invalid HCN management interface GUID: {guid}");
        }
        let normalized = guid.to_ascii_lowercase();
        if !ids.contains(&normalized) {
            ids.push(normalized);
        }
    }
    match ids.len() {
        0 => Ok(None),
        1 => Ok(ids.pop()),
        _ => bail!("Multiple HCN management interfaces; refusing ambiguous adapter selection"),
    }
}

impl Network {
    pub fn valid(&self) -> bool {
        valid_guid(&self.network_id)
            && valid_guid(&self.endpoint_id)
            && self.network_id != self.endpoint_id
            && self.name == format!("OpenVMLite-{}", &self.network_id[..8])
    }
    pub fn settings(&self) -> Value {
        json!({"Name":self.name,"Owner":self.name,"SchemaVersion":{"Major":2,"Minor":0},"Type":"Internal",
            "Ipams":[{"Type":"Static","Subnets":[{"IpAddressPrefix":SUBNET,
                "Routes":[{"NextHop":HOST,"DestinationPrefix":"0.0.0.0/0"}]}]}]})
    }

    pub fn endpoint(&self) -> Value {
        json!({"Name":format!("{}-endpoint",self.name),"Owner":self.name,"SchemaVersion":{"Major":2,"Minor":0},
            "HostComputeNetwork":self.network_id,"MacAddress":MAC,
            "IpConfigurations":[{"IpAddress":GUEST,"PrefixLength":24}],
            "Routes":[{"NextHop":HOST,"DestinationPrefix":"0.0.0.0/0"}]})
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
            let props = take(props);
            result("HcnQuery", hr, e)?;
            Ok(serde_json::from_str(&props)?)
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
    pub fn new_network(internet: bool) -> Result<Network> {
        let network_id = Guid::random()?.text();
        let endpoint_id = Guid::random()?.text();
        let name = format!("OpenVMLite-{}", &network_id[..8]);
        Ok(Network {
            network_id,
            endpoint_id,
            name,
            internet,
        })
    }
    pub fn new_id() -> Result<String> {
        Ok(format!("OpenVMLite-{}", Guid::random()?.text()))
    }
    pub fn exists(n: &Network) -> Result<bool> {
        let a = Api::load()?;
        match a.open(&Guid::parse(&n.network_id)?, false)? {
            Some(h) => {
                a.verify(&h, &n.name, false, &n.network_id)?;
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
        a.verify(&net, &n.name, false, &n.network_id)?;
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
            a.verify(&h, &n.name, false, &n.network_id)?;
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
        // The management port can appear asynchronously after creation.
        for _ in 0..40 {
            let v = a.query(&h, false)?;
            if let Some(guid) = management_interface(&v, n)? {
                return Ok(Some(guid));
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        bail!(
            "HCN network {} exists but has no verified management interface; run network-info",
            n.name
        )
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
        Ok(json!({"expected":n,"network":network,"endpoint":endpoint}))
    }
    pub fn check() -> Result<()> {
        let _ = Api::load()?;
        Ok(())
    }
}
#[cfg(windows)]
pub use windows::{
    check, ensure, exists, fresh_endpoint, host_interface, inspect, new_id, new_network, remove,
    remove_endpoint,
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
        };
        let v = json!({"ID":NID,"Name":n.name,"Owner":n.name,"Type":"Internal","Health":{"Extra":{"Resources":{"Allocators":[
            {"ManagementPort":true,"Tag":"Host Vnic","NicFriendlyName":"OpenVMLite-abcd",
             "InterfaceGuid":"FF4873BB-2079-469A-B200-6B23BF8D0905"},
            {"ManagementPort":false,"Tag":"Guest Vnic","InterfaceGuid":"faa0c1ae-a47c-4ade-bbb3-9c489df14182"}
        ]}}}});
        (n, v)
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
    fn dedicated_network_and_endpoint() {
        let n = Network {
            network_id: "network".into(),
            endpoint_id: "endpoint".into(),
            name: "OpenVMLite-test".into(),
            internet: false,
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
