# Playing

Everything the client does at the keyboard, for someone who knows SubSpace and for someone
who does not. The defaults are Continuum's, so a veteran should not have to read this.

**The keys below are those defaults.** Change one on the settings window and this page
cannot know: **F1 in the game is the one place that shows the keys you actually have**,
because it reads them out of the table rather than having them written down beside it.
That is how Continuum's own help works, and it is why this page says "the defaults"
rather than "the keys".

## Flying

| Key | Does |
|---|---|
| Arrows | Turn and thrust |
| Shift | Afterburner |
| Ctrl | Guns |
| Tab | Bombs |
| Shift+Tab | Mines |
| Delete | Multifire |
| Esc | Menu — 1-8 change ship, S spectate, A arena list (in a zone), N zone news, O options, F frame rate, Q quit the game. F2 and F12 work with it open, and so do the flying keys |
| Enter | Open the chat line; Enter again sends, Esc throws it away (with *Enter to chat* off: send what you have typed) |
| V | Voice menu (with *Enter to chat* on; see below) |
| F1 | Help pages (F1 or Page Down turns the page, Page Up goes back, Esc closes). A zone that sends its own help pages, as some do inside their LVZ files, has them shown first, and this client's own page follows |
| F2 | Cycle the stat box views |
| Page Up / Page Down | Select a player in the stat box (and scroll the chat log while the menu is open) |
| F3 / Cmd-R | Refresh the zone list (on the start screen) |
| F5 / Cmd-S | Offline sandbox (on the start screen) |
| F7 / Cmd-K | Next start-screen skin |
| P / Cmd-P | Profile dialog: name, password, arena, zone address (on the start screen) |
| Left / Right | Ship, then spectator, on the start screen; the wheel over the ships too |
| Up / Down | Zone selection on the start screen; double-click a zone to play it |
| F11 | Spectator mode on and off, as in Continuum (off goes back to the ship you last flew) |
| Print Screen | Save a screenshot (a `screenshots` folder beside the settings file) |
| F12 | Frame rate and ping; press again for the technical detail (zoom, how frames reach the screen, tick count), and again to hide it |
| Ctrl +/- | Zoom in or out, in the settings window's steps |

Gamepads: left stick or D-pad steers, RT/LT thrust and reverse, bumpers afterburner, A guns,
B bombs, X mines, Y multifire. Every key and button is rebindable on the settings window
(Esc then O in the game, or F2 on the start-up screen; see [settings.md](settings.md)) or in
the settings file.

While the menu is open the whole chat log is on screen, and Page Up/Down scroll it.

Esc then A, or typing `?arena`, shows the zone's arenas in a box at the top of the screen,
yours first and marked `>`, each with how many are playing in it. Page Up and Page Down
choose one, Enter goes there, and a click on a row goes there too. Esc puts the list away.
The game carries on underneath, so you can still fly and type while it is up.

## Chat

Press Enter to open the chat line, type, and press Enter to send it; Esc throws it away.
That frees the letter keys for the voice menu (below). SubSpace and Continuum have no chat
box to open — you type and the characters go straight to the chat line — and you can have
that back by turning off **Enter to chat** under Settings > Accessibility (`[chat]
enter_to_chat = no` in the settings file). The rest of this section holds either way.

One key is both a character and a game key — the backquote, which is repel. It repels while
the chat line is empty and types a backquote once there is something on the line, which is
the rule the originals use for any such key, macro keys included. Everything else that flies
the ship types nothing, so you keep flying, shooting and laying mines while you talk.
Ctrl+Backspace clears the line.

### Voice menu

With the chat line closed, **V** opens the voice menu: a box above the chat log lists the
keys at each level, and the last key of a line sends it — `V G W` says "Woohoo!" to the
whole arena, `V T R` tells your team "He's red!", `V M L` "Break left!". The menu closes the
moment a line goes. Backspace goes up a level, Esc closes it, and it closes itself after four
seconds without a key. Everyone the line goes to hears it and sees it in chat with your
name; zones that support it (`?v`) limit how often you can, and the box counts down while
you are silenced. This menu is ours — Continuum has none.

The prefixes are Continuum's:

| Type | Sends |
|---|---|
| `text` | Public |
| `'text` or `//text` | Your team |
| `"text` | The selected player's team |
| `:name:text` | Private to *name* (Tab completes it) |
| `::text` | Reply to the last private message |
| `/text` | Private to the player selected in the stat box |
| `#text` | Your squad, wherever its members are in the zone (refused, not sent, if you are in none) |
| `;text` or `;N;text` | Chat channel (the current one, or channel *N*) |
| `=N` | Change team |
| `?command` | To the server |

Remote players and `:#squad:name` go through the biller. Typing `::` on an empty line fills
in the last person who messaged you, and `::` again walks back through the five before them.

### Commands the client answers itself

As Continuum does, a few `?commands` never reach the server:

