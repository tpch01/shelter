use std::path::PathBuf;
use std::process::Command;

fn main() {
    let output = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    println!("cargo:rerun-if-changed=data/shelter.gresource.xml");
    println!("cargo:rerun-if-changed=data/style.css");
    println!("cargo:rerun-if-changed=data/icons");
    let status = Command::new("glib-compile-resources")
        .args(["data/shelter.gresource.xml", "--sourcedir=data", "--target"])
        .arg(output.join("shelter.gresource"))
        .status()
        .expect("install GLib development tools to compile Shelter's resources");
    assert!(status.success(), "could not compile Shelter's resources");
}
