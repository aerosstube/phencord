"""What the site tells about each plugin, read from docs/PLUGINS.md and the code of the plugins.

The list says what a plugin does and where. Its settings, permissions and hosts come from
the Rust sources, so a page changes together with the plugin and nobody has to keep it up.
"""

import re
from collections import deque
from dataclasses import dataclass
from pathlib import Path

import check_plugin_docs as docs

SYSTEMS = ("windows", "apple", "intel", "linux")
MARKS = {"✓": "yes", "part": "part", "-": "no"}
WASM = "plugins/wasm"
NATIVE = "plugins/fakenitro"
NATIVE_SPEC = "crates/phencord-host/src/plugins/registry.rs"
NATIVE_WINDOW = "crates/phencord-host/src/gpui/modal_fakenitro.rs"
NATIVE_DEFAULTS = "crates/phencord-common/src/config.rs"
HTTP_HOSTS = "crates/phencord-wasm-host/src/security_v2_http.rs"
MUSIC = "crates/phencord-host/src/rpc_ipc/music.rs"

# What the host lets a plugin do with a permission. The weightiest come first, a page keeps this order.
POWERS = {
    "MessageActions": "Send, edit and delete messages and add reactions in your name",
    "DiscordRestWrite": "Send a few kinds of requests to Discord in your name: hide link previews, change server notifications, pause invites, make or cancel friend invites and send greetings",
    "DiscordRestRead": "Ask Discord in your name for messages, reactions, profiles, friend invites and the devices you are logged in on",
    "OutgoingMessage": "Read, change or stop messages you send",
    "EditMessage": "Read and change the new text when you edit a message",
    "IncomingMessage": "Read messages from the chat and change or hide what you see of them",
    "Gateway": "Read what Discord tells your app while you are online, such as messages, friends, servers and who is in a voice channel",
    "DiscordRestIntercept": "Read the messages, reactions and profiles that Discord loads for you",
    "DiscordStoreRead": "Read what Discord keeps in memory, such as people, servers, channels, roles and friends",
    "ComposerRead": "Read what you type in the message box",
    "ComposerWrite": "Put text into the message box or replace what is there",
    "PickerSend": "See the GIF or sticker you pick, keep it from being sent and put text into the message box instead",
    "UploadFilename": "See and change the names of files you upload",
    "ReadStateActions": "Mark channels and servers as read",
    "PresenceControl": "Change your status and hide your activities from other people",
    "RpcIpc": "Show an activity on your profile",
    "TypingPolicy": "Keep Discord from telling others that you are typing",
    "HttpFetch": "Send and receive data over the internet, but only with a fixed list of websites",
    "AttachmentFetch": "Load files that were posted on Discord",
    "DownloadsWrite": "Save files in your Downloads folder",
    "OpenUrl": "See the links you click, change or stop them, and open pages in your browser or links in other apps",
    "LocalNotifier": "Send data to another program on the same computer",
    "MediaControl": "Control the Spotify app, with previous, play, pause and next",
    "Keybind": "React to hotkeys with arrow keys, F keys and a few other keys, never with letters or numbers",
    "UiTapText": "Read names and other text in Discord's window and change its words and colors",
    "UiTapLayout": "See parts of Discord's window, hide them and add its own buttons and text",
    "UiTapMouse": "React to your clicks in Discord's window",
    "ContextMenus": "Add entries to right-click menus",
    "Navigation": "See which channel is open and open other channels, messages and settings",
    "ClipboardWrite": "Copy text to your clipboard, without reading what is there",
    "NitroCapabilities": "Turn on Nitro features in your own app, such as emoji, stickers, themes and stream quality",
    "ClientPolicy": "Change how parts of Discord work, such as lists, animations, message buttons or warnings",
    "ClientUiPolicy": "Change how parts of Discord work, such as lists, animations, message buttons or warnings",
    "ClientExperiments": "Show Discord's hidden pages for experiments and developers",
    "InputPolicy": "Turn off the F1 key and pasting with the middle mouse button",
    "MessageAlertPolicy": "Mute the sound of new messages",
    "TelemetryPolicy": "Stop Discord from sending usage statistics and crash reports",
    "SystemBadge": "Hide the unread badge on Discord's icon",
    "Sound": "Swap ringtones and lower or mute Discord's sounds",
    "VoiceVolume": "Change how loud people and streams are",
    "VoiceCallIdle": "Keep Discord from ending a quiet call or moving you to another channel",
    "VoiceJoin": "Decide whether a click joins a voice channel",
    "StreamerMode": "Turn Streamer Mode on and off",
    "Narrator": "Read text aloud with the voice of your computer",
    "Notifications": "Show short pop-ups in Discord",
    "DynamicTheme": "Change the colors of Discord",
    "UiSurface": "Make Discord redraw its window, so that changes show",
    "SettingsPanelSnapshot": "Pass its settings and lists to Phencord, which uses them on your computer",
    "LocalStore": "Save its own data on your computer",
    "LocalTimezone": "See the time zone of your computer",
    "Time": "Read the clock and do something at regular intervals",
    "Timers": "Read the clock and do something at regular intervals",
}
NATIVE_POWER = "Run as part of Phencord, outside the sandbox, with no permission limits"
# What some plugins do that no permission says. For those that ask the internet these words replace the
# general ones, they say what is sent and name every website.
OWN_POWERS = {
    "dearrow": "Send the IDs of YouTube videos in your chats to sponsor.ajay.app, and take new thumbnails from dearrow-thumb.ajay.app",
    "decor": "Send the IDs of people whose profiles you open to decor.fieryflames.dev",
    "expression-manager": "Add, rename and delete emoji and rename and delete stickers on servers where you are allowed to",
    "music-rich-presence": "Send the username and API key you enter to ws.audioscrobbler.com, or the username to api.listenbrainz.org or a ListenBrainz server you choose, to learn which song is playing",
    "review-db": "Send your own ID, the IDs of people whose profiles you open and your ReviewDB key, if you enter one, to manti.vendicated.dev",
    "shiki-codeblocks": "Load your own theme from raw.githubusercontent.com, unpkg.com or cdn.jsdelivr.net",
    "user-messages-pronouns": "Send the IDs of people whose messages you load to pronoundb.org",
    "usrbg": "Load its list of banners from usrbg.is-hardly.online",
}

