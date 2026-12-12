//! Local WMI COM client. Calls providers directly, with typed VARIANT values.
use anyhow::{bail, Context, Result};
use std::{mem::ManuallyDrop, ptr};
use windows::{
    core::{BSTR, PCWSTR},
    Win32::System::{
        Com::*,
        Ole::{SafeArrayCreateVector, SafeArrayPutElement},
        Variant::*,
        Wmi::*,
    },
};

#[derive(Debug)]
pub(crate) struct ComFailure(pub u32);
impl std::fmt::Display for ComFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "COM HRESULT 0x{:08X}", self.0)
    }
}
impl std::error::Error for ComFailure {}
fn detach(e: windows::core::Error) -> ComFailure {
    ComFailure(e.code().0 as u32)
}

pub struct Apartment;
impl Apartment {
    pub fn new() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED)
                .ok()
                .map_err(detach)?
        };
        let apartment = Self;
        let result = unsafe {
            CoInitializeSecurity(
                None,
                -1,
                None,
                None,
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
                None,
            )
        };
        if let Err(e) = result {
            // Process-wide COM security may already have been initialized.
            if e.code().0 as u32 != 0x80010119 {
                return Err(detach(e)).context("CoInitializeSecurity");
            }
        }
        Ok(apartment)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub struct Variant(pub VARIANT);
impl Drop for Variant {
    fn drop(&mut self) {
        let _ = unsafe { VariantClear(&mut self.0) };
    }
}
impl Variant {
    fn with(vt: VARENUM, value: VARIANT_0_0_0) -> Self {
        Self(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt,
                    Anonymous: value,
                    ..Default::default()
                }),
            },
        })
    }
    pub fn text(s: &str) -> Self {
        Self::with(
            VT_BSTR,
            VARIANT_0_0_0 {
                bstrVal: ManuallyDrop::new(BSTR::from(s)),
            },
        )
    }
    pub fn boolean(value: bool) -> Self {
        Self::with(
            VT_BOOL,
            VARIANT_0_0_0 {
                boolVal: windows::Win32::Foundation::VARIANT_BOOL(if value { -1 } else { 0 }),
            },
        )
    }
    pub fn uint(value: u32) -> Self {
        // WMI represents CIM_UINT32 as VT_I4.
        Self::with(VT_I4, VARIANT_0_0_0 { lVal: value as i32 })
    }
    pub fn strings(s: &str, variant_elements: bool) -> Result<Self> {
        let element_type = if variant_elements {
            VT_VARIANT
        } else {
            VT_BSTR
        };
        let array = unsafe { SafeArrayCreateVector(element_type, 0, 1) };
        if array.is_null() {
            bail!("SafeArrayCreateVector failed");
        }
        let result = Self::with(
            VARENUM(VT_ARRAY.0 | element_type.0),
            VARIANT_0_0_0 { parray: array },
        );
        if variant_elements {
            let value = Self::text(s);
            unsafe { SafeArrayPutElement(array, &0, ptr::addr_of!(value.0).cast())? };
        } else {
            let b = BSTR::from(s);
            unsafe { SafeArrayPutElement(array, &0, b.as_ptr().cast())? };
        }
        Ok(result)
    }
    fn kind(&self) -> VARENUM {
        unsafe { self.0.Anonymous.Anonymous.vt }
    }
    fn value(&self) -> &VARIANT_0_0_0 {
        unsafe { &self.0.Anonymous.Anonymous.Anonymous }
    }
    pub fn string(&self) -> Result<String> {
        if self.kind() != VT_BSTR {
            bail!("Expected WMI string, found VARIANT type {}", self.kind().0);
        }
        Ok(unsafe { self.value().bstrVal.to_string() })
    }
    pub fn number(&self) -> Result<u32> {
        unsafe {
            match self.kind() {
                VT_I4 => Ok(self.value().lVal as u32),
                VT_UI4 => Ok(self.value().ulVal),
                VT_I2 => Ok(self.value().iVal as u32),
                VT_UI2 => Ok(self.value().uiVal as u32),
                _ => bail!("Expected WMI integer, found VARIANT type {}", self.kind().0),
            }
        }
    }
    pub fn bool(&self) -> Result<bool> {
        if self.kind() != VT_BOOL {
            bail!("Expected WMI boolean");
        }
        Ok(unsafe { self.value().boolVal.0 != 0 })
    }
}

pub fn property(obj: &IWbemClassObject, name: &str) -> Result<Variant> {
    let mut value = Variant(VARIANT::default());
    let name16: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { obj.Get(PCWSTR(name16.as_ptr()), 0, &mut value.0, None, None) }
        .with_context(|| format!("Read WMI property {name}"))?;
    Ok(value)
}
pub fn put(obj: &IWbemClassObject, name: &str, value: &Variant) -> Result<()> {
    let name16: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    unsafe { obj.Put(PCWSTR(name16.as_ptr()), 0, &value.0, 0) }
        .with_context(|| format!("Set WMI property {name}"))
}

