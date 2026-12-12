//! Experimental HCS v2.1 probe. Does not use Hyper-V PowerShell or WSL.
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::Path;

mod console;
#[cfg(any(windows, test))]
mod disk_acl;
#[cfg(windows)]
mod native;
pub mod network;
#[cfg(windows)]
mod serial;
use console::configure as configure_console_schema;

pub fn schema(memory: u32, image: Option<&Path>) -> Result<Value> {
    if !(256..=2048).contains(&memory) {
        bail!("HCS memory must be 256–2048 MiB");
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

/// Pagefile-backed, demand-committed guest RAM with a fixed guest-visible cap.
fn deferred_memory(memory: u32) -> Value {
    json!({"SizeInMB":memory,"AllowOvercommit":true,"EnableDeferredCommit":true})
}

pub fn persistent_schema(
    memory: u32,
    disk: &Path,
    seed: &Path,
    id: &str,
    network: Option<&network::Network>,
) -> Result<Value> {
    let mut v = schema(memory, Some(disk))?;
    v["VirtualMachine"]["ComputeTopology"]["Memory"] = deferred_memory(memory);
    v["Owner"] = format!("OpenVMLite:{id}").into();
    v["ShouldTerminateOnLastHandleClosed"] = false.into();
    v["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["1"] = json!({"Type":"Iso","Path":seed.to_str().ok_or_else(||anyhow::anyhow!("seed path is not Unicode"))?,"ReadOnly":true});
    if let Some(network) = network {
        v["VirtualMachine"]["Devices"]["NetworkAdapters"][&network.endpoint_id] =
            json!({"EndpointId":network.endpoint_id,"MacAddress":network::MAC});
    }
    // Use the processor configuration already proven on this VMP host.
    // Optional CPU scheduling controls are not required to boot a one-vCPU VM.
    console::configure(&mut v, &format!(r"\\.\pipe\{id}-COM1"));
    Ok(v)
}

#[cfg(windows)]
pub(crate) struct StartOptions {
    pub boot_timeout: u32,
    pub foreground: bool,
    pub serial: bool,
}

#[cfg(any(windows, test))]
pub(super) fn configure_lifetime(v: &mut Value, foreground: bool, serial: bool) {
    v["ShouldTerminateOnLastHandleClosed"] = foreground.into();
    if !serial {
        v["VirtualMachine"]["Chipset"]["Uefi"]
            .as_object_mut()
            .unwrap()
            .remove("Console");
        v["VirtualMachine"]["Devices"]
            .as_object_mut()
            .unwrap()
            .remove("ComPorts");
    }
}

#[cfg(any(windows, test))]
pub(super) fn diagnostic_profiles(
    memory: u32,
    disk: &Path,
    seed: &Path,
    id: &str,
    net: Option<&network::Network>,
) -> Result<Vec<(&'static str, Value)>> {
    let base = schema(memory, Some(disk))?;
    let mut profiles = vec![("baseline", base.clone())];
    let mut deferred = base.clone();
    deferred["VirtualMachine"]["ComputeTopology"]["Memory"] = deferred_memory(memory);
    profiles.push(("deferred_memory", deferred));
    let mut serial = base.clone();
    console::configure(&mut serial, &format!(r"\\.\pipe\{id}-COM1"));
    profiles.push(("serial", serial));
    let mut iso = base.clone();
    iso["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["1"] = json!({"Type":"Iso","Path":seed.to_str().ok_or_else(||anyhow::anyhow!("seed path is not Unicode"))?,"ReadOnly":true});
    profiles.push(("seed_iso", iso));
    if let Some(n) = net {
        let mut nic = base.clone();
        nic["VirtualMachine"]["Devices"]["NetworkAdapters"][&n.endpoint_id] =
            json!({"EndpointId":n.endpoint_id,"MacAddress":network::MAC});
        profiles.push(("network_adapter", nic));
    }
    let mut cpu = base.clone();
    cpu["VirtualMachine"]["ComputeTopology"]["Processor"] =
        json!({"Count":1,"Limit":70000,"Weight":50,"ExposeVirtualizationExtensions":false});
    profiles.push(("legacy_cpu_scheduling", cpu));
    let mut combined = persistent_schema(memory, disk, seed, id, net)?;
    configure_lifetime(&mut combined, true, true);
    profiles.push(("combined_foreground", combined.clone()));
    configure_lifetime(&mut combined, true, false);
    profiles.push(("combined_foreground_no_serial", combined.clone()));
    // Test the full persistent configuration, not only persistence on baseline.
    let mut persistent_combined = persistent_schema(memory, disk, seed, id, net)?;
    configure_lifetime(&mut persistent_combined, false, true);
    profiles.push(("combined_persistent", persistent_combined));
    // Test persistence last: a host that supports it may retain a Created system.
    let mut persistent = base;
    persistent["ShouldTerminateOnLastHandleClosed"] = false.into();
    profiles.push(("persistent_handle", persistent));
    Ok(profiles)
}

#[cfg(windows)]
pub use native::{
    console_persistent, diagnose_create, interactive_persistent, rescue_password, start_persistent,
    status_persistent, stop_persistent,
};

pub fn schema_example(console_only: bool) -> Result<Value> {
    let n = network::Network {
        network_id: "11111111-1111-4111-8111-111111111111".into(),
        endpoint_id: "22222222-2222-4222-8222-222222222222".into(),
        name: "OpenVMLite-example".into(),
        internet: false,
        hns_nat: false,
        subnet: crate::hcs::network::legacy_subnet(),
    };
    Ok(
        json!({"vm":persistent_schema(512,Path::new("linux.vhdx"),Path::new("seed.iso"),"OpenVMLite-example",(!console_only).then_some(&n))?,
        "network":(!console_only).then(||n.settings()),"endpoint":(!console_only).then(||n.endpoint())}),
    )
}

pub fn probe(
    memory: u32,
    image: Option<&Path>,
    start: bool,
    schema_only: bool,
    boot_timeout: u32,
) -> Result<()> {
    let config = schema(memory, image)?;
    if boot_timeout != 0 && (!(5..=300).contains(&boot_timeout) || !start || image.is_none()) {
        bail!("--boot-timeout must be 5–300 seconds and requires --start and --image");
    }
    if start && image.is_none() {
        bail!("--start requires --image");
    }
    if schema_only {
        let mut config = config;
        if boot_timeout != 0 {
            configure_console_schema(&mut config, r"\\.\pipe\OpenVMLite-Probe-schema");
        }
        println!("{}", serde_json::to_string_pretty(&config)?);
        return Ok(());
    }
    #[cfg(windows)]
    {
        crate::host::preflight(memory)?;
        native::probe(memory, image, start, boot_timeout)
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
    fn persistent_memory_is_demand_committed_with_requested_cap() {
        let v = persistent_schema(
            1024,
            Path::new("linux.vhdx"),
            Path::new("seed.iso"),
            "test",
            None,
        )
        .unwrap();
        let memory = &v["VirtualMachine"]["ComputeTopology"]["Memory"];
        assert_eq!(memory["SizeInMB"], 1024);
        assert_eq!(memory["AllowOvercommit"], true);
        assert_eq!(memory["EnableDeferredCommit"], true);
        assert!(memory.get("Backing").is_none());
        assert_eq!(
            schema(256, None).unwrap()["VirtualMachine"]["ComputeTopology"]["Memory"]["Backing"],
            "Physical"
        );
    }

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
    fn persistent_schema_has_iso_nic_and_no_handle_termination() {
        let v = schema_example(false).unwrap();
        assert_eq!(v["vm"]["ShouldTerminateOnLastHandleClosed"], false);
        assert_eq!(
            v["vm"]["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["1"]
                ["Type"],
            "Iso"
        );
        assert_eq!(
            v["vm"]["VirtualMachine"]["Devices"]["NetworkAdapters"]
                ["22222222-2222-4222-8222-222222222222"]["EndpointId"],
            "22222222-2222-4222-8222-222222222222"
        );
    }
    #[test]
    fn console_only_has_seed_and_no_nic() {
        let v = schema_example(true).unwrap();
        assert!(v["network"].is_null());
        assert!(v["vm"]["VirtualMachine"]["Devices"]
            .get("NetworkAdapters")
            .is_none());
        assert_eq!(
            v["vm"]["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["1"]
                ["Type"],
            "Iso"
        );
    }
    #[test]
    fn compatibility_defaults_and_diagnostics() {
        let v = schema_example(false).unwrap();
        assert_eq!(
            v["vm"]["VirtualMachine"]["ComputeTopology"]["Processor"],
            json!({"Count":1})
        );
        let profiles = diagnostic_profiles(
            512,
            Path::new("test.vhdx"),
            Path::new("seed.iso"),
            "test",
            None,
        )
        .unwrap();
        assert_eq!(profiles[0].0, "baseline");
        assert_eq!(profiles.last().unwrap().0, "persistent_handle");
        assert_eq!(
            profiles.last().unwrap().1["ShouldTerminateOnLastHandleClosed"],
            false
        );
        assert!(profiles
            .iter()
            .filter(|(name, _)| *name != "persistent_handle" && *name != "combined_persistent")
            .all(|(_, v)| v["ShouldTerminateOnLastHandleClosed"] == true));
        let mut vm = v["vm"].clone();
        configure_lifetime(&mut vm, true, false);
        assert_eq!(vm["ShouldTerminateOnLastHandleClosed"], true);
        assert!(vm["VirtualMachine"]["Devices"].get("ComPorts").is_none());
        assert!(vm["VirtualMachine"]["Devices"]
            .get("NetworkAdapters")
            .is_some());
    }
    #[test]
    fn invalid_probe_inputs() {
        assert!(schema(128, None).is_err());
        assert!(schema(2049, None).is_err());
        assert!(schema(256, Some(Path::new("x.iso"))).is_err());
        assert!(probe(256, None, true, true, 0).is_err());
        assert!(probe(256, Some(Path::new("x.vhdx")), false, true, 30).is_err());
        assert!(probe(256, Some(Path::new("x.vhdx")), true, true, 301).is_err());
    }
}
