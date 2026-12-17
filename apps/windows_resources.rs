//! Build the same icon and version information for both Windows binaries.
use crate::brand;
use std::{env, path::PathBuf};

pub fn embed(bin: &str, description: &str) {
    println!("cargo:rerun-if-changed=../windows_resources.rs");
    let Some(root) = env::var_os("ProgramFiles(x86)") else {
        return;
    };
    let sdk = PathBuf::from(root).join(r"Windows Kits\10\bin");
    let compiler = std::fs::read_dir(sdk)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path().join(r"x64\rc.exe"))
        .filter(|f| f.is_file())
        .max();
    let Some(compiler) = compiler else {
        println!("cargo:warning=SDK rc.exe unavailable for Explorer icon");
        return;
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    let sizes = [16usize, 32, 48, 64, 128];
    let mut ico = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    for n in sizes {
        let offset = 6 + 16 * sizes.len() + data.len();
        let mask = (n.div_ceil(32) * 4) * n;
        let len = 40 + n * n * 4 + mask;
        ico.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        ico.extend((len as u32).to_le_bytes());
        ico.extend((offset as u32).to_le_bytes());
        for word in [
            40,
            n as u32,
            (n * 2) as u32,
            0x0020_0001,
            0,
            (n * n * 4) as u32,
            0,
            0,
            0,
            0,
        ] {
            data.extend(word.to_le_bytes());
        }
        for row in brand::rgba(n).chunks_exact(n * 4).rev() {
            for c in row.as_chunks::<4>().0 {
                data.extend([c[2], c[1], c[0], c[3]]);
            }
        }
        data.resize(data.len() + mask, 0);
    }
    ico.extend(data);
    std::fs::write(out.join("pc-diag.ico"), ico).expect("write icon");
    let version = env!("CARGO_PKG_VERSION");
    let tuple = format!(
        "{},{},{},0",
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH")
    );
    let rc = format!(
        r#"1 ICON "pc-diag.ico"
1 VERSIONINFO
 FILEVERSION {tuple}
 PRODUCTVERSION {tuple}
 FILEOS 0x40004
 FILETYPE 0x1
 BEGIN
   BLOCK "StringFileInfo"
   BEGIN
     BLOCK "040904B0"
     BEGIN
       VALUE "FileDescription", "{description}\0"
       VALUE "FileVersion", "{version}\0"
       VALUE "InternalName", "{bin}\0"
       VALUE "OriginalFilename", "{bin}.exe\0"
       VALUE "ProductName", "pc-diag\0"
       VALUE "ProductVersion", "{version}\0"
     END
   END
   BLOCK "VarFileInfo"
   BEGIN
     VALUE "Translation", 0x409, 1200
   END
 END
"#
    );
    std::fs::write(out.join("desktop.rc"), rc).expect("write RC");
    let status = std::process::Command::new(compiler)
        .current_dir(&out)
        .args(["/nologo", "/fo", "desktop.res", "desktop.rc"])
        .status()
        .expect("RC");
    assert!(status.success(), "Windows application resources failed");
    println!(
        "cargo:rustc-link-arg-bin={bin}={}",
        out.join("desktop.res").display()
    );
}
