//! Native host orchestration. Windows providers are called through COM, never
//! through PowerShell; HNS and IP management use Windows APIs directly.
use super::wmi::{self, property, Apartment, Variant, Wmi};
use super::{ip, legacy, system, validate_nats, validate_share, Nat};
use crate::hcs::network::Network;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::PathBuf;
use windows::{
    core::BSTR,
    Win32::{
        Foundation::VARIANT_TRUE,
        NetworkManagement::WindowsFirewall::*,
        System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER},
    },
};

fn admin() -> Result<()> {
    if !system::is_admin()? {
        bail!("Run as Administrator for host networking.");
    }
    Ok(())
}

fn valid_network(n: &Network) -> Result<()> {
    if !n.valid() {
        bail!("Invalid managed network identity");
    }
    Ok(())
}

fn executable_exists(name: &str) -> bool {
    system::system_directory().is_ok_and(|p| p.join("OpenSSH").join(name).is_file())
        || std::env::var_os("PATH")
            .is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(name).is_file()))
}

fn service_text(name: &str) -> Result<String> {
    Ok(match system::service_status(name)? {
        Some(1) => "Stopped",
        Some(2) => "StartPending",
        Some(3) => "StopPending",
        Some(4) => "Running",
        Some(5) => "ContinuePending",
        Some(6) => "PausePending",
        Some(7) => "Paused",
        Some(_) => "Unknown",
        None => "",
    }
    .into())
}

pub fn doctor() -> Result<String> {
    let wmi = Wmi::connect(r"ROOT\CIMV2")?;
    let os = wmi.query("SELECT Caption, OSArchitecture FROM Win32_OperatingSystem")?;
    let os = os.first().context("Missing Windows OS information")?;
    let cpu=wmi.query("SELECT Name, NumberOfLogicalProcessors, VirtualizationFirmwareEnabled, SecondLevelAddressTranslationExtensions FROM Win32_Processor")?;
    let cpu = cpu.first().context("Missing CPU information")?;
    let computer = wmi.query("SELECT HypervisorPresent FROM Win32_ComputerSystem")?;
    let hypervisor = property(
        computer.first().context("Missing computer information")?,
        "HypervisorPresent",
    )?
    .bool()?;
    let sys = system::system_directory()?;
    let hyperv_module = sys.join(r"WindowsPowerShell\v1.0\Modules\Hyper-V");
    Ok(json!({
        "edition": property(os,"Caption")?.string()?,
        "build":system::os_build()?,
        "architecture":property(os,"OSArchitecture")?.string()?,
        "cpu":property(cpu,"Name")?.string()?,
        "logical_processors":property(cpu,"NumberOfLogicalProcessors")?.number()?,
        "virtualization":if hypervisor { None } else { property(cpu,"VirtualizationFirmwareEnabled").and_then(|v|v.bool()).ok() },
        "slat":if hypervisor { None } else { property(cpu,"SecondLevelAddressTranslationExtensions").and_then(|v|v.bool()).ok() },
        "hypervisor":hypervisor,
        "available_mb":system::available_mb()?,
        "hyperv_cmdlets":hyperv_module.is_dir(),
        "vmms":service_text("vmms")?,
        "administrator":system::is_admin()?,
        "hcs_dll":sys.join("ComputeCore.dll").is_file(),
        "vmcompute":service_text("vmcompute")?,
        "hns":service_text("hns")?,
        "ssh":executable_exists("ssh.exe"),
        "ssh_keygen":executable_exists("ssh-keygen.exe"),
        "host_runtime":"native",
    }).to_string())
}

pub fn ssh_preflight() -> Result<()> {
    admin()?;
    for name in ["ssh.exe", "ssh-keygen.exe"] {
        if !executable_exists(name) {
            bail!("Missing {name}; enable Windows OpenSSH Client.");
        }
    }
    Ok(())
}

fn read_nats(wmi: &Wmi) -> Result<Vec<Nat>> {
    wmi.query("SELECT * FROM MSFT_NetNat")?
        .iter()
        .map(|row| {
            Ok(Nat {
                name: property(row, "Name")?.string()?,
                prefix: property(row, "InternalIPInterfaceAddressPrefix")?.string()?,
                path: property(row, "__RELPATH")?.string()?,
            })
        })
        .collect()
}
fn nat_session() -> Result<Wmi> {
    Wmi::connect(r"ROOT\StandardCimv2")
}

