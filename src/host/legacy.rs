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

pub fn networks() -> Result<Vec<Value>> {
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
    let text = if response.is_null() {
        String::new()
    } else {
        let len = unsafe { (0..).take_while(|&i| *response.add(i) != 0).count() };
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(response, len) });
        unsafe { CoTaskMemFree(response.cast::<c_void>()) };
        text
    };
    if hr < 0 {
        bail!("HNSCall GET networks HRESULT 0x{:08X}: {text}", hr as u32);
    }
    super::decode_legacy_networks(&text)
}

pub fn owned_network(n: &Network) -> Result<Value> {
    Ok(super::select_legacy_network(n, networks()?, false)?.unwrap_or(Value::Null))
}
