//! Boot evidence from a read-only serial console. HCS Running is not guest readiness.
use serde_json::Value;

pub(super) fn configure(config: &mut Value, pipe: &str) {
    config["VirtualMachine"]["Chipset"]["Uefi"]["Console"] = "ComPort1".into();
    config["VirtualMachine"]["Devices"]["ComPorts"]["0"]["NamedPipe"] = pipe.into();
}

#[cfg(any(windows, test))]
#[derive(Default)]
pub(super) struct Evidence {
    pub kernel: bool,
    pub userspace: bool,
    pub cloud_init: bool,
    pub panic: bool,
}
#[cfg(any(windows, test))]
impl Evidence {
    pub fn observe(&mut self, output: &str) {
        self.kernel |= output.contains("Linux version ") || output.contains("Kernel command line:");
        self.userspace |= output
            .lines()
            .any(|line| line.contains("Reached target") && line.contains("Multi-User System"))
            || (output.contains("Debian GNU/Linux")
                && output
                    .lines()
                    .any(|line| line.trim_end().ends_with("login:")));
        self.cloud_init |= output.contains("Cloud-init v.") && output.contains("finished at");
        self.panic |= output.contains("Kernel panic - not syncing");
    }
    pub fn verified(&self) -> bool {
        self.kernel && self.userspace && !self.panic
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn console_config_preserves_disk() {
        let mut value =
            super::super::schema(512, Some(std::path::Path::new("guest.vhdx"))).unwrap();
        configure(&mut value, r"\\.\pipe\OpenVMLite-Probe-schema");
        assert_eq!(
            value["VirtualMachine"]["Devices"]["ComPorts"]["0"]["NamedPipe"],
            r"\\.\pipe\OpenVMLite-Probe-schema"
        );
        assert_eq!(
            value["VirtualMachine"]["Chipset"]["Uefi"]["Console"],
            "ComPort1"
        );
        assert_eq!(
            value["VirtualMachine"]["Devices"]["Scsi"]["Primary disk"]["Attachments"]["0"]["Path"],
            "guest.vhdx"
        );
    }
    #[test]
    fn firmware_or_kernel_only_is_not_verified() {
        let mut e = Evidence::default();
        e.observe("UEFI booting\nLinux version 6.1.0\n");
        assert!(e.kernel);
        assert!(!e.verified());
        e.observe("[ OK ] Reached target multi-user.target - Multi-User System.");
        assert!(e.verified());
        e.observe("Kernel panic - not syncing: example");
        assert!(!e.verified());
    }
    #[test]
    fn debian_login_requires_kernel_evidence() {
        let mut e = Evidence::default();
        e.observe("Debian GNU/Linux 12 debian ttyS0\n\ndebian login:");
        assert!(e.userspace);
        assert!(!e.verified());
        e.observe("Linux version 6.1.0");
        assert!(e.verified());
    }
}
