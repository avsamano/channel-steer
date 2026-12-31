# Export

The page at `http://my-server:9292/settings/export` puts everything channel-steer knows into one ZIP file. Use it to share your results, or to get help with a problem.

It can take a minute or two, because it reads the whole guide. The page shows how far along it is, and the download starts by itself.

## What's in It

| File | What it has |
| --- | --- |
| `summary.json` | The version, your settings, how many streams are in use, and anything that couldn't be read |
| `channels.json` | Every channel, with its group, section, and number, whether it's hidden, and which guide entry Dispatcharr gives it and whether it looks wrong |
| `sources.json` | Dispatcharr's guide sources, and when each was last updated |
| `guide.xml` | The guide for the last 3 hours and the next 2 days, as Dispatcharr sends it, before channel-steer changes anything |
| `now.json` | What the guide says each channel is showing |
| `copies.json` | The channels that look like [copies](copies.md), and how many days they've matched |
| `log.txt` | The latest 2,000 log lines since channel-steer started |
| `data/` | The files channel-steer saves, with every decision, stream, and [channel check](checks.md) it still has |
| `pages/` | The pages in the menu, except Compare, Settings, and Export. Open them in a browser |

If Dispatcharr doesn't answer, you still get the rest. `summary.json` says what's missing.

## What's Left Out

- API keys
- Web and network addresses
- Your ZIP code
- The names of your provider logins. They're numbered instead, in Dispatcharr's order

It still has your channel, group, and guide source names, your local stations, and what was watched and when. The local stations show which area you live in. Only give it to someone you trust with that, and don't attach it to a public issue.

The guide makes up most of the file. A lineup with a few thousand channels can take 10 to 15 MB, and it stops adding to the guide at 20 MB. `summary.json` says if that happened.

The finished file is kept in memory for 10 minutes. No copy is kept in `/data`.
