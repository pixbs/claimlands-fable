# cl-session

## Purpose
One running match. `Session` owns the level, the hex sphere, the `GameState`, and the command log.
It routes commands from the human or the AI policy into `cl-rules`, keeps the state at the start of
the current turn so any move can be undone until the turn ends (R-TURN-03), and can serialise the
whole match as a `Recording` (level string + commands) that replays deterministically without AI.

## Public API
| Item | Role |
|---|---|
| `Session::start(level)` | New match from a `Level`; capitals from the level get the starting treasury |
| `Session::apply(cmd)` | Applies for the current faction, logs on success, snapshots the turn on `EndTurn` |
| `Session::undo()` | Removes the last command of the current turn by replaying from the turn start |
| `Session::play_ai()` | Lets an AI faction take its whole turn and returns the events; `None` on a human's turn or once the match is over |
| `MAX_AI_COMMANDS_PER_TURN` | Commands an AI turn may issue before the session ends the turn for it |
| `Session::snapshot()` | `WorldSnapshot` for the view |
| `Session::recording()` / `Session::replay(&Recording)` | Save and reproduce a match |
| `PlayerKind` | `Human` or `Ai(Profile)` per faction |

## Invariants
- `undo()` restores exactly the state before the undone command (tested by comparison).
- `replay(recording())` reproduces the current state (tested by comparison).
- The log only contains accepted commands.
- An AI turn always ends: after the policy's `EndTurn`, or after `MAX_AI_COMMANDS_PER_TURN`
  commands or a refused proposal, when the session ends it; only a command that wins the match
  leaves it open.

## Testing
Unit tests on tiny levels (`seed=0` plus explicit tiles) for undo, replay and AI turns.
`tests/ai_match.rs` plays whole tier-1 matches on random generated levels (property test): every
command is accepted, every AI turn ends, `play_ai` logs exactly what the policies chose, the same
level gives the same recording, and replay reproduces the state; a session rebuilt from a recording
plays on like the original.
`tests/campaign.rs` starts every campaign level: one capital and starting treasury per faction, the
human and AI players, one full round, and its replay; then twelve rounds of tier-1 play on each
level, every command accepted and every AI turn ended, and their replay.

## Non-goals
Rendering, input, networking (multiplayer arrives later as another command source).
