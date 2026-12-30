//! Embed the documented Common Controls v6 manifest in the file manager.
//! This keeps the ListView's LVS_EX_DOUBLEBUFFER activation independent of
//! the host's default common-controls activation context.
use std::{env, io, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=lite-fm.manifest");
    println!("cargo:rerun-if-changed=lite-fm.rc");
    println!("cargo:rerun-if-changed=lite-fm-icon.rc");
    println!("cargo:rerun-if-changed=lite-fm.ico");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows")
        || env::var_os("CARGO_FEATURE_FM").is_none()
    {
        return;
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
    match env::var("CARGO_CFG_TARGET_ENV").as_deref() {
        Ok("msvc") => {
            // The Windows SDK linker embeds and merges the supplied manifest.
            println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
            println!(
                "cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}",
                root.join("lite-fm.manifest").display()
            );
            // Embed original icon separately from the manifest to avoid
            // duplicate RT_MANIFEST resources. Missing rc.exe leaves the
            // regular system application icon; the FM still builds.
            let out = PathBuf::from(env::var_os("OUT_DIR").expect("output directory"))
                .join("lite-fm-icon.res");
            let rc = env::var_os("RC").unwrap_or_else(|| "rc.exe".into());
            match Command::new(&rc).current_dir(&root).args(["/nologo","/fo"]).arg(&out).arg("lite-fm-icon.rc").status(){
                Ok(status) if status.success()=>println!("cargo:rustc-link-arg-bins={}",out.display()),
                Ok(status)=>panic!("FM icon resource compiler {rc:?} failed: {status}"),
                Err(e) if e.kind()==io::ErrorKind::NotFound=>println!("cargo:warning=MSVC rc.exe unavailable; FM uses stock icon. Set RC or build from Windows SDK command prompt to embed the icon."),
                Err(e)=>panic!("Cannot invoke FM icon resource compiler {rc:?}: {e}"),
            }
        }
        Ok("gnu" | "gnullvm") => {
            let out = PathBuf::from(env::var_os("OUT_DIR").expect("output directory"))
                .join("lite-fm-res.o");
            let triple = env::var("TARGET").expect("target");
            let architecture = triple.split('-').next().expect("architecture");
            let prefix = format!("{architecture}-w64-mingw32-windres");
            let names = if let Some(explicit) = env::var_os("WINDRES") {
                vec![explicit]
            } else {
                vec![prefix.into(), "windres".into()]
            };
            let mut done = false;
            for name in names {
                match Command::new(&name)
                    .current_dir(&root)
                    .args(["-i", "lite-fm.rc", "-O", "coff", "-o"])
                    .arg(&out)
                    .status()
                {
                    Ok(status) if status.success() => {
                        done = true;
                        break;
                    }
                    Ok(status) => panic!("FM manifest resource compiler {name:?} failed: {status}"),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                    Err(e) => panic!("Cannot invoke resource compiler {name:?}: {e}"),
                }
            }
            assert!(done,"Install the Windows resource compiler (windres) or set WINDRES to the SDK/toolchain executable");
            println!("cargo:rustc-link-arg-bins={}", out.display());
        }
        _ => panic!("Unsupported Windows toolchain for embedded FM manifest"),
    }
}
