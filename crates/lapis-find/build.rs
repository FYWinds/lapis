//! Compresses the Japanese readings, which are kept as text in the repository.

use std::{env, fs, path::PathBuf};

const READINGS: &str = "data/readings.txt";

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed={READINGS}");
    let text = fs::read(READINGS).expect("the readings are in the crate");
    let packed = miniz_oxide::deflate::compress_to_vec_zlib(&text, 9);
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo"));
    fs::write(out.join("readings.bin"), packed).expect("the output directory is writable");
}
