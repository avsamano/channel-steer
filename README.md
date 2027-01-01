# channel-steer

When several people watch the same thing in Jellyfin on different channels, each channel uses its own stream from your provider. channel-steer spots that and sends them all to the channel that's already playing, so Dispatcharr uses one stream.

It sits between Jellyfin and Dispatcharr's HDHomeRun output. When someone opens a channel, it checks what's active, compares the guide listings, and answers with a redirect. The video goes straight from Dispatcharr to Jellyfin.

## Features

- Matches live games by team, so "Buffalo Bills at New England Patriots" and "BUF @ NE" count as the same game
- Tells a live game from a replay of the same two teams
- Matches shows only when it's the same episode, and movies only when it's the same movie
- Ignores listings like "Local News" and "Paid Programming" that every station uses
- Keeps other languages, 4K channels, alternate broadcasts, and pregame shows separate
- Can compare the actual video and sound when the guide isn't enough (off by default)
- Starts in log-only mode, so you can check its choices before it moves anyone
- Has a page that scans your guide and shows what it would group right now
- Gives you the exact channel if you pick it a second time
- Opens the channel you picked if a lookup fails
- Fills in Jellyfin's Movies, Sports, Kids, and News rows when your guide keeps its categories in the descriptions
- Can show each program once in those rows, even if several channels have it (off by default)
- Keeps paid programming, empty listings, and channels that don't work or aren't in English out of those rows
- Can have Jellyfin refresh its guide whenever something in it changed (off by default)
- Can add event channels to the top of the guide that list each live game once, and again in 4K if a channel has it (off by default)
- Can sort your channels like a cable lineup, put your local stations on their usual numbers, and hide empty channels and other cities' stations (off by default)
- Can close streams that Jellyfin leaves open with nobody watching (off by default)
- Can use idle streams to learn which channels work, and uses that to open better ones (off by default)
- Can list several copies of one channel once, and open the one that works and has the best picture (off by default)
- Can hide channels that have been dead for days (off by default)
- Notices channels that have another channel's guide, finds out what they really are when it can, and corrects their guide
- Records how streams play, and sorts problems by whether they come from the provider, the server, or an app
- Has its settings on a page of their own, so changing one doesn't mean recreating the container

## Example

The log in steer mode, while one person watches Sports One and another watches Comedy East:

<img src="https://raw.githubusercontent.com/avsamano/channel-steer/main/docs/images/decisions.png" alt="The decision log. Sports Two UK was moved to Sports One for the same live game, and Comedy West to Comedy East for the same episode. A replay, a different episode, and local news were left alone" width="800">

## Quick Start

1. In Dispatcharr, edit an admin user and generate an API key.
2. Run the `avsamano/channel-steer` image from Docker Hub with port 9292 open and a folder mapped to `/data`.
3. Open `http://my-server:9292`, enter Dispatcharr's address and the key, and save.
4. During some live games, open the **Live** page and check the groups.
5. In Jellyfin, change your HDHomeRun tuner's address to use port 9292 instead of Dispatcharr's port.
6. Watch the **Activity** page. When its choices look right, turn on **Steering** in Settings.

