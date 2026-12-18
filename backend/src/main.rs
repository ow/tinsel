mod ai;
mod api;
mod app;
mod builtin;
mod cameramap;
mod color;
mod db;
mod device;
mod engine;
mod images;
mod layout;
mod model;
mod mqtt;
mod oidc;
mod onboard;
mod pace;
mod playback;
mod playlist;
mod preview;
mod proposals;
mod script;
mod web;
mod ws;

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

/// `glimmer probe <ip> [seconds] [fps]`: streams a test pattern and reports timing.
fn probe(ip: &str, seconds: f64, fps: f64) -> Result<(), String> {
    let client = device::Client::new(ip);
    let gestalt = client.gestalt()?;
    println!("{gestalt:?} fw {}", client.firmware()?);
    let before = client.mode()?;
    println!("mode before: {before}");
    let n = gestalt.number_of_led;
    let bpl = gestalt.bytes_per_led();
    let sender = device::rt::Sender::new(ip).map_err(|e| e.to_string())?;
    let token = client.realtime_token()?;
    client.set_mode("rt")?;
    let start = Instant::now();
    let period = Duration::from_secs_f64(1.0 / fps);
    let mut next = start;
    let mut frames = 0;
    let mut worst = Duration::ZERO;
    while start.elapsed().as_secs_f64() < seconds {
        let t = start.elapsed().as_secs_f64();
        let mut frame = vec![0u8; n * bpl];
        for i in 0..n {
            let phase = (i as f64 / 20.0 - t * 2.0).sin() * 0.5 + 0.5;
            let px = &mut frame[i * bpl..(i + 1) * bpl];
            let (r, g, b) = ((phase * 120.0) as u8, 0, ((1.0 - phase) * 120.0) as u8);
            if bpl == 4 {
                px.copy_from_slice(&[0, r, g, b]);
            } else {
                px.copy_from_slice(&[r, g, b]);
            }
        }
        sender
            .send(&token, &frame)
            .map_err(|(_, e)| e.to_string())?;
        frames += 1;
        next += period;
        let now = Instant::now();
        if now > next {
            worst = worst.max(now - next);
            next = now;
        } else {
            std::thread::sleep(next - now);
        }
    }
    println!(
        "sent {frames} frames in {:.2}s ({:.1} fps), worst lateness {worst:?}",
        start.elapsed().as_secs_f64(),
        frames as f64 / start.elapsed().as_secs_f64()
    );
    println!("mode while streaming: {}", client.mode()?);
    let stopped = Instant::now();
    for _ in 0..90 {
        let mode = client.mode()?;
        if mode != "rt" {
            println!("left rt after {:?}: now {mode}", stopped.elapsed());
            break;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if client.mode()? != before {
        client.set_mode(&before)?;
    }
    println!("restored mode: {}", client.mode()?);
    Ok(())
}

/// `glimmer lifx <ip[:port]> [seconds] [fps]`: paints a warm-to-cool white
/// gradient with one moving colour band, to check the CCT mapping. The
/// bulb's zones and power are put back afterwards.
fn lifx(addr: &str, seconds: f64, fps: f64) -> Result<(), String> {
    let mut client = device::lifx::Client::new(addr)?;
    let version = client.version()?;
    println!(
        "LIFX product {} (vendor {}), firmware {:08x}",
        version.product, version.vendor, version.firmware
    );
    let before = client.state()?;
    let before_zones = client.zones().ok();
    println!(
        "before: {}, HSBK {}/{}/{}/{} K",
        if before.power == 0 { "off" } else { "on" },
        before.color.hue,
        before.color.saturation,
        before.color.brightness,
        before.color.kelvin
    );
    let result = (|| -> Result<(), String> {
        let white = device::lifx::White::default();
        client.power(true)?;
        let start = Instant::now();
        let period = Duration::from_secs_f64(1.0 / fps);
        let mut next = start;
        let mut frames = 0u32;
        let mut printed = false;
        while start.elapsed().as_secs_f64() < seconds {
            let t = start.elapsed().as_secs_f64();
            let band = ((t * 2.0) as i64).rem_euclid(5) as usize;
            let mut zones = Vec::with_capacity(26);
            // The top cap stays candle-warm.
            zones.push(device::lifx::Hsbk::from_rgb(
                color::kelvin_to_rgb(1800.0),
                1.0,
                Some(white),
            ));
            for row in 0..5 {
                for col in 0..5 {
                    let kelvin = 1800.0 + row as f32 / 4.0 * 5200.0;
                    let rgb = if col == band {
                        color::hsv_to_rgb(((t * 40.0) % 360.0) as f32 / 360.0, 1.0, 1.0)
                    } else {
                        color::kelvin_to_rgb(kelvin)
                    };
                    zones.push(device::lifx::Hsbk::from_rgb(rgb, 1.0, Some(white)));
                }
            }
            if !printed {
                println!("frame: {}", describe_zones(&zones));
                printed = true;
            }
            client.set64(&device::lifx::candle_slots(&zones), 0)?;
            frames += 1;
            next += period;
            let now = Instant::now();
            if now < next {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
        println!(
            "sent {frames} frames in {:.2}s ({:.1} fps)",
            start.elapsed().as_secs_f64(),
            frames as f64 / start.elapsed().as_secs_f64()
        );
        Ok(())
    })();

    // What the bulb actually stored, before putting its own look back.
    std::thread::sleep(Duration::from_millis(200));
    if let Ok(slots) = client.zones() {
        let zones: Vec<device::lifx::Hsbk> = std::iter::once(slots[0])
            .chain(slots[5..30].iter().copied())
            .collect();
        println!("read back: {}", describe_zones(&zones));
    }
    match before_zones {
        Some(slots) => client.set64(&slots, 0)?,
        None => client.set_color(before.color, 0)?,
    }
    client.power(before.power != 0)?;
    std::thread::sleep(Duration::from_millis(200));
    let after = client.state()?;
    println!(
        "after: {}, HSBK {}/{}/{}/{} K",
        if after.power == 0 { "off" } else { "on" },
        after.color.hue,
        after.color.saturation,
        after.color.brightness,
        after.color.kelvin
    );
    println!(
        "restored{}",
        if before.power == 0 {
            " and switched off"
        } else {
            ""
        }
    );
    result
}

/// How many of a bulb's 26 Candle zones use the white LEDs, and over what
/// temperature range.
fn describe_zones(zones: &[device::lifx::Hsbk]) -> String {
    let mut white = 0;
    let mut colour = 0;
    let mut black = 0;
    let mut lo = u16::MAX;
    let mut hi = 0;
    for zone in zones {
        if zone.brightness == 0 {
            black += 1;
        } else if zone.saturation == 0 {
            white += 1;
            lo = lo.min(zone.kelvin);
            hi = hi.max(zone.kelvin);
        } else {
            colour += 1;
        }
    }
    let range = if white == 0 {
        "no whites".to_string()
    } else {
        format!("{lo}-{hi} K")
    };
    let n = zones.len();
    format!("{white}/{n} white ({range}), {colour}/{n} colour, {black}/{n} black")
}

/// `glimmer onboard <ssid> <password> [device-ip]`: put a freshly-reset Twinkly
/// onto your WiFi *without the Twinkly app*.
///
/// The device must be in AP mode — reset it, and connect your machine to its
/// `Twinkly_xxxx` access point (password `Twinkly2019`); in AP mode the device
/// sits at the static IP 192.168.4.1. Glimmer reads its MAC + firmware,
/// RC4-encrypts your credentials the way the official app does, and hands them
/// to the device. It then joins your network, gets a DHCP address, and shows up
/// in discovery — no app, no account, no Bluetooth.
fn onboard(args: &[String]) -> Result<(), String> {
    let ssid = args
        .get(2)
        .ok_or("usage: glimmer onboard <ssid> <password> [device-ip]")?;
    let password = args
        .get(3)
        .ok_or("usage: glimmer onboard <ssid> <password> [device-ip]")?;
    // Default to the AP-mode static IP; pass another to reach a device you've
    // reached some other way (e.g. a wired Plus controller).
    let ip = args
        .get(4)
        .cloned()
        .unwrap_or_else(|| "192.168.4.1".to_string());

    println!("[onboard] connecting to {ip} (AP mode)…");
    let client = device::Client::new(&ip);
    let gestalt = client.gestalt()?;
    println!(
        "[onboard] device {} {} fw {}",
        gestalt
            .product_code
            .clone()
            .unwrap_or_else(|| "unknown".into()),
        ip,
        client.firmware().unwrap_or_default(),
    );
    client.onboard(ssid, password)?;
    println!("[onboard] credentials sent — the device is joining {ssid}…");
    println!("[onboard] waiting for it to appear on the network (press Ctrl-C to stop)…");

    // After joining, the device leaves 192.168.4.1 and gets a DHCP address on
    // your network. Poll discovery and report anything new.
    let mut known: Vec<String> = device::discover_default()
        .unwrap_or_default()
        .into_iter()
        .filter(|d| !d.ip.starts_with("127.") && !d.ip.starts_with("192.168.4."))
        .map(|d| d.ip)
        .collect();
    loop {
        std::thread::sleep(Duration::from_secs(3));
        let devs = match device::discover_default() {
            Ok(d) => d,
            Err(e) => {
                eprintln!("[onboard] discovery: {e}");
                continue;
            }
        };
        for d in &devs {
            if d.ip.starts_with("127.") || d.ip.starts_with("192.168.4.") {
                continue;
            }
            if !known.iter().any(|k| k == &d.ip) {
                let label = match d.product.as_deref() {
                    Some(p) if !p.is_empty() => p,
                    _ => &d.name,
                };
                println!(
                    "[onboard] online: {} {} → {}",
                    label,
                    d.leds.map(|n| format!("{n} LEDs")).unwrap_or_default(),
                    d.ip,
                );
                known.push(d.ip.clone());
            }
        }
    }
}

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "glimmer=info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("preview") {
        let mut args = args.clone();
        let look = match args.iter().position(|a| a == "--look") {
            Some(i) if i + 1 < args.len() => {
                let name = args.remove(i + 1);
                args.remove(i);
                Some(name)
            }
            _ => None,
        };
        let (Some(script), Some(out)) = (args.get(2), args.get(3)) else {
            return Err(
                "usage: glimmer preview <script.js> <out.png> [seconds] [frames] [--look <name>]"
                    .into(),
            );
        };
        let seconds = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(8.0);
        let frames = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(18);
        preview::run(script, out, seconds, frames, look.as_deref())?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("probe") {
        let ip = args
            .get(2)
            .ok_or("usage: glimmer probe <ip> [seconds] [fps]")?;
        let seconds = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(10.0);
        let fps = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(25.0);
        probe(ip, seconds, fps)?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("lifx") {
        let addr = args
            .get(2)
            .ok_or("usage: glimmer lifx <ip[:port]> [seconds] [fps]")?;
        let seconds = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(10.0);
        let fps = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(20.0);
        lifx(addr, seconds, fps)?;
        return Ok(());
    }
    if args.get(1).map(String::as_str) == Some("onboard") {
        onboard(&args)?;
        return Ok(());
    }

    let data = PathBuf::from(env("GLIMMER_DATA_DIR").unwrap_or("data".into()));
    std::fs::create_dir_all(&data)?;
    let path = data.join("glimmer.sqlite3");
    let conn = db::open(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    if args.get(1).map(String::as_str) == Some("--backup") {
        let dest = args.get(2).ok_or("Supply a destination for --backup")?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dest)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        conn.backup("main", dest, None::<fn(rusqlite::backup::Progress)>)?;
        return Ok(());
    }
    db::sync_builtins(&conn)?;
    db::seed_playlists(&conn)?;
    db::repair_layouts(&conn)?;

    let origin = env("GLIMMER_ORIGIN").unwrap_or("http://localhost:3110".into());
    let origin = origin.trim_end_matches('/').to_string();
    if !(origin.starts_with("http://") || origin.starts_with("https://")) {
        return Err("GLIMMER_ORIGIN must be an HTTP(S) origin".into());
    }
    let feedback_hub = env("GLIMMER_FEEDBACK_HUB").map(|h| h.trim_end_matches('/').to_string());
    if let Some(hub) = &feedback_hub
        && (!(hub.starts_with("http://") || hub.starts_with("https://"))
            || hub.contains([' ', ';', '\'', '"']))
    {
        return Err("GLIMMER_FEEDBACK_HUB must be an HTTP(S) origin".into());
    }
    let oidc = oidc::OidcConfig::from_env(&origin)?.map(|config| {
        tracing::info!("sign-in through {}", config.issuer);
        Arc::new(oidc::Oidc::new(config))
    });
    let dev_login = env("GLIMMER_DEV_LOGIN").as_deref() == Some("1");
    if dev_login && oidc.is_some() {
        return Err("GLIMMER_DEV_LOGIN can't be combined with OIDC sign-in".into());
    }
    let tailscale_login = match std::env::var("GLIMMER_TAILSCALE_LOGIN") {
        Ok(login) => {
            let proof = std::env::var("GLIMMER_TAILSCALE_PROXY_TOKEN")
                .map_err(|_| "GLIMMER_TAILSCALE_LOGIN requires GLIMMER_TAILSCALE_PROXY_TOKEN")?;
            Some(web::TailscaleLogin::new(
                login,
                env("GLIMMER_TAILSCALE_NAME"),
                &proof,
            )?)
        }
        Err(std::env::VarError::NotPresent) => {
            if std::env::var_os("GLIMMER_TAILSCALE_PROXY_TOKEN").is_some() {
                return Err(
                    "GLIMMER_TAILSCALE_PROXY_TOKEN requires GLIMMER_TAILSCALE_LOGIN".into(),
                );
            }
            None
        }
        Err(e) => return Err(e.into()),
    };
    if tailscale_login.is_some() {
        if dev_login || oidc.is_some() {
            return Err(
                "GLIMMER_TAILSCALE_LOGIN can't be combined with development or OIDC sign-in".into(),
            );
        }
        if !origin.starts_with("https://") {
            return Err("GLIMMER_TAILSCALE_LOGIN requires an HTTPS GLIMMER_ORIGIN".into());
        }
        tracing::info!("sign-in through private Tailscale Serve");
    }
    if oidc.is_none() && !dev_login && tailscale_login.is_none() {
        tracing::warn!(
            "no sign-in method configured; set GLIMMER_OIDC_*, GLIMMER_TAILSCALE_LOGIN, or GLIMMER_DEV_LOGIN=1 locally"
        );
    }

    let ai = ai::Ai::from_env();
    let images = rusqlite::Connection::open_with_flags(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    images.busy_timeout(std::time::Duration::from_secs(5))?;
    let app = app::App::new(conn, images, ai);
    if let Some(seed) = env("GLIMMER_SEED") {
        let json = if seed.starts_with('[') {
            seed
        } else {
            std::fs::read_to_string(&seed)?
        };
        app.seed(&json)?;
    }
    app.start()?;
    if let Some(config) = mqtt::Config::from_env() {
        mqtt::spawn(app.clone(), config);
    } else {
        tracing::info!("MQTT is off (set GLIMMER_MQTT_HOST)");
    }

    let server = web::server(
        app.clone(),
        origin,
        oidc,
        dev_login,
        tailscale_login,
        feedback_hub.as_deref(),
    );
    let bind = env("GLIMMER_BIND").unwrap_or("127.0.0.1:3111".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("listening on {bind}");
    let static_dir = PathBuf::from(env("GLIMMER_STATIC_DIR").unwrap_or("dist".into()));
    axum::serve(listener, web::router(server, static_dir))
        .with_graceful_shutdown(async {
            let mut term =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("signal handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
        })
        .await?;
    // Stop streaming cleanly; the strings keep their last frame, then return to their own mode.
    tokio::task::spawn_blocking(move || app.engine.shutdown()).await?;
    Ok(())
}