# Settings the program shows that change nothing people can see. Their values only reach style sheets and labels
# that nobody draws, or wait for something that Discord, a website or the program never tells the plugin.
WITHOUT_EFFECT = {
    "call-timer": ("showInHoverCard",),
    "fake-profile-themes": ("nitroFirst",),
    "platform-indicators": ("list", "badges", "colorMobileIndicator"),
    "review-db": ("hideBlockedUsers",),
    "role-color-everywhere": ("memberList", "voiceUsers"),
    "show-hidden-things": ("showInvitesPaused",),
    "show-me-your-name": ("friendNicknames",),
    "user-voice-show": ("showInUserProfileModal", "showInMemberList"),
    "usrbg": ("voiceBackground",),
}
# Discord asks once, while it starts, whether to send crash reports (wasm_bridge/restart.rs in the host).
ASKED_AT_START = "no-telemetry"
# Clearer words for settings whose description in the program is empty, wrong here or hard to understand.
ABOUT = {
    "account-panel-server-profile.prioritizeServerProfile": "Open your server profile with a left click and your main profile with a right click",
    "always-trust.file": "Skip the warning about potentially dangerous downloads",
    "anonymise-file-names.anonymiseByDefault": "Rename the files you upload. The plugin does nothing when this is off",
    "anonymise-file-names.method": "How the new names are made",
    "anonymise-file-names.randomisedLength": "How many random characters a name gets",
    "anonymise-file-names.consistent": "The name every file gets when Method is Consistent",
    "better-role-dot.bothStyles": "Color names too, not only the dot",
    "better-role-dot.copyRoleColorInProfilePopout": "Also copy the color when you click a role's dot on a profile",
    "better-search.defaultSort": "How results are sorted when your search does not say",
    "better-search.includeNsfw": "Include or leave out age-restricted channels when your search does not say",
    "better-search.showResultActions": "Show a button on each result that copies the message ID",
    "better-sessions.backgroundCheck": "Look for new logins while Discord is open, and tell you about them",
    "better-sessions.checkInterval": "How often to look for new logins",
    "better-settings.disableFade": "Skip the fade when pop-ups and dialogs open and close",
    "blur-nsfw.ignoredChannels": "IDs of channels that stay uncovered, separated by spaces or commas",
    "call-timer.format": "How the length of a call is written",
    "character-counter.colorEffects": "Turn the number yellow and then red as you get close to the limit",
    "client-theme.color": "Your color as a hex code with six characters",
    "client-theme.resetColor": "Use the standard color 313338 instead of yours",
    "copy-emoji-markdown.copyUnicode": "For standard emoji, copy the emoji itself. Off gives some common ones as a name like :alien:",
    "custom-commands.tagsList": 'One command as name=text, or several as {"hello":"Hi there","bye":"See you"}',
    "custom-commands.tagComponent": "A quick place for one more command, also as name=text",
    "custom-rpc.enablePresence": "Show the activity",
    "custom-rpc.config": "The same settings as JSON text, used for fields you leave empty",
    "custom-rpc.appName": "The name of the activity. Empty uses the application's own name",
    "custom-rpc.timestampMode": "Which time the activity shows",
    "custom-rpc.startTime": "Unix time in seconds, used when Timestamp Mode is Custom",
    "custom-rpc.endTime": "Unix time in seconds, used when Timestamp Mode is Custom",
    "custom-rpc.imageBig": "The name of a picture in your application, or a link that starts with https",
    "custom-rpc.imageSmall": "The name of a picture in your application, or a link that starts with https",
    "dearrow.replaceElements": "What to replace. Applies to messages loaded from now on",
    "dearrow.dearrowByDefault": "Replace titles and thumbnails right away",
    "decor.changeDecoration": "The code or address of a decoration. It only puts Decor Active on your own profile, where only you see it",
    "decor.agreedToGuidelines": "Agree to Decor's guidelines, which hides the line about them on profiles",
    "expression-manager.editAndDelete": "Add the entries that clone, rename and delete",
    "expression-manager.stickerCopyAndOpen": "Add the entries that copy the link of a sticker and open its picture",
    "expression-manager.cloneGuildId": "ID of the server that gets cloned emoji. Empty means the server you have open",
    "expression-manager.cloneEmojiName": "Name for cloned emoji, 2 to 32 letters, numbers or underscores",
    "expression-manager.renameValue": "The new name that Rename Guild Emoji and Rename Guild Sticker give",
    "expression-manager.stickerTagsValue": "Emoji or words that help find a sticker, set by Rename Guild Sticker. Empty keeps the old ones",
    "fakenitro.enable_emoji_bypass": "Send emoji that need Nitro, even where custom emoji are not allowed",
    "fakenitro.emoji_size": "Size of the emoji you send",
    "fakenitro.transform_emojis": "Show emoji sent this way like real emoji, only to you",
    "fakenitro.enable_sticker_bypass": "Send stickers that need Nitro, even where stickers are not allowed",
    "fakenitro.sticker_size": "Size of the stickers you send",
    "fakenitro.transform_stickers": "Show stickers sent this way like real stickers, only to you",
    "fakenitro.transform_compound_sentence": "Do the same in messages that also hold other text",
    "fakenitro.enable_stream_quality_bypass": "Share your screen in the quality that needs Nitro",
    "fakenitro.use_hyperlinks": "Hide the long address of the picture behind a short text",
    "fakenitro.hyperlink_text": "That short text. {{NAME}} becomes the name of the emoji, or the word sticker",
    "fakenitro.disable_embed_permission_check": "Turn off the warning you get in channels that show links without a picture",
    "fakenitro.enable_client_themes": "Unlock Nitro themes and app icons, only on your computer",
    "fix-images-quality.originalImagesInChat": "Load the originals of large images and GIFs too, which uses more data and memory",
    "greet-sticker-picker.greetMode": "Send a real greeting, or a normal message with the picture of the sticker",
    "ignore-activities.importCustomRPC": "Treat the activity from CustomRPC as if it were in Ids List",
    "ignore-activities.listMode": "Whitelist shows only the apps in Ids List. Blacklist hides them",
    "ignore-activities.idsList": "IDs or names of apps, separated by commas",
    "ignore-activities.ignorePlaying": "Hide games and most other apps",
    "ignore-activities.ignoreListening": "Hide what you listen to, for example on Spotify",
    "ignore-activities.ignoreCompeting": "Hide activities that say you are competing",
    "image-filename.showFullUrl": "Show the full link instead of the file name. GIFs always show the link",
    "image-zoom.invertScroll": "Reverse the direction of the mouse wheel",
    "implicit-relationships.sortByAffinity": "Put the people you interact with most on top. Off sorts by name",
    "irc-colors.lightness": "Change it if the colors are too light or too dark",
    "irc-colors.saturation": "Change it if the colors are too strong or too dull",
    "irc-colors.applyColorOnlyInDms": "Meant to color names only in direct messages, but leaves all names uncolored for now",
    "loading-quotes.enablePluginPresetQuotes": "Use the jokes that come with the plugin",
    "loading-quotes.additionalQuotes": "Your own lines, separated by the character below",
    "loading-quotes.additionalQuotesDelimiter": "The character between your lines",
    "mention-avatars.showAtSymbol": "Keep the @ in front of the name",
    "message-latency.latency": "Mark messages that took at least this long to arrive",
    "message-latency.detectDiscordKotlin": "Also mark every message from an old Discord app on Android",
    "message-link-embeds.messageBackgroundColor": "Make the stripe at the side of the preview gray instead of blue",
    "message-link-embeds.listMode": "Blacklist skips what is in ID List. Whitelist shows previews only for what is in it",
    "message-link-embeds.idList": "IDs of servers, channels or people, separated by commas",
    "message-link-embeds.clearMessageCache": "Type anything here to forget the messages the plugin remembers",
    "message-logger.logEdits": "Keep the old text of edited messages",
    "message-logger.inlineEdits": "Show the old text above the message. Off shows it in a box under the message",
    "message-logger.ignoreGuilds": "Comma-separated list of server IDs to ignore",
    "more-quick-reactions.reactionCount": "How many quick reactions appear over a message",
    "music-rich-presence.scrobblerBackend": "The service that knows what you listen to",
    "music-rich-presence.instanceBaseURL": "Address of your own ListenBrainz server",
    "music-rich-presence.instanceAPIBaseUrl": "Address of the API of your own ListenBrainz server",
    "music-rich-presence.username": "Your name on Last.fm or ListenBrainz",
    "music-rich-presence.shareUsername": "Show a link to your Last.fm or ListenBrainz profile",
    "music-rich-presence.clickableLinks": "Add a View Track button that opens the page of the song",
    "music-rich-presence.hideWithSpotify": "Show nothing while Spotify is your activity",
    "music-rich-presence.hideWithActivity": "Show nothing while you have any other activity",
    "music-rich-presence.statusName": "Your own name for the activity. {artist}, {album} and {title} are not filled in yet",
    "music-rich-presence.statusDisplayType": "What the member list says about the music",
    "music-rich-presence.nameFormat": "What the activity is called",
    "music-rich-presence.missingArt": "What to show when a song has no cover. The large logo works only with Last.fm",
    "music-rich-presence.showLogo": "Show the small Last.fm logo next to the cover. ListenBrainz has none here",
    "music-rich-presence.showAlbumCover": "Show the cover of the album instead of a placeholder",
    "new-guild-settings.guild": "Mute the new server",
    "new-guild-settings.messages": "Which messages notify you",
    "new-guild-settings.highlights": "Turn off highlights, which tell you about busy chats",
    "no-blocked-messages.ignoreMessages": "Also empty new messages from these people as they arrive",
    "no-blocked-messages.applyToIgnoredUsers": "Include people you ignored, not only those you blocked",
    "no-pending-count.hideFriendRequestsCount": "Hide the number of people who want to be your friend",
    "no-pending-count.hideMessageRequestsCount": "Hide the number on Message Requests",
    "no-pending-count.hidePremiumOffersCount": "Hide the badge for Nitro offers",
    "no-reply-mention.userList": "IDs of people for Should Ping Listed, separated by commas or spaces",
    "no-reply-mention.roleList": "IDs of roles for Should Ping Listed, separated by commas or spaces",
    "no-reply-mention.shouldPingListed": "What the two lists mean",
    "no-server-emojis.shownEmojis": "Which emoji the suggestions show while you type",
    "no-telemetry.disableAnalytics": "Block usage statistics, and clean Discord links in your messages",
    "no-telemetry.enableSentry": "Let Discord send crash reports. Needs a restart",
    "notification-volume.notificationVolume": "How loud message, call and interface sounds are",
    "open-in-app.itunes": "Open Apple Music links in the Music app or iTunes",
    "permissions-viewer.permissionsSortOrder": "Which role is named when more than one gives the same permission",
    "quick-reply.shouldMention": "Whether your reply pings the person. Add Shift to Ctrl+Up or Ctrl+Down for the opposite",
    "quick-reply.ignoreBlockedAndIgnored": "Skip messages from people you blocked or ignored",
    "relationship-notifier.offlineRemovals": "Also tell you at startup who removed you while Discord was closed",
    "relationship-notifier.friendRequestCancels": "Notify when a friend request is taken back or declined, also when you did it yourself",
    "replace-google-search.customEngineURL": "The search address of your own engine. What you search for is added at the end",
    "replace-google-search.replacementEngine": "The search engine that opens instead of Google",
    "review-db.authorize": "The key to your ReviewDB account. Reading reviews works without it",
    "review-db.notifyReviews": "Tell you at startup how many reviews you have",
    "review-db.showWarning": "Show a reminder to be respectful above the reviews",
    "role-color-everywhere.chatMentions": "Show role colors in the mentions in chat",
    "role-color-everywhere.reactorsList": "Show role colors in the list of people who reacted",
    "send-timestamps.replaceMessageContents": "Turn the times in your messages into timestamps. The plugin does nothing when this is off",
    "shiki-codeblocks.theme": "Colors for the code",
    "shiki-codeblocks.customTheme": "Link to a VS Code theme, a JSON file on raw.githubusercontent.com, unpkg.com or cdn.jsdelivr.net",
    "show-all-message-buttons.noReactions": "Leave the quick reactions out of the row",
    "show-connections.iconSize": "Changes only the space around the icons for now, not the icons",
    "show-connections.iconSpacing": "Space between the icons",
    "show-hidden-channels.channelFilter": "Which hidden channels to list",
    "show-hidden-things.showTimeouts": "Mark timed-out people in the member list",
    "show-hidden-things.showModView": "Add Mod View to the right-click menu of people on every server",
    "show-me-your-name.inReplies": "Also change the names in reply previews",
    "show-timeout-duration.displayStyle": "Where the time shows. In the Tooltip shows only an icon, without the time",
    "silent-message-toggle.persistState": "Keep the bell on when you open another channel",
    "silent-message-toggle.autoDisable": "Turn the bell off again after one silent message",
    "silent-typing.isEnabled": "Hide that you are typing",
    "silent-typing.showTypingIn": "IDs of channels where others may see it, separated by commas",
    "super-reaction-tweaks.superReactByDefault": "Open the reaction picker on Super Reactions",
    "text-replace.stringRules": 'One rule such as find=>replace, or several as [{"find":"a","replace":"b"}]',
    "text-replace.regexRules": "The same with regular expressions, such as /pattern/gi=>replace",
    "typing-indicator.indicatorMode": "The first two both show dots. Avatars shows how many people are typing",
    "unlocked-avatar-zoom.zoomMultiplier": "How much further you can zoom in",
    "user-voice-show.showInMessages": "Show the channel next to names in chat. Applies to messages loaded from now on",
    "usrbg.nitroFirst": "USRBG banner also marks people who have a Nitro banner",
    "vc-narrator.voice": "Name of a voice on your computer. Empty uses the standard voice",
    "vc-narrator.volume": "How loud the voice is. 1 is the loudest",
    "vc-narrator.rate": "How fast the voice speaks",
    "vc-narrator.sayOwnName": "Say your own name when you join, leave or mute yourself",
    "vc-narrator.latinOnly": "Say only the Latin letters and digits of a name",
    "vc-narrator.joinMessage": "What it says when somebody joins. {{USER}} becomes the name",
    "vc-narrator.leaveMessage": "What it says when somebody leaves",
    "vc-narrator.moveMessage": "What it says when you go to another channel. {{CHANNEL}} becomes its name",
    "vc-narrator.muteMessage": "What it says when you mute yourself",
    "vc-narrator.unmuteMessage": "What it says when you unmute yourself",
    "vc-narrator.deafenMessage": "What it says when you deafen yourself",
    "vc-narrator.undeafenMessage": "What it says when you undeafen yourself",
    "view-icons.format": "File type of still pictures. Animated ones are always webp",
    "view-icons.imgSize": "How large the picture opens, in pixels",
    "view-raw.messageContextMenu": "Add View Raw to the right-click menu of messages",
    "view-raw.showRawMessage": "Show a button on messages that copies their data. Message Context Menu needs it too",
    "view-raw.showRawGuild": "Add View Raw to the right-click menu of servers and channels",
    "view-raw.showRawUser": "Add View Raw to the right-click menu of people",
    "volume-booster.multiplier": "How much louder it gets. 2x lifts the loudest volume from 200% to 400%",
    "xs-overlay.webSocketPort": "The port XSOverlay listens on",
    "xs-overlay.preferUDP": "Turn this on for an old XSOverlay that cannot use WebSockets",
    "xs-overlay.pingColor": "Color of mentions of people",
    "xs-overlay.channelPingColor": "Color of mentions of channels",
    "xs-overlay.soundPath": "The sound it plays. Write default, warning or error",
    "xs-overlay.timeout": "How long a message stays on screen",
    "xs-overlay.lengthBasedTimeout": "Keep long messages on screen longer",
    "xs-overlay.opacity": "How solid a message looks. 0 cannot be seen",
    "xs-overlay.volume": "How loud the sound is. 1 is the loudest",
}
UNITS = {"min": " minutes", "s": " seconds"}

