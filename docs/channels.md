# Channel Order

A big lineup can be hard to get around in Jellyfin, which sorts it by channel number. channel-steer can renumber the channels so they're in sections, like a cable lineup, and hide the ones with nothing on. Both are off by default, and nothing changes in Dispatcharr.

## See What It Would Do

Open `http://my-server:9292/channels`. It shows the number each channel would get, which ones would be hidden, and which ones it couldn't sort. This works before you turn anything on.

![The Channels page, with made-up stations and networks sorted into sections](images/channels.png)

## Turn It On

Decide on this before anyone makes favorites or sets recordings. Jellyfin treats a channel with a new number as a new channel, so existing ones are lost.

1. Point Jellyfin's tuner at channel-steer, as in [Installing](installing.md).
2. Point Jellyfin's guide at channel-steer, as in [The Guide Repair](guide.md).
3. On the [Settings page](settings.md), turn on **Sort channels** and enter **Your ZIP code**. To hide empty channels too, turn on **Hide empty channels**. Then save.
4. Run the **Refresh Guide** scheduled task.

Both the tuner and the guide have to come from channel-steer. If the guide comes straight from Dispatcharr, it has the old numbers, and channels show the wrong listings.

To go back, turn both off and run Refresh Guide again.

## The Sections

| Numbers | Section |
| --- | --- |
| 1 to 59 | Your local stations, and numbers you choose |
| 60 to 99 | Other local stations, like "NBC (Springfield)" |
| 100 to 199 | National sports |
| 200 to 299 | News and weather |
| 300 to 399 | Entertainment |
| 400 to 499 | Home and learning |
| 500 to 599 | Kids and family |
| 600 to 699 | Movies and premiums |
| 700 to 799 | Music and faith |
| 800 to 899 | Regional sports |
| 900 to 949 | Canadian, UK, and Spanish sports |
| 950 to 969 | Channels it couldn't sort |
| 970 to 999 | 4K |

It goes by the channel's name, whatever number the channel has in Dispatcharr. The list of networks it knows is mostly American. If it doesn't know the name, a word like "sports" or "news" decides. Backup channels go at the end of their section.

Channels numbered 1000 and up in Dispatcharr are sorted only if they're a network it knows, like HBO or CNN, or one of your local stations. Everything else up there keeps its number, including games, replays, and second copies of a network. So number the groups that change every day, like one channel for each game, from 1000 up.

If a section is full, channels numbered 1000 and up keep their numbers. Others go in 950 to 969, and then in 9000 and up. When the 4K section is full, more 4K channels go in their usual section.

## The 4K Section

Channels with 4K, UHD, or 2160p in their names go in a section of their own, whatever number they have in Dispatcharr. Local stations stay with the other local ones.

Some names are wrong, so [channel checks](checks.md) correct them over time:

| What the checks find | What happens |
| --- | --- |
| A channel in the 4K section is never 4K | It moves to its usual section |
| A channel somewhere else is always 4K | It moves to the 4K section |
| It's 4K some of the time | It stays where it is |

This takes at least 14 days and 20 checks that all agree, and a channel moves like this once a month at most. Checks that fail, and ones while nothing is scheduled, don't count. Numbers you choose never change, and channels named for one game go only by their names.

A channel's own page says how long it has been 4K, or not. Until it moves, the Channels page shows when a channel says it's 4K and isn't.

Jellyfin ties favorites and recordings to a channel's number, so you may have to set those again for a channel that moved.

## Your Local Stations

In the US, enter **Your ZIP code** on the Settings page. ABC, CBS, NBC, FOX, The CW, and PBS then get the numbers they have on an antenna in your area, like NBC on 4.

- **If your own station is in the lineup,** it gets the number. channel-steer looks for your city or the station's call letters in the channel's name.
- **If it isn't,** the same network from another city gets it. Stations in your time zone come first, so shows air at the usual hour. Your own station takes over if you add it later.

The Channels page lists your stations and which channel got each number. Two stations can't share a number, so the second one stays with the other locals.

