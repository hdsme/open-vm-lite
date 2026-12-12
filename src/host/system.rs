//! Native Windows host system information and preflight.
#[cfg(windows)]
use anyhow::Context;
use anyhow::{bail, Result};
#[cfg(any(windows, test))]
fn memory_preflight(guest_mb: u32, available_mb: u64) -> Result<()> {
    let required = u64::from(guest_mb) + 1152;
    if available_mb < required {
        bail!("Insufficient available host RAM: {available_mb} MiB available, {required} MiB required (guest RAM + 1152 MiB). Close applications first.");
    }
    Ok(())
}

#[cfg(windows)]
pub use native::{preflight, preflight_deferred, prepare_runtime};

#[cfg(not(windows))]
pub fn prepare_runtime(_: bool) -> Result<()> {
    bail!("HCS runtime requires Windows")
}

#[cfg(not(windows))]
pub fn preflight_deferred(_memory: u32) -> Result<()> {
    bail!("HCS preflight requires Windows")
}

#[cfg(any(windows, test))]
fn deferred_preflight(guest: u32, available: u64, commit: u64) -> Result<()> {
    // Budget boot working set, not the full maximum, while still checking
    // that Windows can commit the configured cap. Never disable host reserve.
    memory_preflight(guest.min(512), available)?;
    if commit < u64::from(guest) + 1152 {
        bail!("Insufficient available Windows commit capacity for {guest} MiB maximum plus 1152 MiB host reserve; enable a system-managed pagefile or close applications.");
    }
    Ok(())
}