pub struct Wmi {
    svc: IWbemServices,
    _apartment: Apartment,
}
impl Wmi {
    pub fn connect(namespace: &str) -> Result<Self> {
        let apartment = Apartment::new()?;
        let loc: IWbemLocator =
            unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
                .map_err(detach)?;
        let empty = BSTR::new();
        let svc = unsafe {
            loc.ConnectServer(
                &BSTR::from(namespace),
                &empty,
                &empty,
                &empty,
                128,
                &empty,
                None,
            )
        }
        .map_err(detach)
        .with_context(|| format!("Connect WMI {namespace}"))?;
        // RPC_C_AUTHN_WINNT=10, RPC_C_AUTHZ_NONE=0.
        unsafe {
            CoSetProxyBlanket(
                &svc,
                10,
                0,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_PKT_PRIVACY,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
        }
        .map_err(detach)?;
        Ok(Self {
            svc,
            _apartment: apartment,
        })
    }
    pub fn query(&self, query: &str) -> Result<Vec<IWbemClassObject>> {
        let e = unsafe {
            self.svc.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0),
                None,
            )
        }
        .map_err(detach)
        .with_context(|| format!("WMI query {query}"))?;
        let mut rows = Vec::new();
        loop {
            let mut item = [None];
            let mut count = 0;
            let hr = unsafe { e.Next(30000, &mut item, &mut count) };
            hr.ok().map_err(detach).with_context(|| {
                format!("WMI enumeration {query} (HRESULT 0x{:08X})", hr.0 as u32)
            })?;
            if hr.0 == WBEM_S_TIMEDOUT.0 {
                bail!("WMI query timed out: {query}");
            }
            if count == 0 {
                break;
            }
            rows.push(item[0].take().context("WMI returned missing object")?);
            if rows.len() > 65536 {
                bail!("Excessive WMI results");
            }
        }
        Ok(rows)
    }
    fn class(&self, name: &str) -> Result<IWbemClassObject> {
        let mut obj = None;
        unsafe {
            self.svc.GetObject(
                &BSTR::from(name),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                Some(&mut obj),
                None,
            )
        }?;
        obj.context("WMI class missing")
    }
    pub fn create(&self, class: &str, props: &[(&str, Variant)]) -> Result<()> {
        let instance = unsafe { self.class(class)?.SpawnInstance(0) }?;
        for (name, val) in props {
            put(&instance, name, val)?;
        }
        unsafe {
            self.svc.PutInstance(
                &instance,
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_CREATE_ONLY.0),
                None,
                None,
            )
        }
        .with_context(|| format!("Create WMI instance {class}"))
    }
    pub fn delete(&self, path: &str) -> Result<()> {
        unsafe {
            self.svc
                .DeleteInstance(&BSTR::from(path), WBEM_GENERIC_FLAG_TYPE(0), None, None)
        }
        .context("Delete owned WMI instance")
    }
    pub fn method(&self, class: &str, method: &str, props: &[(&str, Variant)]) -> Result<()> {
        let class_obj = self.class(class)?;
        let method16: Vec<u16> = method.encode_utf16().chain(Some(0)).collect();
        let mut input = None;
        let mut output_sig = None;
        unsafe { class_obj.GetMethod(PCWSTR(method16.as_ptr()), 0, &mut input, &mut output_sig) }?;
        let input = unsafe {
            input
                .context("Missing WMI method input signature")?
                .SpawnInstance(0)
        }?;
        for (name, val) in props {
            put(&input, name, val)?;
        }
        let mut output = None;
        unsafe {
            self.svc.ExecMethod(
                &BSTR::from(class),
                &BSTR::from(method),
                WBEM_GENERIC_FLAG_TYPE(0),
                None,
                &input,
                Some(&mut output),
                None,
            )
        }?;
        let status =
            property(&output.context("Missing WMI method output")?, "ReturnValue")?.number()?;
        if status != 0 {
            bail!("WMI {class}.{method} returned {status}");
        }
        Ok(())
    }
}

pub fn provider_load_failure(error: &anyhow::Error) -> bool {
    error.chain().any(|e| {
        e.downcast_ref::<ComFailure>()
            .is_some_and(|e| super::tolerated_nat_provider_error(e.0))
            || e.downcast_ref::<windows::core::Error>()
                .is_some_and(|e| super::tolerated_nat_provider_error(e.code().0 as u32))
    })
}

#[cfg(test)]
#[test]
fn local_wmi_query_and_variants() {
    let wmi = Wmi::connect(r"ROOT\CIMV2").unwrap();
    let rows = wmi
        .query("SELECT Caption FROM Win32_OperatingSystem")
        .unwrap();
    assert!(!property(&rows[0], "Caption")
        .unwrap()
        .string()
        .unwrap()
        .is_empty());
    assert_eq!(Variant::text("Việt Nam").string().unwrap(), "Việt Nam");
    assert!(Variant::boolean(true).bool().unwrap());
    assert_eq!(Variant::uint(42).number().unwrap(), 42);
    Variant::strings("test", true).unwrap();
    Variant::strings("test", false).unwrap();
}
