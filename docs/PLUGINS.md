# Built-in plugins

Phencord comes with 141 built-in plugins. [FakeNitro](#emoji-stickers-and-gifs) and [NoTrack](#privacy) are on after the installation, all others wait until you switch them on in **User Settings > Phencord Settings > Plugins**. Most start right away, and Discord tells you when one needs a restart.

Names and ideas come from [Vencord](https://github.com/Vendicated/Vencord), so a plugin you know from there has the same name here. These versions are written in Rust for Phoenix, and some do less than the original. The list says what each one does **here**.

| | Windows | Mac, Apple Silicon | Mac, Intel | Linux |
|---|:--:|:--:|:--:|:--:|
| Plugins that do something useful today | 124 | 125 | 64 | 44 |

✓ works, *part* works in part, - does not work there. Windows and Linux mean the usual 64-bit PC. On Windows and Linux for ARM Phencord has no settings pages yet, so plugins cannot be switched on there.

The list was written from the code of each plugin and checked against Discord 2.0.102043. Nobody has tried every plugin by hand on every system, and on an Intel Mac nobody has tried any yet. If one behaves differently for you, please [open an issue](https://github.com/aerosstube/phencord/issues/new).

## Reading chat

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **BetterSearch** | Sets a default order for message search and copies message IDs from results | ✓ | ✓ | - | - |
| **FullSearchContext** | Adds jump, copy link and copy ID to the right-click menu of search results. *No reply, reaction, edit or delete entries.* | ✓ | ✓ | - | - |
| **iLoveSpam** | Shows messages by accounts Discord marked as spammers instead of collapsing them | ✓ | ✓ | ✓ | - |
| **JumpToTop** | Puts a button in the channel header that opens the oldest message | ✓ | ✓ | - | - |
| **MentionAvatars** | Puts a small picture into each mention, the avatar or the role's icon | - | ✓ | - | - |
| **MessageLatency** | Adds the sending delay to messages that arrived late, two seconds or more. *Marks only messages from other people, not your own.* | ✓ | ✓ | ✓ | - |
| **MessageLinkEmbeds** | Shows the author and text of a linked message under the link. *Only if Discord has already loaded the linked message since it started.* | ✓ | ✓ | ✓ | - |
| **MessageLogger** | Shows the crossed-out old text above messages that other people edited. *Keeps edits, not deleted messages, and forgets them after a restart.* | ✓ | ✓ | ✓ | - |
| **NoBlockedMessages** | Removes messages of people you blocked or ignored from the chat. *On an Intel Mac only Ignore Messages works, and it leaves empty messages.* | ✓ | ✓ | part | - |
| **NoUnblockToJump** | Takes you straight to messages from blocked or ignored people, without a warning window | ✓ | ✓ | ✓ | ✓ |
| **RevealAllSpoilers** | Opens every spoiler of a message on Ctrl-click, add Shift for the whole channel | ✓ | ✓ | - | - |
| **ShikiCodeblocks** | Colors code in chat like a code editor, with ten themes or your own. *Only for code blocks that name their language.* | ✓ | ✓ | - | ✓ |
| **ShowAllMessageButtons** | Shows the full button row on a hovered message without pressing Shift | ✓ | ✓ | ✓ | - |
| **ValidUser** | Replaces unknown-user mentions in messages with the person's name | ✓ | ✓ | - | - |
| **WhoReacted** | Writes up to three names of people who reacted beside each reaction | ✓ | ✓ | - | - |

## Writing messages

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **CharacterCounter** | Shows how many of 2000 characters you have typed, in red near the limit. *Always counts to 2000, also with Nitro.* | ✓ | ✓ | - | - |
| **CustomCommands** | Turns short commands like /hello into text you saved, also inside edits. *Write your commands as name=text in the plugin settings first.* | ✓ | ✓ | ✓ | ✓ |
| **NoMaskedUrlPaste** | Pastes a link over selected text as is, without making the text clickable | ✓ | ✓ | ✓ | - |
| **NoReplyMention** | Turns off the ping in every reply, except for people and roles you list | ✓ | ✓ | ✓ | ✓ |
| **PreviewMessage** | Adds an eye button that shows your unsent message in a small pop-up. *One short line of text, without images or embeds.* | ✓ | ✓ | - | - |
| **QuickMention** | Adds a button on messages that puts the author's mention into your text | ✓ | ✓ | - | - |
| **QuickReply** | Picks a message to answer with Ctrl+Up and Ctrl+Down. *The pick shows only in a small notice; macOS may reserve these keys.* | ✓ | ✓ | - | - |
| **SendTimestamps** | Turns a time you type into one that everybody sees in their own zone. *Type it in backticks or after /ts, there is no button.* | ✓ | ✓ | ✓ | ✓ |
| **SilentMessageToggle** | Puts a bell button by the message box for sending without a notification | ✓ | ✓ | - | ✓ |
| **SpotifyShareCommands** | Makes a Spotify link from an address or ID typed after /track, /album, /artist. *Cannot read the current song, always add an address or ID after the command.* | ✓ | ✓ | ✓ | ✓ |
| **TextReplace** | Swaps words in the messages you send, following rules you write yourself. *Comes without rules, you type them in as find=>replace.* | ✓ | ✓ | ✓ | ✓ |
| **Unindent** | Removes the shared indent from code blocks in messages you send or edit | ✓ | ✓ | ✓ | ✓ |

## Emoji, stickers and GIFs

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **BetterGifAltText** | Gives GIFs a description made from their file name or link | ✓ | ✓ | ✓ | - |
| **BetterGifPicker** | Opens the GIF picker on your favorites | ✓ | ✓ | - | ✓ |
| **CopyEmojiMarkdown** | Copies emojis as text with name and ID, by right-click on message or picker | ✓ | ✓ | - | - |
| **ExpressionManager** | Clones emojis to your server, saves, renames or deletes emojis and stickers by right-click. *Stickers cannot be cloned, new names are typed in the plugin settings.* | ✓ | ✓ | - | - |
| **FakeNitro** | Sends emoji and stickers of any server as pictures, opens Nitro themes, app icons and stream quality. *Others get a picture or a link, not a real emoji.* | ✓ | ✓ | ✓ | part |
| **FavoriteEmojiFirst** | Lists your favorite emoji on top when you type a colon and a name | ✓ | ✓ | ✓ | ✓ |
| **GifPaste** | Puts a chosen GIF's link in the message box so you can add text | ✓ | ✓ | - | - |
| **GreetStickerPicker** | Sends a greeting sticker by right click or by typing /greet. *No list to pick from; another sticker needs its ID after /greet.* | part | part | - | - |
| **MoreQuickReactions** | Lets you choose how many quick reactions appear over a message, up to 42 | ✓ | ✓ | ✓ | - |
| **NoServerEmojis** | Leaves only standard emoji in the suggestions shown while you type. *The option for emoji of the current server gives wrong results.* | ✓ | ✓ | ✓ | ✓ |
| **petpet** | Saves a petting GIF of an avatar or image to Downloads with /petpet. *Takes only PNG images from Discord and does not send the GIF. An Intel Mac shows no message when it is saved.* | ✓ | ✓ | part | - |
| **StickerPaste** | Puts a picked sticker into the message box, so you can add text first. *The sticker looks like a text code until you send.* | ✓ | ✓ | - | - |
| **SuperReactionTweaks** | Opens the reaction picker on Super Reactions and sets how many play together | ✓ | ✓ | ✓ | - |

## Images, files and links

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **AlwaysTrust** | Opens risky file downloads without the warning Discord normally shows first | ✓ | ✓ | - | - |
| **AnonymiseFileNames** | Renames files you upload to random characters, a fixed word or a timestamp | ✓ | ✓ | part | ✓ |
| **BetterUploadButton** | Opens the file picker when you click plus, Shift and click opens the menu | - | ✓ | - | - |
| **CopyFileContents** | Puts a button on text and code files that copies everything inside. *Only for files up to 256 KB.* | ✓ | ✓ | - | - |
| **Dearrow** | Replaces clickbait YouTube titles and preview pictures with ones suggested by DeArrow users. *A video changes only when its message loads again, not at first sight.* | part | part | part | - |
| **DirectFileDownload** | Saves attachments straight to your Downloads folder, without a browser tab. *Common pictures, audio, video, PDF, TXT, JSON and ZIP, up to 64 MB. An Intel Mac has no menu entry and shows no message.* | ✓ | ✓ | part | - |
| **FixImagesQuality** | Loads original images in chat, and lossless copies of very large ones. *Uses more data; pictures already loaded stay as they are.* | ✓ | ✓ | ✓ | - |
| **HideMedia** | Adds a button that hides the pictures, files and embeds of one message | ✓ | ✓ | - | ✓ |
| **ImageFilename** | Writes the file name, or the full link, on pictures and GIFs in chat. *The text is always visible, not only when you hover.* | ✓ | ✓ | - | part |
| **ImageLink** | Keeps the address visible when a message holds nothing but a picture link | ✓ | ✓ | ✓ | part |
| **ImageZoom** | Zooms images in the viewer up to 50 times, with adjustable wheel speed | ✓ | ✓ | ✓ | ✓ |
| **NoMosaic** | Stacks the pictures of one message under each other, uncropped, instead of tiling them | ✓ | ✓ | - | ✓ |
| **OpenInApp** | Sends Spotify, Steam, Epic Games, Tidal and Apple Music links to their desktop apps | ✓ | ✓ | ✓ | - |
| **ReplaceGoogleSearch** | Opens Google search links in another engine, such as DuckDuckGo or your own. *Changes nothing until you choose an engine in the settings.* | ✓ | ✓ | ✓ | - |
| **ReverseImageSearch** | Adds Google Lens, TinEye, Yandex and three more searches to the image menu | ✓ | ✓ | - | - |
| **UnsuppressEmbeds** | Adds a message button that hides link previews or brings them back. *On other people's messages only where you may manage messages.* | ✓ | ✓ | - | - |

## Voice and sound

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **CallTimer** | Tells you in a pop-up how long a call lasted once you leave. *There is no running timer during the call.* | part | part | part | - |
| **DisableCallIdle** | Keeps you in a quiet call and stops the move to the AFK channel. *On Linux only the direct call part works.* | ✓ | ✓ | ✓ | part |
| **SecretRingToneEnabler** | Plays Discord's rare ringtone for calls, or the Snow Halation one if you choose | ✓ | ✓ | - | - |
| **SpotifyControls** | Adds Previous, Play and Next buttons for the Spotify app to Phencord settings. *The track title does not show, and the buttons sit only in settings.* | part | part | part | - |
| **UserVoiceShow** | Adds the voice channel somebody is in to their name in chat. *Set when a message loads and not updated later; two other settings do nothing.* | ✓ | ✓ | ✓ | - |
| **VcNarrator** | Says aloud who joins or leaves your voice channel, and your own mutes | ✓ | ✓ | ✓ | - |
| **VoiceChatDoubleClick** | Connects you to a voice channel only after two quick clicks | ✓ | ✓ | ✓ | - |
| **VoiceMessages** | Turns on Discord's own voice message recording on your computer | ✓ | ✓ | ✓ | - |
| **VolumeBooster** | Makes people and streams much louder once their volume slider passes 100%. *The slider still ends at 200%, real volume reaches 400% by default.* | ✓ | ✓ | ✓ | - |

## Servers and channels

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **BetterFolders** | Closes the other server folders when you open one. *Turn on Close Others first, there is no separate folder sidebar.* | ✓ | ✓ | ✓ | ✓ |
| **ForceOwnerCrown** | Puts a gold crown by the server owner in the member list. *Not next to names in chat.* | ✓ | ✓ | - | - |
| **KeepCurrentChannel** | Reopens your last channel when Discord starts or you switch accounts | ✓ | ✓ | - | - |
| **MutedServersActivityBadge** | Shows the small activity icon, such as for voice chats, on muted servers too | ✓ | ✓ | ✓ | ✓ |
| **OverrideForumDefaults** | Opens forums as list or gallery and sorted the way you choose | ✓ | ✓ | ✓ | ✓ |
| **PauseInvitesForever** | Adds server menu entries that pause invites for a day or resume them. *Lasts 24 hours, not forever, and needs the Manage Server permission.* | ✓ | ✓ | - | - |
| **PlainFolderIcon** | Shows closed server folders as one folder symbol in the folder's color | ✓ | ✓ | - | ✓ |
| **ServerInfo** | Shows member, channel and role counts and the boost level from a server's menu. *Only a short pop-up, the card in Phencord settings stays empty.* | part | part | - | - |
| **ServerListIndicators** | Shows how many friends are online, how many servers you have, or both | ✓ | ✓ | - | - |
| **ShowHiddenChannels** | Lists channels you have no access to and who sits in the voice ones. *Real names, topics and messages stay hidden, Discord does not send them.* | ✓ | ✓ | part | part |
| **ShowHiddenThings** | Marks timed-out people in the member list and adds a Mod View menu item. *Does not mark servers with paused invites yet.* | part | part | part | part |
| **TypingIndicator** | Marks channels, direct messages and servers where somebody is typing. *Shows dots or a number, no avatars.* | ✓ | ✓ | - | - |

## People and profiles

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **AccountPanelServerProfile** | Opens your profile for the open server when you right-click your name, bottom left | ✓ | ✓ | - | - |
| **AlwaysExpandRoles** | Shows all roles of a person in the profile right away | ✓ | ✓ | ✓ | ✓ |
| **Decor** | Shows a small Decor label on profiles of people who use the Decor service. *Avatar decorations are not drawn, you only get this label and a sign-in button.* | part | part | - | part |
| **EditUsers** | Gives people a nickname, tag and name color that only you see. *Set with the /edituser command and the ID of the person.* | ✓ | ✓ | - | part |
| **FakeProfileThemes** | Turns two colors into invisible text for your bio with the /fakeprofiletheme command. *Profiles in Phencord stay uncolored, only other mods can show the colors.* | part | part | part | - |
| **FriendInvites** | Makes, lists and cancels friend invite links through commands typed in the message box. *Type the whole command yourself, for example /friendinvite create.* | ✓ | ✓ | - | - |
| **ImplicitRelationships** | Ranks people you deal with often but have not added as friends. *Opens with /implicit-relationships, may stop once it tracks more than about 60 people.* | ✓ | ✓ | - | - |
| **MutualGroupDMs** | Adds the group chats you share with someone to their right-click menu. *Shows up to four, and nothing on the profile itself.* | part | part | - | - |
| **NoProfileThemes** | Shows profiles in the normal Discord colors instead of their Nitro ones. *Your own profile loses its colors on your screen too.* | ✓ | ✓ | - | - |
| **PlatformIndicators** | Adds a computer, phone or browser icon after names in chat messages. *Shows in chat only, not in the member list or on profiles.* | ✓ | ✓ | ✓ | - |
| **ReviewDB** | Shows what others wrote about a person on ReviewDB in the profile. *Read only, you cannot write reviews.* | part | part | - | part |
| **ShowConnections** | Shows linked accounts as icons on profiles, a click opens the account's page. *Plain symbols, not brand logos; accounts without a page get copied instead.* | ✓ | ✓ | - | part |
| **ShowMeYourName** | Shows usernames beside nicknames in chat, or only one of the two. *Works in chat only, not in the member list.* | ✓ | ✓ | ✓ | - |
| **SortFriendRequests** | Puts the newest friend requests on top and can show when each one arrived | ✓ | ✓ | - | - |
| **UnlockedAvatarZoom** | Lets you zoom deeper while cropping a new avatar, up to 16 times | ✓ | ✓ | - | - |
| **USRBG** | Marks profiles of people who have a banner on USRBG. *Shows only the words USRBG Banner, not the picture.* | part | part | - | part |
| **ViewIcons** | Opens avatars, banners and server icons in your browser from menus and profiles | ✓ | ✓ | - | - |

## Your status

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **AutoDNDWhilePlaying** | Switches you to Do Not Disturb during games and restores your old status afterwards. *On an Intel Mac others see it, your own Discord keeps showing the old status.* | ✓ | ✓ | part | - |
| **CustomRPC** | Shows an activity you write yourself, with own text, pictures and two buttons. *Needs the ID of your own application from the Discord Developer Portal.* | ✓ | ✓ | ✓ | ✓ |
| **IgnoreActivities** | Keeps chosen games, music or streams out of the status others see. *Nothing is hidden at first; Ids List hides all other apps by default.* | ✓ | ✓ | ✓ | - |
| **MusicRichPresence** | Shows the song you play as your activity, taken from Last.fm or ListenBrainz. *Needs your Last.fm API key and username, or a ListenBrainz username.* | ✓ | ✓ | ✓ | ✓ |

## Privacy

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **BetterSessions** | Warns you with a pop-up when your account is logged in somewhere new | ✓ | ✓ | - | - |
| **BlurNSFW** | Puts spoiler covers on pictures and videos in age-restricted channels. *Only covers newly loaded messages, your own uploads stay visible.* | ✓ | ✓ | ✓ | - |
| **ClearURLs** | Strips tracking parts from links in messages you send or edit | ✓ | ✓ | ✓ | ✓ |
| **NoTrack** | Stops Discord from sending usage statistics and crash reports about you. *Already on after installing; the crash report setting needs a restart.* | ✓ | ✓ | ✓ | ✓ |
| **SilentTyping** | Stops others from seeing that you type, except in channels you list | ✓ | ✓ | ✓ | ✓ |
| **StreamerModeOnStream** | Turns Streamer Mode on while you share your screen and off again afterwards | ✓ | ✓ | ✓ | - |

## Look and feel

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **AlwaysAnimate** | Keeps GIFs, emoji and stickers moving even when Discord's settings would stop them. *Covers GIFs, emoji and stickers only, not avatars or server icons.* | ✓ | ✓ | ✓ | ✓ |
| **BetterRoleDot** | Copies a role's color code when you click its dot, can also color names. *Needs role colors shown as dots in Discord's accessibility settings.* | ✓ | ✓ | - | part |
| **BetterSettings** | Opens and closes popups and dialogs at once, without the fade | ✓ | ✓ | - | - |
| **ClientTheme** | Recolors Discord from a single color that you choose | ✓ | ✓ | - | ✓ |
| **ColorSighted** | Draws online, idle, busy and offline status as plain colored dots without symbols | ✓ | ✓ | - | - |
| **IrcColors** | Gives every person's name its own steady color in chat and the member list. *The setting that limits it to direct messages leaves all names uncolored.* | ✓ | ✓ | - | ✓ |
| **LoadingQuotes** | Replaces the lines on the loading screen with jokes or your own text | ✓ | ✓ | ✓ | ✓ |
| **NoF1** | Stops the F1 key from opening Discord's help | ✓ | ✓ | ✓ | - |
| **NoTypingAnimation** | Freezes the moving dots shown while someone types | ✓ | ✓ | ✓ | - |
| **oneko** | Adds a small cat that runs after your mouse pointer in the Discord window | ✓ | ✓ | ✓ | - |
| **RoleColorEverywhere** | Colors mentions in chat and names in reaction and poll lists by role. *Names in voice channels and role headings in the member list stay as they are.* | part | part | - | - |

## Notifications

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **NewGuildSettings** | Mutes every server you join and applies the notification settings you chose | ✓ | ✓ | - | - |
| **NoPendingCount** | Hides the small Nitro badge. *The counts of friend and message requests stay.* | part | part | - | part |
| **NoSystemBadge** | Removes the unread badge from the Dock, the taskbar and the tray icon | ✓ | ✓ | ✓ | - |
| **NotificationVolume** | Adds a slider that makes message, call and interface sounds quieter than voices. *On an Intel Mac only the sound of notifications.* | ✓ | ✓ | part | - |
| **RelationshipNotifier** | Tells you who unfriended you and which servers or groups you lost. *Also reports friends you removed and servers you left yourself.* | ✓ | ✓ | ✓ | - |
| **XSOverlay** | Sends new messages to XSOverlay so you can read them in VR. *Needs XSOverlay, a Windows app; messages from muted channels come too.* | ✓ | - | - | - |

## Tools for moderators and developers

| Plugin | What it does | Windows | Apple Silicon | Intel Mac | Linux |
|---|---|:--:|:--:|:--:|:--:|
| **BetterRoleContext** | Adds entries to a role's menu that copy its ID, color and permissions. *View Permissions copies the list to the clipboard, it opens no window.* | ✓ | ✓ | - | - |
| **Experiments** | Shows Discord's hidden Experiments, Build Overrides and Developer Options pages in settings | ✓ | ✓ | ✓ | ✓ |
| **PermissionsViewer** | Lists what a member, role or channel may do, from the right-click menu. *The pop-up names six permissions, the full list of a member or channel can be copied.* | ✓ | ✓ | - | - |
| **ShowTimeoutDuration** | Shows the time left beside a timed-out member's name in the member list. *Knows only timeouts that come in while Discord is open.* | ✓ | ✓ | - | - |
| **ViewRaw** | Copies the data behind a message, server, channel or person as JSON text. *Opens no viewer, and knows only messages loaded while it is on.* | ✓ | ✓ | - | - |

## Waiting for a fix

These 15 can be switched on, but do nothing you can see on Discord 2.0.102043 yet.

| Plugin | What it is meant for |
|---|---|
| **BiggerStreamPreview** | Open the preview picture of a stream in a larger size |
| **CustomIdle** | Set how long until you go idle |
| **DontRoundMyTimestamps** | Round relative times down, which Discord does by itself now |
| **GameActivityToggle** | Hide the game you play and your Spotify with two switches |
| **MemberCount** | Show how many members are online and in voice |
| **MessageClickActions** | Delete, edit or answer a message when you click on it |
| **OnePingPerDM** | Play one sound per direct or group chat until you read it |
| **PictureInPicture** | Open videos from the chat in a floating player |
| **ReadAllNotificationsButton** | Mark every server as read with one button |
| **ReplyTimestamp** | Show above a reply when the original message was written |
| **Translate** | Translate messages and your drafts |
| **TypingTweaks** | Color the names of people who are typing by their role |
| **UserMessagesPronouns** | Show people's pronouns next to their names in chat |
| **ValidReply** | Fetch the original of a reply that Discord has not loaded |
| **VencordToolbox** | Add a button above the chat with Phencord shortcuts |

## Shown, but not possible

The Plugins page also lists 18 plugins from Vencord that cannot be switched on.

- **Discord does this by itself now:** CopyUserURLs, NoOnboardingDelay, PinDMs, VoiceDownload.
- **Not possible in Phoenix, most of them need the web page inside the old Discord:** AddAttachments, BetterYouTubeEmbeds, ConsoleJanitor, ConsoleShortcuts, CrashHandler, F8Break, FixCodeblockGap, FixSpotifyEmbeds, GifProviderSwitcher, NoDevtoolsWarning, PermissionFreeWill, ReactErrorDecoder, SpotifyCrack, ThemeAttributes.

## Your own plugins

A plugin is a single `.wasm` file. Drop it into the `plugins` folder and it appears on the Plugins page, switched off. [How to build one](ADVANCED.md#write-a-plugin).
