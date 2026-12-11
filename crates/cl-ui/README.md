# cl-ui

## Purpose
Everything drawn with egui: the in-game HUD (resources, turn, actions), menus and level select, the
victory screen, and the debug panel that mirrors the prototype's instrumentation. The theme copies
the prototype's CSS palette (`#0e0b16` deep, `rgba(27,22,38,.82)` panels, `#2f2740` lines,
`#ece4d4` text, `#8b809c` muted, `#f2b45c` gold, `#58c2b0` teal, monospace type).

## Public API
| Item | Role | Status |
|---|---|---|
| `theme::apply(&egui::Context)` | Installs the palette and monospace defaults | ported |
| `theme::TEXT_SIZE`, `theme::LABEL_SIZE` | The prototype's 11 px text and 9 px labels | ported |
| `Screen` | What the app shows: `MainMenu`, `LevelSelect`, `CustomLevel`, `Settings`, `Game`; new screens join as variants | done |
| `Menu` | Menu view-model and drawing: `Menu::new(levels, can_paste)`, transitions (`choose`, `back`, `pick`, `submit_custom`, `paste`), the app's answers (`started`, `reject`), `Menu::ui(ctx, pixel_scale) -> MenuAction` | done |
| `MenuAction`, `LevelChoice` | What the app does next: start a campaign index or a pasted string, read the clipboard, change the pixel scale | done |
| `LevelEntry`, `MainItem`, `menu::level_rows`, `menu::panel_rect`, `menu::pixel_scale_action` | Rows of the campaign list, main-menu entries, and the pure layout and settings helpers | done |
| `Hud` + `HudInfo` | Top-left readout and the debug toggle; `Hud::ui(ctx, &info) -> HudAction` | skeleton |
| `HudAction` | What the app should do in response (pixel-scale change, debug toggle) | skeleton |
| Game HUD (treasury, turn, build/recruit buttons, end turn, undo), victory | game screens | issues M3, M6 |

## Invariants
- Pure presentation: no game logic, no rendering resources; the app supplies data and applies actions.
- Every interactive control returns its effect through `HudAction` or `MenuAction`; nothing mutates
  shared state. The menu names a level but never parses one: the app validates it through
  `cl-level` and answers with `Menu::started` or `Menu::reject` (`docs/design/menus.md`).
- One `Screen` value decides what is drawn; the HUD is drawn only on `Screen::Game`.
- Every menu control is at least `menu::TOUCH` (40 px) on each side, and the menu panel stays
  inside `panel_rect(ctx.content_rect())`.

## Testing
Layout logic that computes strings and actions is unit tested; visual review happens on the web preview.
The menu's transitions, the campaign row text, the empty-field and rejection errors, the
pixel-size choices and the panel's fit on desktop, phone and safe-area rectangles are unit tested
in `src/menu.rs`.

## Non-goals
World visuals, input on the planet, wgpu integration (`cl-app` owns `egui-wgpu`/`egui-winit`).
