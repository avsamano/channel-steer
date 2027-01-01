# channel-steer Docs

channel-steer sends people watching the same thing in Jellyfin on different channels to one shared Dispatcharr stream. It can also repair the guide on its way to Jellyfin, list each live game once at the top of it, and sort the channels like a cable lineup. Start with Installing.

The pages are at `http://my-server:9292`:

| Page | What it has |
| --- | --- |
| Home | Whether everything works, what's playing, and what needs attention |
| Live | What's on several channels now, live events, and comparing two channels |
| Channels | Every channel and how it's doing, and copies |
| Activity | Steering decisions, streams, channel checks, and problems |
| Settings | The biggest choices, a page for each group of settings, and the export |

Each part has its own page in these docs.

| Page | What it covers |
| --- | --- |
| [Installing](installing.md) | Running the container, connecting Jellyfin, storage, and updating |
| [Settings](settings.md) | What each setting does, and using variables instead |
| [The Guide Repair](guide.md) | Filling in Jellyfin's Movies, Sports, Kids, and News rows |
| [Event Channels](events.md) | Listing each live game once, at the top of the guide |
| [Channel Order](channels.md) | Sorting channels into sections, choosing numbers, and hiding empty channels |
| [Abandoned Streams](streams.md) | Closing streams that Jellyfin leaves open, and timing how long channels take to start |
| [Problems](problems.md) | Finding out whether trouble comes from the provider, the server, or an app |
| [Channel Checks](checks.md) | Using idle streams to learn which channels work |
| [Copies](copies.md) | Listing several versions of one channel once, and opening the best |
| [Export](export.md) | One file with everything channel-steer knows, for getting help |
| [How Matching Works](matching.md) | What counts as the same broadcast, and what viewers notice |
| [The Video Check](video-check.md) | Confirming uncertain matches by comparing the video and sound |
