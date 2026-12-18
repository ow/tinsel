# Tinsel iOS development

For first-time setup and everyday controls, see the [Tinsel quickstart](../README.md). The iOS app supports:

- **Add a string** puts a new (or reset) Twinkly string on your Wi-Fi without the Twinkly app and adds it to Glimmer. The phone joins the string's own setup network, hands it the Wi-Fi details and waits for the server to see it.
- **Lights** includes per-light playlist group settings. Those playback groups (A–D) are separate from Spaces.
- **Playlists** lets you build and order effect or preset entries, set timing and shuffle, and configure annual date windows. Seasonal automation chooses what the lights show; it does not turn them on or off. Clock-time and sunset scheduling are not built in.
- **Spaces** lets you control several strings together without editing the A–D playlist groups. Open a space and choose **Play Effects & Playlists**. Scan the space to make effects move across its 3D layout.
- **Scan** scans a map with ARKit running the camera. Exposure, focus and white balance are held still during a scan, and every picture goes to the server with the lens and the phone's position, so the map comes out in metres and the right way up.
- **Lights** lists the lights and controls power, brightness, effects, presets, and playlists. Open a light and tap the gear to rename it, change its playlist group, or set whether it follows seasonal playlists. Browse Effects shows animated previews rendered by the Glimmer server without sending commands to the lights; tap a card to apply it. The Lights tab follows device health and changes from other clients while active.

The phone is linked to a server once: type its address, sign in there as usual in the sheet that opens, and approve. The session is kept in the keychain.

The backend's `GLIMMER_DEV_LOGIN=1` signs everyone in as the demo account, Sam. For separate household identities, configure the server with an OpenID Connect provider that supplies a household group, using the [server configuration](../docs/server.md#configuration) and the callback `<origin>/auth/callback`. Disable development sign-in and relink each phone once. Keep the server private.

## iPhone priorities

1. Round out day-to-day light and map settings: connection details, reconnect and refresh, and map names.
2. Edit an effect's colors and key parameters, save presets, and build playlists on the phone. Add schedule editing after that.
3. Give the mobile live-status connection a server option to skip the web mirror's RGB stream before opening the beta more widely.
4. Keep split/merge, output calibration, transitions, and effect scripting web-first.

## Building

Open `Glimmer.xcodeproj` in Xcode 16 or later. Put your own identity in `Local.xcconfig` next to `Config.xcconfig` (it is not in Git):

```
PRODUCT_BUNDLE_IDENTIFIER = com.yourname.glimmer
DEVELOPMENT_TEAM = ABCDE12345
```

Adding a string uses the Hotspot Configuration capability (`Support/Glimmer.entitlements`); the bundle identifier has to have it enabled, which Xcode does when it manages signing for a team that may use it.

The server needs to be reachable from the phone at the address in `GLIMMER_ORIGIN`. Plain HTTP only works for addresses on the local network.

## Layout

- `GlimmerKit/` is a Swift package with everything that needs no screen: the server's API, linking, and the Twinkly setup protocol (the same RC4 scheme as `backend/src/onboard.rs`, held to the same results by its tests). Test it on a Mac with `swift test`.
- `Glimmer/` is the app: SwiftUI screens, `Camera.swift` (ARKit) and the setup flow in `AddStringScreen.swift`. Xcode picks up every file in the folder.
- `Support/` holds the entitlements and the part of Info.plist that build settings can't express.

For trying the screens in the simulator, a debug build started with `GLIMMER_DEBUG_ADDRESS` and `GLIMMER_DEBUG_TOKEN` in its environment starts out linked (`GLIMMER_DEBUG_TAB` picks the tab). The camera and joining a string's network need a real phone.
