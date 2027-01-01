# Channel Checks

Most of the time, some of your provider's streams aren't being used. channel-steer can use them to try your channels one after another, and learn which ones work, how fast they start, and how good they look.

The results help elsewhere:

- [Event channels](events.md) open the channel that works and has the best picture
- [Combined copies](copies.md) open the best one
- [The 4K section](channels.md#the-4k-section) and [4K event channels](events.md#games-in-4k) go by what's really in 4K
- Channels with [the wrong guide](channels.md#channels-with-the-wrong-guide) are compared with others to find out what they are
- [Dead channels](channels.md#hiding-dead-channels) can be hidden
- Steering joins the best-looking stream when several match, and stops using a match that the picture keeps disproving

## Turning It On

Turn on **Check channels** on the [Settings page](settings.md). The results are at `http://my-server:9292/activity/checks`, and on each channel's own page.

Checks use a lot of data. Each one plays a channel for about 12 seconds, usually 10 to 20 MB. A thousand channels can use around 15 GB, and most channels are checked again after 4 hours. Leave this off if your connection has a data limit, or if your provider doesn't allow frequent channel changes.

## What It Checks First

1. Channels someone picked again to get away from, and ones you asked for with **Check it next** on a channel's page
2. Channels that let someone down in the last day, if [Abandoned Streams](streams.md) is on
3. Steering decisions. When someone picks one channel and is sent to another, it compares the two while the program is on
4. Channels for games on now or in the next 90 minutes, starting with each game's first choice
5. Channels people picked lately
6. Channels that say they're 4K and have a game coming, channels whose guide looks wrong, possible [copies](copies.md) of one channel, and whether their pictures match
7. Channels numbered under 1000, if they're sorted
8. Everything else

Within each group, channels that haven't been checked go first, and then the oldest results. Game channels are checked again after 45 minutes, or 15 if they failed.

## Staying Out of the Way

- At least one stream is always left free, and the rest are used. With 4 streams and nobody watching, that's 3 checks at once. To leave more free, raise **Streams the checks leave free**.
- If the [video check](video-check.md) is on, one more is left free while someone is watching, since the video check may need it.
- When someone picks a channel, a check stops right away to give its stream back, and no new ones start for a few seconds.
- If Dispatcharr stops answering, all checks stop.

The number of streams comes from Dispatcharr's tuner count. If your provider allows fewer, set **Provider streams** to the real limit. The page shows how it got to its number.

## What It Looks For

| Problem | What it means |
| --- | --- |
| No video | Nothing arrived in 25 seconds |
| Couldn't read the video | Something arrived, but it wasn't playable video |
| Slow to start | The first video took more than 10 seconds |
| Too slow to keep up | Video arrives slower than it plays, so it stops to load |
| Offline screen | A black picture that never moves, with no sound. Many providers send this in place of a channel that's down |
| Black screen | Every picture was black and the same, but there's sound |
| Picture doesn't move | The same picture the whole time, like a "no event" card |
| No sound | Silent, or no sound at all |

One failure doesn't mean much, since a login may have been busy. A channel that failed is tried again after an hour. Look for ones that fail again and again.

## Channels That Aren't Always On

A team's channel can be blank, or have no signal at all, until its next game. That can last a whole off-season. When a channel shows nothing, or only an offline screen, channel-steer looks at what the guide has on. It only counts as a failure if a real program should have been on. With an empty guide, a title like No Game Today, only the channel's name, or one listing longer than 8 hours, it goes under Off the Air instead. It's tried again every hour, or every 15 minutes around a game.

If the guide lists normal programs on a channel that's really off the air, it still counts as a failure. If Dispatcharr can't say what's on, the result is shown, but it isn't held against the channel when picking the main [copy](copies.md).

## Checking Steering

When someone is sent to another channel, the two are compared up to four times while the program is on. If they never match, nobody else is sent there for that program. Games are the exception, because two broadcasts of one game can have different cameras.

## Comparing Groups and Logins

The page also compares your channel groups and your provider logins, so you can see whether one works better than the others.

## What It Skips

Dividers, game channels with no game, and any channels hidden from Jellyfin.
