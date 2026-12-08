use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let target = env::var("TARGET").unwrap_or_default();
    if target == "aarch64-unknown-linux-musl" {
        let output = Command::new(env::var("RUSTC").unwrap_or_else(|_| "rustc".into()))
            .args(["--print", "sysroot"])
            .output()
            .expect("Failed to run rustc --print sysroot");

        let sysroot = String::from_utf8(output.stdout).unwrap().trim().to_string();
        let self_contained = PathBuf::from(sysroot)
            .join("lib/rustlib")
            .join(&target)
            .join("lib/self-contained");

        println!(
            "cargo:rustc-link-search=native={}",
            self_contained.display()
        );
        for obj in ["rcrt1.o", "crti.o", "crtbegin.o", "crtend.o", "crtn.o"] {
            println!(
                "cargo:rustc-link-arg={}",
                self_contained.join(obj).display()
            );
        }
    }
}
