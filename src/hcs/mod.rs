//! Experimental HCS v2.1 probe. Does not use Hyper-V PowerShell or WSL.
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;

#[cfg(any(windows, test))]
mod disk_acl;
#[cfg(windows)]
mod native;

pub fn schema(memory: u32, image: Option<&Path>) -> Result<Value> {
    if !(256..=1024).contains(&memory) {
        bail!("HCS probe memory must be 256–1024 MiB");
    }
    let mut vm = json!({
        "SchemaVersion": {"Major": 2, "Minor": 1},
        "Owner": "OpenVMLite-Probe",
        "ShouldTerminateOnLastHandleClosed": true,
        "VirtualMachine": {
            "Chipset": {"Uefi": {}},
            "ComputeTopology": {
                "Memory": {"Backing": "Physical", "SizeInMB": memory},
                "Processor": {"Count": 1}
            }
        }
    });
    if let Some(image) = image {
        if !image
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("vhdx"))
        {
            bail!("HCS image must be a VHDX");
        }
        let path = image
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("image path is not Unicode"))?;
        vm["VirtualMachine"]["Chipset"]["Uefi"]["BootThis"] = json!({
            "DevicePath": "Primary disk", "DiskNumber": 0, "DeviceType": "ScsiDrive"
        });
        vm["VirtualMachine"]["Devices"] = json!({
            "Scsi": {"Primary disk": {"Attachments": {"0": {"Type": "VirtualDisk", "Path": path}}}}
        });
    }
    Ok(vm)
}

pub fn probe(memory: u32, image: Option<&Path>, start: bool, schema_only: bool) -> Result<()> {
    let config = schema(memory, image)?;
    if start && image.is_none() {
        bail!("--start requires --image");
    }
    if schema_only {
        println!("{}", serde_json::to_string_pretty(&config)?);
        return Ok(());
    }
    #[cfg(windows)]
    {
        crate::host("hcs_preflight", &[("CS_MEMORY", &memory.to_string())])?;
        native::probe(memory, image, start)
    }
    #[cfg(not(windows))]
    {
        bail!("HCS runtime requires Windows; use --schema-only for offline validation");
    }
}

pub fn check() -> Result<Value> {
    #[cfg(windows)]
    {
        native::check()
    }
    #[cfg(not(windows))]
    {
        bail!("HCS requires Windows");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_schema_is_legacy_and_ephemeral() {
        let v = schema(256, None).unwrap();
        assert_eq!(v["SchemaVersion"], json!({"Major": 2, "Minor": 1}));
        assert_eq!(v["ShouldTerminateOnLastHandleClosed"], true);
        assert_eq!(
            v["VirtualMachine"]["ComputeTopology"]["Processor"]["Count"],
            1
        );
        assert_eq!(
            v["VirtualMachine"]["ComputeTopology"]["Memory"]["SizeInMB"],
            256
        );
        assert!(v["VirtualMachine"].get("Devices").is_none());
    }
    #[test]
    fn disk_schema_has_matching_uefi_scsi_device() {
        let p = Path::new(r"C:\My Guest\debian12.vhdx");
        let v = schema(512, Some(p)).unwrap();
        assert_eq!(
            v["VirtualMachine"]["Chipset"]["Uefi"]["BootThis"]["DevicePath"],
            "Primary disk"
        );
        assert_eq!(
            v["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["0"]["Path"],
            p.to_str().unwrap()
        );
        assert!(v["VirtualMachine"]["Devices"]
            .get("NetworkAdapters")
            .is_none());
    }
    #[test]
    fn invalid_probe_inputs() {
        assert!(schema(128, None).is_err());
        assert!(schema(2048, None).is_err());
        assert!(schema(256, Some(Path::new("x.iso"))).is_err());
        assert!(probe(256, None, true, true).is_err());
    }
}
