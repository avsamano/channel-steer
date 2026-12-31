//! Compares two short recordings of live channels to see if they carry the same feed.
//!
//! Channels add logos, tickers, different ads, a delay, or their own commentary, so
//! the pictures and sound never match exactly. Two things survive that:
//!
//! - Sound: for each moment, whether energy rises or falls between neighboring
//!   pitch bands. This ignores volume, compression, and picture changes.
//! - Motion: how a tiny gray version of the picture changes from frame to frame.
//!   Anything that sits still, like a logo or score box, cancels out.
//!
//! Each is compared at every possible delay. A match needs several seconds that
//! agree at one delay, so an ad break in part of the recording doesn't matter.
//!
//! The sound comparison follows Haitsma and Kalker, "A Highly Robust Audio Fingerprinting
//! System" (ISMIR 2002), sections 4.2 and 4.3.

use rustfft::{FftPlanner, num_complex::Complex};

pub const AUDIO_RATE: usize = 5512;
pub const VIDEO_FPS: usize = 10;
pub const WIDTH: usize = 32;
pub const HEIGHT: usize = 18;

const FFT: usize = 2048;
const HOP: usize = 64;
const BANDS: usize = 33;
/// Audio frames compared together, about 3 seconds.
const AUDIO_BLOCK: usize = 256;
/// Unrelated sound disagrees on about half of the bits. The paper allows 0.35.
const MAX_BIT_ERROR: f64 = 0.30;
/// Video frames compared together, 4 seconds.
const VIDEO_BLOCK: usize = 40;
const MIN_MOTION_MATCH: f64 = 0.70;
const NEEDED_SECS: f64 = 8.0;

pub struct Recording {
    sound: Vec<Option<u32>>,
    motion: Vec<Vec<f32>>,
    /// Black and silent the whole time, like a provider's offline screen.
    pub blank: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Score {
    pub audio_secs: f64,
    pub video_secs: f64,
}

impl Score {
    pub fn is_match(&self) -> bool {
        self.audio_secs >= NEEDED_SECS || self.video_secs >= NEEDED_SECS
    }
}

impl Recording {
    /// `audio` is mono 16-bit at AUDIO_RATE. `video` is gray WIDTH x HEIGHT at VIDEO_FPS.
    pub fn new(audio: &[i16], video: &[u8]) -> Self {
        let mean = |f: &[u8]| f.iter().map(|&p| u64::from(p)).sum::<u64>() / f.len().max(1) as u64;
        let sound = sound_bits(audio);
        let dark = video.chunks(WIDTH * HEIGHT).all(|f| mean(f) < 20);
        Self { blank: dark && sound.iter().all(Option::is_none), sound, motion: motion(video) }
    }

    /// Seconds of usable sound and picture.
    pub fn secs(&self) -> (f64, f64) {
        ((self.sound.len() * HOP) as f64 / AUDIO_RATE as f64, self.motion.len() as f64 / VIDEO_FPS as f64)
    }
}

fn sound_bits(audio: &[i16]) -> Vec<Option<u32>> {
    if audio.len() < FFT {
        return vec![];
    }
    let fft = FftPlanner::<f32>::new().plan_fft_forward(FFT);
    let window: Vec<f32> =
        (0..FFT).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / FFT as f32).cos()).collect();
    // Bands are spaced evenly by pitch between 300 and 2000 Hz.
    let edges: Vec<usize> = (0..=BANDS)
        .map(|i| (300.0 * (2000.0f64 / 300.0).powf(i as f64 / BANDS as f64) * FFT as f64 / AUDIO_RATE as f64) as usize)
        .collect();
    let mut previous: Option<Vec<f32>> = None;
    let mut out = vec![];
    let mut buffer = vec![Complex::default(); FFT];
    for at in (0..=audio.len() - FFT).step_by(HOP) {
        for (i, slot) in buffer.iter_mut().enumerate() {
            *slot = Complex::new(audio[at + i] as f32 * window[i], 0.0);
        }
        fft.process(&mut buffer);
        let energy: Vec<f32> =
            edges.windows(2).map(|e| buffer[e[0]..e[1].max(e[0] + 1)].iter().map(|c| c.norm_sqr()).sum()).collect();
        // Near-silence is only noise, and would match other near-silence.
        let loud = audio[at..at + FFT].iter().map(|s| (*s as f64).powi(2)).sum::<f64>() / FFT as f64 > 40.0f64.powi(2);
        if let Some(before) = &previous {
            let bits = (0..BANDS - 1).fold(0u32, |bits, m| {
                let rise = (energy[m] - energy[m + 1]) - (before[m] - before[m + 1]);
                bits << 1 | u32::from(rise > 0.0)
            });
            out.push(loud.then_some(bits));
        }
        previous = Some(energy);
    }
    out
}

fn motion(video: &[u8]) -> Vec<Vec<f32>> {
    let frames = video.as_chunks::<{ WIDTH * HEIGHT }>().0;
    // Leave out the edges, where tickers, logos, and score boxes move on their own.
    let cells: Vec<usize> = (3..HEIGHT - 5).flat_map(|y| (4..WIDTH - 4).map(move |x| y * WIDTH + x)).collect();
    frames.windows(2).map(|w| cells.iter().map(|&i| w[1][i] as f32 - w[0][i] as f32).collect()).collect()
}

