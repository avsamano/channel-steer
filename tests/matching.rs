//! Example listings, and whether they should count as the same broadcast.

use channel_steer::listing::Listing;
use channel_steer::matcher::{Rules, Verdict, compare};
use chrono::{Duration, TimeZone, Utc};
use serde_json::{Value, json};

const RULES: Rules = Rules { tolerance_min: 75, separate_4k: true };

/// `extra` may set anything Dispatcharr returns, plus "off" (start, in minutes) and "len".
fn item(channel: &str, title: &str, sub: &str, extra: Value) -> Listing {
    let start =
        Utc.with_ymd_and_hms(2026, 12, 27, 18, 0, 0).unwrap() + Duration::minutes(extra["off"].as_i64().unwrap_or(0));
    let mut p = json!({"id": 1, "title": title, "sub_title": sub, "start_time": start.to_rfc3339(),
        "end_time": (start + Duration::minutes(extra["len"].as_i64().unwrap_or(180))).to_rfc3339()});
    for (k, v) in extra.as_object().into_iter().flatten() {
        p[k] = v.clone();
    }
    let mut l = Listing::new(channel, &p);
    l.add_detail(&p);
    l
}
fn live(channel: &str, title: &str, sub: &str) -> Listing {
    item(channel, title, sub, json!({"is_live": true}))
}
#[track_caller]
fn check(a: &Listing, b: &Listing, want: Verdict) {
    for (x, y) in [(a, b), (b, a)] {
        let got = compare(x, y, RULES);
        assert_eq!(
            got.verdict, want,
            "{} [{} | {}] and {} [{} | {}]: {}",
            x.channel, x.title, x.sub_title, y.channel, y.title, y.sub_title, got.why
        );
    }
}

#[test]
fn one_live_game_in_every_wording() {
    let l = json!({"is_live": true});
    let with = |off: i64| json!({"is_live": true, "off": off});
    let all = [
        item("US: CBS 4 Boston", "NFL Football", "Buffalo Bills at New England Patriots", l.clone()),
        item("CBS 2 New York", "NFL Football: Bills at Patriots", "", l.clone()),
        item("UK: Sky Sports NFL", "Live NFL: Buffalo @ New England", "", with(-30)),
        item("CA: TSN 1 HD", "NFL on TSN", "Buffalo vs. New England", with(-40)),
        item("ESPN", "NFL: BUF @ NE", "", l.clone()),
        item("NFL 03: Bills vs Patriots @ 1:00 PM ET", "NFL Football", "", l.clone()),
        item(
            "CTV",
            "NFL Football",
            "",
            json!({"is_live": true, "description": "The Buffalo Bills visit the New England Patriots at Gillette Stadium."}),
        ),
    ];
    for a in &all {
        for b in &all {
            check(a, b, Verdict::Same);
        }
    }
}

#[test]
fn a_replay_is_not_the_live_game() {
    let now = live("ESPN", "MLB Baseball", "New York Yankees at Boston Red Sox");
    let game = |extra| item("MLB Network", "MLB Baseball", "New York Yankees at Boston Red Sox", extra);
    let other = |extra| item("YES Network", "MLB Baseball", "New York Yankees at Boston Red Sox", extra);
    check(&now, &game(json!({"is_previously_shown": true})), Verdict::No);
    check(&now, &game(json!({"original_air_date": "20261226"})), Verdict::No);
    check(&now, &game(json!({"description": "From 12/26/2026 at Fenway Park."})), Verdict::No);
    check(&now, &game(json!({"off": 120, "is_live": true})), Verdict::No);
    check(&now, &item("MLB Network", "MLB Classics", "New York Yankees at Boston Red Sox", json!({})), Verdict::No);
    // Nothing marks it as a replay, but nothing says it's live either.
    check(&now, &game(json!({})), Verdict::Likely);
    check(&other(json!({})), &game(json!({})), Verdict::Likely);
    // Two replays could be of two different games.
    check(&other(json!({"is_previously_shown": true})), &game(json!({"is_previously_shown": true})), Verdict::No);
    let same_day = json!({"is_previously_shown": true, "original_air_date": "20261020"});
    check(&other(same_day.clone()), &game(same_day), Verdict::Same);
}