#[derive(serde::Serialize, serde::Deserialize)]
struct NatInventory {
    instances: Option<Vec<Nat>>,
    provider_load_failure: bool,
    error: Option<String>,
}
pub(crate) fn nat_worker() -> Result<()> {
    super::worker::disable_error_dialogs();
    eprintln!("[WinNAT] Query MSFT_NetNat");
    let inventory = match (|| -> Result<Vec<Nat>> {
        let wmi = nat_session()?;
        // Flatten provider errors before apartment shutdown.
        read_nats(&wmi).map_err(|e| {
            if wmi::provider_load_failure(&e) {
                anyhow::Error::new(wmi::ComFailure(0x80041013))
            } else {
                anyhow::anyhow!("{e:#}")
            }
        })
    })() {
        Ok(rows) => NatInventory {
            instances: Some(rows),
            provider_load_failure: false,
            error: None,
        },
        Err(e) => NatInventory {
            instances: None,
            provider_load_failure: wmi::provider_load_failure(&e),
            error: Some(format!("{e:#}")),
        },
    };
    println!("{}", serde_json::to_string(&inventory)?);
    Ok(())
}

fn nat_inventory() -> Result<Vec<Nat>> {
    // Cache only the exact known provider failure for the current CLI process;
    // successful results are always refreshed to detect foreign NAT changes.
    use std::sync::atomic::{AtomicBool, Ordering};
    static UNAVAILABLE: AtomicBool = AtomicBool::new(false);
    if UNAVAILABLE.load(Ordering::Relaxed) {
        return Err(wmi::ComFailure(0x80041013).into());
    }
    let response: NatInventory =
        super::worker::query("internal-nat-query", "WinNAT inventory", 45)?;
    match response {
        NatInventory {
            instances: Some(rows),
            provider_load_failure: false,
            error: None,
        } => Ok(rows),
        NatInventory {
            instances: None,
            provider_load_failure: true,
            ..
        } => {
            UNAVAILABLE.store(true, Ordering::Relaxed);
            Err(wmi::ComFailure(0x80041013).into())
        }
        other => bail!(
            "WinNAT inventory failed: {}",
            other
                .error
                .unwrap_or_else(|| "invalid worker response".into())
        ),
    }
}

/// Read-only inventory; provider failures remain distinguishable from an empty list.
pub fn network_diagnostics() -> Result<Value> {
    admin()?;
    let hcn = match crate::hcs::network::all_networks() {
        Ok(rows) => json!({"available":true,"networks":rows}),
        Err(e) => json!({"available":false,"error":format!("{e:#}")}),
    };
    let nat = match nat_inventory() {
        Ok(rows) => {
            json!({"available":true,"instances":rows.iter().map(|n|json!({"name":n.name,"prefix":n.prefix})).collect::<Vec<_>>()})
        }
        Err(e) => {
            json!({"available":false,"error":format!("{e:#}"),"provider_load_failure":wmi::provider_load_failure(&e)})
        }
    };
    Ok(
        json!({"hcn":hcn,"winnat":nat,"note":"Read-only; stop/down a conflicting sandbox using its original state home. No network resources changed."}),
    )
}

