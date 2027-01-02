//! Compile the built-in simulation kernels with the Windows SDK. Ship only
//! our bytecode in the program, with no redistributable compiler or model.
use std::{env, fs, path::PathBuf, process::Command};

const SOURCE: &str = "src/ai_gpu/llm.hlsl";

fn sdk_bin() -> PathBuf {
    let bin = env::var_os("WindowsSdkDir")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env::var_os("ProgramFiles(x86)").expect("Windows SDK root"))
                .join(r"Windows Kits\10")
        })
        .join("bin");
    fs::read_dir(bin)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path().join("x64"))
        .filter(|dir| dir.join("fxc.exe").is_file() && dir.join("dxc.exe").is_file())
        .max()
        .expect("Install Windows SDK 10.0.19041+ x64 (fxc.exe and dxc.exe)")
}

fn main() {
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let sdk = sdk_bin();
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo OUT_DIR"));
    for kernel in ["Initialize", "Prefill", "Decode", "Golden"] {
        for mode in ["native", "min16", "float"] {
            if kernel == "Initialize" && mode != "float" {
                continue;
            }
            let mut cmd = match mode {
                "native" => {
                    let mut cmd = Command::new(sdk.join("dxc.exe"));
                    cmd.args(["-T", "cs_6_2", "-enable-16bit-types", "-D", "NATIVE=1"]);
                    cmd
                }
                _ => {
                    let mut cmd = Command::new(sdk.join("fxc.exe"));
                    cmd.args(["-T", "cs_5_0"]);
                    if mode == "min16" {
                        cmd.args(["-D", "MIN16=1"]);
                    }
                    cmd
                }
            };
            // FXC rejects IEEE strict with min16float. The sticky flag uses
            // an integer exponent mask on each path.
            if mode != "min16" {
                cmd.arg("-Gis");
            }
            let status = cmd
                .args(["-nologo", "-O3", "-E", kernel, "-Fo"])
                .arg(out.join(format!("{kernel}_{mode}.cso")))
                .arg(SOURCE)
                .status()
                .expect("Run Windows SDK shader compiler");
            assert!(status.success(), "Compiling {kernel} ({mode}) failed");
        }
    }
}
