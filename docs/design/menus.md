# Menus

Status: decided (#40). The game opens on the main menu, drawn over the title planet.

## Screens

`cl_ui::Screen` is the one value that says what the app shows. A new full-screen state (the in-game
HUD, the replay viewer, the victory screen) joins as a variant.

| Screen | Content | Escape / BACK |
|---|---|---|
| `MainMenu` | CONTINUE (only while a match is in memory), CAMPAIGN, CUSTOM LEVEL, SETTINGS | resumes the match, if any |
| `LevelSelect` | one row per `Level::campaign()` entry: number, title, difficulty label | main menu |
| `CustomLevel` | the level-string field, PASTE, PLAY | main menu |
| `Settings` | PIXEL SIZE 1×–4×, the readout's control | main menu |
| `Game` | the match; a MENU button under the debug toggle (left of it is the REPLAY button's place) | main menu |

The victory screen (#133) is drawn over `Game`. A decided match closes any menu, so the screen is
seen at once, and while it is up the menu is not drawn and Escape does nothing: REPLAY opens the
viewer on the match, NEW MATCH ends it and opens the main menu without CONTINUE. Starting a level
clears the screen.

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

CONTINUE resumes the match held in memory. Nothing is saved across a reload or an app restart:
saving needs a storage backend per platform and a save format (`Recording` is the candidate),
which is larger than this screen. Until then a reload returns to the main menu with no CONTINUE.

The pixel size applies at once and lasts until the page or app is closed, like every HUD setting;
nothing is stored. Reduced motion is not a menu setting: it follows the system preference (#118).