The numbers come from the station list on [Where's It On](https://wheresiton.com/local-channels), which is shared under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). channel-steer sends your ZIP code there, saves the answer, and checks again after 30 days. If the site can't be reached, it keeps using the last answer. channel-steer isn't affiliated with the site.

### Stations From Other Cities

Some lineups have hundreds of stations from all over the country. Turn on **Hide stations from other cities** to hide the ones that aren't yours, and other areas' versions of Spectrum News and News 12. A station standing in for one of yours stays.

[Event channels](events.md) can still use the hidden ones, so a game that's only on another city's station is still listed.

Nothing is hidden until your stations have been looked up.

## Choose Your Own Numbers

This is optional. Open a channel from the Channels page and give it a number from 1 to 999, or list them all under **Numbers you choose** on the Settings page. They win over your local stations' numbers.

They go by the channel's full name in Dispatcharr. If two channels have the same name, the first one gets the number. This also works for channels numbered 1000 and up, and for ones it couldn't sort.

If another channel has that number, it moves to the next open one in its section. Home says so if a name isn't found, such as after a channel was renamed.

## Hiding Dead Channels

With [channel checks](checks.md) on, **Hide dead channels** leaves out ones that don't work. A channel is hidden after it has failed for 3 days, at least 12 times, while the guide had something on. It keeps being checked, and comes back the next time it works.

These are never hidden for being dead:

- National sports channels, and regional sports and team channels. Some only work during games
- Anything, if more than a quarter of the checked channels are failing. That's a problem with the provider

## Finding a Channel

The Channels page has every channel in its section, with how it did in its last checks. Search by name, group, or number, or show only channels with problems, copies, or hidden ones. Select a channel to see its number, group, guide source, latest checks, and copies.

## When Channels Change

- **A new channel** goes after the last one in its section. Nothing else moves.
- **A renamed channel** keeps its number, even if the new name fits another section. To move it, use `CHANNEL_NUMBERS`.
- **A channel that moves to another number in Dispatcharr** keeps the number it has here, unless it goes to 1000 or higher and isn't a network or your local station.
- **A removed channel** has its number held for 60 days, in case it comes back. That includes one made again in Dispatcharr with the same name.

The numbers are saved in `channels.json` in the data folder. If you delete that file while the container is stopped, every channel gets sorted again from the start.

## Which Channels Are Hidden

`HIDE_EMPTY` leaves out:

- Dividers, like "### SPORTS ###"
- Channels whose name says nothing is on, like "NBA 07: No Game Today" and "No Event Scheduled"
- Channels named for something that's over, like "Iowa vs. Drake @ Nov 19 19:00"
- Channels whose listings in the guide are all for a day that's over, like "Iowa vs. Drake @ Nov 19 7:00 PM"
- Numbered event channels with no event, like "PPV EVENT 02", "UFC 03:", and ":Golf 03"

It checks each time Jellyfin refreshes its guide, so a channel comes back once its name has a game. If your provider adds games during the day, have Jellyfin refresh its guide every few hours.

[Event channels](events.md) can still use a hidden channel if the guide has a game on it.

## Channels With the Wrong Guide

Guides are often matched to channels automatically, and a few end up with another channel's. channel-steer goes by the guide, so it looks for these and works around them. Nothing changes in Dispatcharr.

| What it sees | What it does |
| --- | --- |
| **Wrong guide.** The guide is for a different team, or you said it's wrong | The channel isn't used for events, steering, or copies, unless the checks find out what it really is |
| **Guide may be wrong.** The guide's name has nothing in common with the channel's, or the picture doesn't match other channels with the same guide | Events and copies only use it when nothing else is left. Steering doesn't send anyone to it, or away from it |

These channels stay in your lineup, and picking one still opens it.

To see them, choose **Guide may be wrong** in the list next to the search box on the Channels page. Each channel's own page has two buttons:

- **Wrong guide** is for one it missed.
- **Guide is right** is for one it doubts by mistake, such as a channel that changed its name.

It looks again every 10 minutes, and reads which guide each channel has when Dispatcharr's guide updates, or every hour. When a channel gets a different guide, your answer is dropped and it's judged again.

### Finding Out What They Are

With [channel checks](checks.md) on, idle streams compare each of these channels with up to six others: three that its name says it could be, and three that its guide says it could be.

| Its picture matches | What that means | What happens |
| --- | --- | --- |
| A channel with its name | The guide is wrong | Jellyfin gets the other channel's guide for it. Events use it as a last choice for that channel, and so do copies if **Combine copies** is on |
| A channel with its guide | Only the name is off | It's used like any other channel |
| Neither | It can't tell | Nothing changes |

It takes matches during two different programs, a couple of hours apart. A team's channel can only be compared while something is on. If your lineup has nothing to compare a channel with, its page says so.

### What Isn't Judged

Games' own channels, empty channels, and local stations whose guide goes by call letters aren't judged by name.
