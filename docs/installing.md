# Installing

## Requirements

- Dispatcharr, connected to Jellyfin as an HDHomeRun tuner
- Guide data in Dispatcharr for the channels you want matched
- A machine that runs Docker and that Jellyfin can reach

The published image runs on both Intel/AMD and ARM machines.

## Get an API Key

In Dispatcharr, edit an **admin** user and select **Generate API Key**. channel-steer uses it to read the active streams and the guide. Treat it like a password.

## Run the Container

The image is `avsamano/channel-steer` on Docker Hub. It's also on GitHub's registry as `ghcr.io/avsamano/channel-steer`.

### With a Docker App or Dashboard

Create a container from the `latest` tag of `avsamano/channel-steer` with these settings:

| Setting | Value |
| --- | --- |
| Environment variable `DISPATCHARR_URL` | Dispatcharr's address, like `http://my-server:9191` |
| Environment variable `DISPATCHARR_API_KEY` | The key you generated |
| Port | 9292 |
| Folder or volume mapping | A folder on your machine, mapped to `/data` in the container |
| Restart policy | Always, or unless stopped |

### With Docker Compose

1. Download [`docker-compose.yml`](../docker-compose.yml) and [`.env.example`](../.env.example) into a folder.
2. Rename `.env.example` to `.env` and fill in the first two settings.
3. Run `docker compose up -d`.

### With Docker on the Command Line

```
docker run -d --name channel-steer --restart unless-stopped \
  -e DISPATCHARR_URL=http://my-server:9191 \
  -e DISPATCHARR_API_KEY=your-key-here \
  -p 9292:9292 \
  --log-opt max-size=10m --log-opt max-file=3 \
  -v /path/to/channel-steer-data:/data \
  avsamano/channel-steer:latest
```

The container's log should show three lines starting with `check:` that end in `ok`. If the lineup check fails, look at Dispatcharr's network access settings, which can limit who may read the lineup.

## Connect Jellyfin

1. During some live games, open `http://my-server:9292/on-now` and check that the groups make sense. Jellyfin isn't involved yet. A long channel list can take a while to scan.

   ![The On Now page, with a live game and an episode of Friends grouped under The Same, and a listing with no episode number under Probably the Same](images/on-now.png)

2. In Jellyfin's dashboard, open the Live TV settings and note your HDHomeRun tuner's address, so you can go back to it.
3. Edit the tuner and change only the host and port. For example, `http://my-server:9191/hdhr` becomes `http://my-server:9292/hdhr`.
4. Run the **Refresh Guide** scheduled task.
5. Open `http://my-server:9292/` to see its decisions as people watch. Highlighted rows are matches.
6. When the matches look right, set `MODE` to `steer` and recreate the container.

If the tuner address includes a channel profile, like `/hdhr/Family`, set `LINEUP_PATH` to `/hdhr/Family/lineup.json`.

To stop using channel-steer, put the old tuner address back and run Refresh Guide again. While the tuner points at channel-steer, Jellyfin can't open new channels if the container is stopped.

## Settings

| Variable | Default | What it does |
| --- | --- | --- |
| `DISPATCHARR_URL` | None, required | Dispatcharr's address |
| `DISPATCHARR_PUBLIC_URL` | Same as `DISPATCHARR_URL` | The address Jellyfin should use for video, if it can't open the one above |
| `DISPATCHARR_API_KEY` | None | An admin user's API key. Without it, nothing is matched |
| `MODE` | `log` | `log` records matches without moving anyone. `steer` moves them |
| `CONFIDENCE` | `certain` | `certain` moves people only for proven matches. `likely` also accepts probable ones |
| `VERIFY` | `false` | `true` confirms probable matches by comparing the video. See [How Matching Works](matching.md) |
| `VERIFY_KEEP_FREE` | `1` | Provider streams to leave unused while checking video |
| `VERIFY_SECONDS` | `45` | How long each video check records, from 20 to 120 |
| `VERIFY_GAP_SECONDS` | `240` | Time between checks of the same two channels |
| `PROVIDER_STREAMS` | Read from Dispatcharr | How many streams your provider allows at once |
| `LINEUP_PATH` | `/hdhr/lineup.json` | The lineup Jellyfin uses. Only channels in it are matched |
| `NEVER_STEER` | None | Parts of channel names to leave alone, separated by commas |
| `START_TOLERANCE_MINUTES` | `75` | How far apart two listings of one game may start |
| `SEPARATE_4K` | `true` | Keeps 4K channels apart from the rest |
| `OVERRIDE_SECONDS` | `120` | How long you have to pick a channel again and get that exact one |
| `LOOKUP_TIMEOUT` | `4` | Seconds to spend looking for a match before opening the channel as picked |
| `PORT` | `9292` | The port inside the container |
| `DATA_DIR` | `/data` | Where the decision log is kept inside the container |
| `TZ` | `Etc/UTC` | Your time zone, for log times |
| `PUID` / `PGID` | `1000` | The user and group that own the data files |
| `LOG_LEVEL` | `INFO` | `DEBUG`, `INFO`, `WARNING`, or `ERROR` |

The pages on port 9292 have no login. Keep the port on your home network.

## Turning On the Video Check

`/on-now` has a list called Probably the Same. If channels you care about keep landing there, set `VERIFY` to `true` and recreate the container.

The check opens a second channel for about 45 seconds, which uses one of your provider's streams. It waits until enough streams are free, and stops as soon as someone opens a channel. Dispatcharr's tuner count tells it how many streams you have. If that number is higher than your provider allows, set `PROVIDER_STREAMS` to the real limit.

## Storage

| What | Most it can use |
| --- | --- |
| The decision log in `/data` | About 10 MB, in two files |
| Recordings for the video check | A few MB, deleted after each check |
| The container's log | 30 MB with the Compose file or command above. Otherwise, whatever Docker is set to allow, which may be unlimited |

If you create the container in a Docker app, look for a log size setting there, or set a limit for all containers in Docker's own settings.

Each update also leaves the old image behind. `docker image prune` removes images that no container uses and that have lost their tag.

## Updating

Pull the newest image and recreate the container, keeping the same `/data` folder. With Compose, that's `docker compose pull` and then `docker compose up -d`.

`latest` is always the newest full release. To stay on one version, use its number as the tag, like `0.1.0`.
