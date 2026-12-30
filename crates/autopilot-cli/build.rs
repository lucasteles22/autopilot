fn main() {
    // O nome do asset da release leva o alvo exato desta compilação.
    println!("cargo:rustc-env=AUTOPILOT_TARGET={}", std::env::var("TARGET").unwrap());
}
