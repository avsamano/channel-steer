# channel-steer

When several people watch the same live event in Jellyfin on different channels, each channel uses its own stream from your provider. channel-steer spots that and sends them all to the channel that's already playing, so Dispatcharr uses one stream.

It sits between Jellyfin and Dispatcharr's HDHomeRun output. When someone opens a channel, it checks what's active, compares the guide listings, and answers with a redirect. The video goes straight from Dispatcharr to Jellyfin.

## Features

- Matches games by team, so "Buffalo Bills at New England Patriots" and "BUF @ NE" count as the same game
- Knows the NFL, NBA, NHL, and MLB teams, and compares names for other sports
- Matches other shows when the title, episode, and start time agree
- Keeps other languages, 4K channels, replays, and pregame shows separate
- Starts in log-only mode, so you can check its choices before it moves anyone
- Has a page that scans your guide and shows what it would group right now
- Gives you the exact channel if you pick it a second time
- Opens the channel you picked if a lookup fails

## Example

The log in steer mode, with ESPN already playing:

```
STEERED | SKY -> ESPN | same NFL game: Buffalo Bills / New England Patriots
normal | HGTV | ESPN: different titles
normal | SKY | picked twice, so giving the exact channel
```

## Quick Start

1. In Dispatcharr, edit an admin user and generate an API key.
2. Run the `avsamano/channel-steer` image from Docker Hub with `DISPATCHARR_URL` and `DISPATCHARR_API_KEY` set, port 9292 open, and a folder mapped to `/data`.
3. During some live games, open `http://my-server:9292/on-now` and check the groups.
4. In Jellyfin, change your HDHomeRun tuner's address to use port 9292 instead of Dispatcharr's port.
5. Watch the log at `http://my-server:9292/`. When its choices look right, set `MODE` to `steer`.

[Installing](https://github.com/avsamano/channel-steer/blob/main/docs/installing.md) covers Docker apps, Compose, and the command line.

## Documentation

| Page | What it covers |
| --- | --- |
| [Installing](https://github.com/avsamano/channel-steer/blob/main/docs/installing.md) | Running the container, connecting Jellyfin, settings, and updating |
| [How Matching Works](https://github.com/avsamano/channel-steer/blob/main/docs/matching.md) | What counts as the same broadcast, what viewers notice, and the limits |

## Development

```
pip install -e ".[dev]"
pytest
```

`channel_steer/matcher.py` decides whether two listings are the same broadcast. `channel_steer/app.py` is the web service. Neither needs any libraries beyond Python.

## Legal

This is an unofficial project, not affiliated with Dispatcharr, Jellyfin, or HDHomeRun. It includes no channels or streams.

Released under the [MIT License](https://github.com/avsamano/channel-steer/blob/main/LICENSE).
