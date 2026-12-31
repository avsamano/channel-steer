# Settings

Set these as environment variables on the container, then recreate it. A blank value uses the default, and so does leaving the variable out.

| Variable | Default | What it does |
| --- | --- | --- |
| `DISPATCHARR_URL` | None, required | Dispatcharr's address |
| `DISPATCHARR_PUBLIC_URL` | Same as `DISPATCHARR_URL` | The address Jellyfin should use for video, if it can't open the one above |
| `DISPATCHARR_API_KEY` | None | An admin user's API key. Without it, nothing is matched |
| `MODE` | `log` | `log` records matches without moving anyone. `steer` moves them |
| `CONFIDENCE` | `certain` | `certain` moves people only for proven matches. `likely` also accepts probable ones |
| `VERIFY` | `false` | `true` confirms probable matches by comparing the video. See [The Video Check](video-check.md) |
| `VERIFY_KEEP_FREE` | `1` | Provider streams to leave unused while checking video |
| `VERIFY_SECONDS` | `45` | How long each video check records, from 20 to 120 |
| `VERIFY_GAP_SECONDS` | `240` | Time between checks of the same two channels |
| `PROVIDER_STREAMS` | Read from Dispatcharr | How many streams your provider allows at once |
| `LINEUP_PATH` | `/hdhr/lineup.json` | The lineup Jellyfin uses. Only channels in it are matched, and the `/guide` page reads the same profile |
| `LIST_PROGRAMS_ONCE` | `false` | `true` shows a program [once in each of Jellyfin's rows](guide.md#listing-each-program-once), not once for every channel that has it |
| `NEVER_STEER` | None | Parts of channel names to leave alone, separated by commas |
| `EVENT_CHANNELS` | `0` | How many [event channels](events.md) to add to the top of the guide, up to 50 |
| `FAVORITE_TEAMS` | None | Teams to put on the first event channels, separated by commas |
| `EVENT_FIRST_NUMBER` | `0.01` | The first event channel's number |
| `CHANNEL_ORDER` | `false` | `true` sorts channels into sections. See [Channel Order](channels.md) |
| `LOCAL_ZIP` | None | Your US ZIP code, to give [your local stations](channels.md#your-local-stations) their usual numbers. Needs `CHANNEL_ORDER` |
| `CHANNEL_NUMBERS` | None | Numbers you choose, like `4=NBC (Springfield),11=PBS`. Needs `CHANNEL_ORDER` |
| `HIDE_EMPTY` | `false` | `true` hides dividers, and game channels with no game |
| `HIDE_OTHER_LOCALS` | `false` | `true` hides [stations from other cities](channels.md#stations-from-other-cities). Needs `CHANNEL_ORDER` and `LOCAL_ZIP` |
| `CLOSE_ABANDONED` | `off` | `close` closes [streams nobody is watching](streams.md). `log` only records them. Needs the two Jellyfin settings |
| `JELLYFIN_URL` | None | Jellyfin's address, like `http://my-server:8096` |
| `JELLYFIN_API_KEY` | None | An API key from Jellyfin's dashboard |
| `ABANDONED_SECONDS` | `20` | How long a channel has to start playing once its video arrives, from 10 to 600 |
| `REFRESH_GUIDE` | `false` | `true` has Jellyfin [refresh its guide](guide.md#refreshing-by-itself) when something changed. Needs the two Jellyfin settings |
| `CHECK_CHANNELS` | `false` | `true` uses idle streams to [try your channels](checks.md) and records which ones work. Uses a lot of data |
| `PREFERRED_GROUPS` | None | Channel groups with the best versions, best first, separated by commas. Used to choose the main [copy](copies.md) of a channel |
| `CHECK_KEEP_FREE` | `1` | Provider streams the checks always leave free, at least 1 |
| `START_TOLERANCE_MINUTES` | `75` | How far apart two listings of one game may start |
| `SEPARATE_4K` | `true` | Keeps 4K channels apart from the rest |
| `OVERRIDE_SECONDS` | `120` | How long you have to pick a channel again and get that exact one |
| `LOOKUP_TIMEOUT` | `4` | Seconds to spend looking for a match before opening the channel as picked |
| `PORT` | `9292` | The port inside the container |
| `DATA_DIR` | `/data` | Where the decision log, stream log, channel checks, picture comparisons, event schedule, last guide refresh, channel numbers, and local stations are kept inside the container |
| `TZ` | `Etc/UTC` | Your time zone, for log times |
| `PUID` / `PGID` | `1000` | The user and group that own the data files |
| `LOG_LEVEL` | `INFO` | `DEBUG`, `INFO`, `WARNING`, or `ERROR` |

The pages on port 9292 have no login. Keep the port on your home network.
