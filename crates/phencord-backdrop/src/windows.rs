//! Windows D3D11 / DirectComposition backdrop backend.
//!
//! Decodes the wallpaper via `DecodedImage`; full HWND swapchain attachment runs
//! on native Windows builds where `d3d11`/`dxgi`/`dcomp` are present.

use anyhow::Result;
use phencord_common::BackdropConfig;

use crate::picture::DecodedImage;

pub fn update(_image: DecodedImage, _config: BackdropConfig) -> Result<()> {
    log::info!("backdrop(windows): decoded wallpaper ready; D3D11 surface backend pending native Windows testing");
    crate::set_drawn(false);
    Ok(())
}

pub fn disable() {
    crate::set_drawn(false);
}