HEADING = re.compile(r"^## (.+)$")
CELL = re.compile(r"(.+?)(?: \*(.+)\*)?")
WORDS = re.compile(r"(?<=[a-z\d])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z]{2})")
TOKEN = re.compile(r'//[^\n]*|"(?:[^"\\]|\\.)*"|-?\d[\w.]*|\w+(?:::\w+)*!?|\S', re.DOTALL)
ATTRIBUTE = re.compile(r"#\[(?:phencord_sdk::)?(plugin(?:_v\d+)?\()")
SETTINGS_TYPE = re.compile(r"\btype Settings = (\w+);")
NATIVE_SETTING = re.compile(r'b\.(?:switch_row|card_title)\((?:\s*"[^"]*",)?\s*"([^"]+)".*?\bfn_cfg\.(\w+)', re.DOTALL)
EXAMPLE_IDS = re.compile(r"\d{15,}(?:,\d{15,})*")
WEBSITE = re.compile(r"[\w-]+(?:\.[\w-]+)+")


@dataclass(frozen=True)
class Setting:
    label: str
    default: str
    choices: tuple[str, ...]
    # What it does in one short sentence. Empty when that would only repeat the label.
    about: str = ""


@dataclass(frozen=True)
class Plugin:
    name: str
    words: str
    slug: str
    group: str
    does: str
    limits: str
    marks: dict[str, str]
    settings: tuple[Setting, ...]
    powers: tuple[str, ...]
    hosts: tuple[str, ...]
    is_native: bool
    is_on: bool
    needs_restart: bool
    source: str
    # Labels of the settings that the program shows and that do nothing.
    silent: tuple[str, ...] = ()


