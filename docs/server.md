# Server & web reference

For iPhone setup, start with the [Tinsel quickstart](../README.md).

Live animations for [Twinkly](https://twinkly.com/) LED strings and [LIFX](https://www.lifx.com/) bulbs, controlled from a web app and from home automation over MQTT.

- **Effects are small JavaScript modules** run in a sandboxed QuickJS runtime on the server, 25–30 times a second. They see each LED's mapped position, so the same effect suits a curtain, a tree or a handrail. Built-in effects include aurora, plasma, fire, snowfall, twinkle and comets, and seasonal ones grouped by holiday and season. The settings a light shows can be made an effect's own defaults, which it then starts with everywhere, playlists included.
- **Write effects in the browser** with a live preview, version history, and an option to try a draft on a real string. Or describe one and let an AI write it.
- **An AI assistant** (optional) also names presets, suggests settings for an effect ("warmer and slower") and builds playlists from a description. Anything that changes more than one thing is shown for approval first; see [AI assistant](#ai-assistant).
- **Transitions are scripts too.** Settings holds the transitions for all lights for turning on, turning off, and changing effect, and any light can have its own instead (in its settings, the gear on the light): wipes, irises, blinds, curtains, burns, melts, ripples, mosaics, glitches, starbursts and more. Give a slot several and one is picked at random each time, never the same twice in a row; a playlist can bring its own for the changes between its entries.
- **Playlists** let effects take turns, each for its own time, in order or shuffled. A light plays one like an effect, and the string keeps streaming live (no movie per entry). Built-in seasonal playlists (Halloween, Christmas, Independence Day, New Year, Valentine's, Easter, Vappu, Juhannus and the four seasons) start by themselves on the first day of their window and hand back whatever the light showed before when it ends, unless someone picked something else meanwhile; shorter windows nest inside longer ones. Their schedule, dates, lights and effects can all be changed, and effects can be switched off one by one. The built-in Everyday playlist has every effect that isn't seasonal, apart from a few that flash or move too busily. Lights playing the same playlist show the same entry together, unless they're in different light groups (A–D, in each light's settings): each group then plays the playlist on its own and avoids the effect another group is showing.
- **Twinkly strings and LIFX bulbs.** Strings stream over Twinkly's realtime protocol. LIFX bulbs are driven over the LAN protocol; a Candle Colour's 26 zones get their own layout, and near-white colours are sent as a temperature for the tunable white LEDs rather than approximated with RGB. Animation frames are crossfaded through the bulb's own transition engine, which looks smoother than its matrix refresh on the older E14 model.
- **Split one string into several lights.** For example, the two handrails of a staircase curtain become separate lights with their own effects and their own MQTT device. The string's settings draw every LED where the Twinkly app mapped it, coloured by light, so boundaries can be moved LED by LED without lighting the string, and a light whose first or last LEDs sit apart from the rest gets a hint to move them to its neighbour.
- **Maps put several strings in one space.** Scan the strings with a phone's camera from a few spots and every LED gets a place in a shared 3D space, so one effect runs across trees, pillars and a string up the driveway as a single picture; see [Maps](#maps).
- **Stored movies.** Effects that loop can be rendered once and uploaded to the string, which then plays them smoothly even on patchy Wi-Fi. Transitions are still streamed live, and the hand-over between the two is seamless.
- **MQTT** follows the topics of [twinkly-mqtt](https://github.com/FruitieX/twinkly-mqtt), with added presets and multiple colours (see below).

Twinkly: only Generation II strings (firmware 2.5.6 or later). The realtime and movie protocols are documented by the [xled project](https://xled-docs.readthedocs.io/). Stored movies are a Twinkly feature; LIFX bulbs always stream. LIFX: colour bulbs over the LAN protocol, with matrix support for the Candle Colour.

## Running locally

```sh
nix develop
npm ci && npm run build
cargo run --manifest-path backend/Cargo.toml  # GLIMMER_DEV_LOGIN=1 for a local sign-in button
npm run dev                                    # UI with hot reload at http://localhost:3110
```

`node scripts/fake-twinkly.mjs [port] [leds] [rgbw|rgb] [curtain|staircase]` simulates a string at `127.0.0.1:8099`; add it in the app under that address. `node scripts/fake-ai.mjs [port]` answers the AI prompts with canned replies (`GLIMMER_AI_URL=http://127.0.0.1:8097/v1`). `node scripts/fake-lifx.mjs [port]` simulates a LIFX Candle Colour, and `cargo run -- lifx 127.0.0.1:56700 [seconds] [fps]` paints a warm-to-cool test gradient on it. `npm test` runs the UI's unit tests and `npm run test:ui` the browser checks against both fakes. `cargo run -- probe <ip> [seconds] [fps]` streams a test pattern to a real string and reports timing.

## Diagnosing uneven playback

Open a Twinkly light’s settings and choose **Download playback trace** on each affected controller soon after a hitch. This only reads the server; it doesn’t interrupt the lights. The authenticated endpoint is `GET /api/devices/{id}/playback`. It retains the most recent 7,200 live frame attempts (about 4 min 48 s at 25 fps), 128 playback changes and 128 control requests per worker in memory. A restart or disabling the device clears that history. Stored movies, identification and mapping are not sampled.

- Compare `changes` by shared `requestedAtUs` for batched actions, or by playlist ID, entry index and `entry.startedAtMs` across synchronized lights. The server timestamps are Unix microseconds except for the playlist's existing millisecond timestamp. Compare the same time window, not the same frame number.
- In `frames`, compare `intervalUs` (between render ticks) and `localSendGapUs` (between complete local UDP sends) against `targetUs`. `renderUs` includes tick bookkeeping, `outputUs` covers encoding and sending, and `latenessUs` measures how far the tick missed its deadline. A null interval has no preceding sample or successful send to compare.
- `meanLevel`, `meanChange` and `peakChange` summarize the encoded channel bytes on a 0–255 scale. An unchanged frame can be intentional. No pixel stream, token, or raw HTTP body is included.
- Look for `noSocket`, `noToken`, `failed`, or a partial `packetsSent` count, then correlate with `control` phases such as login, verify and mode reads. Compare `fps` (attempts) with `localFps` in `/api/state`. Even a complete `sent` frame confirms only local socket acceptance, not Wi-Fi delivery, reassembly or display.

## Configuration

| Variable                                                                      | Meaning                                                                                                                                                                                                                                                                                                                                                     |
| ----------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `GLIMMER_ORIGIN`                                                              | Address the app is opened at, e.g. `https://glimmer.example.com`.                                                                                                                                                                                                                                                                                           |
| `GLIMMER_BIND`                                                                | Listen address (default `127.0.0.1:3111`).                                                                                                                                                                                                                                                                                                                  |
| `GLIMMER_DATA_DIR`                                                            | Where the SQLite database lives (default `data`).                                                                                                                                                                                                                                                                                                           |
| `GLIMMER_SQLITE_JOURNAL_MODE`                                                 | `WAL` (default) or `DELETE` (needed on NFS).                                                                                                                                                                                                                                                                                                                |
| `GLIMMER_OIDC_ISSUER`, `GLIMMER_OIDC_CLIENT_ID`, `GLIMMER_OIDC_CLIENT_SECRET` | OpenID Connect sign-in (e.g. Pocket ID). The callback is `<origin>/auth/callback`.                                                                                                                                                                                                                                                                          |
| `GLIMMER_OIDC_ALLOWED_GROUPS`                                                 | Comma-separated groups allowed to sign in.                                                                                                                                                                                                                                                                                                                  |
| `GLIMMER_DEV_LOGIN=1`                                                         | Local development sign-in without a provider.                                                                                                                                                                                                                                                                                                               |
| `GLIMMER_MQTT_HOST`, `_PORT`, `_USERNAME`, `_PASSWORD`, `_PREFIX`             | MQTT broker; Twinkly topics default to `home/lights/twinkly`.                                                                                                                                                                                                                                                                                               |
| `GLIMMER_MQTT_LIFX_PREFIX`                                                    | LIFX topics; defaults to `home/lights/lifx` (the parent of the Twinkly prefix plus `/lifx`).                                                                                                                                                                                                                                                                |
| `GLIMMER_AI_URL`, `GLIMMER_AI_KEY`, `GLIMMER_AI_MODEL`                        | An OpenAI-compatible chat completions endpoint (e.g. a Hermes agent, model `hermes-agent`) for the AI assistant.                                                                                                                                                                                                                                            |
| `GLIMMER_SEED`                                                                | JSON (or a path to it) with devices to add on start. Only missing devices are added, so the same seed can be kept in the deployment. E.g. `[{"name": "Curtain", "ip": "192.0.2.20"}]` or `[{"name": "Candle", "ip": "192.0.2.21", "kind": "lifx", "fixtures": [{"id": "candle", "name": "Candle", "start": 0, "count": 0}]}]`. Optional `"enabled": false`. |
| `GLIMMER_TZ`                                                                  | IANA time zone in which seasonal playlists start and end, e.g. `Europe/Helsinki`. Falls back to `TZ`, then UTC.                                                                                                                                                                                                                                             |
| `GLIMMER_FEEDBACK_HUB`                                                        | Origin of an injected feedback widget, allowed by the CSP.                                                                                                                                                                                                                                                                                                  |

Strings, lights, presets, playlists and effects are all edited in the app.

## MQTT

Each light publishes its state, retained, on its device's prefix (`home/lights/twinkly` for Twinkly strings, `home/lights/lifx` for LIFX bulbs) followed by `<light id>`:

```json
{
  "id": "Curtain",
  "name": "Curtain",
  "power": true,
  "brightness": 0.6,
  "color": { "h": 30, "s": 0.58 },
  "colors": [
    { "h": 30, "s": 0.58 },
    { "h": 270, "s": 0.8 }
  ],
  "preset": "Aurora",
  "presets": ["Aurora", "Fire", "Playlist: Christmas", "Playlist: Everyday"],
  "effect": "aurora"
}
```

Commands go to `<prefix>/<light id>/set` and may contain any of these fields:

- `power`
- `brightness` (0–1)
- `color`: in any of homectl's forms (`{h,s}`, `{x,y}`, `{r,g,b}`, `{ct}`)
- `colors`: one per colour slot of the effect
- `preset`: a preset name, or `Playlist: <name>` to play a playlist (`preset` in the state then names the playlist)
- `scriptId`: an effect id such as `solid` or `aurora`
- `transition_ms` or `transition` (in seconds)

The available preset and playlist names are also published on `<prefix>/<light id>/presets`.

## Playlists

Playlists are managed under `/api/playlists` (`GET`, `POST`, and `PUT`/`DELETE` on `/api/playlists/<id>`) and included in `/api/state`:

```json
{
  "name": "Christmas",
  "shuffle": true,
  "transitions": [
    { "scriptId": "starburst", "durationMs": 1500, "params": { "rays": 7 } },
    { "scriptId": "flash", "durationMs": 1200, "params": {} }
  ],
  "season": { "from": "12-01", "to": "12-27" },
  "autoEnabled": true,
  "lights": null,
  "entries": [
    {
      "scriptId": "xmas-classic-lights",
      "presetId": null,
      "params": {},
      "colors": [],
      "durationS": 150,
      "enabled": true
    }
  ]
}
```

`season` is `null`, `MM-DD` dates (which may wrap over the new year), `{"easter": [-7, 1]}` (days around Easter Sunday) or `{"midsummer": [-1, 2]}` (days around Midsummer Eve, the Friday from 19 to 25 June). With `autoEnabled`, the playlist switches the chosen `lights` (all when `null`) to itself at the start of each window, without touching their power, and at the end puts back what they showed before, if they are still on it. Each light gets this once per window, and lights added during a window join from its next start. Set a light's playlist with `{"playlist": "<id or name>"}` on `/api/fixtures/<id>/state`; picking an effect or preset ends it. `transitions` (optional) are used between the entries instead of each light's changing-effect transitions; with several, one is picked at random each time.

## AI assistant

With `GLIMMER_AI_URL` set (`ai` is `true` in `/api/state`), the app offers:

- **Preset names.** A preset saved without a name is called "Preset N" (the lowest free number). "Name it with AI" saves it that way, closes the dialog and has the AI name it in the background from the effect's code, its settings and colours and, if the model takes pictures, a PNG contact sheet of the look. The new name (up to 30 characters, made unique) is saved and reaches the app and MQTT like any rename; if naming fails, or someone renamed the preset meanwhile, it keeps its name. If a request with a picture fails but the same request without one works, no more pictures are sent until the server restarts.
- **Ask AI for settings** on a light's effect settings and on an effect's page: up to four proposed looks, fitted to the effect's params and colour slots, shown with live previews. Nothing changes until you try one or save it as a preset.
- **Create with AI** on the Playlists page: the proposed playlist (its effects with existing presets, built-in looks or new presets) is checked against what exists and shown for review, with a box for the playlist, each of its effects and each new preset. "Create" saves only what is ticked, new presets first; a new playlist's schedule starts switched off.

The endpoints behind these are `POST /api/ai/name-preset/<id>` (returns at once), `POST /api/ai/suggest-looks` with `{"scriptId", "prompt", "params", "colors"}` (returns `{"looks": [...]}`) and `POST /api/ai/playlist` with `{"prompt"}` (returns a proposal). The last two save nothing; approved items are applied with `POST /api/presets` and `POST /api/playlists`.

## Transitions

The transitions for all lights are app settings: `GET`/`PUT /api/settings` (also in `/api/state` as `settings`) holds `{"transitions": {"on": [...], "off": [...], "change": [...]}}`, each slot a list of `{"scriptId", "durationMs", "params"}`. With several in a slot one is picked at random each time, never the one picked last; an empty list switches instantly. A single object instead of a list (the older format) is accepted as a list of one.

A light's `transitions` (in `/api/state` and `PUT /api/fixtures/<id>`) has the same slots, each either its own list or `null` to follow the list for all lights, which is looked up whenever a transition runs, so changing it applies to every following light right away. `POST /api/settings/follow` with `{"slot": "change"}` sets that slot to `null` on every light. A playlist's own `transitions` still replace the changing-effect slot between its entries, and a `transition` object or `transitionMs` in a state change (from the UI or MQTT) overrides the slots for that change.

Databases from before these settings start the lists for all lights from the built-in ones (wipe up, wipe down, crossfade); light slots still holding those follow them, and changed ones stay the light's own.

## Maps

A map covers several Twinkly strings and places all their LEDs in one space. Make one under Maps, pick its strings, and scan it with a phone:

1. Open the map on the phone and choose "Scan the first angle". The strings light up white; frame as many of the lights as you can. It works best in the dark, and with the scan brightness as low as the camera still sees clear colours.
2. "Scan from here" and hold still for a few seconds. Every LED shows its own sequence of red, green and blue (about ten frames for a thousand LEDs) and the phone takes a picture of each frame. The pictures are lined up if the hand drifts, and steady lights that aren't the strings (windows, street lamps) are ignored.
3. One angle gives a flat picture of the lights. Scan again from a few steps to the side, with many of the same lights in view, and the map works out where each camera stood and where the LEDs are in space. Every further angle pins down more LEDs and tightens the rest; trees and pillars need angles from around them.

After each scan the strings show how sure the map is of every LED, from red (a guess) through amber to green (pinned down by rays that cross at a fair angle), so it is plain on the lights where another angle would help; the map's page shows the same in 3D. LEDs seen from one angle only are placed on that camera's ray at their neighbours' depth, and LEDs nothing saw are placed between their neighbours along the string. Angles can be removed again.

"Use this map" lays the strings' lights out by it: every light whose positions are set to "Mapped in the Twinkly app" (shown as "Its place in the map" from then on) takes its LEDs' places in the shared space, and those lights run on one clock, so an effect is one picture across all of them. Lights with another layout keep it. Strings in a map that is in use always stream live, since a stored movie would drift from the others. Effects that keep their own state (particles, games) still run once per light.

The camera needs a secure page: open Glimmer over HTTPS, or on the machine it runs on. A string that is disabled is never lit for a scan; the scan is refused instead.

The API is `GET`/`POST /api/maps` (`{"name", "deviceIds"}`), `GET`/`PUT`/`DELETE /api/maps/<id>` (`{"name", "applied"}`), `POST /api/maps/<id>/scan` (`{"brightness"}`, lights the strings for aiming and returns `{"scanId", "frames", "settleMs"}`), `POST /api/maps/<id>/scan/<scanId>/begin`, then `POST /api/maps/<id>/scan/<scanId>/frames/<n>` with each picture (JPEG or PNG) as the body, `settleMs` after the previous one was answered; the last answers with the reading and the new map. `DELETE /api/maps/<id>/scan` hands the strings back, `DELETE /api/maps/<id>/views/<viewId>` removes an angle and `POST /api/maps/<id>/quality` with `{"on"}` shows or hides the red-to-green display.

## iPhone app

`ios/` holds a native app for what a web page can't do: putting a new string on the Wi-Fi (it joins the string's own setup network), and scanning maps with ARKit, which holds the camera's exposure still and tells the server the lens and where the phone stood for every picture. Maps scanned that way come out in metres and upright, and the solver starts from the phone's own positions. It also lists and switches the lights. See [ios/README.md](../ios/README.md).

The phone is linked without its session ever appearing in an address: the app makes up a secret and opens `/auth/app?challenge=<SHA-256 of it>` in a sign-in sheet; whoever is signed in there approves; the app then posts `{"secret"}` to `/api/auth/app-token` and gets `{"token", "user"}`, once. The token is a session of its own, sent as `Authorization: Bearer <token>` (with the server's own address as `Origin`, like every change), and `POST /api/auth/logout` with it ends it.

Scans from the app send an `X-Glimmer-Camera` header with each picture: JSON with `fx`, `fy`, `cx`, `cy`, `width`, `height` (the lens, for a picture of that size), `transform` (camera to world as ARKit gives it, 16 numbers column by column) and `session` (positions only compare within one tracking session). Angles scanned in a browser and in the app mix freely.

## Writing effects

See [docs/effects.md](effects.md). The same guide is given to the AI when it writes effects.

## Deployment

See [docs/DEPLOYMENT.md](DEPLOYMENT.md).

## Trademarks

Glimmer is an independent project and is not affiliated with or endorsed by Twinkly or LEDWORKS. "Twinkly" is used only to name the devices it works with.

## License

MIT, see [LICENSE](../LICENSE).
