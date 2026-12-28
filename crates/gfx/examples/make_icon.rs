//! Regenerates assets/snapit.ico and optionally a macOS .iconset directory:
//!   cargo run -p snapit-gfx --example make_icon
//!   cargo run -p snapit-gfx --example make_icon -- --iconset path/to/snapit.iconset
//!   cargo run -p snapit-gfx --example make_icon -- --no-ico --iconset path/to/snapit.iconset

use std::path::{Path, PathBuf};

/// Standard macOS `.iconset` entries required by `iconutil -c icns`.
const ICONSET_ENTRIES: &[(&str, u32)] = &[
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
];

fn write_iconset(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    for &(name, size) in ICONSET_ENTRIES {
        let pm = snapit_gfx::brand::icon(size);
        let png = snapit_gfx::io::encode(&pm, snapit_gfx::io::Format::Png, 100)?;
        let path = dir.join(name);
        std::fs::write(&path, &png).map_err(|e| format!("write {}: {e}", path.display()))?;
    }
    Ok(())
}

fn main() {
    let mut write_ico = true;
    let mut iconset_dir: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--iconset" => {
                let Some(val) = args.next() else {
                    eprintln!("error: --iconset requires a directory path");
                    std::process::exit(2);
                };
                iconset_dir = Some(PathBuf::from(val));
            }
            "--no-ico" => {
                write_ico = false;
            }
            "-h" | "--help" => {
                println!("Usage: make_icon [--iconset <DIR>] [--no-ico]");
                return;
            }
            other => {
                eprintln!("error: unknown argument '{other}'");
                eprintln!("Usage: make_icon [--iconset <DIR>] [--no-ico]");
                std::process::exit(2);
            }
        }
    }

    if write_ico {
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/snapit.ico");
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        let bytes = snapit_gfx::brand::ico(&[16, 20, 24, 32, 40, 48, 64, 256]).unwrap();
        std::fs::write(&out, &bytes).unwrap();
        println!("wrote {} ({} bytes)", out.display(), bytes.len());
    }

    if let Some(dir) = iconset_dir {
        if let Err(err) = write_iconset(&dir) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        println!("wrote {} ({} PNGs)", dir.display(), ICONSET_ENTRIES.len());
    }
}
