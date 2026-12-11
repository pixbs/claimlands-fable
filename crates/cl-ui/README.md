# cl-ui

## Purpose
Everything drawn with egui: the in-game HUD (resources, turn, actions), menus and level select, the
victory screen, and the debug panel that mirrors the prototype's instrumentation. The theme copies
the prototype's CSS palette (`#0e0b16` deep, `rgba(27,22,38,.82)` panels, `#2f2740` lines,
`#ece4d4` text, `#8b809c` muted, `#f2b45c` gold, `#58c2b0` teal, monospace type).

## Public API
| Item | Role | Status |
|---|---|---|
| `theme::apply(&egui::Context)`, `theme::INK` … | Installs the palette and monospace defaults | ported |
| `Hud::ui(ctx, &HudInfo) -> Vec<HudAction>` | The `≡` toggle, the painting rail, and behind the toggle the readout and the controls (hex-planet.html 122–173, 2975–3053) | ported |
| `HudInfo`, `Readout` (+ `FieldCount`, `WoodCount`, `TownCount`), `TileLine` | What the app fills each frame: `updateStats`' counts, the tile under the pointer, size, seed, settings | ported |
| `Settings`, `ClickMode`, `PIXEL_SCALES` | The panel's toggles and click mode with the prototype's defaults; `Settings::apply` takes the setting actions | ported |
| `HudAction` | Size, pixel size, air, clouds, edges, drift, click mode, new continents, clear territory, clear cover; `Game(GameAction)` for the game HUD | ported |
| `tile_line`, `tiles_label`, `cover_label`, `slider_value`, `slider_x` | The strings and slider mapping, pure and tested | ported |
| `covers(ctx, pos)` | Whether a point is on a HUD panel or button as last laid out, so the app can route a press before egui's next pass | ported |
| `icons` | The prototype's 12 × 12 pixel icons as rectangles | ported |
| `MatchInfo`, `GameView`, `ActionSlot`, `TreasuryLine`, `SelectedTile`, `UnitLine` | The game HUD's input: nothing, or the match (`Playing`): faction and turn, who plays, the winner, the selected territory's gold and wheat, the selected tile, and one slot per `GameAction` with its enabled state and price as the app derived them from the rules | new |
| `GameAction` | Field, town, recruit, upgrade, undo, end turn, in the bar's order | new |
| `button_text`, `headline`, `status`, `treasury_text`, `tile_text`, `bar_rows`, `button_width`, `MIN_TOUCH`, `ACTION_H` | The game HUD's strings and layout, pure and tested | new |
| `Hud::replay_ui(ctx, Option<&ReplayInfo>) -> Option<ReplayAction>`, `Hud::replay_open`, `ReplayPanel` | The replay viewer behind the `REPLAY` toggle, open only while the debug panels are, shown beside `≡` while the debug panels are open (the prototype has no such button, so the default screen keeps its look): start, step back, play/pause, step forward, end, scrubber, speed, the recording text box with COPY (through `egui::Context::copy_text`), PASTE, LOAD and SAMPLE. Apart from `HudAction`, which stays `Copy` while a replay action can carry a recording's text | done |
| `ReplayPanel::set_text(text, Option<TextSummary>)`, `text`, `summary`, `summarised`, `TextSummary`, `replay::MAX_EDIT_BYTES`, `replay::summary_line`, `replay::kib` | The panel's buffer holds the whole recording text with what the app read of it (commands; turns when it replays). Up to `MAX_EDIT_BYTES` (12 KiB, measured so the frame that lays the box out stays within 4 ms in release) it is the editable box; past it a read-only summary (`RECORDING · 2708 KiB · 200000 COMMANDS · 3125 TURNS`) with COPY and CLEAR stands in, and COPY and LOAD take the whole text (#146) | done |
| `Screen` | What the app shows: `MainMenu`, `LevelSelect`, `CustomLevel`, `Settings`, `Game`; new screens join as variants | done |
| `Menu` | Menu view-model and drawing: `Menu::new(levels)`, transitions (`choose`, `back`, `pick`, `set_custom_text`, `paste`, `submit_custom`), the app's answers (`started`, `reject`, `close` for a screen shown over the match, `ended` when the match is over, `restored` for a saved match, which offers CONTINUE), `Menu::ui(ctx, pixel_scale) -> MenuAction` | done |
| `MenuAction`, `LevelChoice` | What the app does next: start a campaign index or a pasted string, read the clipboard, change the pixel scale | done |
| `LevelEntry`, `MainItem`, `menu::level_rows`, `menu::panel_rect`, `menu::pixel_scale_action`, `menu::elide` | Rows of the campaign list, main-menu entries, and the pure layout, settings and message helpers | done |
| `menu::MAX_LEVEL_CHARS`, `menu::MAX_ERROR_CHARS` | The field holds at most 65 536 characters (a paste over it is refused with a message); an error over 160 characters loses its middle, keeping the field it names and the reason | done |
| `Fact`, `Notice`, `group(mover, summary, &facts)` | R-UI-03: the changes of one batch (a command of the human's or a computer's turn) with their factions, as the app reads them off the rule events, grouped into notices: turn summary, starvation, units lost, territory split, capital moved, capital taken, faction out, victory (`docs/design/visuals.md`, Event notices) | new |
| `Notices`, `ShownNotice`, `opacity`, `MAX_NOTICES`, `NOTICE_MS`, `FADE_MS`, `MAX_STEP_MS` | The stack on screen: at most 4, oldest dropped first; `advance(frame_ms)` ages them on the frame clock, at most 0.1 s a frame; `retract(tag)` takes back an undone command's notices; `shown(reduced)` lists them newest first with their strength (no fade under reduced motion) | new |
| `HudInfo::notices`, `HudAction::Centre(TileId)` | The notices `Hud::ui` draws under the status panel in a match; a tap on one that names a tile asks the app to centre the camera there | new |
| `victory_ui(ctx, &VictoryInfo) -> Option<VictoryAction>` | The victory screen (R-STAT-01): winner, the rule that won, turns, killed / lost / all-time gold per faction, `REPLAY` and `NEW MATCH` (`docs/design/visuals.md`) | new |
| `VictoryInfo`, `VictoryCondition`, `FactionTally`, `VictoryAction` | What the app fills from the decided state, and what the screen asks for; `describe`, `headline`, `cells` give its strings | new |
| `panel_width`, `TOUCH`, `COLUMNS` | The screen's width on a given screen, the 40 px touch height, the table's headings | new |