def tokens_of(code):
    return deque(token for token in TOKEN.findall(code) if not token.startswith("//"))


def text_of(literal):
    """The text of a Rust string literal. A backslash at the end of a line joins it with the next one."""
    return re.sub(r"\\(?:\n\s*|(.))", lambda escape: escape[1] or "", literal[1:-1])


def group_of(tokens, end, code, names):
    """Everything up to the closing bracket, as a list and as the `name = value` or `name: value` pairs."""
    values, pairs = [], {}
    while tokens[0] != end:
        if tokens[0] == ",":
            tokens.popleft()
        elif tokens[1] in "=:":
            name = tokens.popleft()
            tokens.popleft()
            pairs[name] = value_of(tokens, code, names)
        else:
            values.append(value_of(tokens, code, names))
    tokens.popleft()
    return values, pairs


def skip_methods(tokens):
    """`.to_owned()` and the like do not change what a value says."""
    while tokens and tokens[0] == ".":
        tokens.popleft()
        tokens.popleft()
        depth = 0
        while tokens and (depth or tokens[0] == "("):
            depth += {"(": 1, ")": -1}.get(tokens.popleft(), 0)


def value_of(tokens, code, names=None):
    """Reads the Rust value in front of `tokens`. Constants and small helper functions are looked up in `code`."""
    names = names or {}
    token = tokens.popleft()
    if token in ("&", "vec!"):
        return value_of(tokens, code, names)
    if token in "([":
        value = group_of(tokens, {"(": ")", "[": "]"}[token], code, names)[0]
    elif token[0] == '"':
        value = text_of(token)
    elif re.match(r"-?\d", token):
        value = float(re.match(r"-?[\d_.]+", token)[0].replace("_", ""))
    elif token in ("true", "false"):
        value = token == "true"
    elif tokens and tokens[0] == "{":
        tokens.popleft()
        value = group_of(tokens, "}", code, names)[1]
    elif tokens and tokens[0] == "(":
        tokens.popleft()
        values, pairs = group_of(tokens, ")", code, names)
        value = pairs or called(token, values, code)
    else:
        value = names[token] if token in names else constant(token, code)
    skip_methods(tokens)
    return value