fn check_hns_nat(n: &Network) -> Result<()> {
    // Never invoke the undocumented HNSCall in the main process. HCN v2 is
    // available on build 17763 and can identify foreign NAT/ICS networks.
    let owned = super::select_hcn_nat(n, &crate::hcs::network::all_networks()?)?;
    let result = nat_inventory();
    let nats = match result {
        Ok(nats) => nats,
        Err(e) if wmi::provider_load_failure(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    if !nats.is_empty() && owned.is_none() {
        bail!("Foreign or unverifiable standalone NAT configuration; stop/down the owning sandbox before retrying");
    }
    // Only the optional NAT-name correlation for a verified existing network
    // needs legacy metadata. It runs in an isolated, read-only worker.
    let legacy_name = if nats.iter().any(|nat| nat.name != n.name) {
        match owned.as_ref().and_then(|row| row["NatName"].as_str()) {
            Some(name) => Some(name.to_owned()),
            None => legacy::owned_network(n)?["NatName"]
                .as_str()
                .map(str::to_owned),
        }
    } else {
        None
    };
    validate_nats(n, &nats, legacy_name.as_deref())?;
    Ok(())
}

fn check_winnat(n: &Network, create: bool) -> Result<()> {
    let nats=nat_inventory().map_err(|e| {
        if wmi::provider_load_failure(&e) {
            e.context("NetNat CIM provider unavailable (0x80041013). Use init --offline or explicitly test --hns-nat")
        } else {e}
    })?;
    if validate_nats(n, &nats, None)?.is_none() && create {
        let wmi = nat_session()?;
        // Use create-only WMI instance semantics; never update or replace an existing NAT.
        // Provider-specific creation still requires Windows runtime validation.
        wmi.create(
            "MSFT_NetNat",
            &[
                ("Name", Variant::text(&n.name)),
                ("InternalIPInterfaceAddressPrefix", Variant::text(&n.subnet)),
            ],
        )?;
        let created = nat_inventory()?;
        if validate_nats(n, &created, None)?.is_none() {
            bail!("WinNAT creation did not produce the expected instance");
        }
    }
    Ok(())
}

/// Pick a subnet once, before writing the seed or generating SSH keys.
pub fn allocate_network(n: &mut Network, allow_fallback: bool) -> Result<()> {
    admin()?;
    ssh_preflight()?;
    if system::service_status("hns")? != Some(4) {
        bail!("Host Network Service is not running.");
    }
    let mut occupied: Vec<_> = ip::occupied_prefixes()?
        .into_iter()
        .map(|(addr, bits, _)| (addr, bits))
        .collect();
    let networks = crate::hcs::network::all_networks()?;
    occupied.extend(super::network_prefixes(&networks)?);
    // Include standalone NAT prefixes even when the corresponding NIC is down.
    if n.internet {
        let result = nat_inventory();
        match result {
            Ok(nats) => {
                for nat in nats {
                    if let Some(prefix) = super::parse_prefix(&nat.prefix)? {
                        occupied.push(prefix);
                    }
                }
            }
            Err(e) if wmi::provider_load_failure(&e) && (n.hns_nat || allow_fallback) => {
                if !n.hns_nat {
                    eprintln!("NetNat provider unavailable (0x80041013); trying experimental HNS NAT. Standalone NATs cannot be enumerated.");
                    n.hns_nat = true;
                }
            }
            Err(e) => return Err(e).context("Enumerate standalone NAT before allocating subnet"),
        }
    }
    let seed = u32::from_str_radix(&n.network_id[..8], 16)?;
    n.subnet = super::choose_subnet(&occupied, seed)?;
    eprintln!("[Network] Validate allocated subnet {}", n.subnet);
    network_preflight(n, "")?;
    eprintln!(
        "Selected {}: host {}, guest {}, backend {}",
        n.subnet,
        n.host_ip(),
        n.guest_ip(),
        if n.hns_nat {
            "HNS NAT"
        } else if n.internet {
            "WinNAT"
        } else {
            "private offline"
        }
    );
    Ok(())
}

pub fn network_preflight(n: &Network, guid: &str) -> Result<()> {
    valid_network(n)?;
    ssh_preflight()?;
    if system::service_status("hns")? != Some(4) {
        bail!("Host Network Service is not running.");
    }
    let adapter = if guid.is_empty() {
        None
    } else {
        Some(ip::adapter(guid)?)
    };
    ip::assert_routes(n, adapter.as_ref())?;
    super::assert_network_prefixes(n, &crate::hcs::network::all_networks()?)?;
    if n.internet {
        if n.hns_nat {
            check_hns_nat(n)?;
        } else {
            check_winnat(n, false)?;
        }
    }
    Ok(())
}

pub fn network_host(n: &Network, guid: &str) -> Result<()> {
    valid_network(n)?;
    admin()?;
    let adapter = ip::adapter(guid)?;
    ip::assert_routes(n, Some(&adapter))?;
    super::assert_network_prefixes(n, &crate::hcs::network::all_networks()?)?;
    if n.hns_nat {
        check_hns_nat(n)?;
    }
    if n.internet && !n.hns_nat {
        check_winnat(n, false)?;
    }
    ip::ensure_gateway(&adapter, n)?;
    if n.internet && !n.hns_nat {
        check_winnat(n, true)?;
    }
    Ok(())
}

pub fn network_cleanup(n: &Network) -> Result<()> {
    valid_network(n)?;
    admin()?;
    if !n.internet || n.hns_nat {
        return Ok(());
    }
    let nats = nat_inventory()?;
    let owned: Vec<_> = nats.iter().filter(|v| v.name == n.name).collect();
    if owned.len() > 1 || owned.first().is_some_and(|v| v.prefix != n.subnet) {
        bail!("Managed NAT prefix or identity mismatch; refusing deletion");
    }
    if let Some(nat) = owned.first() {
        super::assert_network_prefixes(n, &crate::hcs::network::all_networks()?)?;
        crate::hcs::network::exists(n)?;
        nat_session()?.delete(&nat.path)?;
    }
    Ok(())
}

fn share_query(
    wmi: &Wmi,
    name: &str,
) -> Result<Vec<windows::Win32::System::Wmi::IWbemClassObject>> {
    // name is validated ASCII before entering the query.
    wmi.query(&format!("SELECT * FROM MSFT_SmbShare WHERE Name='{name}'"))
}
fn fw_rules() -> Result<INetFwRules> {
    let policy: INetFwPolicy2 =
        unsafe { CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER) }?;
    Ok(unsafe { policy.Rules() }?)
}
fn rule_exists(rules: &INetFwRules, name: &str) -> Result<bool> {
    match unsafe { rules.Item(&BSTR::from(name)) } {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.code().0 as u32, 0x80070002 | 0x80070490) => Ok(false),
        Err(e) => Err(e).context("Check existing firewall rule"),
    }
}
fn add_rule(rules: &INetFwRules, name: &str, alias: &str, n: &Network) -> Result<()> {
    if rule_exists(rules, name)? {
        bail!("Firewall rule already exists; refusing overwrite");
    }
    let rule: INetFwRule = unsafe { CoCreateInstance(&NetFwRule, None, CLSCTX_INPROC_SERVER) }?;
    let interfaces = Variant::strings(alias, true)?;
    unsafe {
        rule.SetName(&BSTR::from(name))?;
        rule.SetDescription(&BSTR::from("Open VM Lite managed SMB session"))?;
        rule.SetProtocol(6)?;
        rule.SetLocalPorts(&BSTR::from("445"))?;
        rule.SetLocalAddresses(&BSTR::from(n.host_ip().to_string().as_str()))?;
        rule.SetRemoteAddresses(&BSTR::from(n.guest_ip().to_string().as_str()))?;
        rule.SetInterfaces(&interfaces.0)?;
        rule.SetProfiles(NET_FW_PROFILE2_ALL.0)?;
        rule.SetDirection(NET_FW_RULE_DIR_IN)?;
        rule.SetAction(NET_FW_ACTION_ALLOW)?;
        rule.SetEnabled(VARIANT_TRUE)?;
        rules.Add(&rule)?;
    }
    Ok(())
}
fn remove_share(wmi: &Wmi, name: &str) -> Result<()> {
    let shares = share_query(wmi, name)?;
    if shares.len() > 1 {
        bail!("Ambiguous SMB share; refusing deletion");
    }
    if let Some(row) = shares.first() {
        if property(row, "Name")?.string()? != name {
            bail!("SMB share identity mismatch");
        }
        wmi.delete(&property(row, "__RELPATH")?.string()?)?;
    }
    Ok(())
}

