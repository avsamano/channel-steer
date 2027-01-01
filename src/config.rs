//! Settings from environment variables.

use crate::events::UHD;
use crate::listing::norm;
use crate::locals::SITE;
use crate::matcher::Rules;
use crate::order::KEPT_FROM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Log,
    Steer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confidence {
    Certain,
    Likely,
}

/// What to do with streams nobody is watching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    Off,
    Log,
    Close,
}

#[derive(Clone, Debug)]
pub struct Config {
    /// Address this service uses for Dispatcharr.
    pub internal: String,
    /// Address Jellyfin uses for Dispatcharr.
    pub public: String,
    pub api_key: String,
    pub mode: Mode,
    pub confidence: Confidence,
    pub lineup_path: String,
    pub never: Vec<String>,
    pub tolerance_min: i64,
    pub separate_4k: bool,
    pub override_secs: u64,
    pub lookup_secs: f64,
    pub port: u16,
    pub data_dir: String,
    pub verify: bool,
    pub verify_secs: u64,
    pub verify_gap_secs: u64,
    pub keep_free: i64,
    pub provider_streams: Option<i64>,
    /// How many event channels to add. Zero turns them off.
    pub event_channels: usize,
    /// More of them, for games in 4K.
    pub uhd_event_channels: usize,
    pub event_first_number: String,
    pub favorite_teams: Vec<String>,
    /// Put channels in sections, each with a number of its own.
    pub channel_order: bool,
    /// Numbers the viewer chose, with the channels' names in `norm` form.
    pub channel_numbers: Vec<(u32, String)>,
    /// Blank, or the five digits that say which local stations are the viewer's.
    pub local_zip: String,
    /// Where to look them up. Only the tests change it.
    pub local_site: String,
    /// Leave out dividers, and game channels waiting for a game.
    pub hide_empty: bool,
    /// Leave out stations from other cities, once `local_zip` says which ones are the viewer's.
    pub hide_other_locals: bool,
    /// Put a program in Jellyfin's rows once, not once for each channel showing it.
    pub list_once: bool,
    /// Keep paid programming, other languages, and channels that don't work out of those rows.
    pub tidy_rows: bool,
    /// Keep a record of how streams play, for finding problems.
    pub record_playback: bool,
    pub close_abandoned: Close,
    /// Seconds a channel has to start playing once its video arrives.
    pub abandoned_secs: u64,
    pub jellyfin_url: String,
    pub jellyfin_key: String,
    /// Have Jellyfin refresh its guide when something changed.
    pub refresh_guide: bool,
    /// Try channels with streams nobody is using.
    pub check_channels: bool,
    /// Channel groups with the best versions, best first, in `norm` form.
    pub preferred_groups: Vec<String>,
    /// List copies of a channel once.
    pub combine_copies: bool,
    /// Parts of channel names never to combine.
    pub keep_apart: Vec<String>,
    /// Leave out channels that have failed for days.
    pub hide_dead: bool,
    /// Streams those checks always leave alone.
    pub check_keep_free: i64,
}

impl Config {
    /// True if Jellyfin gets a different lineup than Dispatcharr's.
    pub fn changes_lineup(&self) -> bool {
        self.channel_order || self.hide_empty || self.combine_copies || self.hide_dead
    }

    pub fn from_env() -> Result<Self, String> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Blank counts as unset, since Docker apps often pass empty variables.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let text = |name: &str, default: &str| {
            get(name).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
        };
        fn number<T: std::str::FromStr>(name: &str, value: String) -> Result<T, String> {
            value.parse().map_err(|_| format!("{name} must be a number, not '{value}'"))
        }
        let yes = |name: &str, default: &str| {
            matches!(text(name, default).to_lowercase().as_str(), "1" | "true" | "yes" | "on")
        };