def called(name, values, code):
    """`String::new()` is an empty text, a wrapper like `SettingKind::Bool(true)` is what it holds."""
    helper = re.search(rf"\bfn {name}\(([^)]*)\)[^{{]*\{{(.*?)\n\}}", code, re.DOTALL)
    if helper:
        return value_of(tokens_of(helper[2]), code, dict(zip(re.findall(r"(\w+):", helper[1]), values)))
    return values[0] if values else ""


def constant(name, code):
    found = re.search(rf"\bconst {name}: [^=]+= (.*?);\n", code, re.DOTALL)
    return value_of(tokens_of(found[1]), code) if found else name


def digits(number):
    return f"{number:.2f}".rstrip("0").rstrip(".")


def spoken_number(number, unit, limits=()):
    """`limits` are the smallest and the largest number people can set."""
    # The only moments people can set are those of CustomRPC, and there 0 stands for none.
    if unit == "s" and not number:
        return "not set"
    sign = "" if unit in UNITS else unit
    span = " (from {} to {})".format(*(digits(limit) + sign for limit in limits)) if limits else ""
    return digits(number) + UNITS.get(unit, unit) + span


def spoken_about(description, label):
    """One short sentence, or nothing when it only says the label again."""
    words = re.sub("^Whether to (.)", lambda start: start[1].upper(), description).rstrip(".")
    bare = [re.sub(r"\W", "", text).lower() for text in (words, label)]
    return "" if bare[0] in ("", bare[1]) else f"{words}."


