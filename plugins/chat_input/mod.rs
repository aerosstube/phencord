//! Native Phencord implementations of Vencord's `chat_input` plugin batch (22 plugins).
//!
//! Covers chat composer enhancements, custom slash commands/tags, attachment filename
//! anonymisation, reply mention suppression, masked URL unmasking, emoji/sticker helpers,
//! quick reactions, super reaction tweaks, and keyboard/input hygiene.

mod attachments;
mod commands;
mod composer_and_links;
mod emojis;
mod helpers;
mod input_and_mentions;
mod social_commands;
mod stickers_and_reactions;
#[cfg(test)]
mod tests;

use crate::plugins::api::NativePlugin;

use self::attachments::{
    AddAttachments, AnonymiseFileNames, BetterUploadButton, CopyFileContents,
};
use self::commands::CustomCommands;
use self::composer_and_links::{CharacterCounter, GifPaste, NoMaskedUrlPaste};
use self::emojis::{CopyEmojiMarkdown, ExpressionManager, FavoriteEmojiFirst, NoServerEmojis};
use self::input_and_mentions::{NoF1, NoMiddleClickPaste, NoReplyMention};
use self::social_commands::{FriendInvites, Petpet, QuickMention};
use self::stickers_and_reactions::{
    GreetStickerPicker, MoreQuickReactions, StickerPaste, SuperReactionTweaks,
};

#[allow(unused_imports)]
pub use self::composer_and_links::{CharCountDiag, evaluate_char_count, unmask_pasted_urls};
#[cfg(test)]
pub use self::composer_and_links::last_observed_char_count;
#[allow(unused_imports)]
pub use self::emojis::{format_emoji_markdown, should_show_autocomplete_emoji};
pub use self::input_and_mentions::{is_no_f1_active, is_no_middle_click_paste_active};

pub fn plugins() -> Vec<Box<dyn NativePlugin>> {
    vec![
        Box::new(AddAttachments),
        Box::new(AnonymiseFileNames),
        Box::new(BetterUploadButton),
        Box::new(CharacterCounter),
        Box::new(CopyEmojiMarkdown),
        Box::new(CopyFileContents),
        Box::new(CustomCommands),
        Box::new(ExpressionManager),
        Box::new(FavoriteEmojiFirst),
        Box::new(FriendInvites),
        Box::new(GifPaste),
        Box::new(GreetStickerPicker),
        Box::new(MoreQuickReactions),
        Box::new(NoF1),
        Box::new(NoMaskedUrlPaste),
        Box::new(NoMiddleClickPaste),
        Box::new(NoReplyMention),
        Box::new(NoServerEmojis),
        Box::new(Petpet),
        Box::new(QuickMention),
        Box::new(StickerPaste),
        Box::new(SuperReactionTweaks),
    ]
}