pub fn share(
    n: &Network,
    guid: &str,
    name: &str,
    account: &str,
    path: &str,
    readonly: bool,
) -> Result<()> {
    validate_share(n, name)?;
    admin()?;
    if account.is_empty()
        || account.contains(['\r', '\n', ',', '\0'])
        || !PathBuf::from(path).is_dir()
    {
        bail!("Invalid share account or source path");
    }
    let adapter = ip::adapter(guid)?;
    let wmi = Wmi::connect(r"ROOT\Microsoft\Windows\Smb")?;
    if !share_query(&wmi, name)?.is_empty() {
        bail!("Share already exists; unmount it first");
    }
    let _apartment = Apartment::new()?;
    let rules = fw_rules()?;
    if rule_exists(&rules, name)? {
        bail!("Firewall rule already exists");
    }
    // Create the encrypted share atomically with only the requested access
    // list, not a temporary unencrypted or Everyone-accessible share.
    wmi.method(
        "MSFT_SmbShare",
        "CreateShare",
        &[
            ("Name", Variant::text(name)),
            ("Path", Variant::text(path)),
            (
                "Description",
                Variant::text("Open VM Lite managed SMB session"),
            ),
            ("CachingMode", Variant::uint(0)),
            ("EncryptData", Variant::boolean(true)),
            (
                if readonly {
                    "ReadAccess"
                } else {
                    "ChangeAccess"
                },
                Variant::strings(account, false)?,
            ),
        ],
    )?;
    let setup = (|| -> Result<()> {
        let shares = share_query(&wmi, name)?;
        if shares.len() != 1
            || !property(&shares[0], "EncryptData")?.bool()?
            || property(&shares[0], "CachingMode")?.number()? != 0
        {
            bail!("SMB encryption/caching verification failed");
        }
        add_rule(&rules, name, &adapter.alias, n)
    })();
    if let Err(e) = setup {
        if let Err(cleanup) = remove_share(&wmi, name) {
            return Err(e).context(format!("SMB rollback failed: {cleanup}"));
        }
        return Err(e);
    }
    Ok(())
}

pub fn unshare(n: &Network, name: &str) -> Result<()> {
    validate_share(n, name)?;
    admin()?;
    let wmi = Wmi::connect(r"ROOT\Microsoft\Windows\Smb")?;
    remove_share(&wmi, name)?;
    let _apartment = Apartment::new()?;
    let rules = fw_rules()?;
    if rule_exists(&rules, name)? {
        unsafe { rules.Remove(&BSTR::from(name)) }?;
    }
    Ok(())
}
