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
type Open = unsafe extern "system" fn(*const u16, u32, *mut Handle) -> Hr;
type Create =
    unsafe extern "system" fn(*const u16, *const u16, Handle, *const c_void, *mut Handle) -> Hr;
type Wait = unsafe extern "system" fn(Handle, u32, *mut *mut u16) -> Hr;
type Action = unsafe extern "system" fn(Handle, Handle, *const u16) -> Hr;
use super::disk_acl::{vm_access, VmAccess};

const ALREADY_STOPPED: u32 = 0x80370110;
const NOT_FOUND: u32 = 0x8037010E;
const NOT_CAPABLE: u32 = 0x80070307;
const ENDPOINT_ATTACHED: u32 = 0x803B0014;

#[derive(Debug)]
struct HcsError {
    stage: String,
    phase: &'static str,
    hr: u32,
    document: String,
}
impl std::fmt::Display for HcsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = match self.hr {
            NOT_CAPABLE => "ERROR_NOT_CAPABLE (requested capability unavailable)",
            ENDPOINT_ATTACHED => "HCN_E_ENDPOINT_ALREADY_ATTACHED",
            ALREADY_STOPPED => "HCS_E_SYSTEM_ALREADY_STOPPED",
            NOT_FOUND => "HCS_E_SYSTEM_NOT_FOUND",
            _ => "HCS/Windows error",
        };
        write!(
            f,
            "{} {} failed: HRESULT 0x{:08X} ({reason})",
            self.stage, self.phase, self.hr
        )?;
        if !self.document.is_empty() {
            write!(f, "; {}", self.document)?;
        }
        Ok(())
    }
}
impl std::error::Error for HcsError {}
fn code(e: &anyhow::Error) -> Option<u32> {
    e.downcast_ref::<HcsError>().map(|e| e.hr)
}
fn stopped(e: &anyhow::Error) -> bool {
    matches!(code(e), Some(ALREADY_STOPPED | NOT_FOUND))
}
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
    open_system: Open,
    shutdown: Action,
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
            open_system: symbol!("HcsOpenComputeSystem", Open),
            shutdown: symbol!("HcsShutDownComputeSystem", Action),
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
            return Err(HcsError {
                stage: stage.into(),
                phase: "submission",
                hr: initial as u32,
                document: String::new(),
            }
            .into());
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
            return Err(HcsError {
                stage: stage.into(),
                phase: "completion",
                hr: result as u32,
                document: text,
            }
            .into());
        }
        Ok(serde_json::from_str(&text).unwrap_or({
            if text.is_empty() {
                Value::Null
            } else {
                Value::String(text)
            }
        }))
    }
    fn terminate_if_present(&self, system: &Guard<'_>) -> Result<()> {
        match self.call(system, "HcsTerminateComputeSystem", self.terminate, None) {
            Err(e) if stopped(&e) => Ok(()),
            result => result.map(|_| ()),
        }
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
    let hcn = super::network::check();
    Ok(
        json!({"computecore_loaded":true,"required_exports_present":true,"vm_disk_acl_exports_present":true,"hcn_exports_present":hcn.is_ok(),"hcn_error":hcn.err().map(|e|e.to_string()),"runtime_tested":false}),
    )
}
pub fn probe(memory: u32, image: Option<&Path>, start: bool, boot_timeout: u32) -> Result<()> {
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
        let mut config = super::schema(memory, disk.as_deref())?;
        let pipe = format!(r"\\.\pipe\{id}-COM1");
        if boot_timeout != 0 {
            super::console::configure(&mut config, &pipe);
        }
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
        let mut serial = Value::Null;
        if start {
            api.call(&system, "HcsStartComputeSystem", api.start, None)?;
            started = true;
            if boot_timeout != 0 {
                eprintln!("Observing guest COM1 for up to {boot_timeout} seconds...");
                serial = super::serial::capture(&pipe, boot_timeout);
            }
            let query = api.call(
                &system,
                "HcsGetComputeSystemProperties",
                api.properties,
                Some(r#"{"PropertyTypes":["Memory"]}"#),
            );
            // Always attempt explicit termination of our own disposable VM.
            api.terminate_if_present(&system)?;
            properties = query?;
        }
        Ok(
            json!({"probe_id":id,"created":true,"started":started,"disk_access_granted":granted,
            "guest_boot_verified":serial["guest_boot_verified"].as_bool().unwrap_or(false),"serial":serial,"properties":properties,"memory_mb":memory,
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

impl Api {
    fn open_owned(&self, id: &str) -> Result<Option<(Guard<'_>, Value)>> {
        let mut system = Guard {
            handle: ptr::null_mut(),
            close: &self.close_system,
        };
        let hr = unsafe { (self.open_system)(wide(id).as_ptr(), 0x1000_0000, &mut system.handle) };
        if hr as u32 == 0x8037010E {
            return Ok(None);
        }
        if hr < 0 {
            bail!("HcsOpenComputeSystem: HRESULT 0x{:08X}", hr as u32);
        }
        if system.handle.is_null() {
            bail!("HCS returned null VM handle");
        }
        let props = self.call(
            &system,
            "HcsGetComputeSystemProperties",
            self.properties,
            Some(r#"{"PropertyTypes":[]}"#),
        )?;
        if props["Owner"] != format!("OpenVMLite:{id}") || props["Id"].as_str() != Some(id) {
            bail!("Compute system ownership mismatch");
        }
        Ok(Some((system, props)))
    }
}
pub fn status_persistent(id: &str) -> Result<Value> {
    let api = Api::load()?;
    let opened = api.open_owned(id)?;
    Ok(match opened {
        Some((h, p)) if p["State"] == "Running" => api.call(
            &h,
            "HcsGetComputeSystemProperties",
            api.properties,
            Some(r#"{"PropertyTypes":["Memory"]}"#),
        )?,
        Some((_h, p)) => p,
        None => json!({"Id":id,"State":"Stopped"}),
    })
}
pub fn start_persistent(
    id: &str,
    memory: u32,
    disk: &Path,
    seed: &Path,
    network: Option<&super::network::Network>,
    options: super::StartOptions,
) -> Result<()> {
    let super::StartOptions {
        boot_timeout,
        foreground,
        serial,
    } = options;
    let api = Api::load()?;
    if let Some((_h, p)) = api.open_owned(id)? {
        if p["State"] == "Running" {
            return Ok(());
        }
        bail!(
            "Existing compute system is in state {}; use stop --force to release a failed VM",
            p["State"]
        );
    }
    let mut doc = super::persistent_schema(memory, disk, seed, id, network)?;
    super::configure_lifetime(&mut doc, foreground, serial);
    eprintln!(
        "Creating HCS VM: foreground={foreground}, serial={serial}, seed=ISO, nic={}",
        network.is_some()
    );
    let op = api.operation()?;
    let mut system = Guard {
        handle: ptr::null_mut(),
        close: &api.close_system,
    };
    let hr = unsafe {
        (api.create)(
            wide(id).as_ptr(),
            wide(&doc.to_string()).as_ptr(),
            op.handle,
            ptr::null(),
            &mut system.handle,
        )
    };
    let result = (|| -> Result<()> {
        api.complete(&op, "HcsCreateComputeSystem", hr)?;
        if system.handle.is_null() {
            bail!("HCS returned null VM handle");
        }
        for p in [disk, seed] {
            vm_access(api.grant_vm_access, "HcsGrantVmAccess", id, p)?;
        }
        api.call(&system, "HcsStartComputeSystem", api.start, None)?;
        Ok(())
    })();
    if let Err(e) = result {
        if !system.handle.is_null() {
            if let Err(clean) = api.terminate_if_present(&system) {
                eprintln!("VM cleanup error: {clean}; use stats to inspect");
            }
        }
        if code(&e) == Some(NOT_CAPABLE) {
            eprintln!("Run hcs-diagnose to isolate unsupported HCS configuration. If persistent_handle fails but combined_foreground passes, try start --foreground.");
        }
        return Err(e);
    }
    if foreground {
        eprintln!("VM started in foreground. Keep this terminal open; run shell or stop in a second Administrator terminal. Closing this process forcibly stops the VM.");
        if boot_timeout > 0 && serial {
            let log = super::serial::capture_live(&format!(r"\\.\pipe\{id}-COM1"), boot_timeout);
            if log["connected"] != true {
                eprintln!("Serial connection unavailable: {}", log["error"]);
            }
        }
        loop {
            match api.call(
                &system,
                "HcsGetComputeSystemProperties",
                api.properties,
                Some(r#"{"PropertyTypes":[]}"#),
            ) {
                Ok(p)
                    if p["State"] == "Running"
                        || p["State"] == "Stopping"
                        || p["State"] == "Paused" => {}
                Ok(p) => {
                    eprintln!("VM exited: {}", p["State"]);
                    break;
                }
                Err(e) if stopped(&e) => break,
                Err(e) => return Err(e.context(
                    "Foreground VM monitoring failed; closing the last handle may terminate the VM",
                )),
            }
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    } else {
        drop(system);
        if boot_timeout > 0 && serial {
            // A missing diagnostic console must not turn a successful start into a failure.
            if let Err(e) = console_persistent(id, boot_timeout) {
                eprintln!("VM started; serial log unavailable: {e}");
            }
        }
    }
    Ok(())
}
pub fn stop_persistent(id: &str, force: bool) -> Result<()> {
    let api = Api::load()?;
    let Some((system, p)) = api.open_owned(id)? else {
        return Ok(());
    };
    if p["State"] == "Stopped" {
        return Ok(());
    }
    if force {
        api.terminate_if_present(&system)?;
    } else {
        match api.call(&system, "HcsShutDownComputeSystem", api.shutdown, None) {
            Err(e) if stopped(&e) => (),
            result => {
                result.context("Graceful shutdown failed; try Linux sudo poweroff, or stop --force (risk of data loss)")?;
            }
        }
    }
    Ok(())
}
pub fn console_persistent(id: &str, seconds: u32) -> Result<()> {
    let p = status_persistent(id)?;
    if p["State"] != "Running" {
        bail!("VM is not Running; use start --no-wait");
    }
    let pipe = format!(r"\\.\pipe\{id}-COM1");
    let v = super::serial::capture_live(&pipe, seconds);
    eprintln!(
        "\nSerial evidence: kernel={}, userspace={}, panic={}, bytes={}",
        v["linux_kernel_seen"], v["userspace_seen"], v["kernel_panic_seen"], v["bytes_read"]
    );
    if !v["connected"].as_bool().unwrap_or(false) {
        bail!("Could not connect to serial console: {}", v["error"]);
    }
    Ok(())
}

// Use Windows system RNG; no password argument, no insecure fixed default.
#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(algorithm: Handle, buffer: *mut u8, len: u32, flags: u32) -> i32;
}
pub fn rescue_password() -> Result<String> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let mut random = [0u8; 24];
    let status =
        unsafe { BCryptGenRandom(ptr::null_mut(), random.as_mut_ptr(), random.len() as u32, 2) };
    if status < 0 {
        bail!("BCryptGenRandom failed: 0x{:08X}", status as u32);
    }
    Ok(URL_SAFE_NO_PAD.encode(random))
}
pub fn interactive_persistent(id: &str) -> Result<()> {
    if status_persistent(id)?["State"] != "Running" {
        bail!("VM not running")
    }
    super::serial::interactive(&format!(r"\\.\pipe\{id}-COM1"))
}

pub fn diagnose_create(
    memory: u32,
    source: &Path,
    network: Option<&super::network::Network>,
) -> Result<Value> {
    let api = Api::load()?;
    // Keep a temporary copy under the original ACL-restricted state directory.
    let temp = source
        .parent()
        .context("Missing sandbox directory")?
        .join(super::network::new_id()?);
    fs::create_dir(&temp)?;
    let result = (|| -> Result<Value> {
        let disk = temp.join("diagnose.vhdx");
        let seed = temp.join("diagnose.iso");
        fs::copy(source, &disk).context("Copy sandbox disk for create-only diagnostics")?;
        fs::write(
            &seed,
            crate::seed::build(
                "#cloud-config\n",
                "instance-id: diagnostic\n",
                "version: 2\nethernets: {}\n",
            )?,
        )?;
        let profiles =
            super::diagnostic_profiles(memory, &disk, &seed, "OpenVMLite-Diagnostic", network)?;
        let mut reports = Vec::new();
        for (name, mut doc) in profiles {
            let id = super::network::new_id()?;
            doc["Owner"] = format!("OpenVMLite:{id}").into();
            if doc["VirtualMachine"]["Devices"].get("ComPorts").is_some() {
                super::console::configure(&mut doc, &format!(r"\\.\pipe\{id}-COM1"));
            }
            let op = api.operation()?;
            // Never attach the real sandbox endpoint to a diagnostic VM.
            let diagnostic_endpoint = if doc["VirtualMachine"]["Devices"]
                .get("NetworkAdapters")
                .is_some()
            {
                let n = super::network::fresh_endpoint(
                    network.context("NIC profile requires network")?,
                )?;
                eprintln!("Diagnostic endpoint: {}", n.endpoint_id);
                super::network::ensure(&n)?;
                doc["VirtualMachine"]["Devices"]["NetworkAdapters"] = json!({n.endpoint_id.clone():{"EndpointId":n.endpoint_id,"MacAddress":super::network::MAC}});
                Some(n)
            } else {
                None
            };
            eprintln!("Testing HCS create-only profile: {name}");
            let mut system = Guard {
                handle: ptr::null_mut(),
                close: &api.close_system,
            };
            let hr = unsafe {
                (api.create)(
                    wide(&id).as_ptr(),
                    wide(&doc.to_string()).as_ptr(),
                    op.handle,
                    ptr::null(),
                    &mut system.handle,
                )
            };
            let created = api.complete(&op, "HcsCreateComputeSystem", hr);
            let cleanup = if system.handle.is_null() {
                Ok(())
            } else {
                api.terminate_if_present(&system)
            };
            drop(system);
            drop(op);
            let error = created.as_ref().err();
            reports.push(json!({"profile":name,"id":id,"endpoint_id":diagnostic_endpoint.as_ref().map(|n|&n.endpoint_id),"created":created.is_ok(),
                "hresult":error.and_then(code).map(|x|format!("0x{x:08X}")),
                "error":error.map(|e|e.to_string()),
                "cleanup_error":cleanup.as_ref().err().map(|e|e.to_string())}));
            if cleanup.is_err() {
                bail!(
                    "Diagnostic VM cleanup failed for {id}; stop testing. Partial results: {}",
                    json!(reports)
                );
            }
            // No guest is started; verify that no compute system survived the closed handles.
            if api.open_owned(&id)?.is_some() {
                bail!("Diagnostic compute system {id} still exists; stop testing. Partial results: {}",json!(reports));
            }
            if let Some(n) = diagnostic_endpoint {
                super::network::remove_endpoint(&n).with_context(|| {
                    format!(
                        "Diagnostic endpoint {} cleanup failed; partial results: {}",
                        n.endpoint_id,
                        json!(reports)
                    )
                })?;
            }
        }
        Ok(
            json!({"create_only":true,"guest_started":false,"network_profile_included":network.is_some(),"profiles":reports}),
        )
    })();
    if result.is_ok() {
        if let Err(e) = fs::remove_dir_all(&temp) {
            eprintln!("Diagnostic files retained at {}: {e}", temp.display());
        }
    } else {
        eprintln!(
            "Diagnostic files retained for safe inspection at {}",
            temp.display()
        );
    }
    result
}
