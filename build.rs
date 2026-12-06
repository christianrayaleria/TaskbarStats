// Embeds the icon, manifest and version info, and the official PawnIO setup (downloaded once and hash-checked, like the C# build).
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf, process::Command};

const PAWNIO_URL: &str = "https://github.com/namazso/PawnIO.Setup/releases/download/2.2.0/PawnIO_setup.exe";
const PAWNIO_SHA256: &str = "1f519a22e47187f70a1379a48ca604981c4fcf694f4e65b734aaa74a9fba3032";

fn main() {
    let dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let setup = dir.join("assets").join("PawnIO_setup.exe");
    if !setup.exists() {
        let ok = Command::new("curl.exe").args(["-sSfL", "-o"]).arg(&setup).arg(PAWNIO_URL).status().map(|s| s.success()).unwrap_or(false);
        if !ok { panic!("could not download {PAWNIO_URL}; put it at {}", setup.display()); }
    }
    let hash = format!("{:x}", Sha256::digest(fs::read(&setup).unwrap()));
    if hash != PAWNIO_SHA256 { panic!("PawnIO_setup.exe hash mismatch ({hash}); delete it and rebuild"); }
    println!("cargo:rerun-if-changed=assets/PawnIO_setup.exe");
    println!("cargo:rerun-if-changed=res/app.rc");
    println!("cargo:rerun-if-changed=res/app.manifest");

    // version info for Explorer / Settings > Apps
    let v = env::var("CARGO_PKG_VERSION").unwrap();
    let parts: Vec<&str> = v.split('.').collect();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::write(out.join("version.rc"), format!(
        "1 VERSIONINFO FILEVERSION {a},{b},{c},0 PRODUCTVERSION {a},{b},{c},0 BEGIN BLOCK \"StringFileInfo\" BEGIN BLOCK \"040904b0\" BEGIN \
         VALUE \"ProductName\", \"TaskbarStats\\0\" VALUE \"FileDescription\", \"TaskbarStats\\0\" VALUE \"ProductVersion\", \"{v}\\0\" \
         VALUE \"FileVersion\", \"{v}\\0\" END END BLOCK \"VarFileInfo\" BEGIN VALUE \"Translation\", 0x409, 1200 END END\n",
        a = parts[0], b = parts[1], c = parts[2])).unwrap();
    let rc = fs::read_to_string(dir.join("res").join("app.rc")).unwrap()
        .replace("app.ico", &dir.join("res").join("app.ico").display().to_string().replace('\\', "/"))
        .replace("app.manifest", &dir.join("res").join("app.manifest").display().to_string().replace('\\', "/"))
        + &fs::read_to_string(out.join("version.rc")).unwrap();
    let combined = out.join("combined.rc");
    fs::write(&combined, rc).unwrap();
    embed_resource::compile(&combined, embed_resource::NONE);
}
