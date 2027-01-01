# The Guide Repair

Jellyfin's Movies, Sports, Kids, and News rows, and the filters in its guide, only work when each listing has a category Jellyfin knows. Some guides leave the category out and write it in the description instead, like "(Sitcom) - 2009-05-18". The information is there, but Jellyfin doesn't read it.

channel-steer can pass the guide from Dispatcharr to Jellyfin and add the missing fields on the way. Dispatcharr's own guide isn't changed. This works separately from matching, so it runs whether `MODE` is `log` or `steer`.

## See What It Would Do

Open `http://my-server:9292/live/rows`. It reads your whole guide, counts the listings in each of Jellyfin's rows before and after, and lists what would be in each row right now. Nothing is sent to Jellyfin.

![The Jellyfin's Rows page, with a table of listings before and after for Movies, Sports, Kids, and News, then the titles on now in each row](images/guide.png)

If a row was already full before the repair, your guide has its categories and you may not need this.

## Turn It On

1. In Jellyfin's dashboard, open the Live TV settings and note the address of your XMLTV guide provider, so you can go back to it.
2. Change only the host and port. For example, `http://my-server:9191/output/epg` becomes `http://my-server:9292/output/epg`. Keep a profile name or anything after a `?` as it is.
3. Run the **Refresh Guide** scheduled task.

If the provider points at some other guide, use the address from Dispatcharr's **EPG** button with the port changed. Its channels need to match your tuner's.

To turn it off, put the old address back and run Refresh Guide again.

Jellyfin refreshes its guide once a day by default. If your guide changes during the day, as sports and event channels often do, set the Refresh Guide task to run every 4 to 6 hours, or let channel-steer start it.

## Refreshing by Itself

Turn on **Refresh Jellyfin's guide by itself** on the [Settings page](settings.md), and channel-steer starts Jellyfin's Refresh Guide task when something changed. It needs Jellyfin's address and an API key, which [Abandoned Streams](streams.md#turning-it-on) explains.

| What changed | When it refreshes |
| --- | --- |
| Dispatcharr has a new guide | An hour after Jellyfin last downloaded one |
| Your settings that affect the guide, or channel-steer's version | An hour after |
| Channels appeared, disappeared, or moved | Two hours after |
| The new guide has games for a [4K event channel](events.md#games-in-4k) that was empty | A few minutes after |

It waits because Jellyfin keeps a downloaded guide for an hour. A refresh before then uses the new channel list with the old guide, so programs can show up on the wrong channels. That goes for refreshes you start yourself, too. After changing settings that move channels, wait until the last download is an hour old.

A 4K event channel is the exception. The guide Jellyfin just downloaded already lists its games, and only the channel is missing, so a second refresh right away is safe.

Home says when the guide was last sent and when the next refresh is coming. Jellyfin's own schedule still runs, so nothing is lost if channel-steer is off.

## What It Adds

| In your guide | What Jellyfin gets |
| --- | --- |
| "(movie) - 2001" at the end of a description | The Movies row, and the year |
| "(Comedy drama) - 2003" on a listing named "Calendar Days (2003)" that runs 70 minutes or more | The Movies row |
| "(sports)", "(Basketball)", "(Sports event)", and similar | The Sports row |
| Two NFL, NBA, NHL, or MLB teams, like "Miami Heat @ Dallas Mavericks" | The Sports row, unless the title names another day |
| "(Kids)", "(Children)", or "(family)" | The Kids row |
| "(news)", "(Weather)", or "(Newsmagazine)" | The News row |
| Other kinds it knows, like "(Sitcom)" | A genre on the listing |
| Raised or bracketed labels, like "ᴸᶦᵛᵉ" and "(New)" | Jellyfin's own Live and New badges, with a clean title |
| "House Hunters - A Cabin in the Woods" | The show's name, with the episode's name in its own field |
| "(S6, ep 4)" | The season and episode number |

Everything else passes through as it was. A field the guide already has is never replaced.

The one exception is a channel with [the wrong guide](channels.md#finding-out-what-they-are). Once the checks know what it really is, it gets that channel's listings instead of its own.

## Listing Each Program Once

When several channels have the same program, Jellyfin's rows show it once for each of them. Turn on **List each program once** to show it once, from the first channel in Dispatcharr's order that has it. If the game is on an [event channel](events.md), that's the one the row shows.

Every program stays in the guide on all of its channels. The extra copies lose what puts them in a row:

- Their Movies, Sports, Kids, or News category. Jellyfin's guide filters and colors use it too, so they skip these copies.
- Their season and episode number, and the episode's name, because either one puts a program in the Shows row. The name moves to the description.
- Their Live badge, which moves a program to the front of the On Now row

Two listings count as copies when they start at the same time with the same name and are about the same thing. A game only needs the same teams at about the same time. If channels describe a program differently, it can still show up twice. The On Now row lists everything that's playing, so ordinary programs can repeat there after the live ones.

## Keeping Clutter Out

Some listings fill the rows without being worth picking. These are kept out of them:

| What | How it's recognized |
| --- | --- |
| Paid programming | The title, or a category like "Paid Program" or "Shopping" |
| Listings with nothing on | Titles like "No Game Today" and "Off Air" |
| Programs in another language | Most of the channel's guide is in one, or the channel's name says so |
| Channels that keep failing | They failed most of their [channel checks](checks.md) |

They all stay in the guide on their own channels, and you can still watch and record them. When a program is [listed once](#listing-each-program-once), a channel left out here isn't the one that's chosen. The page above says how many listings were left out.

This is on unless you change it, and nothing is removed from the lineup. If you watch channels in other languages, you may want them in the rows. Turn off **Keep clutter out of Jellyfin's rows** on the [Settings page](settings.md#guide-and-events), under Guide and Events. Refresh Jellyfin's guide afterward.

## What It Leaves Alone

- **Titles with a dash that might not be a show.** "Far Mission - Fallout" is only split when the guide says it's a kind of show.
- **Titles of games.** Jellyfin's guide only shows the title on a TV, so "NHL Hockey - Rangers at Bruins" stays whole.
- **Channels with nothing on**, like "No Game Today".
- **Documentaries.** Jellyfin counts the category "Documentary" as news. They're labeled "Documentaries" so they stay out of the News row.
- **Films about sports.** They only go in the Movies row.

Listings with no category and no known teams stay out of the rows, because the guide gives nothing to go on.

## If Something Goes Wrong

If Dispatcharr stops partway through, channel-steer breaks off the download instead of passing on half a guide. Current versions of Jellyfin then keep using the last one they downloaded. While the provider points at channel-steer, Jellyfin can't get a new guide if the container is stopped.

The guide itself isn't saved. It's repaired a piece at a time as it passes through.
