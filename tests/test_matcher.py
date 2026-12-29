import unittest
from datetime import datetime, timedelta, timezone
from channel_steer.matcher import Listing, same_broadcast

T = datetime(2026, 12, 27, 18, 0, tzinfo=timezone.utc)
def L(ch, title="", sub="", desc="", off=0):
    return Listing(ch, title, sub, desc, T + timedelta(minutes=off), T + timedelta(minutes=off + 200))

BILLS = [L("US: CBS 4 Boston", "NFL Football", "Buffalo Bills at New England Patriots"),
         L("CBS 2 New York", "NFL Football: Bills at Patriots"),
         L("UK: Sky Sports NFL", "Live NFL: Buffalo @ New England", off=-30),
         L("CA: TSN 1 HD", "NFL on TSN", "Buffalo vs. New England", off=-60),
         L("NFL 03: Bills vs Patriots @ 1:00 PM ET"),
         L("CTV", "NFL Football", "", "Josh Allen leads the way. The Buffalo Bills visit town as Buffalo Bills at New England Patriots from Gillette Stadium."),
         L("ESPN", "NFL: BUF @ NE")]
YES = [
    (L("Sky Sports Main Event", "Live: Man Utd v Arsenal"), L("USA Network", "Premier League Soccer", "Manchester United vs. Arsenal", off=20)),
    (L("ESPN", "College Football", "Michigan Wolverines at Ohio State Buckeyes"), L("FOX", "College Football: #3 Michigan at #1 Ohio State")),
    (L("NESN", "NHL Hockey", "Boston Bruins at Toronto Maple Leafs"), L("Sportsnet", "NHL Hockey: Bruins vs Leafs")),
    (L("CBS 2", "NCIS", "Page Not Found"), L("CBS 4", "NCIS", "Page Not Found")),
    (L("MSG", "NBA Basketball", "Boston Celtics at New York Knicks"), L("NBA TV", "NBA: Boston at New York")),
]
NO = [
    (L("FOX 5", "NFL Football", "Dallas Cowboys at New York Giants"), L("CBS 2", "NFL Football", "Buffalo Bills at New York Jets")),
    (L("FOX 5", "NFL Football"), L("CBS 2", "NFL Football")),
    (L("A", "NFL Football", "New York at Los Angeles"), L("B", "NFL Football", "Giants at Chargers")),
    (L("A", "Boston at Toronto"), L("B", "NBA Basketball", "Celtics at Raptors")),
    (L("ESPN", "College Football", "Michigan at Penn State"), L("FOX", "College Football", "Michigan State at Penn State")),
    (L("ESPN", "NFL Football", "Bills at Patriots"), L("ESPN Deportes", "NFL Football", "Bills at Patriots")),
    (L("ESPN", "NFL Football", "Bills at Patriots"), L("NFL Network", "NFL Replay", "Bills at Patriots")),
    (L("ESPN", "NFL Football", "Bills at Patriots"), L("ESPN 4K", "NFL Football", "Bills at Patriots")),
    (L("ESPN", "MLB Baseball", "Yankees at Red Sox"), L("MLB", "MLB Baseball", "Yankees at Red Sox", off=240)),
    (L("CBS 2", "Local News"), L("CBS 4", "Local News")),
    (L("CBS 2", "Channel 2 News at 6"), L("CBS 4", "Channel 2 News at 6", "", "x" * 50)),
    (L("TNT", "Breakfast at Tiffany's", off=0), L("AMC", "Breakfast at Tiffany's", off=120)),
    (L("TNT SPORTS 1", "Live: Chelsea v Arsenal"), L("Sky", "Women's Super League: Chelsea v Arsenal")),
    (L("ESPN", "College Basketball", "Houston at Cincinnati"), L("CBS", "NFL Football", "Texans at Bengals")),
    (L("TBS", "Friends", "The One A"), L("CW", "Friends", "The One B")),
    (L("TBS", "Friends"), L("CW", "Friends")),
    (L("ESPN", "NHL: Rangers at Devils"), L("MSG+", "NHL: New York at New Jersey")),
]

class Matching(unittest.TestCase):
    def test_same_game_every_wording(self):
        for a in BILLS:
            for b in BILLS:
                with self.subTest(a=a.channel, b=b.channel):
                    self.assertTrue(same_broadcast(a, b)[0], same_broadcast(a, b)[1])
    def test_same(self):
        for a, b in YES:
            with self.subTest(a=a.title, b=b.title):
                self.assertTrue(same_broadcast(a, b)[0], same_broadcast(a, b)[1])
    def test_not_same(self):
        for a, b in NO:
            for x, y in ((a, b), (b, a)):
                with self.subTest(a=x, b=y):
                    self.assertFalse(same_broadcast(x, y)[0], same_broadcast(x, y)[1])
