//! UniFFI's binding generator, run against the built library to produce
//! the Kotlin bindings (see the crate's Cargo.toml).

fn main() {
    uniffi::uniffi_bindgen_main()
}
