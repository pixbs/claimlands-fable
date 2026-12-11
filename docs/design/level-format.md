# Level format

A level is one line of URL-safe text. `crates/cl-level` parses and serialises it; `Level::parse` then
`to_string` is the identity for every valid level (proptest).

```
CL1;n=8;seed=1234;players=3;human=R;ai=Y:h60,i2;ai=G:h30,i1;land=42;forest=10;victory=majority:60,3;tiles=12LTRp,13LFR,14LCY,40S,77-90L
```

## Grammar

```
level    = "CL1" { ";" field } ;
field    = "name=" name | "n=" int | "seed=" int | "players=" int | "human=" factions
         | "ai=" ai | "land=" int | "forest=" int | "victory=" victory | "tiles=" tiles ;
name     = 1*( ALPHA | DIGIT | "_" | "." | "-" ) ;
factions = 1*( "R" | "Y" | "G" | "B" ) ;
ai       = faction ":" [ aiprop { "," aiprop } ] ;
aiprop   = "h" int | "i" int ;
victory  = "majority:" int "," int ;
tiles    = entry { "," entry } ;
entry    = ( int | int "-" int ) letters ;
letters  = [ "L" | "S" ] [ "E" | "F" | "O" | "T" | "C" ] [ "R" | "Y" | "G" | "B" | "N" ] [ "p" | "w" | "k" ] ;
```

Letters may appear in any order; each class at most once. Serialisation writes them in the order
terrain, cover, owner, unit. Likewise `h` and `i` in `ai` may come in either order, each at most once.
`int` is ASCII digits only: no sign, no spaces.

