//! Which time zone a station is in, going by the city or state in its name.
//!
//! Networks air most shows by the local clock, so a station from another zone runs early or late.

use crate::listing::norm;
use std::collections::HashMap;
use std::sync::LazyLock;

/// Hours behind Eastern time, and the TV cities and states there. A state with two zones is under
/// the one most of its people are in, and its other cities are listed by name.
const ZONES: &[(i8, &str, &str)] = &[
    (
        0,
        "CT DC DE FL GA IN KY MA MD ME MI NC NH NJ NY OH PA RI SC VA VT WV",
        "albany|akron|alpena|asheville|atlanta|augusta|baltimore|bangor|binghamton|bluefield|boston|buffalo|burlington|\
         charleston|charlotte|charlottesville|chattanooga|cincinnati|clarksburg|cleveland|columbia sc|columbus|dayton|\
         daytona beach|detroit|elmira|erie|flint|florence|fort myers|ft myers|fort wayne|gainesville|grand rapids|greensboro|\
         greenville|harrisburg|harrisonburg|hartford|indianapolis|jacksonville|johnstown|kalamazoo|knoxville|lancaster|\
         lansing|lexington|lima|louisville|macon|manchester|marquette|miami|myrtle beach|new haven|new york|new york city|\
         norfolk|orlando|parkersburg|philadelphia|pittsburgh|plattsburgh|presque isle|providence|raleigh|richmond|roanoke|\
         saginaw|salisbury|savannah|scranton|south bend|south florida|st petersburg|steubenville|syracuse|tallahassee|tampa|\
         terre haute|toledo|traverse city|tri cities|utica|washington|washington dc|watertown|west palm beach|wheeling|\
         wilkes barre|wilmington|winston salem|worcester|youngstown|zanesville",
    ),
    (
        1,
        "AL AR IA IL KS LA MN MO MS ND NE OK SD TN TX WI",
        "abilene|alexandria|amarillo|austin|baton rouge|beaumont|biloxi|birmingham|bismarck|bowling green|brownsville|\
         cedar rapids|champaign|chicago|columbia mo|corpus christi|dallas|davenport|decatur|des moines|dothan|duluth|\
         eau claire|evansville|fargo|fort smith|ft smith|fort worth|green bay|greenwood|gulfport|harlingen|hattiesburg|houston|\
         huntsville|jackson|jonesboro|joplin|kansas city|la crosse|lafayette|lake charles|laredo|lincoln|little rock|lubbock|\
         madison|mankato|memphis|meridian|midland|milwaukee|minneapolis|minot|mobile|monroe|montgomery|nashville|new orleans|\
         odessa|oklahoma city|omaha|ottumwa|paducah|panama city|pensacola|peoria|quincy|rockford|san angelo|san antonio|selma|\
         sherman|shreveport|sioux city|sioux falls|st joseph|st louis|st paul|topeka|tulsa|tupelo|tuscaloosa|tyler|victoria|waco|\
         wausau|wichita|wichita falls",
    ),
    (
        2,
        "AZ CO ID MT NM UT WY",
        "albuquerque|billings|boise|bozeman|butte|casper|cheyenne|colorado springs|denver|el paso|flagstaff|glendive|\
         grand junction|great falls|helena|idaho falls|missoula|phoenix|pocatello|pueblo|rapid city|salt lake city|santa fe|\
         tucson|twin falls",
    ),
    (
        3,
        "CA NV OR WA",
        "bakersfield|bend|chico|eugene|eureka|fresno|las vegas|los angeles|medford|monterey|oakland|palm springs|redding|reno|\
         sacramento|salinas|san diego|san francisco|san jose|santa barbara|santa maria|seattle|spokane|stockton|tacoma|\
         yakima|yuma",
    ),
    (4, "AK", "anchorage|fairbanks|juneau"),
    (5, "HI", "honolulu|hilo|maui"),
];
/// Full names people use in place of a city. "Washington" and "New York" are cities above.
const STATES: &[(i8, &str)] = &[
    (0, "connecticut|delaware|maine|massachusetts|michigan|ohio|pennsylvania|vermont"),
    (
        1,
        "alabama|arkansas|illinois|iowa|kansas|louisiana|minnesota|mississippi|missouri|nebraska|oklahoma|texas|wisconsin",
    ),
    (2, "arizona|colorado|montana|new mexico|utah|wyoming"),
    (3, "california|nevada|oregon"),
    (4, "alaska"),
    (5, "hawaii"),
];