#[test]
fn an_evening_game_dated_yesterday_in_utc_is_still_live() {
    let at = |ch: &str| {
        item(ch, "NBA Basketball", "Celtics at Knicks", json!({"off": 450, "original_air_date": "20261227"}))
    };
    check(&at("ESPN"), &at("MSG"), Verdict::Same);
}

#[test]
fn different_games() {
    let nfl = |ch: &str, sub: &str| live(ch, "NFL Football", sub);
    check(
        &nfl("FOX 5", "Dallas Cowboys at New York Giants"),
        &nfl("CBS 2", "Buffalo Bills at New York Jets"),
        Verdict::No,
    );
    check(&nfl("FOX 5", ""), &nfl("CBS 2", ""), Verdict::No);
    check(&nfl("A", "New York at Los Angeles"), &nfl("B", "Giants at Chargers"), Verdict::Likely);
    check(&live("A", "Boston at Toronto", ""), &live("B", "NBA Basketball", "Celtics at Raptors"), Verdict::Likely);
    check(
        &live("ESPN", "College Football", "Michigan at Penn State"),
        &live("FOX", "College Football", "Michigan State at Penn State"),
        Verdict::No,
    );
    check(&live("ESPN", "College Basketball", "Houston at Cincinnati"), &nfl("CBS", "Texans at Bengals"), Verdict::No);
    check(
        &live("TNT SPORTS 1", "Live: Chelsea v Arsenal", ""),
        &live("Sky", "Women's Super League: Chelsea v Arsenal", ""),
        Verdict::No,
    );
    check(
        &live("ABC", "NBA Finals", "Celtics at Lakers, Game 3"),
        &live("NBA TV", "NBA Finals", "Celtics at Lakers, Game 5"),
        Verdict::No,
    );
}

#[test]
fn versions_people_choose_on_purpose() {
    let sub = "Buffalo Bills at New England Patriots";
    let espn = live("ESPN", "Monday Night Football", sub);
    check(&espn, &live("ESPN2", "Monday Night Football with Peyton and Eli", sub), Verdict::No);
    check(&espn, &live("ESPN Deportes", "Monday Night Football", sub), Verdict::No);
    check(&espn, &live("ESPN 4K", "Monday Night Football", sub), Verdict::No);
    check(&espn, &live("ABC", "NFL Pregame", sub), Verdict::No);
    check(&espn, &live("ABC", "Monday Night Football", sub), Verdict::Same);
}

#[test]
fn other_sports() {
    check(
        &live("Sky Sports Main Event", "Live: Man Utd v Arsenal", ""),
        &item(
            "USA Network",
            "Premier League Soccer",
            "Manchester United vs. Arsenal",
            json!({"is_live": true, "off": 20}),
        ),
        Verdict::Same,
    );
    check(
        &live("ESPN", "College Football", "Michigan Wolverines at Ohio State Buckeyes"),
        &live("FOX", "College Football: #3 Michigan at #1 Ohio State", ""),
        Verdict::Same,
    );
    check(
        &live("Sky Sports F1", "Live: Monaco Grand Prix", ""),
        &live("ESPN", "Formula 1 Monaco Grand Prix", ""),
        Verdict::Likely,
    );
    check(
        &live("Sky Sports F1", "Monaco Grand Prix Qualifying", ""),
        &live("ESPN", "Formula 1 Monaco Grand Prix", ""),
        Verdict::No,
    );
    check(&live("A", "UFC 320: Prelims", ""), &live("B", "UFC 321: Prelims", ""), Verdict::No);
}

