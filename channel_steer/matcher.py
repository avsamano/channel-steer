"""Decide whether two guide entries are the same broadcast.

Bias: when unsure, say no. A missed match costs one extra stream; a wrong
match puts someone on a programme they did not choose.
"""
import re
import unicodedata
from dataclasses import dataclass
from datetime import datetime

# league: "city|nickname|other names". City + nickname is added automatically.
_TEAMS = {
    "nfl": """arizona|cardinals|ari;atlanta|falcons|atl;baltimore|ravens|bal;buffalo|bills|buf;carolina|panthers|car
chicago|bears|chi;cincinnati|bengals|cin;cleveland|browns|cle;dallas|cowboys|dal;denver|broncos|den;detroit|lions|det
green bay|packers|gb;houston|texans|hou;indianapolis|colts|ind;jacksonville|jaguars|jax;kansas city|chiefs|kc
las vegas|raiders|lv;los angeles|chargers|lac|la;los angeles|rams|lar|la;miami|dolphins|mia;minnesota|vikings|min
new england|patriots|ne;new orleans|saints|no;new york|giants|nyg|ny;new york|jets|nyj|ny;philadelphia|eagles|phi
pittsburgh|steelers|pit;san francisco|49ers|sf;seattle|seahawks|sea;tampa bay|buccaneers|bucs|tb;tennessee|titans|ten
washington|commanders|was|wsh""",
    "nba": """atlanta|hawks|atl;boston|celtics|bos;brooklyn|nets|bkn;charlotte|hornets|cha;chicago|bulls|chi;cleveland|cavaliers|cavs|cle
dallas|mavericks|mavs|dal;denver|nuggets|den;detroit|pistons|det;golden state|warriors|gsw|gs;houston|rockets|hou;indiana|pacers|ind
los angeles|clippers|lac|la;los angeles|lakers|lal|la;memphis|grizzlies|mem;miami|heat|mia;milwaukee|bucks|mil
minnesota|timberwolves|wolves|min;new orleans|pelicans|nop|no;new york|knicks|nyk|ny;oklahoma city|thunder|okc;orlando|magic|orl
philadelphia|76ers|sixers|phi;phoenix|suns|phx;portland|trail blazers|blazers|por;sacramento|kings|sac;san antonio|spurs|sas|sa
toronto|raptors|tor;utah|jazz|uta;washington|wizards|was|wsh""",
    "nhl": """anaheim|ducks|ana;boston|bruins|bos;buffalo|sabres|buf;calgary|flames|cgy;carolina|hurricanes|canes|car;chicago|blackhawks|chi
colorado|avalanche|avs|col;columbus|blue jackets|cbj;dallas|stars|dal;detroit|red wings|det;edmonton|oilers|edm;florida|panthers|fla
los angeles|kings|lak|la;minnesota|wild|min;montreal|canadiens|habs|mtl;nashville|predators|preds|nsh;new jersey|devils|nj|njd
new york|islanders|nyi|ny;new york|rangers|nyr|ny;ottawa|senators|sens|ott;philadelphia|flyers|phi;pittsburgh|penguins|pens|pit
san jose|sharks|sj|sjs;seattle|kraken|sea;st louis|blues|stl;tampa bay|lightning|tb|tbl;toronto|maple leafs|leafs|tor
utah|mammoth|uta;vancouver|canucks|van;vegas|golden knights|vgk;washington|capitals|caps|was|wsh;winnipeg|jets|wpg""",
    "mlb": """arizona|diamondbacks|dbacks|ari|az;atlanta|braves|atl;baltimore|orioles|bal;boston|red sox|bos;chicago|cubs|chc|chi
chicago|white sox|chw|cws|chi;cincinnati|reds|cin;cleveland|guardians|cle;colorado|rockies|col;detroit|tigers|det;houston|astros|hou
kansas city|royals|kc;los angeles|angels|laa|la;los angeles|dodgers|lad|la;miami|marlins|mia;milwaukee|brewers|mil;minnesota|twins|min
new york|mets|nym|ny;new york|yankees|nyy|ny;athletics|a s|ath|oakland;philadelphia|phillies|phi;pittsburgh|pirates|pit
san diego|padres|sd;san francisco|giants|sf;seattle|mariners|sea;st louis|cardinals|stl;tampa bay|rays|tb;texas|rangers|tex
toronto|blue jays|tor;washington|nationals|nats|was|wsh""",
}

