# Settings

Open `http://my-server:9292/settings` to change these. Saving puts them to use right away, without recreating the container. Nobody's video is interrupted.

When a change affects Jellyfin's guide, the page says so. Jellyfin needs a [guide refresh](guide.md#refreshing-by-itself) before it shows.

The first page has the biggest choices, and changing one saves it right away. Everything else is on a page of its own, in the same groups as below, with a Save button.

![The Settings page, with a card each for steering, event channels, sorting, copies, channel checks, and abandoned streams](images/settings.png)

## Connections

| Setting | Default | What it does | Variable |
| --- | --- | --- | --- |
| Dispatcharr's address | None | Jellyfin has to be able to open it too, so don't use localhost. | `DISPATCHARR_URL` |
| Dispatcharr API key | None | From an admin user in Dispatcharr. Without it, nothing is matched. | `DISPATCHARR_API_KEY` |
| Jellyfin's address | None | Needed to close abandoned streams and refresh the guide. | `JELLYFIN_URL` |
| Jellyfin API key | None | From Jellyfin's dashboard, under API Keys. | `JELLYFIN_API_KEY` |
| Address Jellyfin uses for video | The same address | Only if Jellyfin can't open Dispatcharr's address above. | `DISPATCHARR_PUBLIC_URL` |
| Lineup | `/hdhr/lineup.json` | Change it if Jellyfin uses a channel profile, like /hdhr/Family/lineup.json. | `LINEUP_PATH` |
| Provider streams | From Dispatcharr | How many your provider allows at once. Leave it blank to use Dispatcharr's tuner count. | `PROVIDER_STREAMS` |

## Steering

| Setting | Default | What it does | Variable |
| --- | --- | --- | --- |
| Steering | Only record what it would do | Sends people watching the same thing to one shared stream. | `MODE` |
| [How sure to be](matching.md) | Only proven matches | Probable matches can sometimes be wrong. | `CONFIDENCE` |
| [Video check](video-check.md) | Off | Confirms probable matches by comparing the video. It uses an extra stream while someone is watching. | `VERIFY` |
| Channels to leave alone | None | Any channel with one of these in its name is never steered. | `NEVER_STEER` |
| Time to pick again | `120` | How many seconds you have to pick a channel again and get that exact one, or the next copy. | `OVERRIDE_SECONDS` |
| Start time difference | `75` | How many minutes apart two listings of one game may start. | `START_TOLERANCE_MINUTES` |
| Keep 4K apart | On | Never treats a 4K channel as the same as an ordinary one. | `SEPARATE_4K` |
| Time to look for a match | `4` | In seconds. After that, the channel opens as picked. | `LOOKUP_TIMEOUT` |
| Video check length | `45` | In seconds. | `VERIFY_SECONDS` |
| Time between video checks | `240` | In seconds, for the same two channels. | `VERIFY_GAP_SECONDS` |
| Streams the video check leaves free | `1` | While it runs. | `VERIFY_KEEP_FREE` |

## Guide and Events