#[test]
fn episodes() {
    let friends = |ch: &str, extra: Value| item(ch, "Friends", "", extra);
    let blurb = "Six friends living in New York City navigate work, love, and life together.";
    check(
        &friends("TBS", json!({"season": 5, "episode": 14})),
        &friends("CW", json!({"season": 5, "episode": 14})),
        Verdict::Same,
    );
    check(
        &friends("TBS", json!({"season": 5, "episode": 14})),
        &friends("CW", json!({"season": 5, "episode": 15})),
        Verdict::No,
    );
    // Every episode can share one description, so it proves nothing.
    check(
        &friends("TBS", json!({"description": blurb})),
        &friends("CW", json!({"description": blurb})),
        Verdict::Likely,
    );
    check(&friends("TBS", json!({"season": 5, "episode": 14})), &friends("CW", json!({})), Verdict::Likely);
    check(
        &friends("TBS", json!({"season": 5, "episode": 14})),
        &friends("CW", json!({"season": 5, "episode": 14, "off": 30})),
        Verdict::No,
    );
    check(
        &friends("TBS", json!({"original_air_date": "19990211"})),
        &friends("CW", json!({"original_air_date": "19990218"})),
        Verdict::No,
    );
    // Some guides give every episode the date the series began.
    let first = json!({"description": "Six friends living in New York City. (Sitcom) - 1994-09-22"});
    check(&friends("TBS", first.clone()), &friends("CW", first), Verdict::Likely);
    check(
        &item("TBS", "Friends", "The One Where Everybody Finds Out", json!({})),
        &item("CW", "Friends", "The One With the Cop", json!({})),
        Verdict::No,
    );
    check(
        &item("CBS 2", "NCIS", "Page Not Found", json!({})),
        &item("CBS 4", "NCIS", "Page Not Found", json!({})),
        Verdict::Same,
    );
    check(
        &item("A", "NCIS", "Page Not Found", json!({"len": 60})),
        &item("B", "NCIS", "Page Not Found", json!({"len": 120})),
        Verdict::Likely,
    );
    check(&item("A", "Show", "Episode 5", json!({})), &item("B", "Show", "Episode 5", json!({})), Verdict::No);
    check(&item("A", "Dark Skies", "Part 1", json!({})), &item("B", "Dark Skies", "Part 2", json!({})), Verdict::No);
}

#[test]
fn generic_listings_never_match() {
    let same = json!({"is_live": true, "is_new": true, "description": "The latest news, weather, and sports from around the area tonight.", "original_air_date": "20261227", "season": 1, "episode": 2});
    for t in [
        "Local News",
        "Eyewitness News at 6",
        "Channel 2 News",
        "News",
        "KDKA Weather",
        "Paid Programming",
        "To Be Announced",
        "Movie",
        "Live Event",
        "College Basketball",
        "No Information Available",
        "SportsCenter",
        "",
    ] {
        check(&item("CBS 2", t, "", same.clone()), &item("CBS 4", t, "", same.clone()), Verdict::No);
    }
}

#[test]
fn movies_and_specials() {
    let movie = |y: &str, off: i64| json!({"categories": ["Movie", "Drama"], "production_date": y, "off": off});
    check(
        &item("TNT", "Little Women", "", movie("2019", 0)),
        &item("AMC", "Little Women", "", movie("2019", 1)),
        Verdict::Same,
    );
    check(
        &item("TNT", "Little Women", "", movie("2019", 0)),
        &item("AMC", "Little Women", "", movie("1994", 0)),
        Verdict::No,
    );
    check(
        &item("TNT", "Breakfast at Tiffany's", "", movie("1961", 0)),
        &item("AMC", "Breakfast at Tiffany's", "", movie("1961", 60)),
        Verdict::No,
    );
    check(&item("TNT", "Little Women", "", json!({})), &item("AMC", "Little Women", "", json!({})), Verdict::Likely);
    let gala =
        json!({"is_live": true, "description": "Music and performances from Times Square to ring in the new year."});
    check(
        &item("ABC 7", "New Year's Rockin' Eve", "", gala.clone()),
        &item("ABC 5", "New Year's Rockin' Eve", "", gala),
        Verdict::Same,
    );
}

