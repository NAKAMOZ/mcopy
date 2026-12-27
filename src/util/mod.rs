pub mod log;
pub mod out;
pub mod path;
pub mod shell;

/// Open a URL or local file path using the OS default handler.
pub fn open_with_system(target: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // `start` is a cmd builtin, not an executable; CREATE_NO_WINDOW stops
        // a transient console window from flashing when invoked from the GUI.
        std::process::Command::new("cmd")
            .args(["/C", "start", "", target])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(target)
            .spawn()?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(target).spawn()?;
    }

    Ok(())
}