_LEAGUE_HINTS = {
    "nfl": r"\bnfl\b|(sunday|monday|thursday) night football",
    "nba": r"\bnba\b|\bbasketball\b",
    "nhl": r"\bnhl\b|\bhockey\b",
    "mlb": r"\bmlb\b|\bbaseball\b",
}
# Seen with these, the pro-team table must not be used (Houston vs Cincinnati
# in the NCAA is not Texans vs Bengals).
_NOT_PRO = re.compile(r"\bcollege\b|\bncaa\w*|\bcfb\b|\bcbb\b|\bwnba\b|\bmls\b|\bnwsl\b|\bsoccer\b|\bahl\b|\bpwhl\b"
                      r"|\bufl\b|\bcfl\b|\bminor league\b|\bmilb\b|\bhigh school\b|\bg league\b|\blacrosse\b|\bbowl\b(?<!super bowl)")

_ALIASES = {  # non-table teams with common alternative names
    "man utd": "manchester united", "man united": "manchester united", "man city": "manchester city",
    "spurs": "tottenham", "tottenham hotspur": "tottenham", "wolves": "wolverhampton",
    "wolverhampton wanderers": "wolverhampton", "newcastle united": "newcastle", "west ham united": "west ham",
    "leeds united": "leeds", "brighton hove albion": "brighton", "brighton and hove albion": "brighton",
    "nottm forest": "nottingham forest", "psg": "paris saint germain", "paris sg": "paris saint germain",
    "inter": "inter milan", "internazionale": "inter milan", "atletico": "atletico madrid",
    "bayern": "bayern munich", "bayern munchen": "bayern munich", "barca": "barcelona",
    "borussia dortmund": "dortmund", "juve": "juventus", "usa": "united states", "usmnt": "united states",
}

_NOT_LIVE = re.compile(
    r"\b(replay|re air|reair|rewind|highlights?|classics?|encore|condensed|recap|pre ?game|post ?game|pre ?match|"
    r"post ?match|pre ?show|post ?show|countdown|preview|kickoff show|tape delay|delayed|best of|greatest games?)\b")
_GENERIC = re.compile(
    r"^(paid program(ming)?|infomercial|to be announced|tba|no (information|data|program).*|programming|off air|sign off|"
    r"local program(ming)?|(\w+ ){0,3}news( at .*| \d.*)?|news|weather|movie|sports?|live|.*news(room|cast)|eyewitness news.*|"
    r"(college |nfl |nba |nhl |mlb |ncaa |men s |women s |live )*(football|basketball|hockey|baseball|soccer|golf|tennis|racing|boxing)|"
    r"nfl|nba|nhl|mlb|ncaa|premier league|sportscenter|sports center)$")
_LANG = [
    ("es", re.compile(r"\b(es|esp|spanish|espanol|deportes|telemundo|univision|unimas|tudn|universo|latino|latin|mx|galavision)\b")),
    ("fr", re.compile(r"\b(fr|french|francais|rds\d?|tva)\b")),
    ("pt", re.compile(r"\b(pt|portuguese|br)\b")),
    ("de", re.compile(r"\b(de|german|deutsch)\b")),
    ("it", re.compile(r"\b(it|italian|italia)\b")),
    ("ar", re.compile(r"\b(ar|arabic)\b")),
]
_UHD = re.compile(r"\b(4k|uhd|2160p?)\b")
_WOMEN = re.compile(r"\b(women s?|womens|ladies|wsl|nwsl|wnba|pwhl|uwcl)\b")
# Extra words that make it a DIFFERENT team, so "Michigan" != "Michigan State".
_DISTINCT = set("state st tech united city am a m southern northern eastern western central north south east west "
                "christian international ii b u21 u23 u20 u19 u18 reserves reserve women womens academy "
                "wednesday county rovers athletic real sporting inter new".split())
_FILLER = set("fc afc cf sc ac the club live hd fhd uhd 4k".split())


def norm(text):
    text = unicodedata.normalize("NFKD", str(text or ""))
    text = "".join(c for c in text if not unicodedata.combining(c)).lower().replace("&", " and ")
    return re.sub(r"\s+", " ", re.sub(r"[^a-z0-9]+", " ", text)).strip()


