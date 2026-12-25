//! Generates the functions for the text of the panel.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    lapis_text::generate::generate("zh-CN");
}