/// Seconds that agree at the best single delay.
fn best_run(len_a: usize, len_b: usize, block: usize, per_sec: f64, agrees: impl Fn(usize, usize) -> bool) -> f64 {
    if len_a < block || len_b < block {
        return 0.0;
    }
    let mut best = 0;
    for delay in -((len_b - block) as i64)..=(len_a - block) as i64 {
        let (a0, b0) = (delay.max(0) as usize, (-delay).max(0) as usize);
        let overlap = (len_a - a0).min(len_b - b0);
        if overlap <= best {
            continue;
        }
        let hits = (0..overlap / block).filter(|i| agrees(a0 + i * block, b0 + i * block)).count();
        best = best.max(hits * block);
    }
    best as f64 / per_sec
}

pub fn compare(a: &Recording, b: &Recording) -> Score {
    let sound_agrees = |x: usize, y: usize| {
        let (mut wrong, mut used) = (0u32, 0u32);
        for i in 0..AUDIO_BLOCK {
            if let (Some(p), Some(q)) = (a.sound[x + i], b.sound[y + i]) {
                wrong += (p ^ q).count_ones();
                used += 1;
            }
            // Most wrong delays are obvious after a few frames.
            if i == 32 && used > 16 && wrong as f64 > used as f64 * 32.0 * 0.42 {
                return false;
            }
        }
        used as usize > AUDIO_BLOCK * 3 / 4 && (wrong as f64) < used as f64 * 32.0 * MAX_BIT_ERROR
    };
    let motion_agrees = |x: usize, y: usize| {
        let (mut dot, mut pa, mut pb) = (0f64, 0f64, 0f64);
        let mut busy = 0;
        for i in 0..VIDEO_BLOCK {
            let (mut d, mut e, mut f) = (0f32, 0f32, 0f32);
            for (p, q) in a.motion[x + i].iter().zip(&b.motion[y + i]) {
                d += p * q;
                e += p * p;
                f += q * q;
            }
            // Give each frame similar weight, so one scene cut can't decide the block.
            let scale = ((e * f).sqrt() as f64).sqrt().max(1.0);
            dot += d as f64 / scale;
            pa += e as f64 / scale;
            pb += f as f64 / scale;
            busy += usize::from(e > 150.0 && f > 150.0);
        }
        busy >= VIDEO_BLOCK / 2 && dot > MIN_MOTION_MATCH * (pa * pb).sqrt()
    };
    Score {
        audio_secs: best_run(a.sound.len(), b.sound.len(), AUDIO_BLOCK, AUDIO_RATE as f64 / HOP as f64, sound_agrees),
        video_secs: best_run(a.motion.len(), b.motion.len(), VIDEO_BLOCK, VIDEO_FPS as f64, motion_agrees),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Repeatable noise.
    struct Dice(u64);
    impl Dice {
        fn roll(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % 2000) as f32 / 1000.0 - 1.0
        }
    }

    /// Sound and moving picture made from a seed, starting `skip` seconds in.
    fn show(seed: u64, skip: usize, secs: usize) -> (Vec<i16>, Vec<u8>) {
        let mut d = Dice(seed);
        let audio: Vec<i16> = (0..(skip + secs) * AUDIO_RATE).map(|_| (d.roll() * 8000.0) as i16).collect();
        let mut d = Dice(seed + 1000);
        let mut video = vec![];
        let (mut x, mut y) = (0.0, 0.0);
        for _ in 0..(skip + secs) * VIDEO_FPS {
            x += d.roll();
            y += d.roll();
            for j in 0..HEIGHT {
                for i in 0..WIDTH {
                    video.push((128.0 + 60.0 * ((i as f32 * 0.7 + x).sin() * (j as f32 * 0.9 + y).cos())) as u8);
                }
            }
        }
        (audio[skip * AUDIO_RATE..].to_vec(), video[skip * VIDEO_FPS * WIDTH * HEIGHT..].to_vec())
    }

    fn score(a: &(Vec<i16>, Vec<u8>), b: &(Vec<i16>, Vec<u8>)) -> Score {
        compare(&Recording::new(&a.0, &a.1), &Recording::new(&b.0, &b.1))
    }

    #[test]
    fn finds_a_delayed_feed_with_a_logo_at_lower_volume() {
        let mut late = show(7, 6, 40);
        late.0.iter_mut().for_each(|s| *s /= 3);
        for frame in late.1.as_chunks_mut::<{ WIDTH * HEIGHT }>().0 {
            frame[5 * WIDTH + 5..5 * WIDTH + 10].fill(255);
        }
        let s = score(&show(7, 0, 40), &late);
        assert!(s.audio_secs > 25.0 && s.video_secs > 25.0, "{s:?}");
    }

    #[test]
    fn picture_alone_is_enough_when_commentary_differs() {
        let (a, mut b) = (show(7, 0, 40), show(7, 3, 40));
        b.0 = show(99, 0, 40).0;
        let s = score(&a, &b);
        assert!(s.audio_secs < 1.0 && s.is_match(), "{s:?}");
    }

    #[test]
    fn unrelated_or_blank_feeds_do_not_match() {
        assert!(!score(&show(7, 0, 40), &show(8, 0, 40)).is_match());
        let blank = (vec![0; 40 * AUDIO_RATE], vec![90; 40 * VIDEO_FPS * WIDTH * HEIGHT]);
        assert!(!score(&blank, &blank).is_match());
        assert!(!score(&(vec![], vec![]), &blank).is_match());
    }
}
