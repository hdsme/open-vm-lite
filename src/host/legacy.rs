//! Read-only legacy HNS metadata via vmcompute.dll HNSCall, as used by hcsshim.
//! Undocumented ABI: dynamically resolve and fail closed if unavailable.
use crate::hcs::network::Network;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::{ffi::c_void, ptr};
use windows_sys::Win32::Foundation::FreeLibrary;
use windows_sys::Win32::System::{
    Com::CoTaskMemFree,
    LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
};
struct Library(windows_sys::Win32::Foundation::HMODULE);
impl Drop for Library {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { FreeLibrary(self.0) };
        }
    }
}
type HnsCall = unsafe extern "system" fn(*const u16, *const u16, *const u16, *mut *mut u16) -> i32;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn networks_native() -> Result<Vec<Value>> {
    let library = Library(unsafe {
        LoadLibraryExW(
            wide("vmcompute.dll").as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    });
    if library.0.is_null() {
        return Err(std::io::Error::last_os_error()).context("Load vmcompute.dll");
    }
    let symbol = unsafe { GetProcAddress(library.0, c"HNSCall".as_ptr().cast()) }
        .context("Legacy HNSCall unavailable")?;
    let call: HnsCall = unsafe { std::mem::transmute(symbol) };
    let mut response = ptr::null_mut();
    let hr = unsafe {
        call(
            wide("GET").as_ptr(),
            wide("/networks/").as_ptr(),
            wide("").as_ptr(),
            &mut response,
        )
    };
    // On failure the out pointer is not a successful HNS response. Do not
    // dereference it; this short-lived worker will release process resources.
    if hr < 0 {
        bail!("HNSCall GET networks HRESULT 0x{:08X}", hr as u32);
    }
    let text = if response.is_null() {
        String::new()
    } else {
        let len = unsafe {
            (0..8 * 1024 * 1024)
                .take_while(|&i| *response.add(i) != 0)
                .count()
        };
        if len == 8 * 1024 * 1024 {
            bail!("Legacy HNS response exceeds size limit");
        }
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(response, len) });
        unsafe { CoTaskMemFree(response.cast::<c_void>()) };
        text
    };
    super::decode_legacy_networks(&text)
}

/// Hidden worker is invoked only in a separate process. If a legacy
/// DLL crashes, the parent receives a normal error with the NTSTATUS.
pub(crate) fn worker() -> Result<()> {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX
    unsafe {
        SetErrorMode(0x0001 | 0x0002);
    }

    eprintln!("Legacy HNS worker: calling read-only HNSCall GET /networks/");
    let rows = networks_native()?;
    eprintln!("Legacy HNS worker: query complete");
    println!("{}", serde_json::to_string(&rows)?);
    Ok(())
}

pub fn networks() -> Result<Vec<Value>> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut child = Command::new(std::env::current_exe()?)
        .arg("internal-hns-query")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .context("Start isolated legacy HNS query")?;
    let stdout = child.stdout.take().context("Missing worker stdout")?;
    let reader = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        stdout.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                other.context("Wait for legacy HNS worker")?;
                bail!("Legacy HNS query timed out; no foreign resources changed");
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("Legacy HNS worker output reader failed"))??;
    if !status.success() {
        let code = status.code().unwrap_or(-1) as u32;
        bail!("Isolated legacy HNS query failed (0x{code:08X}); HCN metadata required. Main CLI remains safe.");
    }
    if bytes.len() > LIMIT {
        bail!("Legacy HNS worker output exceeds size limit");
    }
    let rows: Vec<Value> =
        serde_json::from_slice(&bytes).context("Decode isolated legacy HNS response")?;
    Ok(rows)
}

pub fn owned_network(n: &Network) -> Result<Value> {
    Ok(super::select_legacy_network(n, networks()?, false)?.unwrap_or(Value::Null))
}
