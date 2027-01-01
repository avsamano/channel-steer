# Problems

The page at `http://my-server:9292/activity/problems` shows what looks wrong, and where it most likely comes from. It's under Activity.

## Something Went Wrong

Press this button while something is wrong, or right after. You can add a note, like "the picture froze in the den". It saves what was going on for the last 10 minutes:

- Every stream and player, and how busy the server was
- What Dispatcharr noted, like lost connections
- What Jellyfin's and Dispatcharr's logs say

The reports go in the [export](export.md), so someone can look into them later. The newest 25 are kept.

## Where Problems Come From

| On the page | What it means | What it goes by |
| --- | --- | --- |
| Settings | Settings that are wrong, or don't go together | Your settings here, and the ones in Jellyfin and Dispatcharr |
| Your Provider | Video stopped, came too slowly, or never came | Dispatcharr's speed, and its record of reconnects, buffering, and backups |
| Your Server | Jellyfin couldn't convert video as fast as it plays | How many frames Jellyfin converts each second |
| The Apps People Watch On | An app needs a channel converted, or it fell behind | Why Jellyfin converts it, and how far each player gets. If the provider and the server look fine, it's often Wi-Fi |
| Jellyfin and Dispatcharr | One of them is slow to answer, or has errors | How long each answer takes |
| Not Sure | People left a channel right away | Nothing else explains it |

It looks back 4 days. The causes are a best guess, since nothing can see a TV's Wi-Fi or its picture.

Problems during [channel checks](checks.md) aren't listed here. Only the ones while someone was watching are.

## What It Records

channel-steer asks Dispatcharr and Jellyfin how things are going every 10 seconds while someone watches live TV, and every 2 seconds while a channel starts. It opens no streams of its own, and everything stays in your `/data` folder.

People are called "Viewer 1", "Viewer 2", and so on. Their names, devices' names, and addresses aren't saved here. The reports have parts of Jellyfin's and Dispatcharr's logs, which can have names and addresses in them. Those are taken out when you make an export.

To stop recording, turn off **Record how streams play** on the [Settings page](settings.md#checks), under Checks. The page then only looks at your settings. Each file has a size limit, listed in [Storage](installing.md#storage).
