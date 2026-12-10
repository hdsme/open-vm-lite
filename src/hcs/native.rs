//! Minimal dynamically loaded HCS API. No new system-DLL load-time dependency.
//! Signatures match ComputeCore.h (Windows 10 1809).
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    ffi::{c_char, c_void},
    fs,
    path::Path,
    ptr,
    time::{SystemTime, UNIX_EPOCH},
};

type Handle = *mut c_void;
type Hr = i32;
type Callback = Option<unsafe extern "system" fn(Handle, *mut c_void)>;
type CreateOp = unsafe extern "system" fn(*mut c_void, Callback) -> Handle;
type Close = unsafe extern "system" fn(Handle);
type Create =
    unsafe extern "system" fn(*const u16, *const u16, Handle, *const c_void, *mut Handle) -> Hr;
type Wait = unsafe extern "system" fn(Handle, u32, *mut *mut u16) -> Hr;
type Action = unsafe extern "system" fn(Handle, Handle, *const u16) -> Hr;
use super::disk_acl::{vm_access, VmAccess};

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
    fn GetProcAddress(module: Handle, name: *const c_char) -> *mut c_void;
    fn FreeLibrary(module: Handle) -> i32;
    fn LocalFree(memory: Handle) -> Handle;
}
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
struct Library(Handle);
impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
struct Api {
    _library: Library,
    create_op: CreateOp,
    close_op: Close,
    create: Create,
    close_system: Close,
    wait: Wait,
    start: Action,
    properties: Action,
    terminate: Action,
    grant_vm_access: VmAccess,
    revoke_vm_access: VmAccess,
}
impl Api {
    fn load() -> Result<Self> {
        // LOAD_LIBRARY_SEARCH_SYSTEM32; never resolve ComputeCore from cwd.
        let dll = wide("ComputeCore.dll");
        let lib = Library(unsafe { LoadLibraryExW(dll.as_ptr(), ptr::null_mut(), 0x800) });
        if lib.0.is_null() {
            std::mem::forget(lib);
            return Err(std::io::Error::last_os_error())
                .context("Cannot load ComputeCore.dll from System32");
        }
        macro_rules! symbol {
            ($name:literal, $ty:ty) => {{
                let raw = unsafe { GetProcAddress(lib.0, concat!($name, "\0").as_ptr().cast()) };
                if raw.is_null() {
                    bail!("Missing HCS export {}", $name);
                }
                // Every destination type is a concrete ComputeCore function signature.
                unsafe { std::mem::transmute::<*mut c_void, $ty>(raw) }
            }};
        }
        Ok(Self {
            create_op: symbol!("HcsCreateOperation", CreateOp),
            close_op: symbol!("HcsCloseOperation", Close),
            create: symbol!("HcsCreateComputeSystem", Create),
            close_system: symbol!("HcsCloseComputeSystem", Close),
            wait: symbol!("HcsWaitForOperationResult", Wait),
            start: symbol!("HcsStartComputeSystem", Action),
            properties: symbol!("HcsGetComputeSystemProperties", Action),
            terminate: symbol!("HcsTerminateComputeSystem", Action),
            grant_vm_access: symbol!("HcsGrantVmAccess", VmAccess),
            revoke_vm_access: symbol!("HcsRevokeVmAccess", VmAccess),
            _library: lib,
        })
    }
    fn operation(&self) -> Result<Guard<'_>> {
        let h = unsafe { (self.create_op)(ptr::null_mut(), None) };
        if h.is_null() {
            bail!("HcsCreateOperation returned null");
        }
        Ok(Guard {
            handle: h,
            close: &self.close_op,
        })
    }
    fn complete(&self, op: &Guard<'_>, stage: &str, initial: Hr) -> Result<Value> {
        if initial < 0 {
            bail!(
                "{stage} submission failed: HRESULT 0x{:08X}",
                initial as u32
            );
        }
        let mut document = ptr::null_mut();
        let result = unsafe { (self.wait)(op.handle, 60_000, &mut document) };
        let text = if document.is_null() {
            String::new()
        } else {
            let mut n = 0;
            unsafe {
                while *document.add(n) != 0 {
                    n += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(document, n));
                LocalFree(document.cast());
                text
            }
        };
        if result < 0 {
            bail!(
                "{stage} completion failed: HRESULT 0x{:08X}; {text}",
                result as u32
            );
        }
        Ok(serde_json::from_str(&text).unwrap_or({
            if text.is_empty() {
                Value::Null
            } else {
                Value::String(text)
            }
        }))
    }
    fn call(
        &self,
        system: &Guard<'_>,
        stage: &str,
        action: Action,
        query: Option<&str>,
    ) -> Result<Value> {
        let op = self.operation()?;
        let query = query.map(wide);
        let hr = unsafe {
            action(
                system.handle,
                op.handle,
                query.as_ref().map_or(ptr::null(), |q| q.as_ptr()),
            )
        };
        self.complete(&op, stage, hr)
    }
}
struct Guard<'a> {
    handle: Handle,
    close: &'a Close,
}
impl Drop for Guard<'_> {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.close)(self.handle);
            }
        }
    }
}
pub fn check() -> Result<Value> {
    let _api = Api::load()?;
    Ok(
        json!({"computecore_loaded":true,"required_exports_present":true,"vm_disk_acl_exports_present":true,"runtime_tested":false}),
    )
}
pub fn probe(memory: u32, image: Option<&Path>, start: bool) -> Result<()> {
    let api = Api::load()?;
    let id = format!(
        "OpenVMLite-Probe-{}-{}",
        std::process::id(),
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
    );
    // Use a uniquely named, disposable copy, never attach the original VHDX.
    let temp = std::env::temp_dir().join(&id);
    let disk = if let Some(image) = image {
        if !image.is_file() {
            bail!("VHDX not found: {}", image.display());
        }
        fs::create_dir(&temp)?;
        let path = temp.join("probe.vhdx");
        if let Err(e) = fs::copy(image, &path) {
            let _ = fs::remove_dir_all(&temp);
            return Err(e).context("copy probe VHDX");
        }
        Some(path)
    } else {
        None
    };
    let mut granted = false;
    let result = (|| -> Result<Value> {
        let config = super::schema(memory, disk.as_deref())?;
        let config = wide(&serde_json::to_string(&config)?);
        let name = wide(&id);
        let op = api.operation()?;
        let mut system = Guard {
            handle: ptr::null_mut(),
            close: &api.close_system,
        };
        let hr = unsafe {
            (api.create)(
                name.as_ptr(),
                config.as_ptr(),
                op.handle,
                ptr::null(),
                &mut system.handle,
            )
        };
        api.complete(&op, "HcsCreateComputeSystem", hr)?;
        if system.handle.is_null() {
            bail!("HCS returned a null VM handle");
        }
        // Grant the VM-specific identity access to the disposable disk, not to
        // the original image or its containing directory.
        if let Some(path) = disk.as_deref() {
            vm_access(api.grant_vm_access, "HcsGrantVmAccess", &id, path)?;
            granted = true;
        }
        let mut started = false;
        let mut properties = Value::Null;
        if start {
            api.call(&system, "HcsStartComputeSystem", api.start, None)?;
            started = true;
            let query = api.call(
                &system,
                "HcsGetComputeSystemProperties",
                api.properties,
                Some(r#"{"PropertyTypes":["Memory"]}"#),
            );
            // Always attempt explicit termination of our own disposable VM.
            api.call(&system, "HcsTerminateComputeSystem", api.terminate, None)?;
            properties = query?;
        }
        Ok(
            json!({"probe_id":id,"created":true,"started":started,"disk_access_granted":granted,
            "guest_boot_verified":false,"properties":properties,"memory_mb":memory,
            "image_attached":disk.is_some(),"cleanup":"last handle closed"}),
        )
    })();
    // The system and operation guards have closed before deleting the disposable image.
    if let Some(path) = disk.as_deref() {
        if granted {
            if let Err(error) = vm_access(api.revoke_vm_access, "HcsRevokeVmAccess", &id, path) {
                eprintln!("Probe disk ACL revocation: {error}; attempting deletion");
            }
        }
        if let Err(error) = fs::remove_dir_all(&temp) {
            eprintln!("Probe files remain at {}: {error}", temp.display());
        }
    }
    println!("{}", serde_json::to_string_pretty(&result?)?);
    Ok(())
}