#[test]
fn missing_guide_data() {
    let empty = Listing::new("ESPN", &Value::Null);
    check(&empty, &empty, Verdict::No);
    // Event channels often carry the game in the channel name and no guide at all.
    let named = Listing::new("NFL 03: Bills vs Patriots @ 1:00 PM ET", &Value::Null);
    check(&named, &live("ESPN", "NFL Football", "Bills at Patriots"), Verdict::Same);
    // A network showing the same teams, with no sign that it's live, may be a replay.
    check(&named, &item("NFL Network", "NFL Football", "Bills at Patriots", json!({})), Verdict::No);
}

fn plain(channel: &str, title: &str) -> Listing {
    item(channel, title, "", json!({}))
}

#[test]
fn channels_with_nothing_on() {
    let blurb = json!({"description": "Next game: Minnesota Timberwolves at Denver Nuggets"});
    let idle = |ch: &str, t: &str| item(ch, t, "", blurb.clone());
    for t in [
        "No Game Today",
        "Next Game: Chicago Bulls @ Atlanta Hawks on 2026-12-29 at 07:00PM EST",
        "Next Game: NHL Hockey on 2026-12-29 at 07:00PM EST",
        "No Event Scheduled",
        "Every Sunday Afternoon",
    ] {
        check(&idle("Atlanta Hawks", t), &idle("Chicago Bulls", t), Verdict::No);
    }
    check(&idle("Denver Nuggets", "No Game Today"), &Listing::new("Timberwolves @ Nuggets", &Value::Null), Verdict::No);
    let bare = |ch: &str| Listing::new(ch, &Value::Null);
    check(&bare("NBA 05: No Game Today"), &bare("NBA 05: No Game Today"), Verdict::No);
    let anime = |ch: &str| item(ch, "No Game No Life", "", json!({"season": 1, "episode": 3}));
    check(&anime("A"), &anime("B"), Verdict::Same);
    check(&plain("C-SPAN 2", "Public Affairs Events"), &plain("C-SPAN 3", "Public Affairs Events"), Verdict::No);
}

#[test]
fn copies_of_one_channel() {
    let bare = |ch: &str| Listing::new(ch, &Value::Null);
    check(&bare("Sharks @ Jets"), &bare("Sharks @ Jets (Backup)"), Verdict::Same);
    check(
        &plain("MLB Network", "250 for 250 - Batting Stance"),
        &plain("MLB Network 1080p30", "250 for 250 - Batting Stance"),
        Verdict::Same,
    );
    check(
        &plain("NHL Network", "NHL Hockey - Predators at Panthers"),
        &plain("NHL Network (Backup)", "NHL Hockey - Predators at Panthers"),
        Verdict::Same,
    );
    check(&plain("CBS (Miami)", "Local News"), &plain("CBS (Miami) (Backup)", "Local News"), Verdict::Same);
    check(&plain("CBS (Miami)", "Local News"), &plain("CBS (Boston)", "Local News"), Verdict::No);
    check(&plain("ESPN", "Friends"), &plain("ESPN 2 (Backup)", "Local News"), Verdict::No);
    check(&bare("NBA 05"), &bare("NBA 05"), Verdict::No);
}

