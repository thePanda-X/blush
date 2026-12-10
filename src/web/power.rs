//! Power management for blush web: keep the computer awake while the hub
//! runs, and turn it off when asked from a browser.

/// Stop the computer from going to sleep on idle for as long as this process
/// lives. (The display may still turn off; closing a laptop's lid still
/// does whatever the OS is set to do.) Returns how, for the log.
pub fn keep_awake() -> Option<&'static str> {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetThreadExecutionState(flags: u32) -> u32;
        }
        const ES_CONTINUOUS: u32 = 0x8000_0000;
        const ES_SYSTEM_REQUIRED: u32 = 0x0000_0001;
        // The request belongs to the thread that makes it and lasts until
        // it exits: park a thread for the life of the process.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("keep-awake".into())
            .spawn(move || {
                // SAFETY: a plain Win32 call with constant flags.
                let ok = unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } != 0;
                let _ = tx.send(ok);
                loop {
                    std::thread::park();
                }
            })
            .ok()?;
        rx.recv().ok()?.then_some("SetThreadExecutionState")
    }
    #[cfg(target_os = "macos")]
    {
        // Ends by itself when this process does.
        let pid = std::process::id().to_string();
        let mut cmd = std::process::Command::new("caffeinate");
        cmd.args(["-i", "-w", &pid]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        cmd.spawn().ok().map(|_| "caffeinate")
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        which::which("systemd-inhibit").ok()?;
        let pid = std::process::id();
        let mut cmd = std::process::Command::new("systemd-inhibit");
        cmd.args(["--what=sleep:idle", "--who=blush", "--why=blush web is running", "--mode=block", "sh", "-c"])
            .arg(format!("while kill -0 {pid} 2>/dev/null; do sleep 15; done"))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        cmd.spawn().ok().map(|_| "systemd-inhibit")
    }
}

/// Turn the computer off now. With `BLUSH_POWER_DRY_RUN` set (the e2e
/// tests), only say so.
pub fn shutdown_now() -> Result<(), String> {
    if std::env::var_os("BLUSH_POWER_DRY_RUN").is_some() {
        eprintln!("  (dry run: not shutting down)");
        return Ok(());
    }
    #[cfg(windows)]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("shutdown");
        // /f: don't wait on apps that would ask to save; nobody is there to answer.
        c.args(["/s", "/f", "/t", "0", "/c", "Shut down from blush web"]);
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("osascript");
        c.args(["-e", "tell application \"System Events\" to shut down"]);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("systemctl");
        c.arg("poweroff");
        c
    };
    let out = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| format!("couldn't run the shutdown command: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if std::process::Command::new("shutdown").args(["-h", "now"]).output().is_ok_and(|o| o.status.success()) {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    Err(if err.is_empty() { format!("the shutdown command failed ({})", out.status) } else { format!("the shutdown command failed: {err}") })
}
