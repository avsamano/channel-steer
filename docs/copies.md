# Copies

Many lineups have the same channel several times, from different groups. channel-steer can list each one once, and open the copy that works best when someone picks it.

`http://my-server:9292/channels/copies` shows what it found and which copy is best. Nothing is combined until you turn it on.

## Turning It On

1. Turn on [channel checks](checks.md), and give them a few days.
2. Look through the Copies page. If two channels don't belong together, add part of a name to **Channels never to combine** on the [Settings page](settings.md).
3. Turn on **Combine copies**. If you have hand-picked groups, list them under **Preferred groups**, best first.
4. Run Jellyfin's **Refresh Guide** task, unless channel-steer does that for you.

Jellyfin's tuner and guide both have to come from channel-steer, as in [The Guide Repair](guide.md).

## When Copies Are Combined

Three things have to agree:

| | What it takes |
| --- | --- |
| Names | They don't say the channels are different |
| Guide | The same schedule, for at least 3 days in a row |
| Picture | The video and sound match during two different programs |

The channel with the lowest number stays in the guide, and the others are hidden. It keeps standing in for them even if a better copy turns up, because Jellyfin ties favorites and recordings to it. Only what it opens changes.

When someone picks it, they join a copy that's already playing, or get the best one. If that one is bad, pick the channel again between 10 seconds and 2 minutes later to get the next copy.

A copy goes back in the guide if its schedule stops matching, or if you turn this off. If the guide is only missing for a while, copies stay together for 3 days.

## How It Finds Them

Names aren't enough. Two stations can have the same name, and one channel can have several, like TCM and Turner Classic Movies. So channels have to show the same programs at the same times for up to a week ahead. At least 90 percent has to agree, over a day or more.

That's much stricter than what steering needs. Two channels showing the same game tonight are the same for one evening, which is all steering cares about. They aren't copies, because the rest of their schedules are different.

Many guides only reach two or three days ahead, so the page also shows how many days each pair has kept matching. When their schedules go different ways, the count starts over. A longer count means they're more likely to be real copies.

After that, the names can do one of three things:

| The names | What happens |
| --- | --- |
| Are the same, apart from words like HD or US | They're listed under Copies |
| Are different | They're listed under Need a Look until their pictures match |
| Say they're different channels | They're never copies |

These always count as different channels: East and West feeds, 4K and ordinary ones, different languages, different numbers, like Sky Sports 1 and Sky Sports 2, and local stations with different names. So do sports and team channels with different names, because out of season they can show the same filler for weeks and still have different games later.

A channel needs at least 12 listings with 8 different titles to be compared. That leaves out channels with no guide, game channels, and channels that list the same thing all day.

A channel with [the wrong guide](channels.md#channels-with-the-wrong-guide) is never combined, unless you say it's the same channel.

## Comparing the Pictures

With [channel checks](checks.md) on, two idle streams record both channels at once and compare the picture and sound, the same way as [the video check](video-check.md). It only counts while the guide has a real program on both, since two channels that are off the air can show the same card. Matches during two different programs confirm a copy. After three tries without one, the page lists it under Pictures Didn't Match. That usually means a channel has the wrong guide in Dispatcharr, or that one runs too far behind the other to line them up.

A black screen with no sound isn't compared, because two channels that are both off the air would match, and one that's off the air would never match.

Copies with the same name are compared last, to catch wrong guides there too.

## Deciding Yourself

Each copy has two buttons on the Copies page:

| Button | What it does |
| --- | --- |
| Same channel | Combines them right away, without waiting 3 days or comparing the pictures |
| Not the same | Keeps them apart, whatever the pictures say |

**Undo** takes your answer back, and channel-steer decides again. Your answers last until you change them. Copies are only listed once if **Combine copies** is on.

## The Best One

Event channels and steering use the same order. The first rule that tells two channels apart decides:

1. **It works.** A failure in the last 3 hours, or more failures than not, puts it last. Failures when [nothing was on](checks.md#channels-that-arent-always-on) don't count.
2. **It isn't 4K,** while **Keep 4K apart** is on, since some players can't show 4K. This goes by the picture, not only the name.
3. **It works steadily.** One that fails more than a quarter of the time, or often starts slowly, stops to load, or has no sound, comes after steady ones.
4. **Its resolution is higher.**
5. **Its motion is smoother**, like 60 frames a second instead of 30.
6. **It sends clearly more video,** by about half again as much. A small difference changes with what's on, so it doesn't count.
7. **Its group comes first** in **Preferred groups**.
8. **Its number is lowest.** For steering, the one with the most viewers comes first instead.

This needs [channel checks](checks.md). Channels that haven't been checked come after steady ones that work. A channel whose [guide may be wrong](channels.md#channels-with-the-wrong-guide) comes after all of them.