[Installing](https://github.com/avsamano/channel-steer/wiki/Installing) covers Docker apps, Compose, and the command line.

## Documentation

The full docs are on the [Wiki](https://github.com/avsamano/channel-steer/wiki). They're built from the [`docs/`](https://github.com/avsamano/channel-steer/tree/main/docs) folder, so edit them there.

| Page | What it covers |
| --- | --- |
| [Installing](https://github.com/avsamano/channel-steer/wiki/Installing) | Running the container, connecting Jellyfin, storage, and updating |
| [Settings](https://github.com/avsamano/channel-steer/wiki/Settings) | What each setting does, and using variables instead |
| [The Guide Repair](https://github.com/avsamano/channel-steer/wiki/The-Guide-Repair) | Filling in Jellyfin's Movies, Sports, Kids, and News rows |
| [Event Channels](https://github.com/avsamano/channel-steer/wiki/Event-Channels) | Listing each live game once, at the top of the guide |
| [Channel Order](https://github.com/avsamano/channel-steer/wiki/Channel-Order) | Sorting channels into sections, choosing numbers, and hiding empty channels |
| [Abandoned Streams](https://github.com/avsamano/channel-steer/wiki/Abandoned-Streams) | Closing streams that Jellyfin leaves open, and timing how long channels take to start |
| [Channel Checks](https://github.com/avsamano/channel-steer/wiki/Channel-Checks) | Using idle streams to learn which channels work |
| [Copies](https://github.com/avsamano/channel-steer/wiki/Copies) | Listing several versions of one channel once, and opening the best |
| [How Matching Works](https://github.com/avsamano/channel-steer/wiki/How-Matching-Works) | What counts as the same broadcast, and what viewers notice |
| [The Video Check](https://github.com/avsamano/channel-steer/wiki/The-Video-Check) | Confirming uncertain matches by comparing the video and sound |

## Development

It's written in Rust. Some tests need FFmpeg.

```
cargo test
DATA_DIR=. cargo run
```

| File | What it holds |
| --- | --- |
| `matcher.rs` | Deciding whether two listings are the same broadcast |
| `listing.rs` | Reading a guide entry, and telling live from replay |
| `teams.rs` | Team names and abbreviations |
| `fingerprint.rs` | Comparing the video and sound of two recordings |
| `verify.rs` | When to record, and how many matches to require |
| `steer.rs` | Choosing the channel to open |
| `guide.rs` | Repairing the guide on its way to Jellyfin |
| `events.rs` | Planning the event channels |
| `order.rs` | Sorting and numbering the channels |
| `locals.rs` | Looking up the local stations for a ZIP code |
| `zones.rs` | Finding a station's time zone from its name |
| `sport.rs` | Naming the sport or league of a game |
| `web.rs` | The redirects, the lineup, and starting over when settings change |
| `pages.rs`, `ui.rs` | The pages, and the layout they share |
| `settings.rs`, `config.rs` | The settings, their page, and what they mean |
| `scan.rs`, `digest.rs` | Reading what's on now, and the whole guide |
| `abandoned.rs` | Closing streams nobody is watching |
| `refresh.rs` | Having Jellyfin refresh its guide |
| `copies.rs`, `combined.rs` | Finding copies of a channel by what they show, and combining them |
| `pairs.rs` | Remembering which channels' pictures matched |
| `watch.rs`, `logs.rs`, `trouble.rs` | Recording how streams play, and where problems come from |
| `export.rs` | Putting everything in one file |
| `doubts.rs` | Noticing channels with the wrong guide |
| `probe.rs` | Trying channels with idle streams |
| `dispatcharr.rs`, `jellyfin.rs` | Dispatcharr's and Jellyfin's APIs |

To add a case to the matcher, put the two listings in `tests/matching.rs`. After changing `Cargo.lock`, run `python tools/third_party.py` to update the library licenses.

The pictures in this README and the docs come from the program's own pages, made by `tools/docs_images.py`. A workflow remakes them when those pages change.

## Legal

This is an unofficial project, not affiliated with Dispatcharr, Jellyfin, or HDHomeRun. It includes no channels or streams.

Copyright (C) 2026 avsamano. Released under the [GNU Affero General Public License v3.0](https://github.com/avsamano/channel-steer/blob/main/LICENSE). Anyone can use, change, and share it. Whoever runs a changed version for other people, including over a network, must offer them its source code under the same license.

The libraries it's built with keep their own licenses, listed in [`THIRD-PARTY-LICENSES.txt`](https://github.com/avsamano/channel-steer/blob/main/THIRD-PARTY-LICENSES.txt). The Docker image also includes FFmpeg from Alpine Linux, which is a separate program under the GPL.