## Invariants
- Pure presentation: no game logic, no rendering resources; the app supplies data and applies actions.
- Every interactive control returns its effect through `HudAction`, `ReplayAction` for the
  replay window, or `MenuAction` for the menus; nothing mutates shared state. The HUD keeps whether the debug panels and the
  replay window are open (both start closed) and the replay window's text buffer and last message.
  COPY and CLEAR are the controls that act directly, since they only hand egui the buffer's text
  or empty the buffer.
- The replay panel never lays out more than `replay::MAX_EDIT_BYTES` of text: a longer buffer is
  shown as its summary, kept whole for COPY and LOAD. A keyboard paste that would take the box past
  the limit never reaches it: the panel returns `ReplayAction::Load` of the text it would make, so
  it goes the PASTE button's way (the app's size refusal, then the summary). The summary is the app's word on the buffer:
  `set_text` sets both together, and an edit in the box drops it.
- The menu names a level but never parses one: the app validates it through `cl-level` and
  answers with `Menu::started` or `Menu::reject` (`docs/design/menus.md`).
- One `Screen` value decides what is drawn; the HUD, the replay window and the victory screen are
  drawn only on `Screen::Game`.
- Every menu control is at least 40 px on each side (the rail's tool size), and the menu panel
  stays inside `panel_rect(ctx.content_rect())`. Its areas, like the HUD's, never fade in.
- A segment reports a pick only when it differs from the current value, so a click on the pressed
  button does no work.
- Every HUD area shows in full on the frame it appears, as the prototype's panels do (no CSS
  transition): no fade-in, so nothing depends on egui's clock advancing. The screenshot harness
  freezes `performance.now()`, and a fade keyed on it would hold the HUD faint for good (#127).
- The painting rail is on screen whenever no match runs, and the `Click` segment shows the same
  `ClickMode`: both read `HudInfo::settings`, so they never disagree. In a match the rail is hidden
  and the debug panel's size, click mode and resets are off.
- The game HUD knows no rule: which buttons are on and what they cost come in `GameView`, derived
  by the app from `cl_rules::legal_commands` and `cl_rules::price`. A button that is off takes no
  click; one that is on reports `HudAction::Game`.
- Every game control is at least `MIN_TOUCH` (40) points on each side, inside
  `Context::content_rect` (the safe area), and clear of the debug toggle and of the open debug
  panels; on a screen too short for both, the game panel that would overlap is left out until the
  debug panel closes. While the replay window is open the game panels are hidden: the scene shows
  the replay's world, not the match's.
- Notices are drawn only in a match and not over the replay window, one area per place in the
  stack (at most four ids over a whole match). Each is at least `MIN_TOUCH` high, inside the safe
  area, under the status panel and above the action bar or the open controls, clear of the toggles
  and the readout; a notice that would meet one is left out with every older one. They show in full
  on the frame they appear and fade only with their own age, never egui's clock. A tap on a notice
  is the HUD's (`covers` reports it), so it never reaches the planet.
- The victory screen never leaves the screen's 12 px gutters: it is at most 340 px wide and scrolls
  when the screen is shorter than it. Its buttons are 40 px tall and at least as wide. While it is
  up, its scrim covers the whole screen above the HUD, so only its own buttons act.

## Testing
The strings (stats rows, tile line, slider label), the slider mapping, the defaults and
`Settings::apply` are unit tested, and the HUD is driven headless through `egui::Context` with
synthetic pointer events: the panels start hidden, the toggle opens and closes them, the rail emits
its modes, an open panel draws without acting on its own, `covers` reports the panels and
buttons and nothing else, and with egui's clock held still every fill, line and text is painted at
the theme's own strength. The game HUD's strings, row layout and placement are unit tested; driven
headless, every enabled game button emits its action and disabled ones nothing, the rail and world
tools are off in a match, and on desktop, phone and sideways-phone screens the game panels stay on
screen and off the debug panels and both toggles, are hidden under the replay window, and are
painted at full strength on a clock that stands still. The menu's transitions, the campaign row
text, the empty-field, too-long and rejection errors (and the cut of a long one), the pixel-size
choices and the panel's fit on desktop, phone and safe-area rectangles are unit tested in
`src/menu.rs`; the menu is driven by synthetic key events alone (Tab, Enter, Escape, typing), and
every screen paints at full strength on a held clock. The victory screen's strings are unit tested,
and it is laid out headless on desktop and phone screens in both orientations: it stays inside the
gutters, each button takes a tap along its whole 40 px height and returns its action, the table and
the space around the panel return none, the HUD under the scrim takes no tap, and a screen too short
for it scrolls it. Visual review happens on the web preview (`?victory`).
The replay panel's summary strings are unit tested, and driven headless it shows the box at exactly
`MAX_EDIT_BYTES` and the summary one byte past it (with none of the text laid out), COPY of a
summarised recording hands egui the exact text, LOAD carries it whole, CLEAR goes back to the box,
typing past the limit drops the summary, and a keyboard paste into the focused box that would cross
the limit becomes a LOAD of the spliced text (selection replaced, character offsets on non-ASCII
text) while one that fits, or one with the box unfocused, does not. The frame budget at the recording cap is timed in
`crates/cl-app/tests/replay_text.rs` (release only).
The notice grouping is unit
tested kind by kind and within a busy turn (`r_ui_03_*` in `src/notice.rs`), as are the stack's cap,
its bound over a long match, the undo, the frozen clock, big frame gaps, the fade and its reduced
form, and the stack's layout; driven headless, notices paint at full strength on a held clock, a tap
on one centres its tile and a tap on one without a tile does nothing, and on desktop, phone and
sideways-phone screens with safe-area insets they stay inside the safe area and off every other
panel.

## Non-goals
World visuals, input on the planet, wgpu integration (`cl-app` owns `egui-wgpu`/`egui-winit`).
