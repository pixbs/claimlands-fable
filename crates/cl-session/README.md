# cl-session

## Purpose
One running match. `Session` owns the level, the hex sphere, the `GameState`, and the command log.
It routes commands from the human or the AI policy into `cl-rules`, keeps the state at the start of
the current turn so any move can be undone until the turn ends (R-TURN-03), and can serialise the
whole match as a `Recording` (level string + commands) that replays deterministically without AI.
`Replay` is the replay viewer's controller: a recording stepped forward and back, sought, or played
at a chosen speed, and written to or read from text for the clipboard.

## Public API
| Item | Role |
|---|---|
| `Session::start(level)` | New match from a `Level`; capitals from the level get the starting treasury |
| `Session::apply(cmd)` | Applies for the current faction, logs on success, snapshots the turn on `EndTurn` |
| `Session::undo()` | Removes the last command of the current turn by replaying from the turn start |
| `Session::can_undo()` | Whether the current turn has a command to undo, so a HUD can enable its button |
| `Session::play_ai()` | Lets an AI faction take its whole turn and returns the events; `None` on a human's turn or once the match is over |
| `MAX_AI_COMMANDS_PER_TURN` | Commands an AI turn may issue before the session ends the turn for it |
| `Session::snapshot()` | `WorldSnapshot` for the view |
| `Session::recording()` / `Session::replay(&Recording)` | Save and reproduce a match |
| `Session::revision()` | A counter of accepted commands, undos and rewinds: while it stands still the recording is unchanged, so the autosave writes only when it moved |
| `PlayerKind` | `Human` or `Ai(Profile)` per faction |
| `Recording` `Display` / `Recording::parse(&str)` | The `CLR1` text form (`docs/design/level-format.md`), at most `MAX_COMMANDS` commands; `RecordingError` names the line and the problem |
| `MAX_COMMANDS` / `MAX_COMMAND_LINE_BYTES` | The one recording cap, 200 000 commands, on every path that reads a recording back (see "Recording cap"); the longest command line in bytes, `\r\n` included, so callers can bound the text |
| `command_line(faction, &command)` | One command as its line of that text, for readouts |
| `Replay::load(recording)` | Validates by replaying to the end, keeps a turn start at least every `KEYFRAME_GAP` commands, then sits paused at position 0 |
| `Replay::turns()` | Full rounds completed at the end of the recording, kept from the load's replay so the viewer can summarise a recording without seeking to its end |
| `Replay::step_forward` / `step_back` / `seek(n)` | Move one command or to any position in `0..=len()`; stepping pauses autoplay |
| `Replay::play` / `pause` / `toggle` / `set_speed(Speed)` / `tick(now_us)` | Autoplay, driven by the caller's clock; a gap over `STALL_MICROS` (a hidden tab) counts as that long |
| `Speed` | Autoplay rate as whole microseconds between commands; `PRESETS` from 0.5 to 8 a second |
| `SessionError` | `Level`, `TooLong` (more than `MAX_COMMANDS` commands), `OutOfTurn` (a command for a faction whose turn it is not), `Replay` (a refused command) |

## Invariants
- `undo()` restores exactly the state before the undone command (tested by comparison).
- `replay(recording())` reproduces the current state (tested by comparison), for matches of up to
  `MAX_COMMANDS` commands.
- The log only contains accepted commands.
- An AI turn always ends: after the policy's `EndTurn`, or after `MAX_AI_COMMANDS_PER_TURN`
  commands or a refused proposal, when the session ends it; only a command that wins the match
  leaves it open.
- A `Replay` at position `p` holds exactly the state of replaying the first `p` commands, after any
  sequence of steps, seeks and ticks (property test against a fresh replay).
- Stepping back is `Session::undo`; across an `EndTurn` the previous turn is rebuilt the same way,
  from the kept turn start at or before it. No move replays more than `KEYFRAME_GAP` commands plus
  one turn's, and the kept boards number at most one per `KEYFRAME_GAP` commands.
- Autoplay applies `floor(elapsed / interval)` commands since play started, however the elapsed
  time was split into ticks of up to `STALL_MICROS` (property test): integer microseconds, no
  accumulated float error.
- `Recording::parse(&r.to_string()) == Ok(r)` for every recording, also with `\r\n` line ends
  (property test); arbitrary or damaged text fails with an error, never a panic.

## Recording cap
Decided on #140 (option 1): `MAX_COMMANDS` is 200 000, and `Recording::parse`, `Session::replay`
and `Replay::load` all refuse a recording over it, so a recording the game saved is always one a
person can paste back. Measured with the tier-1 opponent, a 200-round four-faction match holds
11 895 to 13 362 commands (166 to 189 KB); the cap is near round 3 000 of such a match. A
match-shaped recording at the cap is 2 772 133 bytes of ASCII text, about 2.8 M characters: it
fits the web's 5 MB `localStorage` quota in browsers that count characters (Chrome, Firefox), but
not in WebKit (Safari, every iOS browser), which counts UTF-16 bytes, about 2.5 M characters, so
there the autosave stops fitting near 180 000 commands; reporting the refused write is the
autosave's job (#139). `tests/recording_cap.rs` (ignored; `cargo test --release -p cl-session --test
recording_cap -- --ignored --nocapture`) builds a match-shaped one and replays it natively in
about 0.7 s. Rejected: a separate, higher cap for the autosave (a saved match could then fail to
paste back), and a round limit in the rules (it would change the game to fix a storage detail).

## Testing
Unit tests on tiny levels (`seed=0` plus explicit tiles) for undo, replay and AI turns; every
position of a three-turn recording reached by stepping both ways and by every seek pair; the empty
recording; malformed text cases. Property tests for the text round trip, parsing arbitrary text,
random walks of steps and seeks, and autoplay under random frame times.
`tests/ai_match.rs` plays whole matches of tiers 1 to 3, and of tier 2 alone, on random generated
levels (property tests): every command is accepted, every AI turn ends, `play_ai` logs exactly what
the policies chose, the same level gives the same recording, and replay reproduces the state; a
session rebuilt from a recording plays on like the original.
`tests/ai_strength.rs` plays tier 2 against tier 1 for 50 matches on the campaign level Salt Marsh,
each seat taken by tier 2 in half of them, and requires four wins in five; every match replays from
its recording alone (R-STAT-02). An ignored test times tier-2 turns on Last Stand, the largest
campaign level (`docs/design/ai.md`, "Budget").
`tests/campaign.rs` starts every campaign level: one capital and starting treasury per faction, the
human and AI players, one full round, and its replay; then twelve rounds on each level with its
own AI profiles against a tier-1 Red, every command accepted and every AI turn ended, and their replay.

## Non-goals
Rendering, input, networking (multiplayer arrives later as another command source).
