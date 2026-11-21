fn main() {
    #[cfg(windows)]
    {
        let mut res = winres::WindowsResource::new();
        res.set_icon("assets/eclipse.ico");

        // If rc.exe is not directly found in PATH by winres, probe Windows Kits 10
        let kit_base = std::path::Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
        if kit_base.exists() {
            if let Ok(entries) = std::fs::read_dir(kit_base) {
                for entry in entries.flatten() {
                    let candidate = entry.path().join("x64");
                    if candidate.join("rc.exe").exists() {
                        if let Some(cand_str) = candidate.to_str() {
                            res.set_toolkit_path(cand_str);
                            break;
                        }
                    }
                }
            }
        }

        if let Err(e) = res.compile() {
            eprintln!("cargo:warning=Failed to compile Windows resource: {e}");
        }
    }
}