#[test]
fn everything_in_the_title() {
    check(
        &plain("ESPN 2", "College Basketball - Virginia at Clemson ᴸᶦᵛᵉ"),
        &plain("ACC Network", "College Basketball: Virginia at Clemson ᴸᶦᵛᵉ"),
        Verdict::Same,
    );
    check(
        &plain("ESPN 2", "College Basketball - Virginia at Clemson ᴸᶦᵛᵉ"),
        &plain("ACC Network", "College Basketball - Virginia at Clemson"),
        Verdict::Likely,
    );
    check(
        &plain("CW [Kansas City] 1080p", "Hot Bench - Trash and Dash"),
        &plain("CBS (Phoenix)", "Hot Bench - Trash and Dash"),
        Verdict::Same,
    );
    check(
        &plain("CW [Kansas City] 1080p", "Hot Bench - Trash and Dash"),
        &plain("CBS (Phoenix)", "Hot Bench - The Fence"),
        Verdict::No,
    );
    check(
        &plain("MSG", "Chronicles '26 : 1986 Linebackers"),
        &plain("MSG Sportszone", "Chronicles '26 - 1986 Linebackers"),
        Verdict::Same,
    );
    let game = "New Orleans at Toronto";
    check(
        &plain("Sportsnet One", &format!("2026: {game} - Raptors in 30")),
        &Listing::new("Pelicans @ Raptors", &Value::Null),
        Verdict::No,
    );
    check(
        &plain("Sky Sports NFL", "NFL Giants @ Lions Highlights"),
        &Listing::new("Giants @ Lions", &Value::Null),
        Verdict::No,
    );
    check(
        &plain("NBC Sports", "NBA Basketball - New Orleans Pelicans at Toronto Raptors ᴸᶦᵛᵉ"),
        &Listing::new("Pelicans @ Raptors", &Value::Null),
        Verdict::Same,
    );
}

#[test]
fn stations_of_one_network() {
    let new = |ch: &str, t: &str, about: &str| item(ch, &format!("{t} ᴺᵉʷ"), "", json!({"description": about}));
    let (soap, about) =
        ("The Young and the Restless", "Victor makes a deal that could change everything for his family.");
    check(&new("CBS (Atlanta)", soap, about), &new("CBS [Lincoln] 1080p", soap, about), Verdict::Same);
    check(
        &new("CBS (Atlanta)", soap, about),
        &item("CBS (Buffalo)", soap, "", json!({"description": about})),
        Verdict::Likely,
    );
    check(&new("CBS (Atlanta)", soap, ""), &new("CBS (Boston)", soap, ""), Verdict::Likely);
    check(&new("CBS (Atlanta)", soap, about), &new("FOX (Dallas)", soap, about), Verdict::Likely);
    // Stations buy these separately, and air two different new ones a day.
    check(&new("CBS (Atlanta)", "Family Feud", about), &new("CBS (Boston)", "Family Feud", about), Verdict::Likely);
}

#[test]
fn reasons_are_accurate() {
    let why = |a: &Listing, b: &Listing| compare(a, b, RULES).why;
    let (news, show) = (item("CBS 2", "Local News", "", json!({})), item("TBS", "Friends", "", json!({})));
    assert_eq!(why(&news, &show), "different titles");
    assert_eq!(why(&news, &item("CBS 4", "Local News", "", json!({}))), "the title is too general to compare");
}

#[test]
fn category_and_date_at_the_end_of_the_description() {
    let soap = |ch: &str, about: &str| item(ch, "The Young and the Restless ᴺᵉʷ", "", json!({"description": about}));
    let plot = "Danger awaits Phyllis; Victoria fights temptation; Nick points Daniel in the right direction.";
    check(&soap("CBS (Miami)", &format!("{plot} (Soap) - 2026-12-27")), &soap("CBS (Nashville)", plot), Verdict::Same);
    let talk = |ch: &str| {
        item(
            ch,
            "Morning Talk ᴺᵉʷ",
            "",
            json!({"description": "Actor Jane Doe; a cooking demo with chef John Roe. (Talk) - 2026-12-27"}),
        )
    };
    check(&talk("FOX (Dallas)"), &talk("CBS (Las Vegas)"), Verdict::Same);

    let title = "MLB Baseball - Los Angeles Dodgers at Colorado Rockies";
    let game = |ch: &str, about: &str| item(ch, title, "", json!({"description": about}));
    let live = plain("ESPN", &format!("{title} ᴸᶦᵛᵉ"));
    check(
        &live,
        &game("MLB Network", "Hideo Nomo hurls a no-hitter. (Classic sport event, Baseball) - 2020-06-08"),
        Verdict::No,
    );
    check(
        &live,
        &game("MLB Network", "From Coors Field in Denver. (Sports event, Baseball) - 2026-12-26"),
        Verdict::No,
    );
    check(&live, &game("KTLA", "From Coors Field in Denver. (Sports event, Baseball) - 2026-12-27"), Verdict::Same);
}