static CITIES: LazyLock<HashMap<&'static str, i8>> = LazyLock::new(|| {
    let cities = ZONES.iter().map(|(zone, _, names)| (zone, names));
    let states = STATES.iter().map(|(zone, names)| (zone, names));
    cities.chain(states).flat_map(|(zone, names)| names.split('|').map(|n| (n.trim(), *zone))).collect()
});

fn state(code: &str) -> Option<i8> {
    ZONES.iter().find(|(_, states, _)| states.split(' ').any(|s| s == code)).map(|(zone, ..)| *zone)
}

/// The zone of a place like "Tulsa", "Columbus, OH", or "CW 21 Shreveport LA (HD)".
pub fn zone_of(text: &str) -> Option<i8> {
    let name = norm(text);
    // "Cw 20Greensboro" is missing a space.
    let words: Vec<&str> =
        name.split(' ').map(|w| w.trim_start_matches(|c: char| c.is_ascii_digit())).filter(|w| !w.is_empty()).collect();
    for n in (1..=3).rev() {
        for i in 0..(words.len() + 1).saturating_sub(n) {
            let place = words[i..i + n].join(" ");
            let after = words.get(i + n).map(|w| w.to_uppercase());
            if let Some(zone) = CITIES.get(place.as_str()) {
                // Portland, Rochester, and others are in two places. The state settles it, except
                // where the city was listed for being on the other side of a line.
                let states = after.and_then(|s| state(&s));
                return Some(
                    if matches!(
                        place.as_str(),
                        "columbus" | "jackson" | "lafayette" | "charleston" | "florence" | "wilmington"
                    ) {
                        states.unwrap_or(*zone)
                    } else {
                        *zone
                    },
                );
            }
        }
    }
    // Any other city, as long as its state is written in capitals after it.
    let written: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    written.windows(2).filter(|w| w[0].len() > 2).find_map(|w| state(w[1]))
}

/// True if this is a city's name and nothing else, with or without its state.
pub fn is_city(name: &str) -> bool {
    let city = |n: &str| CITIES.contains_key(n) && !STATES.iter().any(|(_, s)| s.split('|').any(|s| s == n));
    city(name)
        || name.rsplit_once(' ').is_some_and(|(place, code)| city(place) && state(&code.to_uppercase()).is_some())
}

/// How well a station's clock fits the viewer's. Lower is better.
pub fn mismatch(viewer: Option<i8>, station: &str) -> i8 {
    match (viewer, zone_of(station)) {
        (Some(a), Some(b)) if a == b => 0,
        (Some(a), Some(b)) => 1 + (a - b).abs(),
        // Almost every call sign that starts with K is west of the Mississippi, so not Eastern.
        (Some(0), None) if norm(station).split(' ').any(|w| w.len() == 4 && w.starts_with('k')) => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places() {
        for (name, want) in [
            ("Cw 50[detroit]", Some(0)),
            ("Cw 29[kansas City]", Some(1)),
            ("CW 21 Shreveport LA (HD) (KPXJ)", Some(1)),
            ("Cw 20Greensboro/high Point/winston-salem Area", Some(0)),
            ("Cw 44[st. Petersburg]", Some(0)),
            ("CBS [Santa Barbara] 1080p", Some(3)),
            ("ABC [Oklahoma] 1080p", Some(1)),
            ("CBS 11 Little Rock Ar (kthv)", Some(1)),
            ("NBC (WMBF) MYRTLE BEACH, SC (D)", Some(0)),
            ("ABC (Smallville, KS)", Some(1)),
            ("NBC (Columbus, MS)", Some(1)),
            ("NBC (Portland, OR)", Some(3)),
            ("NBC (Portland, ME)", Some(0)),
            ("NBC (Portland)", None),
            ("Cw (wkbd)", None),
        ] {
            assert_eq!(zone_of(name), want, "{name}");
        }
        assert_eq!(mismatch(Some(0), "Cw 50[detroit]"), 0);
        assert!(mismatch(Some(0), "Cw (wkbd)") < mismatch(Some(0), "Cw (kstw)"));
        assert!(mismatch(Some(0), "CW CHICAGO") < mismatch(Some(0), "CW SEATTLE"));
        assert_eq!(mismatch(None, "CW SEATTLE"), 1);
    }
}
