//! Reads Jellyfin's and Dispatcharr's own logs, and keeps only the lines about live TV.

use crate::dispatcharr::Dispatcharr;
use crate::jellyfin::Jellyfin;
use chrono::{DateTime, Utc};
use regex::Regex;
use std::collections::VecDeque;
use std::sync::LazyLock;

/// Lines of an error's details to keep after it.
const DETAILS: usize = 8;
const LONGEST: usize = 600;
/// A log bigger than this is skipped, since reading it would take too long.
const BIGGEST: u64 = 200_000_000;

/// The newest lines that fit in a limit.
struct Tail {
    lines: VecDeque<String>,
    size: usize,
    most: usize,
}

impl Tail {
    fn new(most: usize) -> Self {
        Self { lines: VecDeque::new(), size: 0, most }
    }

    fn push(&mut self, line: &str) {
        let line: String = line.chars().take(LONGEST).collect();
        self.size += line.len() + 1;
        self.lines.push_back(line);
        while self.size > self.most {
            self.size -= self.lines.pop_front().map_or(self.size, |l| l.len() + 1);
        }
    }

    fn text(self) -> String {
        self.lines.into_iter().map(|l| l + "\n").collect()
    }
}

/// Picks the lines about live TV out of Jellyfin's log.
struct ServerLog {
    since: DateTime<Utc>,
    /// How many more lines belong to the last one kept.
    more: usize,
}

impl ServerLog {
    fn wants(&mut self, line: &str) -> bool {
        static START: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^\[(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d+ [+-]\d\d:\d\d)\] \[(\w+)\] ").unwrap()
        });
        static LIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?i)livetv|live ?stream|streaming channel|channel stream|tuner|hdhomerun|sharedhttp|/proxy/ts/",
            )
            .unwrap()
        });
        static PLAYING: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)ffmpeg|transcod|mediaencod|dynamichls|xmltv|guide").unwrap());
        // What else people watch is none of this program's business.
        static FILES: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\.(mkv|mp4|m4v|avi|mov|wmv|iso|m2ts|webm|flac|mp3|m4a|srt|ass|nfo|jpg|png)\b").unwrap()
        });
        if FILES.is_match(line) {
            self.more = 0;
            return false;
        }
        let Some(found) = START.captures(line) else {
            self.more = self.more.saturating_sub(1);
            return self.more > 0 && !line.trim().is_empty();
        };
        self.more = 0;
        let at = DateTime::parse_from_str(&found[1], "%Y-%m-%d %H:%M:%S%.f %:z");
        if at.is_ok_and(|t| t.to_utc() < self.since) {
            return false;
        }
        let bad = matches!(&found[2], "WRN" | "ERR" | "FTL");
        let keep = LIVE.is_match(line) || bad && PLAYING.is_match(line);
        if keep && bad {
            self.more = DETAILS + 1;
        }
        keep
    }
}

/// What Jellyfin's log says about live TV since then, up to `most` bytes of it.
pub async fn jellyfin(jellyfin: &Jellyfin, since: DateTime<Utc>, most: usize) -> Result<String, String> {
    let mut files = jellyfin.logs().await?;
    files.retain(|(name, at, size)| name.starts_with("log_") && *at >= since && *size <= BIGGEST);
    files.sort_by_key(|(_, at, _)| *at);
    let (mut out, mut log) = (Tail::new(most), ServerLog { since, more: 0 });
    for (name, ..) in &files {
        let each = |line: &str| {
            if log.wants(line) {
                out.push(line);
            }
            true
        };
        jellyfin.read_log(name, each).await?;
    }
    Ok(out.text())
}

/// One playback log, cut down to how it started, how slow it got, and how it ended.
#[derive(Default)]
struct PlaybackLog {
    start: String,
    end: Option<Tail>,
    live: bool,
    speeds: (usize, f32),
}

impl PlaybackLog {
    /// False once it's clear that it isn't live TV.
    fn add(&mut self, line: &str) -> bool {
        static SPEED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"speed=\s*([\d.]+)x").unwrap());
        static LIVE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)LiveTv|LiveStreamFiles|/proxy/ts/stream|"IsInfiniteStream":\s*true"#).unwrap()
        });
        self.live |= LIVE.is_match(line);
        if self.start.len() < 5000 {
            // The command to run it can be very long, and its end says what it converts to.
            self.start.extend(line.chars().take(2000));
            self.start.push('\n');
        } else if !self.live {
            return false;
        } else {
            if let Some(speed) = SPEED.captures(line).and_then(|c| c[1].parse::<f32>().ok()) {
                // It's always slow for the first moments.
                self.speeds.0 += 1;
                if self.speeds.0 > 10 {
                    self.speeds.1 = if self.speeds.0 == 11 { speed } else { self.speeds.1.min(speed) };
                }
            }
            self.end.get_or_insert_with(|| Tail::new(4000)).push(line);
        }
        true
    }

    fn text(self) -> Option<String> {
        let slowest = if self.speeds.0 > 10 { format!("slowest speed: {}x\n", self.speeds.1) } else { String::new() };
        let end = self.end.map_or(String::new(), |t| format!("[...]\n{}", t.text()));
        self.live.then(|| slowest + &self.start + &end)
    }
}