Status: decided (#121). The grammar has no empty pieces, and the parser never skips one: an empty
field (`;;`, or a `;` ending the line), an empty `tiles` entry or `ai` property (`,,`, or a `,`
starting or ending the list) is an error naming its position, and an empty value is an error naming
its key. Whitespace around the whole line, such as the newline of a file or stdin, is ignored; inside
the line it is an error. There is no escaping, so a `Level` built in code whose `name` holds a `;`
and a whole field after it (`a;ai=Y:h1`) fails `Level::validate` and serialises to the text of a
different level; `parse(to_string()) == Ok(level)` still holds exactly when `validate` accepts the
level.

## Fields

| Key | Range | Default | Meaning |
|---|---|---|---|
| `n` | 2–12 | required | hex-sphere frequency; the sphere has `10n² + 2` tiles |
| `seed` | 0–4294967295 | 1 | world seed; `0` generates nothing (all sea) and the map comes entirely from `tiles` |
| `players` | 2–4 | 2 | factions in play, taken in turn order from Red |
| `human` | letters | `R` | factions controlled by people; all others in play are AI |
| `ai` | `F:h0-100,i0-3` | h50, i1 | hostility and intelligence of one AI faction; repeatable; unlisted AI factions use defaults |
| `land` | 0–100 | 42 | land share in percent for generation (prototype `LAND_FRACTION`) |
| `forest` | 0–100 | 10 | forest growth chance in percent per forest tile per full round (R-FOR-03) |
| `victory` | `majority:<percent>,<turns>` | 60,3 | majority rule parameters (R-VIC-02) |
| `tiles` | entries | none | diffs applied in order after generation |
| `name` | text | none | label shown in menus |

## Tile entries

| Letter | Meaning |
|---|---|
| `L`, `S` | terrain land / sea; `S` also clears cover, owner and unit |
| `E`, `F`, `O`, `T`, `C` | cover empty, field, forest, town, capital |
| `R`, `Y`, `G`, `B`, `N` | owner Red, Yellow, Green, Blue, none |
| `p`, `w`, `k` | unit pawn, warrior, knight, owned by the tile's owner (ignored on unowned tiles) |

Tile ids are hex-sphere indices for the given `n`; `fixtures/hexsphere/n*.json` pins them, so a
level shared today loads the same map in every future version. Ranges `a-b` are inclusive.

## Errors

Empty fields, entries and `ai` properties, unknown keys, duplicate keys (except `ai`), out-of-range
values, malformed entries, ids beyond `10n² + 2`, factions not in play, a faction both human and AI,
and a resulting world that fails `WorldSnapshot::validate` (for example a capital without an owner)
are all errors. Each names the offending field (`LevelError::field`: a key, `version` for the leading
tag, or the malformed field text, which is empty for an empty field) and, for tiles, the entry or the
tile id; an empty field, entry or property is named by its position, counted from 1 (fields after
`CL1`, entries within `tiles`). Nothing is silently ignored, and no input makes the parser panic
(fuzzed by a proptest). `Level::validate` checks the same rules on a `Level` built in code, so every
`Level` it accepts round-trips through the string, and none it rejects does (proptest).

## Recording text

A match (R-STAT-02) travels as text: what the replay viewer's COPY puts on the clipboard and PASTE
reads back. `crates/cl-session/src/text.rs` writes and parses it; `Recording::parse` of the written
text gives back the same recording for every recording (proptest). Status: decided (#44).

The viewer edits a recording text in place only up to `cl_ui::replay::MAX_EDIT_BYTES` (12 KiB,
about 900 commands): egui lays the whole text out whenever it changes or the panel opens, and that
frame grows by about 0.25 ms a KiB. A longer text, up to the cap of a pasted recording, is kept
whole behind a read-only summary (size, and the command and turn counts as far as it parses and
replays) with COPY, CLEAR, PASTE and LOAD working on the whole text. Status: decided (#146).

```
CLR1
CL1;n=2;seed=0;players=2;human=R;ai=Y:h0,i0;tiles=0-6L,0-3N,0CR,1-3ER,5CY,4EY,6EY
R field 1
R end
Y move 4 9
Y end
```

```
recording = "CLR1" NL level NL { command NL } ;
command   = faction " " ( "end" | verb " " tile | "move " tile " " tile ) ;
verb      = "field" | "town" | "recruit" | "upgrade" ;
faction   = "R" | "Y" | "G" | "B" ;
tile      = 1*DIGIT ;   (fits a u32)
```

| Word | Command |
|---|---|
| `end` | `EndTurn` |
| `field t`, `town t` | `BuildField`, `BuildTown` on tile `t` |
| `recruit t`, `upgrade t` | `RecruitPawn`, `Upgrade` on tile `t` |
| `move a b` | `MoveUnit` from `a` to `b` |

The faction is the one that issued the command. Lines are written newline-terminated, one space
between words. Reading accepts what clipboards do to text: `\r\n` line ends, blank lines, and
extra whitespace around lines and between words. `CLR1` versions the command lines on their own;
the level line keeps its own `CL1`.

A recording holds at most 200 000 commands (`cl_session::MAX_COMMANDS`). Status: decided (#140,
option 1). The one cap holds on every path that reads a recording back: the replay viewer's paste,
the autosave when CONTINUE resumes it, `Session::replay` and `Replay::load`. Measured with the
tier-1 opponent, a 200-round match on the four-faction campaign maps holds 11 895 to 13 362
commands (166 to 189 KB, about 14 bytes a command), so the cap sits near round 3 000 of such a
match: only a pathological match reaches it. A match-shaped recording at the cap is 2 772 133
bytes of ASCII text, about 2.8 M characters. That fits the web's 5 MB `localStorage` quota in
browsers that count it in characters (Chrome, Firefox), but not in WebKit (Safari, and so every
iOS browser), which counts UTF-16 bytes, about 2.5 M characters; there the autosave stops fitting
near 180 000 commands, and reporting the refused write is the autosave's job (#139). A recording at
the cap replays natively in under a second (about 0.7 s;
`crates/cl-session/tests/recording_cap.rs`). It still keeps a paste of noise from making the
viewer replay and keep millions of commands.

The replay viewer's paste limit (`cl_app::viewer::MAX_PASTE_BYTES`, about 5.8 MiB) is derived
from the same bound, so the two cannot disagree: the tag line, the longest level line (the menu's
65 536-character limit plus what the canonical form adds), and `MAX_COMMANDS` lines of the longest
command, `R move 4294967295 4294967295`, each with a `\r\n` line end.

Rejected alternatives: a second, higher cap for the autosave only (`Recording::parse_with_limit`)
would let the game save a recording a person cannot paste back; a round limit that ends the match
would change the rules of the game to fix a storage detail. Past the cap the autosave still
writes the recording and warns once that the match will not resume.

Parsing checks the syntax and that the level line parses; an error names the line (counting blank
lines, as an editor does) and the problem, quoting at most 24 characters of the offending text.
Whether the commands are legal is checked when the replay viewer loads the recording, which
replays it to the end first and names the first command that is out of turn or refused.

## Editor

Status: decided. The MVP editor is `cargo xtask level` (`xtask/src/level.rs`); the in-game editor and
level sharing come later. It parses and serialises through `cl-level` only, so it accepts exactly
what the game accepts, and every string it prints is canonical and has been built into a world.

| Command | Prints |
|---|---|
| `cargo xtask level new --n 8 --seed 1234 --players 3` | a new level: the defaults above plus the options; `--n` is required |
| `cargo xtask level set LEVEL [options]` | LEVEL with the options applied; with no options, LEVEL in canonical form |
| `cargo xtask level check LEVEL` | the canonical form on stdout; tile counts, and a note when the input was not canonical, on stderr |
| `cargo xtask level show LEVEL` | the fields with AI defaults filled in, then a count per tile class (sea, land, each cover, each owner, unowned land, each faction's units) with the ids of classes of at most 24 tiles, and the factions without a capital |

`LEVEL` is the string in quotes (`;` ends a shell command) or `-` to read it from stdin, so commands
chain: `cargo xtask level new --n 4 | cargo xtask level set - --tile 7LCR | cargo xtask level show -`.

| Option | Effect |
|---|---|
| `--name`, `--n`, `--seed`, `--players`, `--human`, `--land`, `--forest`, `--victory` | set that field; the value is written as in the string, e.g. `--victory majority:70,2` |
| `--ai F:hH,iI` | add the profile of faction `F`, replacing an existing one; repeatable |
| `--tile ENTRY` | append tile entries (`12LTRp`, `77-90L`, or several joined by `,`); repeatable, applied in order |
| `--unset KEY` | drop a field first, restoring its default; `--unset tiles` and `--unset ai` drop every entry |

Order of application: `--unset`, then the scalar fields, then `--ai`, then `--tile`; the result is
parsed from scratch. A value containing `;` or an empty value is rejected before parsing, so an
option cannot write a field other than its own. Errors exit with status 1 and name the field, or,
for an empty field, which has no name, its position (`level rejected` / `field 2 after CL1 is empty`):

```
$ cargo xtask level set "CL1;n=8" --tile 12LL
Error: level rejected: field `tiles`

Caused by:
    tiles: entry "12LL": terrain given twice
```

## Campaign

Status: decided. Each campaign level is one canonical line in `crates/cl-level/levels/NN-slug.level`
(`NN` its position from `01`, `slug` its title in lower case with `-` for spaces), embedded with
`include_str!` so every platform has them without file access. `Level::campaign()` returns them in
order as `CampaignLevel { index, title, difficulty, level }`; the title is `name` with `_` shown as
a space. The difficulty ramp is in `docs/design/ai.md`.

Every campaign level is generated (`seed` ≠ 0) with Red the only human, and its `tiles` only place
the starting territories. `crates/cl-level/tests/campaign.rs` holds every level to these rules:

| Rule | Why |
|---|---|
| One capital per faction in play, on a hexagon whose six neighbours are land | the start is the same seven tiles for everyone |
| The six neighbours are owned, empty tiles; nothing else is owned; no units | equal income and recruiting on the first turn |
| All capitals joined by walkable land | every faction can reach every other |
| Capitals at least 6 walkable steps apart | at least three free tiles separate the starting territories on any path |
| Each faction reaches at least 40 land tiles before any rival, and the smallest such share is at least 75 % of the largest | enough land to grow, and nobody boxed in |
| No rival's share holds more fields than Red's | the human never starts poorer than an AI |

Walkable land is land without a town: a pawn cannot enter a town outside its territory (R-UNIT-05),
so the unowned towns of a generated world are walls for a starting faction until it has warriors
(R-UNIT-06). Distances and shares are measured over
walkable land, and each tile counts for the faction that reaches it first, ties for nobody.
