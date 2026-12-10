//! Windows local named-pipe client for the HCS COM1 console.
use super::console::Evidence;
use serde_json::{json, Value};
use std::{
    ffi::c_void,
    ptr, thread,
    time::{Duration, Instant},
};

type Handle = *mut c_void;
#[link(name = "kernel32")]
extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: Handle,
        disposition: u32,
        flags: u32,
        template: Handle,
    ) -> Handle;
    fn PeekNamedPipe(
        pipe: Handle,
        buffer: Handle,
        size: u32,
        read: *mut u32,
        available: *mut u32,
        left: *mut u32,
    ) -> i32;
    fn ReadFile(file: Handle, buffer: Handle, size: u32, read: *mut u32, overlapped: Handle)
        -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}

struct Pipe(Handle);
impl Drop for Pipe {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

// No guest input, no network access. Read only the unique local pipe.
// Poll only available bytes to avoid waiting indefinitely for guest output.
pub(super) fn capture(name: &str, seconds: u32) -> Value {
    capture_inner(name, seconds, false)
}
pub(super) fn capture_live(name: &str, seconds: u32) -> Value {
    capture_inner(name, seconds, true)
}
fn capture_inner(name: &str, seconds: u32, live: bool) -> Value {
    use std::io::Write;
    let deadline = Instant::now() + Duration::from_secs(u64::from(seconds));
    let path: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let mut pipe = None;
    let mut error = None;
    let mut log = Vec::new();
    let mut bytes = 0u64;
    let mut evidence = Evidence::default();
    let mut buffer = [0u8; 4096];
    while Instant::now() < deadline {
        if pipe.is_none() {
            // GENERIC_READ, OPEN_EXISTING. HCS owns the server endpoint.
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    0x8000_0000,
                    0,
                    ptr::null_mut(),
                    3,
                    0,
                    ptr::null_mut(),
                )
            };
            if handle as isize == -1 {
                let e = std::io::Error::last_os_error();
                // Pipe not yet present or currently busy: bounded retry.
                if matches!(e.raw_os_error(), Some(2 | 3 | 231)) {
                    error = Some(e.to_string());
                    thread::sleep(Duration::from_millis(100));
                    continue;
                }
                error = Some(e.to_string());
                break;
            }
            pipe = Some(Pipe(handle));
            error = None;
        }
        let handle = pipe.as_ref().expect("connected pipe").0;
        let mut available = 0;
        let success = unsafe {
            PeekNamedPipe(
                handle,
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        };
        if success == 0 {
            error = Some(std::io::Error::last_os_error().to_string());
            break;
        }
        if available == 0 {
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        let mut read = 0;
        let size = available.min(buffer.len() as u32);
        let success = unsafe {
            ReadFile(
                handle,
                buffer.as_mut_ptr().cast(),
                size,
                &mut read,
                ptr::null_mut(),
            )
        };
        if success == 0 {
            error = Some(std::io::Error::last_os_error().to_string());
            break;
        }
        bytes += u64::from(read);
        if live {
            let mut out = std::io::stdout().lock();
            if out
                .write_all(&buffer[..read as usize])
                .and_then(|_| out.flush())
                .is_err()
            {
                break;
            }
        }
        log.extend_from_slice(&buffer[..read as usize]);
        evidence.observe(&String::from_utf8_lossy(&log));
        // Retain a bounded log tail while preserving previously observed evidence.
        if log.len() > 128 * 1024 {
            log.drain(..log.len() - 128 * 1024);
        }
        if evidence.panic {
            break;
        }
        if evidence.verified() && !live {
            break;
        }
    }
    json!({
        "connected": pipe.is_some(),
        "bytes_read": bytes,
        "linux_kernel_seen": evidence.kernel,
        "userspace_seen": evidence.userspace,
        "cloud_init_finished_seen": evidence.cloud_init,
        "kernel_panic_seen": evidence.panic,
        "guest_boot_verified": evidence.verified(),
        "error": error,
        "log_tail": String::from_utf8_lossy(&log)
    })
}

// Duplex serial console, not a guest-agent or a remote execution protocol.
// Guest input is not persisted; Ctrl+] detaches without stopping the VM.
pub(super) fn interactive(name: &str) -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use std::{
        io::{Read, Write},
        os::windows::io::{AsRawHandle, FromRawHandle},
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
    };
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(which: u32) -> Handle;
        fn GetConsoleMode(h: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(h: Handle, mode: u32) -> i32;
    }
    struct Mode(Handle, u32);
    impl Drop for Mode {
        fn drop(&mut self) {
            unsafe {
                SetConsoleMode(self.0, self.1);
            }
        }
    }
    fn set_mode(which: u32, input: bool) -> Option<Mode> {
        unsafe {
            let h = GetStdHandle(which);
            let mut old = 0;
            if h.is_null() || h as isize == -1 || GetConsoleMode(h, &mut old) == 0 {
                return None;
            }
            let new = if input { (old & !7) | 0x200 } else { old | 5 };
            if SetConsoleMode(h, new) == 0 {
                return None;
            }
            Some(Mode(h, old))
        }
    }
    let path: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let until = Instant::now() + Duration::from_secs(15);
    let handle = loop {
        let h = unsafe {
            CreateFileW(
                path.as_ptr(),
                0xc000_0000,
                0,
                ptr::null_mut(),
                3,
                0,
                ptr::null_mut(),
            )
        };
        if h as isize != -1 {
            break h;
        }
        let e = std::io::Error::last_os_error();
        if Instant::now() >= until || !matches!(e.raw_os_error(), Some(2 | 3 | 231)) {
            return Err(e).context("Connect to HCS COM1 duplex named pipe");
        }
        thread::sleep(Duration::from_millis(100));
    };
    // File owns the pipe; cloned handle is independently closed by the writer.
    let mut reader = unsafe { std::fs::File::from_raw_handle(handle) };
    let mut writer = reader.try_clone()?;
    let _input = set_mode((-10i32) as u32, true);
    let _output = set_mode((-11i32) as u32, false);
    if _input.is_none() {
        eprintln!("Raw terminal input unavailable; input may be line buffered.");
    }
    eprintln!("Connected to Linux COM1. Press Enter for login; Ctrl+] detaches.");
    let done = Arc::new(AtomicBool::new(false));
    let input_done = done.clone();
    thread::spawn(move || {
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0u8; 128];
        while !input_done.load(Ordering::Relaxed) {
            match stdin.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Some(i) = buffer[..n].iter().position(|b| *b == 0x1d) {
                        let _ = writer.write_all(&buffer[..i]);
                        break;
                    }
                    if writer.write_all(&buffer[..n]).is_err() {
                        break;
                    }
                }
            }
        }
        input_done.store(true, Ordering::Relaxed);
    });
    let mut output = std::io::stdout().lock();
    let mut buffer = [0u8; 4096];
    while !done.load(Ordering::Relaxed) {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                reader.as_raw_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                &mut available,
                ptr::null_mut(),
            )
        } == 0
        {
            let error = std::io::Error::last_os_error();
            if matches!(error.raw_os_error(), Some(109 | 232 | 233)) {
                break;
            }
            return Err(error).context("Read HCS serial console");
        }
        if available == 0 {
            thread::sleep(Duration::from_millis(20));
            continue;
        }
        let size = available.min(buffer.len() as u32) as usize;
        let n = reader.read(&mut buffer[..size])?;
        if n == 0 {
            bail!("Serial console disconnected")
        }
        output.write_all(&buffer[..n])?;
        output.flush()?;
    }
    done.store(true, Ordering::Relaxed);
    Ok(())
}
