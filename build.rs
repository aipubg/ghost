use std::{fs, path::Path};

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).ok();
    let Ok(entries) = fs::read_dir(src) else {
        return;
    };
    for entry in entries.filter_map(|e| e.ok()) {
        let s = entry.path();
        let d = dst.join(entry.file_name());
        if s.is_dir() {
            copy_dir(&s, &d);
        } else {
            fs::copy(&s, &d).ok();
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=ghost.py");
    // Copy bundled skills next to the compiled binary so AgentRuntime can find them.
    println!("cargo:rerun-if-changed=skills/");
    if Path::new("skills").exists() {
        let out = std::env::var("OUT_DIR").unwrap();
        // The profile dir (target/debug, target/release) is the parent of OUT_DIR's `build` folder,
        // however deep the crate's own folders are.
        let profile_dir = Path::new(&out)
            .ancestors()
            .find(|a| a.file_name().is_some_and(|n| n == "build"))
            .and_then(|b| b.parent());
        if let Some(profile_dir) = profile_dir {
            fs::copy("ghost.py", profile_dir.join("ghost.py"))
                .expect("copy bundled Python helpers");
            copy_dir(Path::new("skills"), &profile_dir.join("skills"));
            fs::copy("ui/ghost-orb.ico", profile_dir.join("ghost-orb.ico")).ok();
            // ghost.exe cannot start without it, so every build puts it there. (In use while
            // Ghost runs; then the one already there is the same file.)
            let loader = profile_dir.join("WebView2Loader.dll");
            if let Err(e) = fs::copy("resources/WebView2Loader.dll", &loader) {
                assert!(
                    loader.exists(),
                    "WebView2Loader.dll could not be placed next to ghost.exe: {e}"
                );
            }
        }
    }

    // Windows-only: watch resources/ui; admin manifest is applied post-link to ghost.exe (not test bins)
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=resources/");
        println!("cargo:rerun-if-changed=ui/");
    }
}
