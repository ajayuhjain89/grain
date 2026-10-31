//! Generates the Swift bindings from the built library (`make ffi`).

fn main() {
    uniffi::uniffi_bindgen_main()
}
