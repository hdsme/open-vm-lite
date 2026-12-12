//! Bounded read-only native diagnostics in an isolated process.
use anyhow::{bail, Context, Result};
pub(crate) fn disable_error_dialogs() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetErrorMode(mode: u32) -> u32;
    }
    // SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX
    unsafe {
        SetErrorMode(0x0001 | 0x0002);
    }
}
pub fn query<T: serde::de::DeserializeOwned>(
    command: &str,
    label: &str,
    timeout: u64,
) -> Result<T> {
    use std::{
        io::Read,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    const LIMIT: usize = 16 * 1024 * 1024;
    let mut child = Command::new(std::env::current_exe()?)
        .arg(command)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .with_context(|| format!("Start isolated {label} query"))?;
    let stdout = child.stdout.take().context("Missing worker stdout")?;
    let reader = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        stdout.take((LIMIT + 1) as u64).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    let deadline = Instant::now() + Duration::from_secs(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                other.with_context(|| format!("Wait for {label} worker"))?;
                bail!("{label} query timed out; no foreign resources changed");
            }
        }
    };
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("{label} worker output reader failed"))??;
    if !status.success() {
        let code = status.code().unwrap_or(-1) as u32;
        bail!("Isolated {label} query failed (0x{code:08X}); no foreign resources changed.");
    }
    if bytes.len() > LIMIT {
        bail!("{label} worker output exceeds size limit");
    }
    serde_json::from_slice(&bytes).with_context(|| format!("Decode isolated {label} response"))
}
