//! Names for the teams in the big North American leagues.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

/// Each team is "city|nickname|other names".
const TEAMS: &[(&str, &str)] = &[
    (
        "nfl",
        "arizona|cardinals|ari;atlanta|falcons|atl;baltimore|ravens|bal;buffalo|bills|buf;carolina|panthers|car
chicago|bears|chi;cincinnati|bengals|cin;cleveland|browns|cle;dallas|cowboys|dal;denver|broncos|den;detroit|lions|det
green bay|packers|gb;houston|texans|hou;indianapolis|colts|ind;jacksonville|jaguars|jax;kansas city|chiefs|kc
las vegas|raiders|lv;los angeles|chargers|lac|la;los angeles|rams|lar|la;miami|dolphins|mia;minnesota|vikings|min
new england|patriots|ne;new orleans|saints|no;new york|giants|nyg|ny;new york|jets|nyj|ny;philadelphia|eagles|phi
pittsburgh|steelers|pit;san francisco|49ers|sf;seattle|seahawks|sea;tampa bay|buccaneers|bucs|tb;tennessee|titans|ten
washington|commanders|was|wsh",
    ),
    (
        "nba",
        "atlanta|hawks|atl;boston|celtics|bos;brooklyn|nets|bkn;charlotte|hornets|cha;chicago|bulls|chi;cleveland|cavaliers|cavs|cle
dallas|mavericks|mavs|dal;denver|nuggets|den;detroit|pistons|det;golden state|warriors|gsw|gs;houston|rockets|hou;indiana|pacers|ind
los angeles|clippers|lac|la;los angeles|lakers|lal|la;memphis|grizzlies|mem;miami|heat|mia;milwaukee|bucks|mil
minnesota|timberwolves|wolves|min;new orleans|pelicans|nop|no;new york|knicks|nyk|ny;oklahoma city|thunder|okc;orlando|magic|orl
philadelphia|76ers|sixers|phi;phoenix|suns|phx;portland|trail blazers|blazers|por;sacramento|kings|sac;san antonio|spurs|sas|sa
toronto|raptors|tor;utah|jazz|uta;washington|wizards|was|wsh",
    ),
    (
        "nhl",
        "anaheim|ducks|ana;boston|bruins|bos;buffalo|sabres|buf;calgary|flames|cgy;carolina|hurricanes|canes|car;chicago|blackhawks|chi
colorado|avalanche|avs|col;columbus|blue jackets|cbj;dallas|stars|dal;detroit|red wings|det;edmonton|oilers|edm;florida|panthers|fla
los angeles|kings|lak|la;minnesota|wild|min;montreal|canadiens|habs|mtl;nashville|predators|preds|nsh;new jersey|devils|nj|njd
new york|islanders|nyi|ny;new york|rangers|nyr|ny;ottawa|senators|sens|ott;philadelphia|flyers|phi;pittsburgh|penguins|pens|pit
san jose|sharks|sj|sjs;seattle|kraken|sea;st louis|blues|stl;tampa bay|lightning|tb|tbl;toronto|maple leafs|leafs|tor
utah|mammoth|uta;vancouver|canucks|van;vegas|golden knights|vgk;washington|capitals|caps|was|wsh;winnipeg|jets|wpg",
    ),
    (
        "mlb",
        "arizona|diamondbacks|dbacks|ari|az;atlanta|braves|atl;baltimore|orioles|bal;boston|red sox|bos;chicago|cubs|chc|chi
chicago|white sox|chw|cws|chi;cincinnati|reds|cin;cleveland|guardians|cle;colorado|rockies|col;detroit|tigers|det;houston|astros|hou
kansas city|royals|kc;los angeles|angels|laa|la;los angeles|dodgers|lad|la;miami|marlins|mia;milwaukee|brewers|mil;minnesota|twins|min
new york|mets|nym|ny;new york|yankees|nyy|ny;athletics|athletics|as|ath|oakland;philadelphia|phillies|phi;pittsburgh|pirates|pit
san diego|padres|sd;san francisco|giants|sf;seattle|mariners|sea;st louis|cardinals|stl;tampa bay|rays|tb;texas|rangers|tex
toronto|blue jays|tor;washington|nationals|nats|was|wsh",
    ),
];

/// Everything a name could mean, as "league:city nickname".
pub static INDEX: LazyLock<HashMap<String, BTreeSet<String>>> = LazyLock::new(|| {
    let mut index: HashMap<String, BTreeSet<String>> = HashMap::new();
    for (league, blob) in TEAMS {
        for entry in blob.split([';', '\n']) {
            let names: Vec<&str> = entry.split('|').map(str::trim).collect();
            let full = if names[0] == names[1] { names[0].to_string() } else { format!("{} {}", names[0], names[1]) };
            let team = format!("{league}:{full}");
            let mut all: Vec<String> = names.iter().map(|n| n.to_string()).collect();
            all.push(full);
            for (short, city) in [("la", "los angeles"), ("ny", "new york")] {
                if names[0] == city {
                    all.push(format!("{short} {}", names[1]));
                }
            }
            for name in all {
                index.entry(name).or_default().insert(team.clone());
            }
        }
    }
    index
});

