# Abandoned Streams

Jellyfin opens a channel before the player starts, and closes it when the player says it stopped. If someone backs out while a channel is still loading, the player never started, so Jellyfin can leave the stream open with nobody watching. Each one uses a stream from your provider until someone closes it by hand.

channel-steer can close them. It compares the streams open in Dispatcharr with what Jellyfin says people are watching.

## Turning It On

1. In Jellyfin's dashboard, open **API Keys** and create one.
2. On the [Settings page](settings.md), enter Jellyfin's address and the key, and select **Test Jellyfin**.
3. Set **Abandoned streams** to **Only record what it would close**, and save.4. Use Jellyfin as usual for a day or two. Then open `http://my-server:9292/activity/streams` and check that nobody was watching the streams it would have closed.
5. Change it to **Close them**.

Jellyfin's API keys can do anything an administrator can, so keep it private. channel-steer uses it only to read who's playing what, which channels are being recorded, and to start its Refresh Guide task if you turn that on.

## When Streams Close

| What happens | When it closes |
| --- | --- |
| Someone stops watching or changes channels, and Jellyfin doesn't close the old one | About 10 seconds later |
| The video arrived, but nobody started watching | After 20 seconds, or the **Time to start playing** in Settings |
| No video has arrived | Dispatcharr gives up by itself, after a minute unless you changed its settings |
| The player crashed or lost power | 5 to 10 minutes later, when Jellyfin notices |

When every provider stream is in use, picking a channel closes the stream that's been abandoned longest, and doesn't wait for those times. The stream only needs to have had video for 10 seconds with nobody watching. A player that stopped answering a minute ago counts as gone too.

## What It Leaves Alone

- Streams with anyone watching or paused, including people who were sent there from another channel
- Channels Jellyfin is recording
- Streams that another app is using
- Channels that are still waiting for their first video

It closes nothing while Jellyfin isn't answering, or while someone is watching a channel it can't tie to a stream. That can happen after channel-steer restarts, because it no longer knows who was sent where. It clears up when they change channels.

A phone that puts Jellyfin to sleep for more than 5 minutes looks like it stopped watching. If the stream closes, pick the channel again.

## The Streams Page

`http://my-server:9292/activity/streams` shows what's open now and what was closed. It also times each channel from the pick to the first video, and to playing:

- **No first video** means nothing arrived from the provider.
- **A long wait for the first video** means the channel or the provider login was slow.
- **A long wait between the first video and playing** is Jellyfin or the player.

If an app's longest time from video to playing is close to 20 seconds, raise **Time to start playing** so its channels don't close just before they start.
