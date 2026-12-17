//! Picks the memory layout of the chip being built for.
use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let rp2350 = env::var_os("CARGO_FEATURE_RP2350").is_some();
    let memory = if rp2350 { "memory-rp2350.x" } else { "memory-rp2040.x" };
    fs::copy(memory, out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory-rp2040.x");
    println!("cargo:rerun-if-changed=memory-rp2350.x");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_WIFI").is_some() {
        nvram(&out);
    }
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    if !rp2350 {
        println!("cargo:rustc-link-arg-bins=-Tlink-rp.x");
    }
}

/// The Wi-Fi chip's board settings, from the text file to the blob the chip takes:
/// each `key=value` line without comments and trailing blanks, ended by a NUL, then
/// two more NULs (as the cyw43 driver's `nvram_bytes!` does).
fn nvram(out: &std::path::Path) {
    let src = "cyw43-firmware/nvram_rp2040.txt";
    println!("cargo:rerun-if-changed={src}");
    let text = fs::read(src).unwrap_or_else(|e| panic!("{src}: {e} (see cyw43-firmware/README.md)"));
    let mut blob = Vec::new();
    for line in text.split(|b| *b == b'\n') {
        let line = line.split(|b| *b == b'#').next().unwrap_or(&[]);
        let end = line.iter().rposition(|b| !b.is_ascii_whitespace()).map_or(0, |i| i + 1);
        if end > 0 {
            blob.extend_from_slice(&line[..end]);
            blob.push(0);
        }
    }
    blob.extend_from_slice(&[0, 0]);
    fs::write(out.join("nvram.bin"), blob).unwrap();
}
