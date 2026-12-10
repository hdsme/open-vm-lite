use anyhow::{bail, Context, Result};
use std::path::Path;
pub(super) type VmAccess = unsafe extern "system" fn(*const u16, *const u16) -> i32;
#[cfg(test)]
type Hr = i32;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}
// HCS accepts the compute-system ID, not the internal Hyper-V RuntimeId.
pub(super) fn vm_access(action: VmAccess, stage: &str, id: &str, path: &Path) -> Result<()> {
    let name = wide(id);
    let path = wide(path.to_str().context("probe VHDX path is not Unicode")?);
    let hr = unsafe { action(name.as_ptr(), path.as_ptr()) };
    if hr < 0 {
        bail!("{stage} failed: HRESULT 0x{:08X}", hr as u32);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn read_wide(ptr: *const u16) -> String {
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    unsafe extern "system" fn mock_access(id: *const u16, path: *const u16) -> Hr {
        if read_wide(id) == "OpenVMLite-Probe-test"
            && read_wide(path) == r"C:\Temp\OpenVMLite-Probe-test\probe.vhdx"
        {
            0
        } else {
            0x80070005u32 as i32
        }
    }

    #[test]
    fn vm_access_passes_compute_id_and_disk_path() {
        let path = Path::new(r"C:\Temp\OpenVMLite-Probe-test\probe.vhdx");
        assert!(vm_access(
            mock_access,
            "HcsGrantVmAccess",
            "OpenVMLite-Probe-test",
            path
        )
        .is_ok());
    }

    #[test]
    fn vm_access_propagates_hresult() {
        let error = vm_access(
            mock_access,
            "HcsGrantVmAccess",
            "wrong-id",
            Path::new("probe.vhdx"),
        )
        .unwrap_err();
        assert!(error
            .to_string()
            .contains("HcsGrantVmAccess failed: HRESULT 0x80070005"));
    }
}
