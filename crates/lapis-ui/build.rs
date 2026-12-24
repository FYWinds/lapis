//! Generates the functions for the text shown by the components.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    lapis_text::generate::generate("zh-CN");
}
