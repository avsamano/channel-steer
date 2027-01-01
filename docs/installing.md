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

You can also leave out both variables and enter them on the Settings page after it starts. Every other setting is there too.

Some apps choose the outside port for you. If yours isn't 9292, use that number wherever these pages say 9292.

### With Docker Compose

1. Download [`docker-compose.yml`](../docker-compose.yml) into a folder.
2. Run `docker compose up -d`.
3. Open `http://my-server:9292` and enter Dispatcharr's address and API key.

To use environment variables instead, see [Settings](settings.md#using-variables-instead). [`.env.example`](../.env.example) lists the common ones.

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

1. During some live games, open `http://my-server:9292/live` and check that the groups make sense. Jellyfin isn't involved yet. A long channel list can take a while to scan.

   ![The On Now page, with a live game and an episode of Friends grouped under The Same, and a listing with no episode number under Probably the Same](images/on-now.png)

2. In Jellyfin's dashboard, open the Live TV settings and note your HDHomeRun tuner's address, so you can go back to it.
3. Edit the tuner and change only the host and port. For example, `http://my-server:9191/hdhr` becomes `http://my-server:9292/hdhr`.
4. Run the **Refresh Guide** scheduled task.
5. Open `http://my-server:9292/activity` to see its decisions as people watch. Highlighted rows are matches.
6. When the matches look right, open **Settings** and set **Steering** to **On**.

To fill in Jellyfin's Movies, Sports, Kids, and News rows, see [The Guide Repair](guide.md). To list each live game once at the top of the guide, see [Event Channels](events.md). To sort the channels like a cable lineup, see [Channel Order](channels.md).

If the tuner address includes a channel profile, like `/hdhr/Family`, set **Lineup** to `/hdhr/Family/lineup.json` on the Settings page. It's under **More** in Connections.

To stop using channel-steer, put the old tuner address back and run Refresh Guide again. While the tuner points at channel-steer, Jellyfin can't open new channels if the container is stopped.

## If Live Channels Start Slowly

This comes from Jellyfin, with or without channel-steer. When Jellyfin runs in Docker, it can give players its internal Docker address, which they can't reach. The player tries it, fails, and starts over, which can add several seconds or more.

To check, play a live channel and open **Playback Info**. If it says Remuxing, and the reason is an error starting direct playback, this is probably the cause.

On Jellyfin 12.0 and later:

1. In the dashboard, open **Networking** and find **Published Server URI**. Write down what's there now, in case you want to go back.
2. Enter the address you open Jellyfin with at home, like `http://192.0.2.10:8096`. If you've set a **Base URL**, add it to the end.
3. Turn on **Use same published server URI for internal and external access** and save. You don't need to restart.
4. Stop the channel and open it again. Playback Info should say Direct Playing.

If the container has a `JELLYFIN_PublishedServerUrl` variable, change that instead, because it overrides this setting. On Jellyfin 10.11 and earlier, the setting doesn't affect live TV. Update Jellyfin, or run its container on the host network.

People watching from outside your home can't reach a home address, so this doesn't speed things up for them. The Android app also says Transcode when Jellyfin is only remuxing. The dashboard shows which one it is.

## Settings

Change them at `http://my-server:9292/settings`. [Settings](settings.md) explains each one.

## Storage

| What | Most it can use |
| --- | --- |
| The decision log in `/data` | About 10 MB, in two files |
| The stream log in `/data` | About 2 MB, in two files |
| The channel checks in `/data` | A few MB. Each channel keeps its last 12 results |
| Picture comparisons in `/data` | Under 1 MB. It keeps the last 3,000 |
| How long copies have matched in `/data` | Under 1 MB. It keeps up to 5,000 pairs |
| Which copies are combined in `/data` | Under 1 MB. It only has channels in your lineup |
| Your settings in `/data` | A few KB. Each save replaces it |
| The event channels' schedule in `/data` | Under 1 MB. Each new guide replaces it |
| What the guide says about your channels in `/data` | Under 1 MB. Each reading of the guide replaces it |
| Which guides look wrong in `/data`, and your answers | Under 1 MB. It only has channels in your lineup, and up to 2,000 answers |
| How streams played in `/data`, every 10 seconds someone watches | About 8 MB, in two files |
| Each viewing, Dispatcharr's events, and answer times in `/data` | About 6 MB, two files for each |
| [Problem reports](problems.md) in `/data` | About 10 MB. It keeps the newest 25 |
| The log in `/data` | About 4 MB, in two files |
| The channel numbers in `/data` | Under 1 MB. Each number is in it once at most |
| Your local stations in `/data` | A few KB. Each lookup replaces it |
| Recordings for comparing pictures | A few MB, deleted after each comparison |
| Recent log lines in memory, for the [export](export.md) | About 1 MB |
| The latest export in memory | About 20 MB, for 10 minutes |
| The container's log | 30 MB with the Compose file or command above. Otherwise, whatever Docker is set to allow, which may be unlimited |

If you create the container in a Docker app, look for a log size setting there, or set a limit for all containers in Docker's own settings.

Each update also leaves the old image behind. `docker image prune` removes images that no container uses and that have lost their tag.

## Updating

Pull the newest image and recreate the container, keeping the same `/data` folder. With Compose, that's `docker compose pull` and then `docker compose up -d`.

`latest` is always the newest full release. To stay on one version, use its number as the tag, like `0.1.0`.
