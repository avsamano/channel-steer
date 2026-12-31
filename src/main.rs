use channel_steer::abandoned::Cleaner;
use channel_steer::config::{Close, Config};
use channel_steer::copies::Finder;
use channel_steer::dispatcharr::Dispatcharr;
use channel_steer::probe::Prober;
use channel_steer::refresh::Refresher;
use channel_steer::steer::Steerer;
use channel_steer::verify::Checker;
use channel_steer::web::{App, router};
use std::io::{Read, Write};
use std::process::ExitCode;
use std::sync::Arc;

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
    let cfg = match Config::from_env() {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if std::env::args().nth(1).as_deref() == Some("health") {
        return if healthy(cfg.port) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    let level = std::env::var("LOG_LEVEL").unwrap_or_default().to_lowercase().replace("warning", "warn");
    log::set_max_level(level.parse().unwrap_or(log::LevelFilter::Info));
    let _ = log::set_logger(&Logger);
    log::info!(
        "mode={:?} confidence={:?} verify={} dispatcharr={}",
        cfg.mode,
        cfg.confidence,
        cfg.verify,
        cfg.internal
    );

    let api = Arc::new(Dispatcharr::new(cfg.clone()));
    let checker = Arc::new(Checker::new(cfg.clone(), api.clone()));
    let steerer = Arc::new(Steerer::new(cfg.clone(), api.clone(), checker.clone()));
    let refresher = Arc::new(Refresher::new(cfg.clone()));
    let finder = Arc::new(Finder::load(&cfg));
    let prober = Arc::new(Prober::new(cfg.clone(), api.clone(), checker.clone()));
    let cleaner = Arc::new(Cleaner::new(cfg.clone(), api.clone()));
    tokio::spawn(self_check(api.clone(), cfg.clone(), cleaner.clone()));
    if cfg.verify {
        tokio::spawn(checker.run());
    }

    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await {
        Ok(l) => l,
        Err(e) => {
            log::error!("couldn't open port {}: {e}", cfg.port);
            return ExitCode::FAILURE;
        }
    };
    let schedule = channel_steer::events::Schedule::load(&cfg);
    let locals = channel_steer::locals::Lookup::load(&cfg);
    let order = channel_steer::order::Order::load(&cfg);
    let app = Arc::new(App {
        cfg,
        api,
        steerer,
        scanning: Default::default(),
        repaired: Default::default(),
        schedule,
        order,
        locals,
        cleaner: cleaner.clone(),
        prober: prober.clone(),
        refresher: refresher.clone(),
        finder: finder.clone(),
    });
    tokio::spawn(app.finder.clone().run(app.clone()));
    tokio::spawn(refresher.run(app.clone()));
    tokio::spawn(cleaner.run(app.clone()));
    tokio::spawn(prober.run(app.clone()));
    let app = router(app);
    let stop = async {
        let mut term =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal handler");
        tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
    };
    tokio::select! {
        r = async { axum::serve(listener, app).await } => if let Err(e) = r { log::error!("server stopped: {e}") },
        _ = stop => log::info!("stopping"),
    }
    ExitCode::SUCCESS
}

/// Say at startup whether Dispatcharr's address and key work.
async fn self_check(api: Arc<Dispatcharr>, cfg: Arc<Config>, cleaner: Arc<Cleaner>) {
    let report = |what: &str, r: Result<String, String>| match r {
        Ok(note) => log::info!("check: {what} ok{note}"),
        Err(e) => log::error!("check: {what} FAILED: {e}"),
    };
    let lineup = api.lineup(None).await;
    let first = lineup.as_ref().ok().and_then(|l| l.first().cloned());
    report("lineup", lineup.map(|l| format!(" ({} channels)", l.len())));
    report("active streams", api.playing().await.map(|_| String::new()));
    if let Some(first) = first {
        report("guide", api.listings(&[first]).await.map(|_| String::new()));
    }
    if cfg.close_abandoned != Close::Off || cfg.refresh_guide {
        report("Jellyfin", cleaner.check().await);
    }
}