def _build_team_index():
    index = {}
    for league, blob in _TEAMS.items():
        for entry in re.split(r"[;\n]", blob):
            names = [n.strip() for n in entry.split("|")]
            team = f"{league}:{names[0]} {names[1]}"
            for n in {*names, f"{names[0]} {names[1]}"}:
                index.setdefault(n, set()).add(team)
    index.setdefault("la", set())
    for short, city in (("la", "los angeles"), ("ny", "new york")):
        for team in index[city]:
            index[f"{short} {team.split(city + ' ', 1)[1]}"] = {team}
    return index


_TEAM_INDEX = _build_team_index()


@dataclass
class Listing:
    channel: str = ""
    title: str = ""
    sub_title: str = ""
    description: str = ""
    start: datetime | None = None
    end: datetime | None = None

    @classmethod
    def from_api(cls, channel, program):
        def when(value):
            try:
                return datetime.fromisoformat(str(value).replace("Z", "+00:00"))
            except ValueError:
                return None
        p = program or {}
        return cls(channel or "", p.get("title") or "", p.get("sub_title") or "", p.get("description") or "",
                   when(p.get("start_time")), when(p.get("end_time")))

    @property
    def context(self):
        return norm(" ".join((self.channel, self.title, self.sub_title, self.description[:300])))


# "@ 1:00 PM" / "at 8pm" are times, not opponents.
_SPLIT = re.compile(r"\s+(?:vs?\.?|versus|at)\s+(?!\d{1,2}(?::\d\d)?\s*(?:[ap]\.?m|et\b|pt\b))|\s*@\s*(?!\s*\d{1,2}(?::\d\d|\s*[ap]\.?m))", re.I)
_DASH = re.compile(r"\s+[-\u2013\u2014]\s+")


_SPORT = re.compile(r"\b(football|basketball|hockey|baseball|soccer|nfl|nba|nhl|mlb|ncaa\w*|cfb|cbb|mls|premier league|la liga|"
                    r"serie a|bundesliga|ligue 1|champions league|rugby|cricket|lacrosse|volleyball|softball|afl|cfl|bowl)\b")


def _clean_side(raw, left):
    raw = re.sub(r"\([^)]*\)|\[[^\]]*\]", " ", raw)
    if left:  # keep what is nearest the separator: "NFL Football: Buffalo Bills"
        raw = re.split(r"[:|]|\.\s|\s[-\u2013\u2014]\s", raw)[-1]
    else:
        raw = re.split(r"[:|,;]|\.\s|\.$|\s[-\u2013\u2014]\s|\s@\s|\s(?:from|in|on|live|at|for|as)\s", raw, flags=re.I)[0]
    words = norm(raw).split()
    words = [w for w in words if w not in _FILLER]
    if left:  # drop league words and rankings that run into the name
        while words and (words[0] in {"nfl", "nba", "nhl", "mlb", "ncaa", "football", "basketball", "hockey",
                                      "baseball", "soccer", "college", "no"} or
                         (words[0].isdigit() and len(words) > 1)):
            words.pop(0)
    while len(words) > 1 and words[0].isdigit():
        words.pop(0)
    name = " ".join(words)
    return _ALIASES.get(name, name)


# Known team names right next to each other in prose: "...the Buffalo Bills visit the Patriots".
_NAMES = "|".join(sorted((re.escape(n) for n in _TEAM_INDEX if len(n) > 3), key=len, reverse=True))
_PROSE = re.compile(rf"\b({_NAMES}) (?:v|vs|versus|at|visit|visits|host|hosts|face|faces|against|take on|takes on|battle|meet) "
                    rf"(?:the )?({_NAMES})\b")


def matchup(listing):
    """Return (side_a, side_b), looking in the most trustworthy text first."""
    if not _NOT_PRO.search(listing.context):
        for text in (listing.title, listing.sub_title, listing.channel, listing.description[:400]):
            hit = _PROSE.search(norm(text))
            if hit and hit.group(1) != hit.group(2):
                return hit.groups()
    for text in (listing.title, listing.sub_title, listing.channel, re.split(r"[.;]", listing.description)[0][:90]):
        text = unicodedata.normalize("NFKD", text or "")
        parts = _SPLIT.split(text, maxsplit=1)
        if len(parts) == 2:
            a, b = _clean_side(parts[0], True), _clean_side(parts[1], False)
            if a and b and a != b and len(a.split()) <= 5 and len(b.split()) <= 5:
                sep = text[len(parts[0]):len(text) - len(parts[1])].strip().lower()
                # "X at Y" is ordinary English ("News at 6"), so it needs a sign of sport.
                if sep in ("at", "@") and not (a in _TEAM_INDEX and b in _TEAM_INDEX) and not _SPORT.search(listing.context):
                    continue
                return a, b
    # "Arsenal - Chelsea" only counts when the text is nothing but two names.
    for text in (listing.sub_title, listing.title):
        parts = _DASH.split(re.sub(r"^[^:]*:\s*", "", text or ""))
        if len(parts) == 2:
            a, b = norm(parts[0]), norm(parts[1])
            if a in _TEAM_INDEX and b in _TEAM_INDEX:
                return a, b
    return None


