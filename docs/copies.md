# Copies

Many lineups have the same channel several times, from different groups. The page at `http://my-server:9292/copies` finds them and shows which copy would be the main one.

It's only a list for now. No channel is combined or hidden because of it.

## How It Finds Them

Names aren't enough. Two stations can have the same name, and one channel can have several, like TCM and Turner Classic Movies. So channels have to show the same programs at the same times for up to a week ahead. At least 90 percent has to agree, over a day or more.

That's much stricter than what steering needs. Two channels showing the same game tonight are the same for one evening, which is all steering cares about. They aren't copies, because the rest of their schedules are different.

Many guides only reach two or three days ahead, so the page also shows how many days each pair has kept matching. When their schedules go different ways, the count starts over. A longer count means they're more likely to be real copies.

After that, the names can do one of three things:

| The names | What happens |
| --- | --- |
| Are the same, apart from words like HD or US | They're listed as copies |
| Are different | They wait until their pictures are compared |
| Say they're different channels | They're never copies |

These always count as different channels: East and West feeds, 4K and ordinary ones, different languages, different numbers, like Sky Sports 1 and Sky Sports 2, and local stations with different names. So do sports and team channels with different names, because out of season they can show the same filler for weeks and still have different games later.

A channel needs at least 12 listings with 8 different titles to be compared. That leaves out channels with no guide, game channels, and channels that list the same thing all day.

## Comparing the Pictures

With [`CHECK_CHANNELS`](checks.md) on, two idle streams record both channels at once and compare the picture and sound, the same way as [the video check](video-check.md). It only counts while the guide has a real program on both, since two channels that are off the air can show the same card. One match confirms a copy. After three tries without one, the page lists it under Not Copies After All. That usually means a channel has the wrong guide in Dispatcharr.

Copies with the same name are compared last, to catch wrong guides there too.

## The Main One

The first rule that tells two copies apart decides:

1. It works most of the time. One failure isn't held against it, and neither are ones when [nothing was on](checks.md#channels-that-arent-always-on).
2. Its group comes first in `PREFERRED_GROUPS`. List your groups there, best first, like `Favorites,Sports`.
3. It had fewer problems in its last check.
4. It has a higher resolution.
5. It comes first in your lineup.
