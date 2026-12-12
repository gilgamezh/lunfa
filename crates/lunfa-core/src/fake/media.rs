//! Made-up attachments for the demo: small PNG pictures, a WAV voice note and a text
//! file, all built in memory from integer maths, so the demo needs no files and no image
//! or audio crate.
//!
//! The PNGs are uncompressed (stored deflate blocks): bigger than a real photo, but valid
//! everywhere and simple enough to check by eye. Their blurhashes carry only the average
//! colour (one component), which is a valid blurhash.

/// One demo picture: a sky gradient, a sun and a horizon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Picture {
    pub(super) width: u32,
    pub(super) height: u32,
    /// Sky at the top, sky at the horizon, ground, sun.
    pub(super) palette: [[u8; 3]; 4],
}

impl Picture {
    /// The colour at (`x`, `y`) of the picture drawn at `width` x `height`.
    fn pixel(&self, x: u32, y: u32, width: u32, height: u32) -> [u8; 3] {
        let [top, horizon, ground, sun] = self.palette;
        let horizon_y = height.saturating_mul(2) / 3;
        if y >= horizon_y {
            return ground;
        }
        let (cx, cy) = (i64::from(width) * 2 / 3, i64::from(horizon_y) * 3 / 4);
        let r = i64::from(width.min(height)) / 7;
        let (dx, dy) = (i64::from(x) - cx, i64::from(y) - cy);
        if dx * dx + dy * dy <= r * r {
            return sun;
        }
        mix(top, horizon, y, horizon_y.max(1))
    }

    /// The picture as a PNG, scaled so its longest side is at most `max_side`.
    pub(super) fn png(&self, max_side: u32) -> Vec<u8> {
        let (w, h) = self.scaled(max_side);
        png(w, h, |x, y| self.pixel(x, y, w, h))
    }

    /// Its size scaled down to fit `max_side`, never up, never to zero.
    pub(super) fn scaled(&self, max_side: u32) -> (u32, u32) {
        let longest = self.width.max(self.height).max(1);
        if longest <= max_side {
            return (self.width.max(1), self.height.max(1));
        }
        let scale = |side: u32| {
            let scaled = u64::from(side) * u64::from(max_side) / u64::from(longest);
            u32::try_from(scaled).unwrap_or(max_side).max(1)
        };
        (scale(self.width), scale(self.height))
    }

    /// The size of [`Picture::png`] at full size, without making it.
    pub(super) fn png_len(&self) -> u64 {
        png_len(self.width, self.height)
    }

    /// A one-component blurhash: the picture's average colour.
    pub(super) fn blurhash(&self) -> String {
        let (w, h) = (self.width.min(32), self.height.min(32));
        let mut sum = [0_u64; 3];
        for y in 0..h {
            for x in 0..w {
                for (s, c) in sum.iter_mut().zip(self.pixel(x, y, w, h)) {
                    *s += u64::from(c);
                }
            }
        }
        let n = u64::from(w.max(1)) * u64::from(h.max(1));
        let [r, g, b] = sum.map(|s| s / n);
        // Size flag 0 (1x1 components), max AC 0, then the DC colour as 4 base-83 digits.
        format!("00{}", base83((r << 16) | (g << 8) | b, 4))
    }
}

/// `a` to `b`, `num`/`den` of the way.
fn mix(a: [u8; 3], b: [u8; 3], num: u32, den: u32) -> [u8; 3] {
    let mut out = [0_u8; 3];
    for ((o, a), b) in out.iter_mut().zip(a).zip(b) {
        let (a, b, num, den) = (i64::from(a), i64::from(b), i64::from(num), i64::from(den));
        *o = u8::try_from(a + (b - a) * num / den).unwrap_or(0);
    }
    out
}

const BASE83: &[u8; 83] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn base83(value: u64, digits: u32) -> String {
    (0..digits)
        .rev()
        .map(|i| {
            let digit = value / 83_u64.pow(i) % 83;
            let index = usize::try_from(digit).unwrap_or(0);
            char::from(BASE83.get(index).copied().unwrap_or(b'0'))
        })
        .collect()
}

/// The most bytes one stored deflate block holds.
const STORED_BLOCK: usize = 65_535;