/// Common alternative names for teams outside the table.
pub fn alias(name: &str) -> &str {
    match name {
        "man utd" | "man united" => "manchester united",
        "man city" => "manchester city",
        "spurs" | "tottenham hotspur" => "tottenham",
        "wolves" | "wolverhampton wanderers" => "wolverhampton",
        "newcastle united" => "newcastle",
        "west ham united" => "west ham",
        "leeds united" => "leeds",
        "brighton hove albion" | "brighton and hove albion" => "brighton",
        "nottm forest" => "nottingham forest",
        "psg" | "paris sg" => "paris saint germain",
        "inter" | "internazionale" => "inter milan",
        "atletico" => "atletico madrid",
        "bayern" | "bayern munchen" => "bayern munich",
        "barca" => "barcelona",
        "borussia dortmund" => "dortmund",
        "juve" => "juventus",
        "usa" | "usmnt" => "united states",
        "byu" => "brigham young",
        "etsu" => "east tennessee state",
        "fau" => "florida atlantic",
        "fdu" => "fairleigh dickinson",
        "fgcu" => "florida gulf coast",
        "fiu" => "florida international",
        "liu" => "long island university",
        "mtsu" => "middle tennessee",
        "njit" => "new jersey institute of technology",
        "ole miss" => "mississippi",
        "siue" | "siu edwardsville" => "southern illinois edwardsville",
        "smu" => "southern methodist",
        "tcu" => "texas christian",
        "ucf" => "central florida",
        "uconn" => "connecticut",
        "umass" => "massachusetts",
        "unc" => "north carolina",
        "unlv" => "nevada las vegas",
        "vcu" => "virginia commonwealth",
        _ => name,
    }
}

/// Spells out a school's initials when its nickname follows: "SIU Edwardsville Cougars".
/// Initials that also start another school's name, like "UNC Greensboro", are left out.
pub fn full_school_name(name: &str) -> String {
    const SCHOOLS: &[&str] = &[
        "siu edwardsville",
        "siue",
        "etsu",
        "fau",
        "fdu",
        "fgcu",
        "fiu",
        "liu",
        "mtsu",
        "ole miss",
        "smu",
        "tcu",
        "ucf",
        "uconn",
        "unlv",
        "vcu",
    ];
    for school in SCHOOLS {
        if let Some(nickname) = name.strip_prefix(school).and_then(|rest| rest.strip_prefix(' ')) {
            return format!("{} {nickname}", alias(school));
        }
    }
    name.to_string()
}

/// Whether a name is one of these teams, or could be.
pub fn is_known(name: &str) -> bool {
    let name = crate::listing::norm(name);
    INDEX.contains_key(&name) || named(&name).is_some()
}

/// The teams a name could be about.
pub struct Named {
    pub teams: BTreeSet<String>,
    /// It has a team's whole name, not only a nickname other teams or shows could share.
    pub full: bool,
}

/// Finds teams by nickname in a normalized name. Cities and short forms like "LA" say too little.
pub fn named(text: &str) -> Option<Named> {
    static NICKNAMES: LazyLock<HashMap<String, BTreeSet<String>>> = LazyLock::new(|| {
        let mut out: HashMap<String, BTreeSet<String>> = HashMap::new();
        for (league, blob) in TEAMS {
            for entry in blob.split([';', '\n']) {
                let names: Vec<&str> = entry.split('|').map(str::trim).collect();
                let full =
                    if names[0] == names[1] { names[0].to_string() } else { format!("{} {}", names[0], names[1]) };
                out.entry(names[1].into()).or_default().insert(format!("{league}:{full}"));
            }
        }
        out
    });
    let words: Vec<&str> = text.split(' ').collect();
    let mut found = Named { teams: BTreeSet::new(), full: false };
    for (nickname, teams) in NICKNAMES.iter() {
        let n = nickname.split(' ').count();
        for at in 0..(words.len() + 1).saturating_sub(n) {
            if words[at..at + n].join(" ") != *nickname {
                continue;
            }
            // A city in front settles which one it is.
            let city = |k: usize| at.checked_sub(k).map(|from| format!("{} {nickname}", words[from..at].join(" ")));
            let exact = (1..=3).filter_map(city).find_map(|name| INDEX.get(&name));
            found.full |= exact.is_some();
            found.teams.extend(exact.unwrap_or(teams).iter().cloned());
        }
    }
    (!found.teams.is_empty()).then_some(found)
}