| Command | Does |
|---|---|
| `?go [arena]` | Change arena (no argument: the public arena) |
| `?namelen N` | Width of the sender column in chat (`?namelen=N` works too: nullspace takes the space, SubSpace's own help documents the `=`) |
| `?status` | How far your ship is upgraded |
| `?news` | Open the zone news (also N in the menu). This one is ours: Continuum opens the news in a window of its own, which this client has no equivalent of |
| `?quit` | Leave the game for the login screen, the same as Q in the menu. Ours — neither the original client nor ASSS has a `?quit` |

### Leaving

Q in the menu leaves the **game**, not the program: it disconnects and puts you back on
the login screen, with the zone and name you were playing under still filled in. That is
what SubSpace and Continuum do — their Quit returns you to the front end, and only the
front end's own Quit (here, Esc on the login screen) ends the program.

Like both originals, it waits until you have half your energy back before it takes
effect, so a fight cannot be quit out of; it says `Exiting game...` while it waits, which
is the original's own wording. Spectators and a dead ship leave at once, and offline
there is nobody to dodge.

### Substitutions

Continuum's `%` substitutions work in anything you send: `%selfname`, `%tickname`, `%squad`,
`%freq`, `%bounty`, `%flags`, `%energy`, `%killed`, `%killer`, `%coord`, `%redname`,
`%redbounty`, `%redflags`.

### Macros

`[macros]` in the settings file binds a key to a line of chat:

```ini
[macros]
Ctrl+F1 = 'help at base
```

## The zone browser

F3 on the login screen lists zones from the directory servers, with population and ping, and
the selected zone's own description underneath. **Four are configured by default** — the
game's own: `sscentral.trenchwars.org`, `sscentral.sscuservers.net`, `directory.poid.be` and
`subspace.gamespec.org`. The client asks all four at once when the login screen opens, and
again each time you press F3, and merges the zones they list. They do not all list the same
zones, and some come and go, so one that does not answer is noted under the list and the
others still fill it.

Set your own with `[directory] servers = host:port` in the settings file, or
`--directory host:port` on the command line (repeatable). **The flag adds to the file's list
rather than replacing it**, so pointing the client at a local test directory does not stop the
built-in ones being asked as well, and it is never written into the settings file.

**`[directory] servers = none` turns the zone browser off** and the client then contacts no
directory at all. An empty value brings the built-in list back.

For a local test directory, see [testing.md](testing.md).

## Replays, the killcam and spectating

```sh
oss-client --server zone:5000 --name YourName --record visit.ossr
oss-client --replay visit.ossr
```

`--record` writes everything the server sent and everything the client sent, plus the map and
the LVZ files, into one `.ossr` file. `--replay` plays it back with no server at all,
spectating and following the player who recorded it. A recording that was cut short still
plays — the format is described in
[oss-core's docs/formats/replay.md](https://github.com/DangerMouseUK/oss-core/blob/main/docs/formats/replay.md).
In the browser, drop an `.ossr` file on the page before entering to watch it.

**Saving the last few minutes.** Every visit keeps its last five minutes in memory, so there
is no need to have started a recording: **F9** saves them as an `.ossr` (in `replays/` in the
settings folder, or as a download in the browser). The clip carries what playback needs to
stand the arena up — the map, the LVZ, the players and the score board — and plays from its
first second. `[replay] save_minutes` sets how much is kept (1-60).

**Playback controls:**

| Key | Does |
|---|---|
| Space | Pause and play |
| `-` / `=` | Slower / faster (¼× to 16×) |
| `,` / `.` | Back / forward 5 seconds (30 with Shift) |
| Click on the bar | Seek there |

Going back starts the recording again and runs it forward to the point asked for, quickly
and without sound.

**The killcam.** When you die, the seconds before it play again from the ship that killed
you, once your own explosion has been seen. It fits itself into the wait before your ship is
back (`Kill:EnterDelay`): played faster when the wait is short, skipped when it is too short
even for that, and it ends the moment you can fly. Esc or a fire key skips it. It is the
client's own record of what it saw, so nothing is asked of the zone. `[replay] killcam = no`
turns it off.

**The spectator camera** (spectating live, or watching a replay):

| Key | Does |
|---|---|
| Arrows | Free camera (Shift moves it faster) |
| Ctrl | Follow the player selected in the stat box |
| `]` / `[` | Follow the next / previous player |
| `\` | Auto: the camera stays on the busiest fight and moves on when another is clearly busier |

The line at the bottom says which the camera is doing. These keys, and the playback ones,
belong to the game only while spectating or watching a replay; anywhere else they type into
chat as ever, so a line can still start with `=`.

**What a zone can turn off.** An arena can turn off the killcam (it shows the killer's
surroundings, which a competitive arena may not want), saving replays, and the free
spectator camera (spectators then follow a player, or auto). It does so with an
experimental client extension: packet `0x3F`, extension `130`, message `1`, then one byte of
bits — 1 the killcam, 2 saving, 4 the free camera. With no message everything is allowed,
and the setting lasts until the next arena change.

## The offline sandbox

F5 on the login screen, or:

```sh
oss-client --sandbox
oss-client --sandbox path/to/map.lvl --lvz path/to/art.lvz
```

Stock settings, no server, any `.lvl` map. Useful for looking at a map, checking an LVZ file,
or trying the controls without logging in anywhere.
