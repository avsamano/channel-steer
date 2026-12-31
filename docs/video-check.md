# The Video Check

Sometimes the guide can't prove that two channels show the same thing. The video check settles those by comparing what the channels are actually sending. It's off by default.

## Turning It On

The On Now page has a list called Probably the Same. If channels you care about keep landing there, turn on **Video check** on the [Settings page](settings.md).

The check opens a second channel for about 45 seconds, which uses one of your provider's streams. It waits until enough streams are free, and stops as soon as someone opens a channel. Dispatcharr's tuner count tells it how many streams you have. If that number is higher than your provider allows, set **Provider streams** to the real limit.

## How It Works

channel-steer tests the pairs that [the guide says are probably the same](matching.md). While someone watches the first channel, it records about 45 seconds of both and compares them.

Two channels never match exactly, so it ignores what channels change:

| Difference | How it's handled |
| --- | --- |
| Logos and score boxes | It compares movement, and things that stay still have none. It also skips the edges of the picture |
| A delay between channels | It tries every delay up to about 35 seconds |
| Different ads | It needs only 8 seconds that agree. If an ad break hides the match, it tries again a few minutes later |
| Different commentary | Matching video or matching sound is enough on its own |
| Picture quality and volume | It uses a tiny gray picture, and compares pitch changes instead of loudness |

The sound comparison follows Haitsma and Kalker, [A Highly Robust Audio Fingerprinting System](https://archives.ismir.net/ismir2002/paper/000014.pdf) (ISMIR 2002). Section 4.2 describes the pitch bands and frame sizes, and section 4.3 the limit on how many bits may differ. The paper allows 35 percent, and channel-steer allows 30 to be stricter.

Two channels can also show the same ad or theme song at once. To rule that out, it needs two matches at least four minutes apart. After four misses in a row, it stops checking that pair until the next program.

The check never overrules the guide. If the guide says two episodes are different, they stay different.

It can't match two separate productions of one game, like the home and away broadcasts, because the cameras are different. Those are only matched when the guide proves the game is the same.
