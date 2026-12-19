//! Pure-Rust WebAssembly Component builder and manifest packager for Phencord
//! plugins.

#![deny(unsafe_code)]

#[allow(unsafe_code)] mod bindings;

#[forbid(unsafe_code)] mod manifest_extract;

#[forbid(unsafe_code)] mod manifest_json;

#[forbid(unsafe_code)] mod package;

#[forbid(unsafe_code)] mod validate;

#[cfg(test)]
#[forbid(unsafe_code)]
mod tests;

pub use manifest_extract::extract_manifest;
pub use manifest_json::{
   BUNDLE_SCHEMA_VERSION,
   BundleManifest,
   BundlePluginEntry,
   PLUGINS_MANIFEST_FILENAME,
   WIT_PACKAGE_VERSION,
   build_bundle_manifest,
   encode_bundle_manifest_json,
   write_bundle_manifest,
};
pub use package::{
   MANIFEST_SECTION_NAME,
   build_all_pilots,
   build_crate_to_component,
   embed_manifest_section,
   encode_component,
   package_core_wasm,
   read_package_name,
   write_atomic,
};
pub use validate::{
   MAX_MANIFEST_SECTION_BYTES,
   MAX_WASM_BYTES,
   is_valid_artifact_name,
   is_valid_plugin_id,
   validate_artifact_name,
   validate_manifest,
};