/// Jellyfin's newest logs of converting live TV, by name.
pub async fn playback(jellyfin: &Jellyfin, since: DateTime<Utc>, most: usize) -> Result<Vec<(String, String)>, String> {
    let mut files = jellyfin.logs().await?;
    files.retain(|(name, at, size)| name.starts_with("FFmpeg.") && *at >= since && *size <= BIGGEST);
    files.sort_by_key(|(_, at, _)| std::cmp::Reverse(*at));
    let mut out = vec![];
    // Movies have these too, so it takes looking at more of them.
    for (name, ..) in files.iter().take(most * 5) {
        let mut log = PlaybackLog::default();
        jellyfin.read_log(name, |line| log.add(line)).await?;
        if let Some(text) = log.text() {
            out.push((name.clone(), text));
            if out.len() >= most {
                break;
            }
        }
    }
    Ok(out)
}

/// Warnings and errors from Dispatcharr's newest log.
pub async fn dispatcharr(api: &Dispatcharr, most: usize) -> Result<String, String> {
    static BAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(WARNING|ERROR|CRITICAL)\b").unwrap());
    let mut out = Tail::new(most);
    for line in api.log().await?.lines().filter(|l| BAD.is_match(l)) {
        out.push(line);
    }
    Ok(out.text())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_live_tv_is_kept() {
        let since = "2027-01-02T01:00:00Z".parse().unwrap();
        let mut log = ServerLog { since, more: 0 };
        let at = "[2027-01-01 20:15:03.123 -05:00]";
        let lines = [
            (false, "[2027-01-01 19:59:00.000 -05:00] [ERR] [5] Jellyfin.LiveTv.LiveTvManager: Old".to_string()),
            (true, format!("{at} [INF] [5] Jellyfin.LiveTv.LiveTvManager: Live stream opened after 312ms")),
            (false, format!("{at} [INF] [5] Emby.Server.Implementations.Session: Playback started for Pat")),
            (false, format!("{at} [ERR] [5] MediaEncoder: ffmpeg failed for /movies/Harbor Lights.mkv")),
            (false, "   at Something.About(The Movie)".into()),
            (true, format!("{at} [ERR] [5] MediaBrowser.MediaEncoding.TranscodeManager: FFmpeg exited with code 1")),
            (true, "   at System.Net.Http".into()),
            (false, format!("{at} [WRN] [5] Jellyfin.Api: Slow HTTP response")),
            (false, "   at Somewhere.Else".into()),
        ];
        for (want, line) in lines {
            assert_eq!(log.wants(&line), want, "{line}");
        }
    }

    #[test]
    fn playback_logs_are_cut_down() {
        let mut log = PlaybackLog::default();
        assert!(log.add(r#"{"Path":"http://tv/proxy/ts/stream/1","IsInfiniteStream":true}"#));
        for i in 0..20_000 {
            let speed = if i == 9000 { 0.62 } else { 1.01 };
            log.add(&format!("frame={i} fps= 60 q=20.0 size=1kB time=00:00:01 bitrate=1kbits/s speed={speed}x"));
        }
        let text = log.text().unwrap();
        assert!(text.starts_with("slowest speed: 0.62x") && text.len() < 12_000, "{}", text.len());
        assert!(text.contains("frame=19999") && text.contains("proxy/ts"));
        // A movie's is dropped as soon as that's clear.
        let mut movie = PlaybackLog::default();
        let read =
            (0..1000).take_while(|i| movie.add(&format!("line {i} about /movies/x with some more words"))).count();
        assert!(read < 200 && movie.text().is_none());
    }

    #[test]
    fn the_newest_lines_win() {
        let mut t = Tail::new(100);
        (0..50).for_each(|i| t.push(&format!("line number {i}")));
        let text = t.text();
        assert!(text.len() <= 100 && text.ends_with("line number 49\n"));
    }
}
