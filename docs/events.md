# Event Channels

A big game can be on dozens of your channels at once, and the rest of the guide hides it. Event channels are a few extra channels at the top of the guide, named "Live Event 1", "Live Event 2", and so on. Each live game is listed on them once, with its sport or league and its teams, like "NHL: Boston Bruins at Ottawa Senators".

Opening one takes you to a real channel that has the game. If someone is already watching it on any of its channels, you join theirs, so it uses one stream. This works in every Jellyfin app, because they look like ordinary channels.

## See What They Would Show

Open `http://my-server:9292/live/events`. It lists the games for the next day, which event channel each one is on, and which real channels have it. This works before you turn them on.

![The Live Events page, with two live games, their event channels, and the real channels showing each one](images/events.png)

## Turn Them On

1. On the [Settings page](settings.md), set **Event channels** to how many you want, and save. Between 10 and 20 covers a busy evening.
2. Point Jellyfin's tuner at channel-steer, as in [Installing](installing.md).
3. Point Jellyfin's guide at channel-steer, as in [The Guide Repair](guide.md).
4. Run the **Refresh Guide** scheduled task.

Both the tuner and the guide have to come from channel-steer. The tuner adds the channels, and the guide fills them in.

To remove them, set it to 0 and run Refresh Guide again.

Steering doesn't affect event channels. They join a game that's already open even when steering only records, since nobody is being moved off a channel they picked.

## Which Games Go First

1. Teams in `FAVORITE_TEAMS`, like `Lakers, Yankees, Michigan`
2. NFL, NBA, NHL, and MLB games
3. Everything else, starting with what's on the most channels

The first ones get the lowest numbers. When there are more games than event channels, the last ones are left out. A game keeps its place when the guide changes, so a recording you set stays on the right game. The one exception is when they're all full. Then a favorite or big league game can replace a smaller one, starting with those that haven't begun.

## What Counts as a Live Game

The guide has to mark it live, and it has to name two teams or be a big event like a UFC card, a WWE show, or a race. These are left out:

- Replays, highlights, and games shown again later the same day
- Pregame and postgame shows, and studio shows
- Alternate broadcasts, like ManningCast or RedZone
- Games the guide doesn't name, like "College Basketball"

Spanish and other language versions aren't used when there's an English one.

## Which Channel Opens

If someone is already watching the game on any channel, it joins them, so it doesn't use another stream. While **Keep 4K apart** is on, it doesn't join a 4K stream, since some players can't show it.

If nobody is watching the game yet, it opens the best channel that has it. With [channel checks](checks.md) on, that's the one that works and has the best picture, in [the same order as copies](copies.md#the-best-one).

Without checks, channels from your **Preferred groups** come first, then the order in your lineup. 4K and backup channels come last.

Channels with [the wrong guide](channels.md#channels-with-the-wrong-guide) aren't used, unless the checks found out what they really are. Those and ones that may have the wrong guide come last.

If the picture is bad, go back and pick the event again between 10 seconds and 2 minutes later. It tries the next channel that has the game, and the one you left gets checked.

An event channel opens up to 30 minutes before the game, and for an hour after it's scheduled to end.

Games often run late, so each one stays in the guide for 30 minutes past its scheduled end, unless another game starts on that channel first. When there are enough event channels, games on the same one are at least an hour apart. When there aren't, the big leagues and your favorite teams get the most room. To give every game more room, raise `EVENT_CHANNELS`.

The rest of the time it has nothing to open, and Jellyfin shows a playback error.

## Games in 4K

Some games are also on a 4K channel. Set **4K event channels** to list those a second time, on channels named "4K Event 1", "4K Event 2", and so on, with "(4K)" after the title. The ordinary listing stays, so everyone can pick the one their TV can show. It's off by default. Few games are in 4K, so 2 to 5 is enough.

- **What counts as 4K** is what [channel checks](checks.md) measure. A channel that hasn't been checked goes by its name, and ones with a game coming are checked first.
- **It opens** the best 4K channel that works. If none do, it opens the game in HD.
- **People share a stream** only with others watching in 4K.
- **They're hidden** while they have no games. When a guide brings a new game, Jellyfin needs one more refresh to add the channel. If **Refresh Jellyfin's guide by itself** is on, that happens within a few minutes. If not, run **Refresh Guide** a second time.

They're numbered right after the other event channels, so with 20 of those, the first one is 0.21.

## Channel Numbers

Event channels are numbered 0.01, 0.02, and so on, which puts them above channel 1 without using any of your numbers. To use others, change **First event channel's number** on the Settings page. [Channel Order](channels.md) never gives their numbers to a real channel. With `900`, they're 900, 901, and up. An event channel whose number a real channel already has is left out.

Choose the numbers before anyone makes these channels favorites. Jellyfin treats a channel with a new number as a new channel.