def pro_game(listing, sides):
    """Resolve to exactly one (league, {team, team}); None if not certain."""
    context = listing.context
    if _NOT_PRO.search(context):
        return None
    a, b = (_TEAM_INDEX.get(s, set()) for s in sides)
    pairs = {(x.split(":")[0], frozenset((x, y))) for x in a for y in b if x != y and x.split(":")[0] == y.split(":")[0]}
    if len({p[0] for p in pairs}) > 1:
        hinted = {lg for lg, rx in _LEAGUE_HINTS.items() if re.search(rx, context)}
        if hinted:
            pairs = {p for p in pairs if p[0] in hinted}
    return next(iter(pairs)) if len(pairs) == 1 else None


def _same_name(a, b):
    if a == b:
        return True
    x, y = set(a.split()), set(b.split())
    if not (x < y or y < x):
        return False
    return not ((x ^ y) & _DISTINCT)


def _language(listing):
    text = norm(listing.channel)
    for code, rx in _LANG:
        if rx.search(text):
            return code
    blurb = norm(listing.title + " " + listing.sub_title)
    if re.search(r"\b(en espanol|futbol|partido|en vivo)\b", blurb):
        return "es"
    return "en"


def same_broadcast(a, b, tolerance_min=75, separate_4k=True, match_shows=True):
    """Return (bool, reason)."""
    if _language(a) != _language(b):
        return False, "different language feeds"
    if separate_4k and bool(_UHD.search(norm(a.channel))) != bool(_UHD.search(norm(b.channel))):
        return False, "one is 4K, the other is not"
    for item in (a, b):
        hit = _NOT_LIVE.search(norm(f"{item.title} {item.sub_title} {item.channel}"))
        if hit:
            return False, f"'{hit.group(0)}' suggests this is not the live event"
    gap = abs((a.start - b.start).total_seconds()) / 60 if a.start and b.start else None

    ma, mb = matchup(a), matchup(b)
    if ma and mb:
        if bool(_WOMEN.search(a.context)) != bool(_WOMEN.search(b.context)):
            return False, "men's and women's events"
        if gap is not None and gap > tolerance_min:
            return False, f"start times are {gap:.0f} min apart"
        ga, gb = pro_game(a, ma), pro_game(b, mb)
        if ga and gb:
            if ga == gb:
                teams = " / ".join(sorted(t.split(":")[1].title() for t in ga[1]))
                return True, f"same {ga[0].upper()} game: {teams}"
            return False, "different games"
        known = [all(s in _TEAM_INDEX for s in m) for m in (ma, mb)]
        # Bare city names that could be several teams ("New York at Los Angeles").
        college = [bool(_NOT_PRO.search(x.context)) for x in (a, b)]
        if any(known) and not all(college):
            return False, "can't tell exactly which teams are playing"
        if (_same_name(ma[0], mb[0]) and _same_name(ma[1], mb[1])) or \
           (_same_name(ma[0], mb[1]) and _same_name(ma[1], mb[0])):
            return True, f"same matchup: {ma[0]} / {ma[1]}"
        return False, "different matchups"

    if not match_shows:
        return False, "no matching matchup"
    title = norm(a.title)
    if not title or title != norm(b.title):
        return False, "different titles"
    if _GENERIC.match(title):
        return False, "title is too generic"
    if gap is None or gap > 5:
        return False, "same title but different start time"
    sub_a, sub_b = norm(a.sub_title), norm(b.sub_title)
    if sub_a and sub_b:
        return (True, "same show and episode") if sub_a == sub_b else (False, "different episodes")
    desc_a, desc_b = norm(a.description), norm(b.description)
    if len(desc_a) >= 40 and desc_a == desc_b:
        return True, "same show and description"
    return False, "same title but nothing to confirm it"
