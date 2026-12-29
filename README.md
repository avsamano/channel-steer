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

## Example

The log in steer mode, with ESPN and TBS already playing:

```
STEERED | Sky Sports NFL -> ESPN | same live event (NFL game, buffalo bills and new england patriots)
normal | NFL Network | ESPN: same teams, but one is a replay; TBS: different titles
normal | CW | TBS: different episodes (S5E14 and S5E15); ESPN: different titles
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
| [How Matching Works](https://github.com/avsamano/channel-steer/blob/main/docs/matching.md) | What counts as the same broadcast, the video check, and what viewers notice |

## Development

It's written in Rust. The tests need nothing else installed.

```
cargo test
cargo run
```

| File | What it holds |
| --- | --- |
| `matcher.rs` | Deciding whether two listings are the same broadcast |
| `listing.rs` | Reading a guide entry, and telling live from replay |
| `teams.rs` | Team names and abbreviations |
| `fingerprint.rs` | Comparing the video and sound of two recordings |
| `verify.rs` | When to record, and how many matches to require |
| `steer.rs` | Choosing the channel to open |
| `scan.rs`, `web.rs` | The guide scan, the pages, and the redirects |
| `dispatcharr.rs` | Dispatcharr's API |

To add a case to the matcher, put the two listings in `tests/matching.rs`.

## Legal

This is an unofficial project, not affiliated with Dispatcharr, Jellyfin, or HDHomeRun. It includes no channels or streams.

Released under the [GNU Affero General Public License v3.0](https://github.com/avsamano/channel-steer/blob/main/LICENSE). If you share a changed version, or run one that other people use, you have to offer them its source code under the same license.
