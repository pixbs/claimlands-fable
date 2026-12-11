# cl-level

## Purpose
Levels are one URL-safe line (`docs/design/level-format.md`): sphere size, seed, players, AI
profiles, tunables, and a diff of tiles applied over the generated world. This crate parses and
serialises that line, validates it, and turns it into the starting `WorldSnapshot`. Campaign levels,
editor output and shared custom levels all pass through here.

## Public API
| Item | Role |
|---|---|
| `Level` | Parsed level; `Level::parse(&str)`, `Display` (canonical serialisation), `validate()` (every rule `parse` enforces, checked on the data) |
| `Level::to_snapshot()` | Generates terrain and cover from `n`/`seed` (seed 0 = all sea), then applies `tiles`; `Err` for a level `validate()` rejects or impossible tiles |
| `AiSpec`, `Victory`, `TileDiff` | Level fields as data |
| `LevelError` | Every parse or validation failure; `field()` names the offending key, and the message names it too; `EmptyField(position)` for `;;` or a trailing `;` (its `field()` is `""`, the message gives the position) |
| `FORMAT_VERSION` | `"CL1"`; unknown versions are rejected |
| `Level::campaign()` | The ten campaign levels in play order as `CampaignLevel { index, title, difficulty, level }`, embedded from `levels/` |
| `Level::title()` | Menu title: `name` with `_` shown as a space |
| `Level::difficulty()` | `Difficulty` label from the strongest AI faction; `None` without AI factions |
| `Difficulty` | `Easy`, `Normal`, `Hard`, `Brutal` (`docs/design/ai.md`), ordered, with `label()` |
| `CAMPAIGN_LEN` | Number of campaign levels |

## Invariants
- `parse(level.to_string()) == Ok(level)` exactly when `validate()` accepts `level` (proptests,
  including names holding `;`, `=` and `,`). `parse` rejects the serialisation of an invalid `Level`,
  except one whose `name` smuggles a whole field after a `;`: the format has no escaping, so that text
  is a different level.
- `parse` follows the grammar exactly: empty fields, empty `tiles` entries and empty `ai` properties
  are errors naming their position, never skipped; only whitespace around the line is ignored.
- `parse` returns `Ok` or `Err` for any text, never panics (proptest over format fragments and
  arbitrary characters); what it accepts round-trips.
- Unknown keys, duplicate keys, out-of-range values and tile ids beyond `10n² + 2` are errors, never
  silently ignored.
- The snapshot produced always passes `WorldSnapshot::validate()`.
- Every campaign level file is one canonical line that parses, builds a world with one capital per
  faction and meets the playability rules of `docs/design/level-format.md` (campaign); players,
  intelligence and hostility never fall from one level to the next.

## Testing
Unit tests per field, error cases per rule in `docs/design/level-format.md`, and a proptest
round trip over random levels. `tests/campaign.rs` checks every campaign level: canonical file,
capitals, fair map (distances, land share and fields per faction over walkable land) and the difficulty ramp.

## Non-goals
Game rules (owners' treasuries, unit moves), the editor (`cargo xtask level`), menus and campaign
progress (`cl-ui`, `cl-app`).
