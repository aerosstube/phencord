//! Native Phencord plugins for URL sanitization, embed fixing, media link handling,
//! translation, and external service integrations (`network_urls` batch — 18 plugins).

mod always_trust_and_youtube;
mod clear_urls;
mod dearrow_and_decor;
mod helpers;
mod host_matchers;
mod media_and_images;
mod open_in_app;
mod search_and_review;
mod shiki_codeblocks;
mod shiki_themes;
mod spotify_and_gif;
mod translate_and_usrbg;

#[cfg(test)]
mod tests_a;
#[cfg(test)]
mod tests_b;

use crate::plugins::api::NativePlugin;

#[allow(unused_imports)]
pub use open_in_app::map_url_to_native_app_uri;
pub use open_in_app::rewrite_external_url_if_active;

/// Returns all 18 native plugins in the `network_urls` batch.
pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(always_trust_and_youtube::AlwaysTrustPlugin),
        Box::new(always_trust_and_youtube::BetterYouTubeEmbedsPlugin),
        Box::new(clear_urls::ClearUrlsPlugin),
        Box::new(dearrow_and_decor::DearrowPlugin),
        Box::new(dearrow_and_decor::DecorPlugin::new()),
        Box::new(media_and_images::DirectFileDownloadPlugin),
        Box::new(media_and_images::FixImagesQualityPlugin),
        Box::new(spotify_and_gif::FixSpotifyEmbedsPlugin),
        Box::new(spotify_and_gif::GifProviderSwitcherPlugin),
        Box::new(media_and_images::ImageLinkPlugin),
        Box::new(media_and_images::OnekoPlugin),
        Box::new(open_in_app::OpenInAppPlugin),
        Box::new(search_and_review::ReplaceGoogleSearchPlugin),
        Box::new(search_and_review::ReverseImageSearchPlugin),
        Box::new(search_and_review::ReviewDbPlugin),
        Box::new(shiki_codeblocks::ShikiCodeblocksPlugin),
        Box::new(translate_and_usrbg::TranslatePlugin),
        Box::new(translate_and_usrbg::UsrbgPlugin::new()),
    ]
}
