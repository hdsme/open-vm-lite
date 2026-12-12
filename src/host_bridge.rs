//! Native host preflight plus a bounded-command-line bridge for the remaining
//! Windows PowerShell networking, diagnostics and SMB operations.
#[cfg(windows)]
use anyhow::Context;
use anyhow::{bail, Result};
#[cfg(any(windows, test))]
use base64::{engine::general_purpose::STANDARD, Engine};

#[cfg(any(windows, test))]
const BOOTSTRAP: &str = r#"
$ErrorActionPreference = 'Stop'
$utf8 = [System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8
try {
    $payload = [Console]::In.ReadToEnd()
    $script = $utf8.GetString([Convert]::FromBase64String($payload))
    $global:LASTEXITCODE = 0
    & ([ScriptBlock]::Create($script))
    exit $LASTEXITCODE
} catch {
    [Console]::Error.WriteLine($_.Exception.Message)
    exit 1
}
"#;

// Windows PowerShell 5.1 requires UTF-16LE for -EncodedCommand. Only this
// constant bootstrap goes in argv; the potentially large script goes in stdin.
#[cfg(any(windows, test))]
fn encoded_bootstrap() -> String {
    STANDARD.encode(
        BOOTSTRAP
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
}

#[cfg(any(windows, test))]
fn script_payload(script: &str) -> String {
    // ASCII Base64 over the pipe avoids PowerShell 5.1 console codepage issues.
    STANDARD.encode(script.trim_start_matches('\u{feff}').as_bytes())
}

pub fn run(action: &str, vars: &[(&str, &str)]) -> Result<String> {
    #[cfg(windows)]
    {
        let output = run_script(include_str!("host.ps1"), action, vars)?;
        if !output.status.success() {
            bail!(
                "Host action {action} failed ({}): {} {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim(),
                String::from_utf8_lossy(&output.stdout).trim(),
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    }
    #[cfg(not(windows))]
    {
        let _ = (action, vars);
        bail!("HCS operations require Windows; this build is for CLI/unit testing only")
    }
}

#[cfg(windows)]
fn run_script(script: &str, action: &str, vars: &[(&str, &str)]) -> Result<std::process::Output> {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let payload = script_payload(script);
    let bootstrap = encoded_bootstrap();
    let exe = native::system_directory()?.join(r"WindowsPowerShell\v1.0\powershell.exe");
    let mut child = Command::new(&exe)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-EncodedCommand",
            &bootstrap,
        ])
        .envs(vars.iter().copied())
        .env("CS_ACTION", action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("launch Windows PowerShell at {}", exe.display()))?;
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        bail!("PowerShell stdin unavailable");
    };
    // Drain stdout/stderr while delivering the payload, even if startup fails
    // before the script reads its input. Dropping stdin signals EOF.
    let writer = std::thread::spawn(move || stdin.write_all(payload.as_bytes()));
    let output = child
        .wait_with_output()
        .context("wait for Windows PowerShell");
    let written = writer
        .join()
        .map_err(|_| anyhow::anyhow!("PowerShell stdin writer panicked"))?;
    let output = output?;
    if output.status.success() {
        written.context("send embedded PowerShell script")?;
    }
    // On a child error preserve the original exit status and stderr rather
    // than masking them with a secondary broken-pipe error.
    Ok(output)
}

#[cfg(any(windows, test))]
fn memory_preflight(guest_mb: u32, available_mb: u64) -> Result<()> {
    let required = u64::from(guest_mb) + 1152;
    if available_mb < required {
        bail!("Insufficient available host RAM: {available_mb} MiB available, {required} MiB required (guest RAM + 1152 MiB). Close applications first.");
    }
    Ok(())
}

#[cfg(windows)]
pub use native::preflight;

#[cfg(not(windows))]
pub fn preflight(_memory: u32) -> Result<()> {
    bail!("HCS preflight requires Windows")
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
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
                SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
            },
            SystemInformation::{
                GetSystemDirectoryW, GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW,
            },
        },
    };

    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;

    pub(super) fn system_directory() -> Result<PathBuf> {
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

    fn is_admin() -> Result<bool> {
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

    fn os_build() -> Result<u32> {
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

    fn available_mb() -> Result<u64> {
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

    fn service_running(name: &str) -> Result<bool> {
        let manager =
            unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(std::io::Error::last_os_error()).context("OpenSCManagerW");
        }
        let manager = ServiceHandle(manager);
        let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
        let service = unsafe { OpenServiceW(manager.0, wide.as_ptr(), SERVICE_QUERY_STATUS) };
        if service.is_null() {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("OpenServiceW({name})"));
        }
        let service = ServiceHandle(service);
        let mut status = SERVICE_STATUS::default();
        if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("QueryServiceStatus({name})"));
        }
        Ok(status.dwCurrentState == SERVICE_RUNNING)
    }

    // __cpuid required unsafe on the minimum supported Rust toolchain.
    #[allow(unused_unsafe)]
    pub fn preflight(memory: u32) -> Result<()> {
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
        if !service_running("vmcompute")? {
            bail!("Host Compute Service (vmcompute) is not running.");
        }
        memory_preflight(memory, available_mb()?)
    }

    #[cfg(test)]
    #[test]
    fn native_queries_do_not_need_a_hypervisor() {
        assert!(os_build().unwrap() >= 17763);
        assert!(system_directory().unwrap().is_dir());
        assert!(available_mb().unwrap() > 0);
        is_admin().unwrap();
        // A basic Windows service is always installed, even on CI.
        service_running("EventLog").unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_is_bounded_and_large_payload_roundtrips() {
        let bootstrap = encoded_bootstrap();
        assert!(bootstrap.len() < 2048, "bootstrap grew unexpectedly");
        let script = format!(
            "{}\n# {}",
            include_str!("host.ps1"),
            "Unicode: Việt Nam 🔧".repeat(4096)
        );
        assert!(script.encode_utf16().count() > 32767);
        let data = script_payload(&script);
        assert!(data.len() > 32767);
        assert_eq!(STANDARD.decode(data).unwrap(), script.as_bytes());
    }

    #[test]
    fn memory_reserve_unchanged() {
        assert!(memory_preflight(512, 1663).is_err());
        assert!(memory_preflight(512, 1664).is_ok());
        assert!(memory_preflight(1024, 2175).is_err());
        assert!(memory_preflight(1024, 2176).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn powershell_pipe_large_payload_and_exit_status() {
        let script = format!(
            "# {}\n[Console]::WriteLine($env:CS_TEST)\n[Console]::WriteLine('Việt Nam')\nexit 17",
            "x".repeat(65536)
        );
        let output = run_script(&script, "test", &[("CS_TEST", "argument value")]).unwrap();
        assert_eq!(output.status.code(), Some(17));
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .collect::<Vec<_>>(),
            ["argument value", "Việt Nam"]
        );
        let output = run_script("Write-Output 'ordinary success'", "test", &[]).unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            "ordinary success"
        );
        let output = run_script("throw 'expected test failure'", "test", &[]).unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("expected test failure"));
    }
}