| Setting | Default | What it does | Variable |
| --- | --- | --- | --- |
| [List each program once](guide.md#listing-each-program-once) | Off | In Jellyfin's rows, instead of once for every channel that has it. | `LIST_PROGRAMS_ONCE` |
| [Refresh Jellyfin's guide by itself](guide.md#refreshing-by-itself) | Off | When your channels or guide change. Needs Jellyfin's address and key. | `REFRESH_GUIDE` |
| [Event channels](events.md) | `0` | Lists each live game once at the top of the guide. 0 is off. | `EVENT_CHANNELS` |
| [4K event channels](events.md#games-in-4k) | `0` | Lists games that have a 4K channel a second time, in 4K. They're hidden while there aren't any. 0 is off. | `UHD_EVENT_CHANNELS` |
| [Keep clutter out of Jellyfin's rows](guide.md#keeping-clutter-out) | On | Paid programming, listings with nothing on, other languages, and channels that keep failing. They stay in the guide. | `TIDY_ROWS` |
| Favorite teams | None | Their games go on the first event channels. | `FAVORITE_TEAMS` |
| First event channel's number | `0.01` | The rest are numbered up from it. | `EVENT_FIRST_NUMBER` |

## Channels

| Setting | Default | What it does | Variable |
| --- | --- | --- | --- |
| [Sort channels](channels.md) | Off | Into sections, like a cable lineup. | `CHANNEL_ORDER` |
| [Your ZIP code](channels.md#your-local-stations) | None | Gives your local stations their usual numbers. It's sent to wheresiton.com to look them up. Needs sorting. | `LOCAL_ZIP` |
| [Numbers you choose](channels.md#choose-your-own-numbers) | None | Needs sorting. You can also set one on a channel's own page. | `CHANNEL_NUMBERS` |
| Hide empty channels | Off | Dividers, game channels with no game, and events that are over. | `HIDE_EMPTY` |
| [Hide stations from other cities](channels.md#stations-from-other-cities) | Off | Needs sorting and your ZIP code. | `HIDE_OTHER_LOCALS` |
| [Combine copies](copies.md) | Off | Lists several copies of a channel once, and opens the best one. Needs channel checks. See what it would do on the Copies page. | `COMBINE_COPIES` |
| Preferred groups | None | Your favorite channel groups, best first. They decide between [copies](copies.md#the-best-one), or channels with one game, that work and look about the same. | `PREFERRED_GROUPS` |
| [Hide dead channels](channels.md#hiding-dead-channels) | Off | Ones that have failed for 3 days while something was on. They come back when they work. Needs channel checks. | `HIDE_DEAD` |
| Channels never to combine | None | Any channel with one of these in its name. | `KEEP_APART` |

## Checks

| Setting | Default | What it does | Variable |
| --- | --- | --- | --- |
| [Check channels](checks.md) | Off | Uses idle streams to try your channels and learn which work. It uses a lot of data. | `CHECK_CHANNELS` |
| [Abandoned streams](streams.md) | Off | Ones Jellyfin leaves open with nobody watching. Needs Jellyfin's address and key. | `CLOSE_ABANDONED` |
| Streams the checks leave free | `1` | Always at least 1. | `CHECK_KEEP_FREE` |
| [Record how streams play](problems.md#what-it-records) | On | Helps find what's behind a problem. It opens no streams, and the files have a size limit. | `RECORD_PLAYBACK` |
| Time to start playing | `20` | How many seconds a channel has to start once its video arrives. | `ABANDONED_SECONDS` |

## Using Variables Instead

Every setting can also be an environment variable on the container, with the name in the last column. That's how they were set before version 0.6.0.

The variables are used until you save a setting for the first time. They fill the pages in, so nothing else changes when you save. After that the pages are in charge, and the variables do nothing. The first page lists the ones you can remove.

Switches are `true` or `false`. Lists are separated by commas. These have their own values:

| Variable | Values |
| --- | --- |
| `MODE` | `log` or `steer` |
| `CONFIDENCE` | `certain` or `likely` |
| `CLOSE_ABANDONED` | `off`, `log`, or `close` |
| `CHANNEL_NUMBERS` | Numbers and names, like `4=NBC (Springfield),11=PBS` |

To go back to variables, delete `settings.json` from the `/data` folder and restart the container.

## Only on the Container

| Variable | Default | What it does |
| --- | --- | --- |
| `PORT` | `9292` | The port inside the container |
| `DATA_DIR` | `/data` | Where channel-steer keeps its files inside the container |
| `TZ` | `Etc/UTC` | Your time zone, for log times |
| `PUID` / `PGID` | `1000` | The user and group that own the data files |
| `LOG_LEVEL` | `INFO` | `DEBUG`, `INFO`, `WARNING`, or `ERROR` |

## Keeping It Private

The pages have no password, so anyone who can open them can change the settings. Keep the port on your home network.

Saved API keys are never shown on the page. If you change Dispatcharr's or Jellyfin's address, you have to enter its key again, so nobody can send a saved key somewhere else. The keys are in `settings.json` in the `/data` folder, which only the user in `PUID` can read. The [export](export.md) leaves them out.