def setting_of(entry, about=None):
    """A `#[setting(..)]` attribute and a `SettingDef { .. }` say the same with other names."""
    kind = entry.get("kind", entry)
    if isinstance(kind, bool):
        kind = {"default": kind}
    default = kind["default_val"] if "default_val" in kind else kind["default"]
    pairs = [tuple(option.values()) if isinstance(option, dict) else tuple(option) for option in kind.get("options", ())]
    labels = {pair[-1]: pair[0] for pair in pairs}
    if isinstance(default, bool):
        spoken = "on" if default else "off"
    elif isinstance(default, float):
        spoken = spoken_number(default, kind.get("unit", ""), (kind["min"], kind["max"]) if "max" in kind else ())
    elif default in ("", "[]"):
        spoken = "empty"
    else:
        spoken = "an example ID" if EXAMPLE_IDS.fullmatch(default) else labels.get(default, default)
    return Setting(entry["label"], spoken, tuple(labels.values()), spoken_about(about or entry.get("description", ""), entry["label"]))


def settings_of(folder, code):
    """In the order of the program: those that change something, then the labels of those that do nothing."""
    owner = SETTINGS_TYPE.search(code)[1]
    if owner == "NoSettings":
        return (), ()
    by_hand = re.search(rf"\bimpl (?:phencord_sdk::)?Settings for {owner} \{{.*?\b(vec!.*?)\n\}}\n", code, re.DOTALL)
    if by_hand:
        entries = value_of(tokens_of(by_hand[1]), code)
    else:
        fields = re.search(rf"\bstruct {owner} \{{(.*?)\n\}}\n", code, re.DOTALL)[1]
        entries = [value_of(tokens_of(part), code) for part in re.split(r"#\[(?=setting\()", fields)[1:]]
    silent = WITHOUT_EFFECT.get(folder, ())
    works = tuple(setting_of(entry, ABOUT.get(f"{folder}.{entry['key']}")) for entry in entries if entry["key"] not in silent)
    return works, tuple(entry["label"] for entry in entries if entry["key"] in silent)


