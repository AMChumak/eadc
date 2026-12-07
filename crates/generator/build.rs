#[path = "src/config.rs"]
mod config;

fn main() {
    // Float math runs only on the build host; firmware contains integer tables.
    let samples: Vec<u16> = (0..config::TABLE_LEN)
        .map(|i| {
            let phase = std::f64::consts::TAU * i as f64 / config::TABLE_LEN as f64;
            (config::MID_CODE as f64 + config::AMPLITUDE as f64 * phase.sin()).round() as u16
        })
        .collect();
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(
        path.join("sine.rs"),
        format!("const SINE: [u16; TABLE_LEN] = {samples:?};\n"),
    )
    .unwrap();
    println!("cargo:rerun-if-changed=src/config.rs");
    println!("cargo:rerun-if-changed=build.rs");
}
