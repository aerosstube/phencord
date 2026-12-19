//! Generated `wit-bindgen` bindings for `phencord:plugin/plugin-v2@0.2.0`.

#![allow(unsafe_code, clippy::too_many_arguments)]

wit_bindgen::generate!({
    path: "../../wit/v2",
    world: "plugin-v2",
    pub_export_macro: true,
    export_macro_name: "__export_phencord_plugin_v2",
    default_bindings_module: "::phencord_sdk::wit_abi_v2::bindings_v2",
    runtime_path: "::phencord_sdk::wit_bindgen::rt",
    with: {
        "phencord:plugin/types@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::types,
        "phencord:plugin/host-log@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_log,
        "phencord:plugin/host-time@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_time,
        "phencord:plugin/host-settings@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_settings,
        "phencord:plugin/host-store@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_store,
        "phencord:plugin/host-gateway@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_gateway,
        "phencord:plugin/host-messages@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_messages,
        "phencord:plugin/host-voice@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_voice,
        "phencord:plugin/host-ui@0.1.0": ::phencord_sdk::wit_abi::bindings::phencord::plugin::host_ui,
    },
});
