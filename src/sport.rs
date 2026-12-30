//! Works out what sport or league a game is, since many guides only give the teams.

use crate::listing::norm;
use regex::Regex;
use std::sync::LazyLock;

/// A short name to put before the teams, and a symbol that's quick to spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sport {
    pub name: &'static str,
    pub symbol: &'static str,
}

/// Words, short name, and symbol. The first match wins, so narrower ones come first.
const LEAGUES: &[(&str, &str, &str)] = &[
    ("wnba", "WNBA", "🏀"),
    ("wnbl", "WNBL", "🏀"),
    ("g league", "G League", "🏀"),
    ("nbl", "NBL", "🏀"),
    ("euroleague", "EuroLeague", "🏀"),
    ("pwhl", "PWHL", "🏒"),
    ("ahl", "AHL", "🏒"),
    ("echl", "ECHL", "🏒"),
    ("ushl", "USHL", "🏒"),
    ("ohl", "OHL", "🏒"),
    ("whl", "WHL", "🏒"),
    ("iihf|world juniors|world junior championship", "World Juniors", "🏒"),
    ("spengler cup", "Spengler Cup", "🏒"),
    ("nwsl", "NWSL", "⚽"),
    ("mls|major league soccer", "MLS", "⚽"),
    ("masl", "MASL", "⚽"),
    ("champions league", "Champions League", "⚽"),
    ("europa league", "Europa League", "⚽"),
    ("saudi (?:pro )?league", "Saudi League", "⚽"),
    ("scottish premiership|spfl", "Scottish Premiership", "⚽"),
    ("(?:english )?premier league", "Premier League", "⚽"),
    ("efl|carabao cup", "EFL", "⚽"),
    ("fa cup", "FA Cup", "⚽"),
    ("la liga|laliga", "La Liga", "⚽"),
    ("serie a", "Serie A", "⚽"),
    ("bundesliga", "Bundesliga", "⚽"),
    ("ligue 1", "Ligue 1", "⚽"),
    ("liga mx", "Liga MX", "⚽"),
    ("a league", "A-League", "⚽"),
    ("cfl", "CFL", "🏈"),
    ("ufl", "UFL", "🏈"),
    ("ufc", "UFC", "🥊"),
    ("pfl", "PFL", "🥊"),
    ("bellator", "Bellator", "🥊"),
    ("wwe", "WWE", "🤼"),
    ("aew", "AEW", "🤼"),
    ("tna", "TNA", "🤼"),
    ("nascar", "NASCAR", "🏁"),
    ("formula 1|f1", "Formula 1", "🏁"),
    ("indycar", "IndyCar", "🏁"),
    ("motogp", "MotoGP", "🏁"),
    ("supercross", "Supercross", "🏁"),
    ("lpga", "LPGA", "⛳"),
    ("pga", "PGA", "⛳"),
    ("liv golf", "LIV Golf", "⛳"),
    ("atp", "ATP", "🎾"),
    ("wta", "WTA", "🎾"),
    ("big bash", "Big Bash", "🏏"),
    ("nrl", "NRL", "🏉"),
    ("six nations", "Six Nations", "🏉"),
];
const SPORTS: &[(&str, &str, &str)] = &[
    ("basketball", "Basketball", "🏀"),
    ("ice hockey|hockey", "Hockey", "🏒"),
    ("softball", "Softball", "🥎"),
    ("baseball", "Baseball", "⚾"),
    ("soccer|futbol", "Soccer", "⚽"),
    ("american football|football", "Football", "🏈"),
    ("volleyball", "Volleyball", "🏐"),
    ("cricket", "Cricket", "🏏"),
    ("rugby", "Rugby", "🏉"),
    ("lacrosse", "Lacrosse", "🥍"),
    ("tennis", "Tennis", "🎾"),
    ("golf", "Golf", "⛳"),
    ("boxing", "Boxing", "🥊"),
    ("mma|mixed martial arts|kickboxing", "MMA", "🥊"),
    ("wrestling", "Wrestling", "🤼"),
    ("horse racing", "Horse Racing", "🏇"),
    ("auto racing|motorsports?|grand prix", "Racing", "🏁"),
    ("darts", "Darts", "🎯"),
];
/// The leagues whose teams are in the built-in list.
const PRO: &[(&str, &str, &str)] =
    &[("nfl", "NFL", "🏈"), ("nba", "NBA", "🏀"), ("nhl", "NHL", "🏒"), ("mlb", "MLB", "⚾")];
