//! Persistent HCS lifecycle orchestration. No application service/daemon.
use crate::{hcs, host, State};
use anyhow::{bail, Result};
use serde_json::Value;
use std::path::Path;

pub fn identity(internet: bool) -> Result<(String, hcs::network::Network)> {
    #[cfg(windows)]
    {
        Ok((
            hcs::network::new_id()?,
            hcs::network::new_network(internet)?,
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = internet;
        bail!("HCS runtime requires Windows")
    }
}
pub fn adapter_guid(s: &State) -> Result<String> {
    #[cfg(windows)]
    {
        Ok(hcs::network::host_interface(&s.network)?.unwrap_or_default())
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        bail!("HCN runtime requires Windows")
    }
}
pub fn net_host(action: &str, s: &State) -> Result<String> {
    let guid = if matches!(action, "network_preflight" | "network_host") {
        adapter_guid(s)?
    } else {
        String::new()
    };
    if action == "network_host" && guid.is_empty() {
        bail!("HCN management interface missing");
    }
    host(
        action,
        &[
            ("CS_NETWORK", &s.network.name),
            ("CS_NETWORK_ID", &s.network.network_id),
            ("CS_HNS_NAT", if s.network.hns_nat { "1" } else { "0" }),
            ("CS_INTERFACE_GUID", &guid),
            ("CS_INTERNET", if s.network.internet { "1" } else { "0" }),
        ],
    )
}
pub fn start(
    home: &Path,
    s: &State,
    boot_timeout: u32,
    foreground: bool,
    serial: bool,
) -> Result<()> {
    #[cfg(windows)]
    {
        let p = hcs::status_persistent(&s.name)?;
        if p["State"] == "Running" {
            return Ok(());
        }
        if p["State"] != "Stopped" {
            bail!(
                "VM state {}; refusing to replace an endpoint while VM may still exist",
                p["State"]
            );
        }
        host("hcs_preflight", &[("CS_MEMORY", &s.memory.to_string())])?;
        if s.network.hns_nat {
            eprintln!("Experimental HNS-managed NAT: if NetNat CIM is unavailable, foreign standalone NAT instances cannot be enumerated. Use only on a host without other NAT workloads.");
        }
        let existed = if s.console_only {
            false
        } else {
            net_host("network_preflight", s)?;
            hcs::network::exists(&s.network)?
        };
        let result = (|| {
            if !s.console_only {
                // HCS may leave a switch attachment after a stopped/failed VM.
                // Recreate only our recorded endpoint; retain the HCN network and host IP.
                hcs::network::remove_endpoint(&s.network)?;
                hcs::network::ensure(&s.network)?;
                net_host("network_host", s)?;
            }
            let root = crate::normal_path(home)?;
            hcs::start_persistent(
                &s.name,
                s.memory,
                &root.join("linux.vhdx"),
                &root.join("seed.iso"),
                (!s.console_only).then_some(&s.network),
                hcs::StartOptions {
                    boot_timeout,
                    foreground,
                    serial,
                },
            )
        })();
        if result.is_err() && !existed && !s.console_only {
            // Do not remove a live network after a console-only error or failed VM cleanup.
            if hcs::status_persistent(&s.name).is_ok_and(|p| p["State"] == "Stopped") {
                if s.network.internet && !s.network.hns_nat {
                    if let Err(e) = net_host("network_cleanup", s) {
                        eprintln!("NAT cleanup: {e}");
                    }
                }
                if let Err(e) = hcs::network::remove(&s.network) {
                    eprintln!("Network cleanup: {e}; use down");
                }
            }
        }
        result
    }
    #[cfg(not(windows))]
    {
        let _ = (home, s, boot_timeout, foreground, serial);
        bail!("HCS runtime requires Windows")
    }
}
pub fn status(s: &State) -> Result<Value> {
    #[cfg(windows)]
    {
        hcs::status_persistent(&s.name)
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        bail!("HCS runtime requires Windows")
    }
}
pub fn stop(s: &State, force: bool) -> Result<()> {
    #[cfg(windows)]
    {
        hcs::stop_persistent(&s.name, force)
    }
    #[cfg(not(windows))]
    {
        let _ = (s, force);
        bail!("HCS runtime requires Windows")
    }
}
pub fn console(s: &State, seconds: u32) -> Result<()> {
    #[cfg(windows)]
    {
        hcs::console_persistent(&s.name, seconds)
    }
    #[cfg(not(windows))]
    {
        let _ = (s, seconds);
        bail!("HCS runtime requires Windows")
    }
}
pub fn remove_network(s: &State) -> Result<()> {
    #[cfg(windows)]
    {
        if status(s)?["State"] != "Stopped" {
            bail!("Stop VM before removing its network")
        }
        if s.console_only {
            return Ok(());
        }
        if s.network.internet && !s.network.hns_nat {
            net_host("network_cleanup", s)?;
        }
        hcs::network::remove(&s.network)
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        bail!("HCS runtime requires Windows")
    }
}

pub fn password() -> Result<String> {
    #[cfg(windows)]
    {
        hcs::rescue_password()
    }
    #[cfg(not(windows))]
    {
        bail!("HCS runtime requires Windows")
    }
}
pub fn interactive(s: &State) -> Result<()> {
    #[cfg(windows)]
    {
        hcs::interactive_persistent(&s.name)
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        bail!("HCS runtime requires Windows")
    }
}

pub fn network_info(s: &State) -> Result<Value> {
    #[cfg(windows)]
    {
        hcs::network::inspect(&s.network)
    }
    #[cfg(not(windows))]
    {
        let _ = s;
        bail!("HCN runtime requires Windows")
    }
}

pub fn diagnose(home: &Path, s: &State) -> Result<Value> {
    #[cfg(windows)]
    {
        if status(s)?["State"] != "Stopped" {
            bail!("Stop sandbox before diagnosing HCS create")
        }
        host("hcs_preflight", &[("CS_MEMORY", &s.memory.to_string())])?;
        let network = if s.console_only {
            None
        } else {
            let info = hcs::network::inspect(&s.network)?;
            if info["network"]["ID"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(&s.network.network_id))
                && info["network"]["Owner"] == s.network.name
                && (info["endpoint"].is_null()
                    || (info["endpoint"]["ID"]
                        .as_str()
                        .is_some_and(|id| id.eq_ignore_ascii_case(&s.network.endpoint_id))
                        && info["endpoint"]["HostComputeNetwork"]
                            .as_str()
                            .is_some_and(|id| id.eq_ignore_ascii_case(&s.network.network_id))
                        && info["endpoint"]["Owner"] == s.network.name))
            {
                Some(&s.network)
            } else {
                eprintln!("No verified existing HCN endpoint; skipping NIC profile");
                None
            }
        };
        if let Some(n) = network {
            hcs::network::remove_endpoint(n)?;
        }
        hcs::diagnose_create(
            s.memory,
            &crate::normal_path(home)?.join("linux.vhdx"),
            network,
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (home, s);
        bail!("HCS runtime requires Windows")
    }
}
