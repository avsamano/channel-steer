# How Matching Works

A missed match costs one extra stream. A wrong match puts someone on something they didn't choose. So each pair of channels gets one of three answers:

| Answer | What happens |
| --- | --- |
| The same | The guide proves it. People are moved to the channel already playing |
| Probably the same | It looks right, but the guide can't prove it. Nobody is moved unless the video check confirms it, or `CONFIDENCE` is `likely` |
| Different | Nobody is moved |

## Live Games

It looks for two teams in the title, subtitle, channel name, and description. For the NFL, NBA, NHL, and MLB, it knows each team's city, nickname, and common abbreviations. Other sports are matched by comparing names, so "Michigan" matches "Michigan Wolverines" but not "Michigan State".

The same two teams may also be in a replay, so matching teams isn't enough:

- If either listing is marked as a rerun, has an earlier air date or date in its text, or uses words like "replay" or "classic", it isn't matched with a live game.
- Both listings need a sign that they're live or new. Without one, the answer is probably the same.
- Start times must be within 75 minutes, which allows for channels that include the pregame show in the listing.
- "Game 3" and "Game 5" are different.

Races, fight cards, and tournaments that channels word differently are at most probably the same.

## Shows

The title must match, and the start times must be within three minutes. Then it needs proof that it's the same episode. It uses the first of these that both listings have:

1. Season and episode number
2. Episode name
3. First air date

If these differ, the shows are different. If neither listing says which episode it is, the answer is probably the same. A matching description doesn't count, since many guides repeat one description for every episode.

## Movies and Specials

Movies need the same title, start time, and release year or movie ID. Live specials need the same title, start time, and full description.

## Never Matched

- General titles, like "Local News", "Paid Programming", "Movie", or "College Basketball" with no teams
- Local newscasts and weather, even with identical listings
- Channels in different languages
- 4K and non-4K channels, unless you set `SEPARATE_4K` to `false`
- Alternate broadcasts, like ManningCast, RedZone, or a kids' version
- A pregame or postgame show with the game itself
- Men's and women's games
- Channels named in `NEVER_STEER`

## The Video Check

With `VERIFY` on, channel-steer tests the pairs that are probably the same. While someone watches the first channel, it records about 45 seconds of both and compares them.

Two channels never match exactly, so it ignores what channels change:

| Difference | How it's handled |
| --- | --- |
| Logos and score boxes | It compares movement, and things that stay still have none. It also skips the edges of the picture |
| A delay between channels | It tries every delay up to about 35 seconds |
| Different ads | It needs only 8 seconds that agree. If an ad break hides the match, it tries again a few minutes later |
| Different commentary | Matching video or matching sound is enough on its own |
| Picture quality and volume | It uses a tiny gray picture, and compares pitch changes instead of loudness |

The sound comparison follows Haitsma and Kalker, [A Highly Robust Audio Fingerprinting System](https://archives.ismir.net/ismir2002/paper/000014.pdf) (ISMIR 2002). Section 4.2 describes the pitch bands and frame sizes, and section 4.3 the limit on how many bits may differ. The paper allows 35 percent, and channel-steer allows 30 to be stricter.

Two channels can also show the same ad or theme song at once. To rule that out, it needs two matches at least four minutes apart. After four misses in a row, it stops checking that pair until the next program.

The check never overrules the guide. If the guide says two episodes are different, they stay different.

It can't match two separate productions of one game, like the home and away broadcasts, because the cameras are different. Those are only matched when the guide proves the game is the same.

## What Viewers Notice

- Jellyfin shows the name of the channel they picked, even when the video comes from another one.
- To get the exact channel, they pick it again between 10 seconds and 2 minutes later. That helps when the shared channel looks bad or they want other commentary.
- When the program ends, they stay on the shared channel until they change channels.
- Jellyfin still counts each channel toward the tuner's simultaneous stream limit, so shared ones count separately there.

## Fixing a Wrong or Missed Match

The decision log at `http://my-server:9292/` says why each choice was made. To keep a channel out of matching, add part of its name to `NEVER_STEER`. For a listing it should have understood, open an issue with both channels' titles, subtitles, and start times.