/// A college game in one of the sports above.
const COLLEGE: &[(&str, &str, &str)] = &[
    ("basketball", "College", "🏀"),
    ("football", "College", "🏈"),
    ("hockey", "College", "🏒"),
    ("softball", "College", "🥎"),
    ("baseball", "College", "⚾"),
    ("soccer", "College", "⚽"),
    ("volleyball", "College", "🏐"),
    ("lacrosse", "College", "🥍"),
    ("wrestling", "College", "🤼"),
];

type Rules = Vec<(Regex, Sport)>;

fn rules(list: &[(&str, &'static str, &'static str)]) -> Rules {
    list.iter()
        .map(|(words, name, symbol)| (Regex::new(&format!(r"\b(?:{words})\b")).unwrap(), Sport { name, symbol }))
        .collect()
}

/// `league` is known from the teams. The texts go from the most trustworthy to the least.
pub fn sport_of(league: Option<&str>, texts: &[String]) -> Option<Sport> {
    static RULES: LazyLock<[Rules; 4]> = LazyLock::new(|| [rules(PRO), rules(LEAGUES), rules(COLLEGE), rules(SPORTS)]);
    static IS_COLLEGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"\b(college|ncaa\w*|cfp|cfb|cbb|big ten|big 12|big east|sec|acc|atlantic 10|mountain west|pac 12|sun belt|missouri valley|coastal athletic|conference usa|ivy league|nonconference|\w+ bowl)\b",
        )
        .unwrap()
    });
    static WOMEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(women|womens|lady)\b").unwrap());
    let [pro, leagues, college, sports] = &*RULES;
    let first = |rules: &Rules, text: &str| rules.iter().find(|(words, _)| words.is_match(text)).map(|(_, s)| *s);
    if let Some(league) = league {
        return first(pro, league);
    }
    let texts: Vec<String> = texts.iter().map(|t| norm(t)).collect();
    let all = texts.join(" ");
    for text in &texts {
        if let Some(found) = first(leagues, text) {
            return Some(found);
        }
        if let Some(found) = first(college, text) {
            if !IS_COLLEGE.is_match(&all) {
                return first(sports, text);
            }
            return Some(if WOMEN.is_match(&all) { Sport { name: "Women's College", ..found } } else { found });
        }
        if let Some(found) = first(sports, text) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_sport() {
        for (league, texts, want) in [
            (Some("nhl"), vec!["Sabres at Panthers"], Some("🏒 NHL")),
            (None, vec!["College Basketball", "Duke at Georgia Tech"], Some("🏀 College")),
            (None, vec!["Live: Women's College Basketball"], Some("🏀 Women's College")),
            (None, vec!["", "🏀 College basketball • Women | ASU 15-0"], Some("🏀 Women's College")),
            (None, vec!["Las Vegas Bowl: USC vs. Ole Miss", "College Football"], Some("🏈 College")),
            (None, vec!["🔴 LIVE: Basketball. NBL"], Some("🏀 NBL")),
            (None, vec!["Saudi League Soccer"], Some("⚽ Saudi League")),
            (None, vec!["", "A Big Ten men's basketball matchup"], Some("🏀 College")),
            (None, vec!["Horse Racing"], Some("🏇 Horse Racing")),
            (None, vec!["PWHL Hockey"], Some("🏒 PWHL")),
            (None, vec!["Harbor vs. Lakeside"], None),
        ] {
            let texts: Vec<String> = texts.into_iter().map(String::from).collect();
            let got = sport_of(league, &texts).map(|s| format!("{} {}", s.symbol, s.name));
            assert_eq!(got.as_deref(), want, "{texts:?}");
        }
    }
}