#[test]
fn event_channels_with_the_day_in_the_name() {
    let now = Utc::now().to_rfc3339();
    // The guide only repeats the channel's name.
    let event = |days: i64| {
        let day = (Utc::now() + Duration::days(days)).format("%a %-d %b");
        let name = format!("LIVE | NHL MINNESOTA - VEGAS (ENG) | {day} 14:05 EST (US) | 8K EXCLUSIVE");
        Listing::new(&name, &json!({"id": 1, "title": name, "start_time": now}))
    };
    let title = "NHL Hockey - Minnesota Wild at Vegas Golden Knights ᴸᶦᵛᵉ";
    let live = Listing::new("NHL Network", &json!({"id": 2, "title": title, "start_time": now}));
    check(&event(0), &live, Verdict::Same);
    check(&event(-3), &live, Verdict::No);
    check(&event(3), &live, Verdict::No);
}

#[test]
fn team_rankings() {
    let tv = live("FOX Sports 1", "College Basketball", "San Diego State at UCLA");
    let about = json!({"is_live": true, "description": "The Aztecs visit Los Angeles. (College Basketball)"});
    check(&tv, &item("Campus 4", "San Diego State Aztecs @ No. 11 UCLA Bruins", "", about), Verdict::Same);
    check(&tv, &live("Campus 5", "College Basketball", "#20 San Diego State at #11 UCLA"), Verdict::Same);
    check(&tv, &live("Campus 6", "College Basketball", "No. 11 UCLA at No. 4 USC"), Verdict::No);
}

#[test]
fn a_station_in_state_college_can_show_a_pro_game() {
    let game = |channel| live(channel, "NBA Basketball", "Houston Rockets at Los Angeles Lakers");
    check(&game("NBC 6 WJAC Johnstown Altoona State College"), &game("NBC 4 New York"), Verdict::Same);
}

#[test]
fn cfp_means_college_football() {
    // Miami and Utah both have pro teams too.
    let a = live("TNT", "College Football Playoff", "Miami vs. Utah");
    check(&a, &live("ESPN", "CFP Quarterfinal", "Miami vs. Utah"), Verdict::Same);
}

#[test]
fn notices_and_condensed_games() {
    let notice = |channel| live(channel, "Stream is live at event time only.", "");
    check(&notice("Hub 8"), &notice("Hub 9"), Verdict::No);
    let game = live("NBC 4 New York", "NBA Basketball", "Houston Rockets at Los Angeles Lakers");
    for title in ["NBA Playback", "Lakers Compacto"] {
        check(&game, &live("Spectrum SportsNet", title, "Houston Rockets at Los Angeles Lakers"), Verdict::No);
    }
}

#[test]
fn an_episode_name_used_all_week() {
    // Game shows give a whole week of episodes one name.
    let day = |channel, new: bool, aired: &str| {
        let about = format!("Contestants solve word puzzles for cash and prizes. (Game show) - {aired}");
        item(channel, "Wheel of Fortune - New Adventures", "", json!({"is_new": new, "description": about}))
    };
    let undated = item(
        "CBS Buffalo",
        "Wheel of Fortune - New Adventures",
        "",
        json!({"description": "Contestants solve word puzzles for cash and prizes. (Game Shows)"}),
    );
    check(&day("NBC Scranton", true, "2026-12-27"), &day("CBS Cleveland", true, "2026-12-27"), Verdict::Same);
    check(&day("NBC Scranton", true, "2026-12-27"), &day("CBS Cleveland", false, "2026-12-24"), Verdict::No);
    check(&day("NBC Scranton", true, "2026-12-27"), &undated, Verdict::Likely);
}

