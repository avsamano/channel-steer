# Channel Checks

Most of the time, some of your provider's streams aren't being used. channel-steer can use them to try your channels one after another, and learn which ones work, how fast they start, and how good they look.

It only collects results for now. No channel is moved, hidden, or changed because of them.

## Turning It On

Set `CHECK_CHANNELS` to `true` and recreate the container. The results are at `http://my-server:9292/checks`.

Checks use a lot of data. Each one plays a channel for about 12 seconds, usually 10 to 20 MB. A thousand channels can use around 15 GB, and most channels are checked again after 4 hours. Leave this off if your connection has a data limit, or if your provider doesn't allow frequent channel changes.

## What It Checks First

1. Channels that let someone down in the last day, if [Abandoned Streams](streams.md) is on
2. Steering decisions. When someone picks one channel and is sent to another, it compares the two while the program is on
3. Channels for games on now or in the next 90 minutes, starting with each game's first choice
4. Channels people picked lately
5. Possible [copies](copies.md) of one channel, and whether their pictures match
6. Channels numbered under 1000, if `CHANNEL_ORDER` is on
7. Everything else

Within each group, channels that haven't been checked go first, and then the oldest results. Game channels are checked again after 45 minutes, or 15 if they failed.

## Staying Out of the Way

- At least one stream is always left free. To leave more, raise `CHECK_KEEP_FREE`.
- When someone picks a channel, a check stops right away to give its stream back, and no new ones start for a few seconds.
- If Dispatcharr stops answering, all checks stop.

The number of streams comes from Dispatcharr's tuner count. If your provider allows fewer, set `PROVIDER_STREAMS` to the real limit.

## What It Looks For

| Problem | What it means |
| --- | --- |
| No video | Nothing arrived in 25 seconds |
| Couldn't read the video | Something arrived, but it wasn't playable video |
| Slow to start | The first video took more than 10 seconds |
| Too slow to keep up | Video arrives slower than it plays, so it stops to load |
| Black screen | Every picture was black |
| Picture doesn't move | The same picture the whole time, like a "no event" card |
| No sound | Silent, or no sound at all |

One failure doesn't mean much. A login may have been busy, or the channel may only be on at certain times. A channel that failed is tried again after an hour. Look for ones that fail again and again.

The page also compares your channel groups and your provider logins, so you can see whether one works better than the others.

## What It Skips

Dividers, game channels with no game, and any channels hidden from Jellyfin.