/// An 8-bit RGB PNG of `width` x `height`, coloured by `pixel(x, y)`.
fn png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..height {
        raw.push(0); // filter: none
        for x in 0..width {
            raw.extend_from_slice(&pixel(x, y));
        }
    }
    let mut zlib = vec![0x78, 0x01];
    let blocks = raw.chunks(STORED_BLOCK).count();
    for (i, block) in raw.chunks(STORED_BLOCK).enumerate() {
        let len = u16::try_from(block.len()).unwrap_or(u16::MAX);
        zlib.push(u8::from(i + 1 == blocks));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit, RGB, deflate, no filter, no interlace

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// What [`png`] makes for this size, in bytes.
fn png_len(width: u32, height: u32) -> u64 {
    let raw = u64::from(height) * (1 + 3 * u64::from(width));
    let blocks = raw.div_ceil(65_535).max(1);
    let zlib = 2 + raw + 5 * blocks + 4;
    8 + (12 + 13) + (12 + zlib) + 12
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(out.get(start..).unwrap_or_default());
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in bytes {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

/// Samples per second of the demo voice note.
const WAV_RATE: u32 = 8_000;

/// A voice note `ms` long: an 8 kHz, 8-bit mono WAV of a soft, wavering hum.
pub(super) fn wav(ms: u32) -> Vec<u8> {
    let samples = WAV_RATE / 1_000 * ms;
    let mut out = Vec::with_capacity(usize::try_from(wav_len(ms)).unwrap_or(0));
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + samples).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1_u16.to_le_bytes()); // mono
    out.extend_from_slice(&WAV_RATE.to_le_bytes());
    out.extend_from_slice(&WAV_RATE.to_le_bytes()); // bytes per second
    out.extend_from_slice(&1_u16.to_le_bytes()); // block align
    out.extend_from_slice(&8_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&samples.to_le_bytes());
    for i in 0..samples {
        // A triangle wave whose period drifts between 16 and 24 samples (333-500 Hz),
        // in syllable-sized bursts of a quarter second.
        let period = 16 + (i / 400) % 9;
        let phase = i % period;
        let half = period / 2;
        let level = if phase < half { phase } else { period - phase };
        let loud = if (i / 2_000) % 4 == 3 { 2 } else { 6 };
        let sample = 128 + level * loud - half * loud / 2;
        out.push(u8::try_from(sample).unwrap_or(128));
    }
    out
}

/// What [`wav`] makes for `ms`, in bytes.
pub(super) fn wav_len(ms: u32) -> u64 {
    44 + u64::from(WAV_RATE / 1_000 * ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: Picture = Picture {
        width: 300,
        height: 200,
        palette: [[10, 20, 30], [200, 150, 100], [40, 60, 20], [250, 230, 120]],
    };

    #[test]
    fn png_is_well_formed_and_its_size_is_known_in_advance() {
        let png = PICTURE.png(u32::MAX);
        assert_eq!(png.get(..8), Some(&b"\x89PNG\r\n\x1a\n"[..]));
        assert_eq!(u64::try_from(png.len()).unwrap(), PICTURE.png_len());
        assert_eq!(png.get(12..16), Some(&b"IHDR"[..]));
        assert_eq!(png.get(16..20), Some(&300_u32.to_be_bytes()[..]));
        assert_eq!(png.get(20..24), Some(&200_u32.to_be_bytes()[..]));
        assert_eq!(png.get(png.len() - 8..png.len() - 4), Some(&b"IEND"[..]));
    }

    #[test]
    fn checksums_match_known_values() {
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        assert_eq!(adler32(b"Wikipedia"), 0x11e6_0398);
    }

    #[test]
    fn scaling_keeps_the_aspect_and_never_grows() {
        assert_eq!(PICTURE.scaled(150), (150, 100));
        assert_eq!(PICTURE.scaled(1_000), (300, 200));
        let thin = Picture {
            width: 2_000,
            height: 1,
            ..PICTURE
        };
        assert_eq!(thin.scaled(100), (100, 1));
    }

    #[test]
    fn blurhash_is_one_component_of_the_average_colour() {
        let hash = PICTURE.blurhash();
        assert_eq!(hash.len(), 6);
        assert!(hash.starts_with("00"));
        assert_eq!(base83(0, 4), "0000");
        assert_eq!(base83(83, 2), "10");
    }

    #[test]
    fn wav_has_the_promised_length() {
        let wav = wav(1_500);
        assert_eq!(u64::try_from(wav.len()).unwrap(), wav_len(1_500));
        assert_eq!(wav.get(..4), Some(&b"RIFF"[..]));
        assert_eq!(wav.get(8..12), Some(&b"WAVE"[..]));
    }
}
