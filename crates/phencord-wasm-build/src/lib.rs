//! Pure-Rust WebAssembly Component builder and manifest packager for Phencord plugins.

#![deny(unsafe_code)]

#[allow(unsafe_code)]
mod bindings;

#[allow(unsafe_code)]
mod bindings_v2;

#[forbid(unsafe_code)]
mod manifest_extract;

#[forbid(unsafe_code)]
mod manifest_extract_v2;

#[forbid(unsafe_code)]
mod package;

#[forbid(unsafe_code)]
mod validate;

#[cfg(test)]
#[forbid(unsafe_code)]
mod tests;
#[cfg(test)]
#[forbid(unsafe_code)]
mod tests_v2;

pub use manifest_extract::extract_manifest;
pub use manifest_extract_v2::{extract_any_manifest, extract_manifest_v2, ExtractedManifest};
pub use package::{
    build_all_pilots, build_crate_to_component, embed_manifest_section, embed_manifest_v2_section,
    encode_component, package_core_wasm, package_core_wasm_any, read_package_name, write_atomic,
    MANIFEST_SECTION_NAME, MANIFEST_V2_SECTION_NAME,
};
pub use validate::{
    is_valid_artifact_name, is_valid_plugin_id, validate_artifact_name, validate_manifest,
    validate_manifest_v2, MAX_MANIFEST_SECTION_BYTES, MAX_WASM_BYTES,
};