#[cfg(windows)]
mod native {
    use super::*;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr::null_mut};
    use windows_sys::Win32::{
        Security::{
            CheckTokenMembership, CreateWellKnownSid, WinBuiltinAdministratorsSid,
            SECURITY_MAX_SID_SIZE,
        },
        System::{
            Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                StartServiceW, SC_HANDLE, SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS,
                SERVICE_RUNNING, SERVICE_START, SERVICE_START_PENDING, SERVICE_STATUS,
                SERVICE_STOPPED,
            },
            SystemInformation::{
                GetSystemDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
            },
        },
    };

    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;

    pub(crate) fn system_directory() -> Result<PathBuf> {
        let mut buf = vec![0u16; 260];
        loop {
            let n = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
            if n == 0 {
                return Err(std::io::Error::last_os_error()).context("GetSystemDirectoryW");
            }
            if n < buf.len() {
                return Ok(PathBuf::from(OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    pub(crate) fn is_admin() -> Result<bool> {
        // DWORD-aligned storage for the well-known Administrators SID.
        let mut sid = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
        let mut size = SECURITY_MAX_SID_SIZE;
        let mut member = 0;
        let sid_ptr = sid.as_mut_ptr().cast();
        if unsafe {
            CreateWellKnownSid(WinBuiltinAdministratorsSid, null_mut(), sid_ptr, &mut size)
        } == 0
        {
            return Err(std::io::Error::last_os_error()).context("CreateWellKnownSid");
        }
        if unsafe { CheckTokenMembership(null_mut(), sid_ptr, &mut member) } == 0 {
            return Err(std::io::Error::last_os_error()).context("CheckTokenMembership");
        }
        Ok(member != 0)
    }

    pub(crate) fn os_build() -> Result<u32> {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        let status = unsafe { RtlGetVersion(&mut version) };
        if status < 0 {
            bail!("RtlGetVersion failed: NTSTATUS 0x{:08X}", status as u32);
        }
        Ok(version.dwBuildNumber)
    }

    pub(crate) fn available_mb() -> Result<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return Err(std::io::Error::last_os_error()).context("GlobalMemoryStatusEx");
        }
        Ok(status.ullAvailPhys / (1024 * 1024))
    }

    struct ServiceHandle(SC_HANDLE);
    impl Drop for ServiceHandle {
        fn drop(&mut self) {
            unsafe {
                CloseServiceHandle(self.0);
            }
        }
    }

    pub(crate) fn service_status(name: &str) -> Result<Option<u32>> {
        let manager =
            unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(std::io::Error::last_os_error()).context("OpenSCManagerW");
        }
        let manager = ServiceHandle(manager);
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let service = unsafe { OpenServiceW(manager.0, wide.as_ptr(), SERVICE_QUERY_STATUS) };
        if service.is_null() {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(1060) {
                return Ok(None);
            }
            return Err(error).with_context(|| format!("OpenServiceW({name})"));
        }
        let service = ServiceHandle(service);
        let mut status = SERVICE_STATUS::default();
        if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("QueryServiceStatus({name})"));
        }
        Ok(Some(status.dwCurrentState))
    }

    // __cpuid required unsafe on the minimum supported Rust toolchain.
    #[allow(unused_unsafe)]
    fn check_platform() -> Result<()> {
        if !is_admin()? {
            bail!("Run as Administrator for HCS VM creation.");
        }
        if !cfg!(target_arch = "x86_64") || os_build()? < 17763 {
            bail!("Requires Windows x64 build 17763 or later.");
        }
        #[cfg(target_arch = "x86_64")]
        if unsafe { std::arch::x86_64::__cpuid(1) }.ecx & (1 << 31) == 0 {
            bail!("Windows hypervisor is not active.");
        }
        Ok(())
    }
    fn preflight_system() -> Result<()> {
        check_platform()?;
        if service_status("vmcompute")? != Some(SERVICE_RUNNING) {
            bail!("Host Compute Service (vmcompute) is not running.");
        }
        Ok(())
    }
    fn ensure_service(name: &str) -> Result<()> {
        let status = service_status(name)?.with_context(|| {
            format!(
                "Service {name} is missing; enable VirtualMachinePlatform with deploy.ps1 first"
            )
        })?;
        if status == SERVICE_RUNNING {
            return Ok(());
        }
        if status == SERVICE_STOPPED {
            let manager = unsafe { OpenSCManagerW(null_mut(), null_mut(), SC_MANAGER_CONNECT) };
            if manager.is_null() {
                return Err(std::io::Error::last_os_error()).context("OpenSCManagerW");
            }
            let manager = ServiceHandle(manager);
            let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let service = unsafe {
                OpenServiceW(
                    manager.0,
                    wide.as_ptr(),
                    SERVICE_START | SERVICE_QUERY_STATUS,
                )
            };
            if service.is_null() {
                return Err(std::io::Error::last_os_error())
                    .with_context(|| format!("Open service {name} for start"));
            }
            let service = ServiceHandle(service);
            if unsafe { StartServiceW(service.0, 0, std::ptr::null()) } == 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(1056) {
                    return Err(error).with_context(|| format!("Start service {name}"));
                }
            }
        } else if status != SERVICE_START_PENDING {
            bail!("Service {name} is in state {status}; resolve it before retrying");
        }
        for _ in 0..60 {
            if service_status(name)? == Some(SERVICE_RUNNING) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        bail!("Service {name} did not reach Running")
    }

    /// Native run only starts existing services; no changes to boot policy,
    /// service startup configuration or Windows optional features.
    pub fn prepare_runtime(network: bool) -> Result<()> {
        check_platform().context("Prepare Windows once with deploy.ps1 or enable-host.ps1 if VMP/hypervisor is not active")?;
        if network {
            ensure_service("hns")?;
        }
        ensure_service("vmcompute")
    }
    pub fn preflight(memory: u32) -> Result<()> {
        preflight_system()?;
        memory_preflight(memory, available_mb()?)
    }
    pub fn preflight_deferred(memory: u32) -> Result<()> {
        preflight_system()?;
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return Err(std::io::Error::last_os_error()).context("GlobalMemoryStatusEx");
        }
        deferred_preflight(
            memory,
            status.ullAvailPhys / 1048576,
            status.ullAvailPageFile / 1048576,
        )
    }

    #[cfg(test)]
    #[test]
    fn native_queries_do_not_need_a_hypervisor() {
        assert!(os_build().unwrap() >= 17763);
        assert!(system_directory().unwrap().is_dir());
        assert!(available_mb().unwrap() > 0);
        is_admin().unwrap();
        // A basic Windows service is always installed, even on CI.
        assert!(service_status("EventLog").unwrap().is_some());
    }
}

#[cfg(windows)]
pub(crate) use native::{available_mb, is_admin, os_build, service_status, system_directory};

#[cfg(test)]
#[test]
fn memory_reserve_unchanged() {
    assert!(memory_preflight(512, 1663).is_err());
    assert!(memory_preflight(512, 1664).is_ok());
    assert!(memory_preflight(1024, 2175).is_err());
    assert!(memory_preflight(1024, 2176).is_ok());
    assert!(deferred_preflight(1024, 1664, 2176).is_ok());
    assert!(deferred_preflight(1024, 1663, 2176).is_err());
    assert!(deferred_preflight(1024, 1664, 2175).is_err());
}
