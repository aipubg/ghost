//! Finds the Python 3 that Ghost's helper scripts run on.

use std::process::Command;

/// What to call it by: GHOST_PYTHON, the one that comes with Ghost, or one this PC has.
pub fn find_python() -> Option<String> {
    static PYTHON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(path) = PYTHON.get() {
        return Some(path.clone());
    }
    let mut candidates: Vec<String> = std::env::var("GHOST_PYTHON").ok().into_iter().collect();
    // The Python that ships with Ghost has psutil, so the helpers work on a computer with no
    // Python of its own.
    let beside = crate::agent::live::find_beside_ghost(&[".venv", "Scripts", "python.exe"]);
    let bundled = crate::agent::live::resolve_python_public();
    candidates.extend(
        beside
            .into_iter()
            .chain(bundled)
            .map(|p| p.to_string_lossy().into_owned()),
    );
    candidates.extend(["python", "python3", "py"].into_iter().map(str::to_owned));
    // uv-managed Python is often installed without a global PATH entry.
    if let Some(root) = dirs::data_dir().map(|p| p.join("uv").join("python")) {
        let mut installed: Vec<_> = std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path().join("python.exe"))
            .filter(|p| p.is_file())
            .collect();
        installed.sort();
        candidates.extend(
            installed
                .into_iter()
                .rev()
                .map(|p| p.to_string_lossy().into_owned()),
        );
    }
    for name in candidates {
        let mut cmd = Command::new(&name);
        cmd.args(["-c", "import sys; print(sys.version_info.major)"]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        if cmd.output().is_ok_and(|out| {
            out.status.success() && String::from_utf8_lossy(&out.stdout).trim() == "3"
        }) {
            let _ = PYTHON.set(name.clone());
            return Some(name);
        }
    }
    None
}