#[test]
fn prose_about_looking_at_something_is_not_a_game() {
    use channel_steer::matcher::matchup;
    for (title, about) in [
        ("The B1G Show", "Get an inside look at what's going on around the Big Ten. (Sports talk)"),
        ("The Raptors Show", "An in-depth look at all things Raptors. (Basketball) - 2022-01-17"),
    ] {
        let show = item("Sports 360", title, "", json!({"is_live": true, "description": about}));
        assert_eq!(matchup(&show), None, "{title}");
    }
    let game = json!({"is_live": true, "description": "The Boston Bruins at Ottawa Senators. (Hockey)"});
    assert!(matchup(&item("Sports 360", "NHL on Ice", "", game)).is_some());
}

#[test]
fn a_team_channel_waiting_for_its_next_game() {
    let next = |channel| live(channel, "\u{26be} [MLB] Athletics - Next: Thu Mar 25, 4:12 PM EDT", "");
    check(&next("Athletics"), &next("Athletics 2"), Verdict::No);
}

#[test]
fn a_matchup_written_twice() {
    let twice =
        live("Dallas Stars", "NHL Hockey - Dallas Stars at Ottawa Senators - Dallas Stars at Ottawa Senators", "");
    assert_eq!((twice.title.as_str(), twice.sub_title.as_str()), ("NHL Hockey", "Dallas Stars at Ottawa Senators"));
}

#[test]
fn colleges_known_by_initials() {
    let about = json!({"is_live": true, "description": "(College Basketball)"});
    let game = |channel, title| item(channel, title, "", about.clone());
    check(
        &game("truTV", "College Basketball - FDU at Villanova"),
        &game("Campus 7", "Fairleigh Dickinson Knights @ Villanova Wildcats"),
        Verdict::Same,
    );
    check(
        &game("SEC Network", "College Basketball - LIU at Florida"),
        &game("Campus 8", "Long Island University Sharks @ No. 8 Florida Gators"),
        Verdict::Same,
    );
    check(
        &game("ESPNU", "College Basketball - Lindenwood at Southern Illinois-Edwardsville"),
        &game("Campus 9", "Lindenwood Lions @ SIU Edwardsville Cougars"),
        Verdict::Same,
    );
    check(
        &game("SEC Network", "College Basketball - North Carolina at Florida"),
        &game("Campus 10", "UNC Greensboro Spartans @ Florida Gators"),
        Verdict::No,
    );
}

#[test]
fn an_episode_dated_today_counts_as_new() {
    let about = "Reporting on international news stories, interviews, and in-depth pieces, covering topics from news.";
    let on = |date: &str| format!("{about} (News) - {date}");
    let new = json!({"is_new": true, "description": on("2026-12-27"), "len": 60});
    let dated = json!({"description": on("2026-12-27"), "len": 60});
    let older = json!({"description": on("2026-10-15"), "len": 60});
    let show = |channel, about: &Value| item(channel, "CBS Mornings", "", about.clone());
    check(&show("CBS (Los Angeles)", &new), &show("CBS (San Francisco)", &dated), Verdict::Same);
    // With neither marked new, or an older date, the guide still can't prove it.
    check(&show("CBS (Los Angeles)", &dated), &show("CBS (San Francisco)", &dated), Verdict::Likely);
    check(&show("CBS (Los Angeles)", &older), &show("CBS (San Francisco)", &older), Verdict::Likely);
}

#[test]
fn mens_and_womens_games_between_the_same_schools() {
    let game = |channel, sport| {
        item(channel, "Lindenwood Lions @ SIU Edwardsville Cougars", "", json!({"is_live": true, "description": sport}))
    };
    check(
        &game("Campus 1", "College basketball • Women | LIN 5-11 • SIUE 9-6"),
        &game("Campus 2", "College basketball • Men | LIN 6-9 • SIUE 7-8"),
        Verdict::No,
    );
}

#[test]
fn saint_is_not_the_end_of_a_sentence() {
    let a = live("Harbor Sports", "NHL Hockey - St. Louis Blues at Vegas Golden Knights", "");
    let b = live("Blues @ Golden Knights", "St. Louis Blues @ Vegas Golden Knights", "");
    let key = |i| channel_steer::matcher::sides(i).unwrap().key();
    assert_eq!(key(&a), key(&b));
    check(&a, &b, Verdict::Same);
}
