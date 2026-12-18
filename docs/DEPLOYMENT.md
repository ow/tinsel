# Run the Tinsel server

Build from this repo at the same revision as the iPhone app. The upstream Glimmer image does not contain Tinsel's server changes.

## Run from source

1. Install Node.js and Rust on your Mac or Linux host. On Linux, you can also use this repo's `nix develop` shell.
2. From the repo root, build the web assets with `npm ci && npm run build`.
3. Pick the address your phone will use, such as `https://lights.example.com`. Set `GLIMMER_ORIGIN` to that exact address. Point your HTTPS reverse proxy at the server (by default `127.0.0.1:3111`).
4. [Configure OpenID Connect](server.md#configuration) and register `<origin>/auth/callback` with your identity provider.
5. From the repo root, run `cargo run --release --manifest-path backend/Cargo.toml`. Open your chosen address on the iPhone to check it reaches the server, then enter it in Tinsel.

For a smoke test on your Mac only, use `GLIMMER_ORIGIN=http://127.0.0.1:3111 GLIMMER_DEV_LOGIN=1 cargo run --manifest-path backend/Cargo.toml` and visit `http://127.0.0.1:3111`. Development sign-in grants access without credentials. Do not enable it on a shared deployment.

## Use Tailscale without a separate login

Tailscale can reach your server from your iPhone even when you're away from home. Keep the server on your home network: **the server**, not Tailscale on your phone, needs to discover and talk to the lights. This sign-in mode permits exactly one Tailscale login.

1. Install Tailscale on the server and iPhone. Sign in to the same tailnet and [enable HTTPS for Tailscale Serve](https://tailscale.com/docs/features/tailscale-serve). Your tailnet rules must allow the iPhone to reach the server's HTTPS port.
2. On the server, run the following. If Serve asks you to enable HTTPS, follow the prompt. Copy the HTTPS address it prints for the next step. Use **Serve**, not Funnel, so access stays inside your tailnet.

   ```sh
   tailscale serve --bg 3112
   ```

3. Install [Caddy](https://caddyserver.com/docs/install). Create a file called `Tinsel.Caddyfile` outside the repo. Tailscale Serve supplies the caller's identity; Caddy adds the local secret Tinsel requires before trusting that identity. Both Caddy's listener and Tinsel's backend stay on loopback.

   ```caddyfile
   {
       admin off
   }

   http://:3112 {
       bind 127.0.0.1
       reverse_proxy 127.0.0.1:3111 {
           header_up X-Glimmer-Proxy-Token {$GLIMMER_TAILSCALE_PROXY_TOKEN}
       }
   }
   ```

4. In a terminal at the repo root, replace the example URL and login below. Use the exact URL from Serve (without a path) and the exact Tailscale login used on your iPhone. Don't set development sign-in or OIDC variables for this setup.

   ```sh
   export GLIMMER_ORIGIN='https://your-server.your-tailnet.ts.net'
   export GLIMMER_TAILSCALE_LOGIN='you@example.com'
   export GLIMMER_TAILSCALE_PROXY_TOKEN="$(openssl rand -hex 32)"
   export GLIMMER_BIND='127.0.0.1:3111'

   caddy start --config /path/to/Tinsel.Caddyfile --adapter caddyfile
   cargo run --release --manifest-path backend/Cargo.toml
   ```

   The proxy and server must use the same token. For a permanent installation, keep it in a private environment file outside the checkout and load it for both services. Don't publish either local port, and never commit the token. If you're using Docker for Tinsel, map its port as `-p 127.0.0.1:3111:8080`, keep Caddy on the host, and leave the image's internal bind setting alone.

5. With Tailscale connected on the iPhone, open the HTTPS URL in Safari. Then enter it in Tinsel, tap **Connect** and approve **Link**. If the site loads but sign-in is denied, check the phone's Tailscale login and that both processes have the same proxy token. For multiple household logins, use OIDC instead; Tailscale Serve can still provide the private HTTPS address, forwarding to the server directly without this Caddy bridge.

## Run in Docker

Build and load the image on a Linux build host with Nix:

```sh
nix build .#container
docker load -i result
```

The image is tagged `tinsel:main`, listens on port `8080`, and stores its database in `/data`. Persist that directory with a volume and set the same origin and sign-in environment variables as above. Keep credentials and device configuration outside the checkout. The server must be able to reach your lights; network discovery also needs access to their local network.

Then [install and link the iPhone app](../README.md#get-started).
