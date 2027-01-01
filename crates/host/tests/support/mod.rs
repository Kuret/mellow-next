//! Only integration test binaries embed the checkout path, including when
//! the release suite copies a binary to a folder without packaged resources.
pub fn seed() {
    mellow_host::test_resources(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources"),
    );
}
