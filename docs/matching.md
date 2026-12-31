# How Matching Works

A missed match costs one extra stream. A wrong match puts someone on something they didn't choose. So each pair of channels gets one of three answers:

| Answer | What happens |
| --- | --- |
| The same | The guide proves it. People are moved to the channel already playing |
| Probably the same | It looks right, but the guide can't prove it. Nobody is moved unless the [video check](video-check.md) confirms it, or `CONFIDENCE` is `likely` |
| Different | Nobody is moved |

When several channels already playing are the same, people join [the best one](copies.md#the-best-one). An open stream that matches is used even if the channel picked has a better picture, because it saves a stream.

Channels whose [guide looks wrong](channels.md#channels-with-the-wrong-guide) are left out of steering.

## Copies of One Channel

"NFL Network", "NFL Network (Backup)", and "NFL Network 1080p" are treated as one channel, as long as their listings don't disagree.

If you pick a backup because the main channel is broken, you could be sent back to the main one while it's still open. Pick the backup again after 10 seconds to get it. To leave backups alone entirely, add `backup` to `NEVER_STEER`.

## Live Games

It looks for two teams in the title, subtitle, channel name, and description. For the NFL, NBA, NHL, and MLB, it knows each team's city, nickname, and common abbreviations. Other sports are matched by comparing names, so "Michigan" matches "Michigan Wolverines" but not "Michigan State".

The same two teams may also be in a replay, so matching teams isn't enough:

- If either listing is marked as a rerun, has an earlier air date or date in its text, or uses words like "replay" or "classic", it isn't matched with a live game.
- Both listings need a sign that they're live or new. Without one, the answer is probably the same.
- Start times must be within 75 minutes, which allows for channels that include the pregame show in the listing.
- "Game 3" and "Game 5" are different.

Some channels are named after a game, like "Lakers @ Celtics", and have no guide. They match a channel whose guide shows that game live. If the name has a date, it has to be today.

Races, fight cards, and tournaments that channels word differently are at most probably the same.

## Shows

The title must match, and the start times must be within three minutes. Then it needs proof that it's the same episode. It uses the first of these that both listings have:

1. Season and episode number
2. Episode name
3. First air date, for something new that also has the same description

If these differ, the shows are different. If neither listing says which episode it is, the answer is probably the same. A matching description doesn't count on its own, since many guides repeat one description for every episode.

Stations of one network, like CBS in two cities, also match when both listings are marked new and have the same start time and description. A listing dated today counts as new if the other one is marked new. This leaves out shows that air several new episodes a day, like Family Feud.

Some game shows use one episode name all week. So listings with the same name don't match if they first aired on different days, and only probably match if just one is marked new.

If the guide puts the episode name in the title, like "Hot Bench - Trash and Dash", it's read from there. A category and date at the end of the description, like "(Classic sport event) - 2020-06-08", are read too.

## Movies and Specials

Movies need the same title, start time, and release year or movie ID. Live specials need the same title, start time, and full description.

## Never Matched

- General titles, like "Local News", "Paid Programming", "Movie", or "College Basketball" with no teams
- Channels with nothing on, like "No Game Today" or "Next Game: Bulls @ Hawks at 7:00 PM"
- Local newscasts and weather, even with identical listings
- Channels in different languages
- 4K and non-4K channels, unless you set `SEPARATE_4K` to `false`
- Alternate broadcasts, like ManningCast, RedZone, or a kids' version
- A pregame or postgame show with the game itself
- Men's and women's games
- Channels named in `NEVER_STEER`

## What Viewers Notice

- Jellyfin shows the name of the channel they picked, even when the video comes from another one.
- To get the exact channel, they pick it again between 10 seconds and 2 minutes later. That helps when the shared channel looks bad or they want other commentary.
- When the program ends, they stay on the shared channel until they change channels.
- Jellyfin still counts each channel toward the tuner's simultaneous stream limit, so shared ones count separately there.

## Fixing a Wrong or Missed Match

The Activity page says why each choice was made. On the Live page, the small text under each channel shows what the guide says about it.

To see why two channels didn't match, open `http://my-server:9292/live/compare` and enter their names. To keep a channel out of matching, add part of its name to **Channels to leave alone** in Settings. For a listing it should have understood, open an issue with both channels' names, titles, and that small text.
