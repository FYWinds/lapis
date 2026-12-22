//! Makes the functions of what the components say.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    lapis_text::generate::generate("zh-CN");
}
