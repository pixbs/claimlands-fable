# Menus

Status: decided (#40). The game opens on the main menu, drawn over the title planet.

## Screens

`cl_ui::Screen` is the one value that says what the app shows. A new full-screen state (the in-game
HUD, the replay viewer, the victory screen) joins as a variant.

| Screen | Content | Escape / BACK |
|---|---|---|
| `MainMenu` | CONTINUE (only while a match is in memory or saved), CAMPAIGN, CUSTOM LEVEL, SETTINGS | resumes the match, if any |
| `LevelSelect` | a `N of M won` line, then one row per `Level::campaign()` entry: number, the won mark `●` when won, title, difficulty label | main menu |
| `CustomLevel` | the level-string field, PASTE, PLAY | main menu |
| `Settings` | PIXEL SIZE 1×–4×, the readout's control; kept across restarts | main menu |
| `Game` | the match; a MENU button under the debug toggle (left of it is the REPLAY button's place) | main menu |

The victory screen (#133) is drawn over `Game`. A decided match closes any menu, so the screen is
seen at once, and while it is up the menu is not drawn and Escape does nothing: REPLAY opens the
viewer on the match, NEW MATCH ends it and opens the main menu without CONTINUE, and NEXT LEVEL or
RETRY, when offered (*Campaign progress*), start a level through `App::start_level`. Starting a
level clears the screen.

Starting a level, from the list or the field, replaces the match in memory without asking. A replay
on screen is closed first and its worlds put back, and while a menu is open the replay viewer
counts as closed (it stops playing and hands the scene back to the live world), so the planet
behind the menu and the world a level replaces are always the live ones. The
debug HUD (readout, controls, painting rail) and the replay window are drawn only on `Game`. While a menu is open the
planet behind it still turns and zooms, but a tap on it edits nothing.

## Split between `cl-ui` and `cl-app`

`cl_ui::Menu` is the view-model: screen, campaign rows, field text and error, with every
transition a plain method tested in `crates/cl-ui/src/menu.rs`. It never parses a level:
it returns `MenuAction::Start(LevelChoice)`, and `cl-app` (`crates/cl-app/src/start.rs`) parses
the string with `Level::parse`, builds the session with `Session::start`, then calls
`Menu::started` or `Menu::reject(message)`. `App::start_level` is the one place a match starts;
another way in (the HUD's PLAY) goes through it with a `LevelChoice`. `cl-ui` therefore keeps its single internal
dependency, `cl-model`, and the field accepts exactly what `cargo xtask level check` accepts.

## Errors

| Input | Shown |
|---|---|
| empty or blank | `paste a level string first`, without asking the app |
| over 65 536 characters (`menu::MAX_LEVEL_CHARS`; the longest real level is about 12 000) | `level string too long: N characters, at most 65536`; a paste that long leaves the field as it was, and typing stops at the limit |
| invalid string or impossible world | the `LevelError` message, which names the field (`tiles: entry "12LL": terrain given twice`) |
| clipboard refused or missing | `clipboard: …` with the browser's reason |

An error over 160 characters (`menu::MAX_ERROR_CHARS`) loses its middle to `…`: level errors quote
the offending text, and the cut keeps the field they name and the reason. The error stays until the field is edited, the screen changes, or a match starts. The field text
survives leaving the screen. Surrounding whitespace is trimmed, so a copied line break does not
matter.

## Input

| Need | Decision |
|---|---|
| Touch | every control is at least 40 × 40 px (`menu::TOUCH`, the prototype's tool buttons) |
| Quick clicks | a click or tap whose press and release land in the same frame activates its control, as a held one does, on every menu screen with or without a match in memory, and so do the game HUD's and the victory screen's buttons. Neither half is held back from egui, and the frame's actions survive egui running the frame twice. A control can be clicked from the frame after it is first drawn |
| Keyboard | Tab and the arrow keys move focus (egui), Enter or Space activates, Enter in the field plays, Escape goes back; focus follows into a new screen and starts on its first control |
| Phone screens | the panel fills the width less a 12 px gutter, up to 360 px, and scrolls when taller than the screen |
| Safe areas | the panel is laid out inside egui's `content_rect`, which excludes the insets the platform reports, and starts below a 64 px top band (gutter, a 40 px row for the corner buttons, gutter). The web page keeps the default `viewport-fit`, so the browser already keeps the canvas out of the notch. winit 0.30 exposes no insets on Android and iOS, so there the gutter and the top band are the only margin |
| Paste on the web | winit cancels the browser's `paste` event, so Ctrl/Cmd+V and PASTE read `navigator.clipboard.readText()` through `platform::read_clipboard`, the replay viewer's path |
| Paste on Android and iOS | winit has no system clipboard binding there; PASTE and the shortcut see egui-winit's in-app clipboard only, and the field takes typed text |

## Continue and persistence

Status: decided (#139). CONTINUE resumes the match held in memory, or the one saved when the app
last ran. The save is the match's recording in its `CLR1` text (R-STAT-02,
`docs/design/level-format.md`), so resuming is `Session::replay` and there is no second format.

| When | The save |
|---|---|
| A match starts (campaign or custom) | replaced by the new match at once |
| A command is accepted, undone, or a turn ends (the computer opponents' too) | rewritten in the same frame (`cl_session::Session::revision` moved) |
| The app is backgrounded, hidden or suspended | written if anything changed, before the system may kill it |
| A replay is on screen | untouched: the viewer plays its own session |
| A faction wins | cleared: a decided match is not offered |
| Start-up | a save that parses, replays and is undecided offers CONTINUE; any other is discarded with the reason logged, never a panic or a stuck menu |

The title screen shows the default world whether or not a save exists; the saved match is built and
shown only when the player continues it (CONTINUE, or Escape on the title screen). Starting another
match first drops it.

| Platform | Storage (`cl-app` `save`) |
|---|---|
| web | `localStorage`, key `claimlands.match`. A disabled or full storage (private modes, blocked site data, the 5 MB quota, which WebKit counts in UTF-16, about 2.5 M characters) is logged once and the game plays on unsaved; an older save is removed rather than offered as the match |
| Android | `match.clr` in the app's internal data path |
| iOS | `match.clr` in `Library/Application Support` of the app's sandbox |

Native writes go to a temporary file that is flushed and then renamed over the save, so a crash
mid-write leaves the previous save whole. A 200-round match between four tier-1 opponents on an
`n = 8` campaign map is 12 000 to 13 400 commands, 166 to 189 KB of text: about 4 % of the web quota.
A recording holds at most `MAX_COMMANDS` (200 000) commands (#140); a longer match is still written,
with a warning that it will not resume. WebKit counts the quota in UTF-16 bytes, about 2.5 M
characters, so there writes start failing near 180 000 commands: a refused write removes the older
save and logs once that the match will not resume after a restart, and the match plays on.

The pixel size applies at once and is kept (*Campaign progress*); every other HUD setting lasts
until the page or app is closed. Reduced motion is not a menu setting: it follows the system
preference (#118).

## Campaign progress

Status: decided (#154). The game remembers which campaign levels the player has won, offers the
next one from the victory screen, and keeps the pixel size. Progress is shown, never enforced:
every level stays playable.

| Decision | Choice |
|---|---|
| What counts as won | The match is decided and its winner is a human faction (`Level::humans`). In a hot-seat level any human's win counts. A loss, a match still running, or a level outside the campaign records nothing |
| Which level it is | Campaign level k when the match's `Level` equals `Level::campaign()[k].level` exactly; a pasted string identical to a campaign level is that level. Any difference makes it a custom level |
| The record's key | The campaign index and the 64-bit FNV-1a hash of the level's canonical string (`Level`'s `Display`), so a level edited later is no longer marked by its old win. FNV-1a, not the standard library's hasher, so every platform and release computes the same value |
| When it is written | On the frame the win is played (and on pause or suspend, with the autosave), before the autosave clears the decided match, and when the pixel size changes |
| Level select | Each won row carries `●` after its number (the monospace font has no check mark, and a glyph of the font keeps the columns aligned); a header line says `N of M won` |
| Victory screen | One row of equal buttons: REPLAY, NEW MATCH, then the next step at the end. After a human win on campaign level k that is not the last, NEXT LEVEL starts k + 1. After a loss, RETRY starts the same level again: a campaign level by its index, a custom one from its canonical string. After a win on the last level or on a custom level there is no third button. One row, not a full-width button above it, keeps the panel short enough for a 568 × 320 phone in landscape without scrolling |
| Pixel size | Written on change; read in `App::new`, so the GPU starts at it and the first frame is drawn at it |

The record lives in the slot `progress` of the autosave's storage (`save::Storage`): `localStorage`
key `claimlands.progress` on the web, `progress.clr` beside `match.clr` on Android and iOS. Both
owners write through one `save::SharedStorage`. It is a few lines of text, versioned by the first:

```text
CLP1
pixel 2
won 0 8f3c2a51d07be694
won 3 01a2b3c4d5e6f708
```

| Line | Meaning |
|---|---|
| `CLP1` | the format and its version; always first |
| `pixel N` | the pixel size, one of `PIXEL_SCALES` (1–4), at most once |
| `won I H` | a won level: campaign index `I` from 0 in decimal digits (at most 32 bits, so every platform reads the same record alike), and `H`, the level hash in exactly 16 lowercase hexadecimal digits |

Fields are separated by one space; lines end in `\n` (a `\r\n` is read too). The writer puts
`pixel` first and the `won` lines in index order. Anything else — another first line, an unknown
entry, an empty line, a value out of range, a sign, upper-case hex, `pixel` twice — makes the whole
record unreadable.

| Failure | Effect |
|---|---|
| No record | nothing won, the default pixel size; nothing is logged |
| A record that is not `CLP1` (another version or format) or breaks a rule above | ignored with one log line naming the reason: nothing counts as won and the default pixel size applies. It is left in place and replaced by the next write (a win or a pixel-size change); a newer build's record is therefore overwritten by an older build that changes something |
| The storage refuses the read | the same, with the storage's error in the line |
| The storage refuses a write | one log line until a write succeeds again (then one line saying so); the change stays in memory, so the list keeps the mark until the app closes, and the match plays on |
