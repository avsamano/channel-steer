use channel_steer::settings::{Store, fields};
use channel_steer::web::{Host, router};
use std::io::{Read, Write};
use std::process::ExitCode;

struct Logger;

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.target().starts_with("channel_steer") && m.level() <= log::max_level()
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            let line = format!("{} {} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), r.level(), r.args());
            channel_steer::export::note(&line);
            println!("{line}");
        }
    }
    fn flush(&self) {}
}

/// `channel-steer health` is the container's health check.
fn healthy(port: u16) -> bool {
    let ask = || -> std::io::Result<String> {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port))?;
        s.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
        s.write_all(b"GET /healthz HTTP/1.0\r\n\r\n")?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        Ok(out)
    };
    ask().is_ok_and(|r| r.contains(" 200 "))
}

#[tokio::main]
async fn main() -> ExitCode {
    let get = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let port = match get("PORT").unwrap_or_else(|| "9292".into()).parse::<u16>() {
        Ok(p) => p,
        Err(_) => {
            eprintln!("PORT must be a number");
            return ExitCode::FAILURE;
        }
    };
    if std::env::args().nth(1).as_deref() == Some("health") {
        return if healthy(port) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let level = std::env::var("LOG_LEVEL").unwrap_or_default().to_lowercase().replace("warning", "warn");
    log::set_max_level(level.parse().unwrap_or(log::LevelFilter::Info));
    let _ = log::set_logger(&Logger);

    let names = fields().map(|f| f.name).chain(["PORT", "DATA_DIR", "LOCAL_SITE"]);
    let env = names.filter_map(|n| Some((n.to_string(), get(n)?))).collect();
    let data = get("DATA_DIR").unwrap_or_else(|| "/data".into());
    channel_steer::export::keep_log(&data);
    log::info!("channel-steer {} started", env!("CARGO_PKG_VERSION"));
    let store = Store::load(&data, env);
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("couldn't open port {port}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let host = Host::new(store, true);
    if host.app().is_none() {
        log::warn!("nothing runs until that's fixed on the Settings page, on port {port}");
    }
    let app = router(host.clone());
    let stop = async {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    };
    tokio::select! {
        r = async { axum::serve(listener, app).await } => if let Err(e) = r { log::error!("server stopped: {e}") },
        _ = stop => {
            log::info!("stopping");
            if let Some(app) = host.app() {
                let _ = tokio::time::timeout(std::time::Duration::from_secs(2), app.recorder.stop()).await;
            }
        }
    }
    ExitCode::SUCCESS
}
