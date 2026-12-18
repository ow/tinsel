# Tinsel

Tinsel is a simple, beautiful, iPhone-native Twinkly app with the ability to map and group sets of Twinkly lights together to play effects across them. I built this because Twinkly split their Pro/Plus and Regular lights into separate apps that can't group together anymore. Tinsel adds 3D mapping, so an effect can sweep across your whole yard instead of looping on each string. Pick an effect, build a playlist, or group lights into a Space and play them together.

## Features

- **Mix Twinkly lights.** Group regular and Pro/Plus strings in one Space, even without a scan.
- **Group and map multiple lights together.** Create a group of multiple Twinkly lights, then map them in 3D from your iPhone so an effect can travel seamlessly from the tree to the roofline.
- **Build a light show.** Pick built-in effects, make playlists, and schedule seasonal displays.
- **Go further.** Write your own effects, try optional AI tools that help generate custom light effects, and more. See the [server and web reference](docs/server.md).

## See Tinsel in action

https://github.com/user-attachments/assets/81702cd1-e067-4a9d-bc61-fd8d77c374a8

[Original demo on X](https://x.com/ow/status/2131058106151129300)

## Get started

### 1. Run the server

Use a Mac or Linux machine that can reach your Twinkly lights on your home network. Install [Node.js](https://nodejs.org/) and [Rust](https://rustup.rs/), then open a terminal in this checkout:

```sh
npm ci && npm run build
```

Choose how your iPhone will reach the server:

- **Tailscale (one account):** Put the server and iPhone on the same tailnet. On the server, run `tailscale serve --bg 3112` to get a private HTTPS address, then follow the [Tailscale sign-in setup](docs/DEPLOYMENT.md#use-tailscale-without-a-separate-login) to connect it to Tinsel. No router port forwarding needed.
- **Your own HTTPS address (one or more accounts):** Put an HTTPS reverse proxy in front of `127.0.0.1:3111`. Set `GLIMMER_ORIGIN` to the exact HTTPS address and [configure OpenID Connect](docs/server.md#configuration), using `<origin>/auth/callback` as the redirect URL.

With those settings exported, start Tinsel from the repo root:

```sh
cargo run --release --manifest-path backend/Cargo.toml
```

You can also [build and run the server in Docker](docs/DEPLOYMENT.md#run-in-docker). Use the server from this repo, not the upstream Glimmer image; the iPhone app needs Tinsel's server changes.

### 2. Install and link the iPhone app

1. [Build and install Tinsel](ios/README.md#building) from `ios/Glimmer.xcodeproj`. You'll need a Mac with Xcode and an iPhone on iOS 17 or later.
2. Open the server's HTTPS address in Safari on your iPhone to check it loads. For Tailscale, turn on the VPN first.
3. In Tinsel, enter that same address, tap **Connect**, finish sign-in, then tap **Link**.

### Install on your own iPhone

- **Over Wi-Fi from Xcode:** [Pair the iPhone with your Mac](https://developer.apple.com/documentation/xcode/managing-your-simulated-and-physical-devices-in-device-hub). Use a cable for first pairing on iOS 26 or earlier. Once paired, put both on the same network, select the iPhone in Xcode, and click **Run**.
- **Internal TestFlight:** With an Apple Developer Program membership and an App Store Connect app record, archive in Xcode and choose [**Distribute App → TestFlight Internal Only**](https://developer.apple.com/documentation/xcode/distributing-your-app-for-beta-testing-and-releases/). Add yourself to an [internal testing group](https://developer.apple.com/help/app-store-connect/test-a-beta-version/add-internal-testers/), assign the build, then install it in TestFlight.

## Add Twinkly lights

1. In **Lights**, tap **+**.
2. **Already on Wi-Fi?** Tap **Find lights on the network**, select your strings, then tap **Add**.
3. **New or reset string?** Put it in setup mode, enter your 2.4 GHz Wi-Fi details, and tap **Set up the string**. Let the iPhone join the string’s temporary network when prompted.

<img src="docs/screenshots/add-lights.png" width="260" alt="Add Lights screen with Wi-Fi discovery and new-string setup">

## Make a Space

Spaces are how you map and connect lights together.

1. In **Spaces**, tap **+**, name your Space, and select the strings to group.
2. Tap **Create**, then **Play Effects & Playlists**. No scan required.
3. For effects that follow the layout, tap **Scan First Angle** and capture your lights from at least two angles.

<img src="docs/screenshots/new-space.png" width="260" alt="New Space screen with two Twinkly strings to select">

## Effects

https://github.com/user-attachments/assets/61e4416d-f79e-4996-9927-033b4dfc217a

Tinsel ships with 128 [effects](backend/js/effects) and 22 [transitions](backend/js/transitions). Try Aurora for a slow glow, Comets for motion, Breakout for something playful, or Christmas gingerbread glow for the holidays. Pick a built-in look, tweak colours and settings like speed where available, or string a few effects together in a playlist.

An effect is a small JavaScript file. Its `meta` describes the controls and preset looks, and its `render(ctx)` sets the colour of each LED frame by frame. The server runs it in QuickJS. Effects can use LED order on a plain string or mapped positions to make a pattern travel across a Space. Transitions are separate scripts that blend one effect into the next.

Start with [the Aurora source](backend/js/effects/aurora.js) or read the [guide to writing effects and transitions](docs/effects.md).

[iOS development](ios/README.md) · [Server and web reference](docs/server.md) · [Writing effects](docs/effects.md) · [MIT license](LICENSE)

Tinsel is a fork of [Glimmer](https://github.com/FruitieX/glimmer) by Rasmus Lövegren.