        let internal = text("DISPATCHARR_URL", "").trim_end_matches('/').to_string();
        if internal.is_empty() {
            return Err("DISPATCHARR_URL isn't set. Use Dispatcharr's address, like http://my-server:9191".into());
        }
        if !internal.starts_with("http://") && !internal.starts_with("https://") {
            return Err("DISPATCHARR_URL must start with http:// or https://".into());
        }
        let mode = match text("MODE", "log").to_lowercase().as_str() {
            "log" => Mode::Log,
            "steer" => Mode::Steer,
            _ => return Err("MODE must be 'log' or 'steer'".into()),
        };
        let confidence = match text("CONFIDENCE", "certain").to_lowercase().as_str() {
            "certain" => Confidence::Certain,
            "likely" => Confidence::Likely,
            _ => return Err("CONFIDENCE must be 'certain' or 'likely'".into()),
        };
        let close_abandoned = match text("CLOSE_ABANDONED", "off").to_lowercase().as_str() {
            "off" | "false" => Close::Off,
            "log" => Close::Log,
            "close" => Close::Close,
            _ => return Err("CLOSE_ABANDONED must be 'off', 'log', or 'close'".into()),
        };
        let jellyfin_url = text("JELLYFIN_URL", "").trim_end_matches('/').to_string();
        let jellyfin_key = text("JELLYFIN_API_KEY", "");
        let refresh_guide = yes("REFRESH_GUIDE", "false");
        if close_abandoned != Close::Off || refresh_guide {
            let what = if refresh_guide { "REFRESH_GUIDE" } else { "CLOSE_ABANDONED" };
            if !jellyfin_url.starts_with("http://") && !jellyfin_url.starts_with("https://") {
                return Err(format!("{what} needs JELLYFIN_URL, like http://my-server:8096"));
            }
            if jellyfin_key.is_empty() {
                return Err(format!("{what} needs JELLYFIN_API_KEY, from Jellyfin's dashboard"));
            }
        }
        let streams = text("PROVIDER_STREAMS", "");
        let list = |name: &str| text(name, "").split(',').map(norm).filter(|n| !n.is_empty()).collect::<Vec<_>>();
        let event_first_number = text("EVENT_FIRST_NUMBER", "0.01");
        if event_first_number.starts_with('-') || event_first_number.parse::<f64>().is_err() {
            return Err(format!("EVENT_FIRST_NUMBER must be a number, not '{event_first_number}'"));
        }
        let mut channel_numbers: Vec<(u32, String)> = vec![];
        for pair in text("CHANNEL_NUMBERS", "").split(',').filter(|p| !p.trim().is_empty()) {
            let bad = || {
                format!(
                    "CHANNEL_NUMBERS must look like 8=FOX (My City),25=PBS, with numbers from 1 to 999. It has '{}'",
                    pair.trim()
                )
            };
            let (number, name) = pair.split_once('=').ok_or_else(bad)?;
            let number: u32 = number.trim().parse().ok().filter(|n| (1..KEPT_FROM).contains(n)).ok_or_else(bad)?;
            if channel_numbers.iter().any(|(n, _)| *n == number) {
                return Err(format!("CHANNEL_NUMBERS has {number} twice"));
            }
            channel_numbers.push((number, norm(name)));
        }
        // The last four digits of a longer one don't matter here.
        let local_zip = text("LOCAL_ZIP", "").split('-').next().unwrap_or("").trim().to_string();
        if !local_zip.is_empty() && (local_zip.len() != 5 || !local_zip.bytes().all(|b| b.is_ascii_digit())) {
            return Err("LOCAL_ZIP must be a five-digit US ZIP code".into());
        }
        Ok(Self {
            public: text("DISPATCHARR_PUBLIC_URL", &internal).trim_end_matches('/').to_string(),
            internal,
            api_key: text("DISPATCHARR_API_KEY", ""),
            mode,
            confidence,
            lineup_path: format!("/{}", text("LINEUP_PATH", "/hdhr/lineup.json").trim_start_matches('/')),
            never: list("NEVER_STEER"),
            event_channels: number::<usize>("EVENT_CHANNELS", text("EVENT_CHANNELS", "0"))?.min(50),
            uhd_event_channels: number::<usize>("UHD_EVENT_CHANNELS", text("UHD_EVENT_CHANNELS", "0"))?.min(20),
            event_first_number,
            favorite_teams: list("FAVORITE_TEAMS"),
            channel_order: yes("CHANNEL_ORDER", "false"),
            channel_numbers,
            local_zip,
            local_site: text("LOCAL_SITE", SITE),
            hide_empty: yes("HIDE_EMPTY", "false"),
            hide_other_locals: yes("HIDE_OTHER_LOCALS", "false"),
            tidy_rows: yes("TIDY_ROWS", "true"),
            list_once: yes("LIST_PROGRAMS_ONCE", "false"),
            close_abandoned,
            abandoned_secs: number::<u64>("ABANDONED_SECONDS", text("ABANDONED_SECONDS", "20"))?.clamp(10, 600),
            jellyfin_url,
            jellyfin_key,
            refresh_guide,
            check_channels: yes("CHECK_CHANNELS", "false"),
            preferred_groups: text("PREFERRED_GROUPS", "").split(',').map(norm).filter(|g| !g.is_empty()).collect(),
            combine_copies: yes("COMBINE_COPIES", "false"),
            keep_apart: list("KEEP_APART"),
            hide_dead: yes("HIDE_DEAD", "false"),
            record_playback: yes("RECORD_PLAYBACK", "true"),
            check_keep_free: number::<i64>("CHECK_KEEP_FREE", text("CHECK_KEEP_FREE", "1"))?.max(1),
            tolerance_min: number("START_TOLERANCE_MINUTES", text("START_TOLERANCE_MINUTES", "75"))?,
            separate_4k: yes("SEPARATE_4K", "true"),
            override_secs: number("OVERRIDE_SECONDS", text("OVERRIDE_SECONDS", "120"))?,
            lookup_secs: number::<f64>("LOOKUP_TIMEOUT", text("LOOKUP_TIMEOUT", "4"))?.clamp(0.5, 30.0),
            port: number("PORT", text("PORT", "9292"))?,
            data_dir: text("DATA_DIR", "/data"),
            verify: yes("VERIFY", "false"),
            verify_secs: number::<u64>("VERIFY_SECONDS", text("VERIFY_SECONDS", "45"))?.clamp(20, 120),
            verify_gap_secs: number("VERIFY_GAP_SECONDS", text("VERIFY_GAP_SECONDS", "240"))?,
            keep_free: number("VERIFY_KEEP_FREE", text("VERIFY_KEEP_FREE", "1"))?,
            provider_streams: if streams.is_empty() { None } else { Some(number("PROVIDER_STREAMS", streams)?) },
        })
    }

    pub fn has_events(&self) -> bool {
        self.event_channels > 0 || self.uhd_event_channels > 0
    }

    /// Every event channel, with the 4K ones last.
    pub fn event_slots(&self) -> impl Iterator<Item = usize> + use<> {
        (0..self.event_channels).chain(UHD..UHD + self.uhd_event_channels)
    }

    /// Counts up from the first number in its last decimal place: 0.01, 0.02, or 1, 2.
    /// The ones for 4K come right after the others.
    pub fn event_number(&self, slot: usize) -> String {
        let slot = if slot >= UHD { slot - UHD + self.event_channels } else { slot };
        let places = self.event_first_number.split_once('.').map_or(0, |(_, d)| d.len());
        let scale = 10f64.powi(places as i32);
        let first: f64 = self.event_first_number.parse().unwrap_or(0.01);
        format!("{:.places$}", ((first * scale).round() + slot as f64) / scale)
    }

    pub fn rules(&self) -> Rules {
        Rules { tolerance_min: self.tolerance_min, separate_4k: self.separate_4k }
    }

    pub fn never_steer(&self, channel: &str) -> bool {
        let name = norm(channel);
        self.never.iter().any(|n| name.contains(n.as_str()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(vars: &[(&str, &str)]) -> Result<Config, String> {
        Config::from_lookup(|n| vars.iter().find(|(k, _)| *k == n).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn address_is_required() {
        assert!(load(&[("DISPATCHARR_URL", " ")]).unwrap_err().contains("DISPATCHARR_URL isn't set"));
        assert!(load(&[("DISPATCHARR_URL", "tv:9191")]).is_err());
    }

    #[test]
    fn blank_values_use_defaults() {
        let c = load(&[("DISPATCHARR_URL", "http://tv:9191/"), ("MODE", ""), ("NEVER_STEER", ""), ("LINEUP_PATH", "")])
            .unwrap();
        assert_eq!(
            (c.public.as_str(), c.mode, c.lineup_path.as_str()),
            ("http://tv:9191", Mode::Log, "/hdhr/lineup.json")
        );
        assert!(c.never.is_empty() && !c.verify && c.confidence == Confidence::Certain);
    }

    #[test]
    fn bad_values_are_explained() {
        let e = load(&[("DISPATCHARR_URL", "http://tv"), ("PORT", "abc")]).unwrap_err();
        assert_eq!(e, "PORT must be a number, not 'abc'");
        assert!(load(&[("DISPATCHARR_URL", "http://tv"), ("MODE", "on")]).is_err());
        for (zip, want) in [("", Some("")), ("12345", Some("12345")), ("12345-6789", Some("12345")), ("1234", None)] {
            let got = load(&[("DISPATCHARR_URL", "http://tv"), ("LOCAL_ZIP", zip)]).ok().map(|c| c.local_zip);
            assert_eq!(got.as_deref(), want);
        }
        let e = load(&[("DISPATCHARR_URL", "http://tv"), ("CLOSE_ABANDONED", "log")]).unwrap_err();
        assert!(e.contains("needs JELLYFIN_URL"), "{e}");
        for bad in ["FOX", "0=FOX", "1000=FOX", "8=FOX,8=CBS"] {
            let e = load(&[("DISPATCHARR_URL", "http://tv"), ("CHANNEL_NUMBERS", bad)]).unwrap_err();
            assert!(e.starts_with("CHANNEL_NUMBERS"), "{e}");
        }
    }
}