def powers_of(permissions, own=""):
    """Words for the permissions, the weightiest first. An unknown permission has to get its words."""
    if unknown := set(permissions) - set(POWERS):
        raise ValueError(f"no words for the permissions {sorted(unknown)}")
    names = set(permissions) - ({"HttpFetch"} if own else set())
    return tuple(dict.fromkeys(([own] if own else []) + [words for name, words in POWERS.items() if name in names]))


def hosts_of(folder, permissions, code, root):
    """The websites a plugin can ask and that its own words do not name yet.

    The host lets every plugin with HttpFetch ask the same ones. This one uses those that its code names."""
    allowed = []
    if folder == "music-rich-presence":
        allowed = re.findall(r'"https://((?:ws|api)\.[\w.]+)', (root / MUSIC).read_text(encoding="utf-8"))
    elif "HttpFetch" in permissions:
        rules = re.findall(r'\bhost_rule\(\s*"([^"]+)"', (root / HTTP_HOSTS).read_text(encoding="utf-8"))
        allowed = [host for host in rules if re.search(rf'(?:"|//){re.escape(host)}\b', code)]
    named = tuple(WEBSITE.findall(OWN_POWERS.get(folder, "")))
    return tuple(host for host in allowed if not host.endswith(named))


def read_code(folder):
    """The sources of a plugin without its tests, which name permissions, hosts and settings of their own."""
    sources = folder / "src"
    paths = sorted(path for path in sources.rglob("*.rs") if not path.relative_to(sources).parts[0].startswith("test"))
    return "\n".join(path.read_text(encoding="utf-8").split("#[cfg(test)]\nmod ")[0] for path in paths)


