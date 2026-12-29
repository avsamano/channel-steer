# How Matching Works

A missed match costs one extra stream. A wrong match puts someone on a show they didn't choose. When channel-steer isn't sure, it opens the channel that was picked.

## Games

It looks for two teams in the title, subtitle, channel name, and description. Both listings must have the same two teams and start within 75 minutes of each other, which allows for channels that list the pregame show as part of the game.

For the NFL, NBA, NHL, and MLB, it knows each team's city, nickname, and common abbreviations. If a listing could mean more than one game, like "New York at Los Angeles", it isn't matched. Other sports are matched by comparing names, so "Michigan" matches "Michigan Wolverines" but not "Michigan State".

Events without two sides, like races and fight cards, follow the rules for other shows.

## Other Shows

The title must be the same and the start times within five minutes. The episode name must also match. If there's no episode name, the description must match instead. General titles like "Local News" are never matched.

## Always Kept Separate

- Channels in different languages, judged by the channel's name
- 4K and non-4K channels, unless you change `SEPARATE_4K`
- Replays, highlights, and pregame or postgame shows
- Men's and women's games
- Channels named in `NEVER_STEER`

## What Viewers Notice

- Jellyfin shows the name of the channel they picked, even when the video comes from another one.
- To get the exact channel, they pick it again between 10 seconds and 2 minutes later. That helps when the shared channel looks bad or they want other commentary.
- When the event ends, they stay on the shared channel until they change channels.
- Jellyfin still counts each channel toward the tuner's simultaneous stream limit, so shared ones count separately there.

## Fixing a Wrong or Missed Match

The decision log at `http://my-server:9292/` says why each choice was made. To keep a channel out of matching, add part of its name to `NEVER_STEER`. For a listing it should have understood, open an issue with both channels' titles, subtitles, and start times.