def wasm_plugins(root):
    """What the code says about each plugin in the sandbox, by the name on the Plugins page."""
    found = {}
    for folder in sorted((root / WASM).iterdir()):
        code = read_code(folder)
        attribute = ATTRIBUTE.search(code)
        if not attribute:
            continue
        about = value_of(tokens_of(code[attribute.start(1) :]), "")
        permissions = about.get("needs", []) + about.get("needs_v2", [])
        settings, silent = settings_of(folder.name, code)
        found[about["name"]] = {
            "settings": settings,
            "silent": silent,
            "powers": powers_of(permissions, OWN_POWERS.get(folder.name, "")),
            "hosts": hosts_of(folder.name, permissions, code, root),
            "is_native": False,
            "is_on": about.get("default_enabled", False),
            "needs_restart": about.get("requires_restart", False) or folder.name == ASKED_AT_START,
            "source": f"{WASM}/{folder.name}",
        }
    return found


def native_plugin(root):
    """FakeNitro has a window of its own and keeps its defaults in the settings file of Phencord."""
    spec = re.search(r"\bFAKENITRO_SPEC\b.*?\n\};", (root / NATIVE_SPEC).read_text(encoding="utf-8"), re.DOTALL)[0]
    code = native_code(root)
    defaults = re.search(r"impl Default for FakeNitroConfig \{.*?\n +(Self \{.*?)\n   \}", code, re.DOTALL)[1]
    defaults = value_of(tokens_of(defaults), code)
    sizes = tuple(spoken_number(size, "px") for size in constant("MEDIA_SIZES", code))
    settings = []
    for label, field in NATIVE_SETTING.findall((root / NATIVE_WINDOW).read_text(encoding="utf-8")):
        unit = "px" if field.endswith("_size") else ""
        plain = setting_of({"label": label, "default": defaults[field], "unit": unit}, ABOUT[f"fakenitro.{field}"])
        settings.append(Setting(label, plain.default, sizes if unit else (), plain.about))
    permissions = [name.title().replace("_", "") for name in re.findall(r"\bHookCaps::(\w+)", spec)]
    return {
        "settings": tuple(settings),
        "powers": powers_of(permissions, NATIVE_POWER),
        "hosts": (),
        "is_native": True,
        "is_on": bool(re.search(r"default_enabled:\s+true", spec)),
        "needs_restart": bool(re.search(r"requires_restart:\s+true", spec)),
        "source": NATIVE,
    }


def native_code(root):
    return "\n".join((root / path).read_text(encoding="utf-8") for path in (NATIVE_DEFAULTS, f"{NATIVE}/state.rs"))


def read_rows(root):
    """The rows of docs/PLUGINS.md as (heading, name, text of the plugin, marks), without marks for those that wait."""
    group, rows = "", []
    for line in (root / docs.LIST).read_text(encoding="utf-8").splitlines():
        if heading := HEADING.match(line):
            group = heading[1]
        if row := docs.ROW.match(line):
            marks = docs.MARKS.match(line)
            text = line[row.end() : marks.start(1) if marks else len(line)].strip(" |")
            rows.append((group, row[1], text, marks.groups() if marks else ()))
    return rows


def in_words(name):
    """The way people write it when they search. FakeNitro is one word for everybody."""
    words = WORDS.sub(" ", name)
    return name if words == name or name == docs.NATIVE else words[0].upper() + words[1:]


def slug_of(name):
    return in_words(name).lower().replace(" ", "-")


def read_plugins(root):
    """The plugins that do something on at least one system, in the order of docs/PLUGINS.md."""
    code = {docs.NATIVE: native_plugin(root), **wasm_plugins(root)}
    plugins = []
    for group, name, text, marks in read_rows(root):
        if marks:
            does, limits = CELL.fullmatch(text).groups()
            systems = {system: MARKS[mark] for system, mark in zip(SYSTEMS, marks)}
            texts = {"group": group, "does": does.rstrip(".") + ".", "limits": limits or ""}
            plugins.append(Plugin(name, in_words(name), slug_of(name), marks=systems, **texts, **code[name]))
    return plugins


def read_waiting(root):
    return [(name, text) for _, name, text, marks in read_rows(root) if not marks]


def read_totals(root):
    marks = [marks for *_, marks in read_rows(root)]
    working = [row for row in marks if row]
    totals = {system: sum(mark != "-" for mark in column) for system, column in zip(SYSTEMS, zip(*working))}
    return totals | {"all": len(marks), "waiting": len(marks) - len(working)}
