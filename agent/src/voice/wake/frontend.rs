const _: &str = "WallView adapted the TensorFlow Lite Microfrontend and KISS FFT for fixed-size Rust processing. See agent/notices/VOICE.md.";

use std::f64::consts::PI;

pub const SAMPLE_RATE: usize = 16_000;
pub const STEP: usize = 160;
pub const CHANNELS: usize = 40;
pub const WINDOW: usize = 480;
const FFT_SIZE: usize = 512;
const HALF: usize = FFT_SIZE / 2;
const SPECTRUM: usize = HALF + 1;
const WINDOW_BITS: u32 = 12;
const FILTERBANK_BITS: i32 = 12;
const LOWER_BAND_HZ: f32 = 125.0;
const UPPER_BAND_HZ: f32 = 7500.0;
const INDEX_ALIGNMENT: usize = 2;
const CHANNEL_BLOCK: usize = 4;
const SMOOTHING_BITS: u32 = 10;
const NOISE_REDUCTION_BITS: u32 = 14;
const EVEN_SMOOTHING: f32 = 0.025;
const ODD_SMOOTHING: f32 = 0.06;
const MIN_SIGNAL_REMAINING: f32 = 0.05;
const PCAN_STRENGTH: f32 = 0.95;
const PCAN_OFFSET: f32 = 80.0;
const PCAN_GAIN_BITS: i32 = 21;
const PCAN_SNR_BITS: u32 = 12;
const PCAN_OUTPUT_BITS: u32 = 6;
const WIDE_DYNAMIC_BITS: u32 = 32;
const WIDE_DYNAMIC_TABLE: usize = 4 * WIDE_DYNAMIC_BITS as usize - 3;
const LOG_SCALE_SHIFT: u32 = 6;
const LOG_SCALE_BITS: u32 = 16;
const LOG_SEGMENTS_BITS: u32 = 7;
const LOG_COEFFICIENT: u64 = 45426;
const LOG_TABLE: [u16; 130] = [
    0, 224, 442, 654, 861, 1063, 1259, 1450, 1636, 1817, 1992, 2163, 2329, 2490, 2646, 2797, 2944, 3087, 3224, 3358, 3487, 3611, 3732, 3848, 3960, 4068, 4172, 4272, 4368, 4460,
    4549, 4633, 4714, 4791, 4864, 4934, 5001, 5063, 5123, 5178, 5231, 5280, 5326, 5368, 5408, 5444, 5477, 5507, 5533, 5557, 5578, 5595, 5610, 5622, 5631, 5637, 5640, 5641, 5638,
    5633, 5626, 5615, 5602, 5586, 5568, 5547, 5524, 5498, 5470, 5439, 5406, 5370, 5332, 5291, 5249, 5203, 5156, 5106, 5054, 5000, 4944, 4885, 4825, 4762, 4697, 4630, 4561, 4490,
    4416, 4341, 4264, 4184, 4103, 4020, 3935, 3848, 3759, 3668, 3575, 3481, 3384, 3286, 3186, 3084, 2981, 2875, 2768, 2659, 2549, 2437, 2323, 2207, 2090, 1971, 1851, 1729, 1605,
    1480, 1353, 1224, 1094, 963, 830, 695, 559, 421, 282, 142, 0, 0,
];
const FEATURE_SCALE: i32 = 256;
const FEATURE_DIVISOR: i32 = 666;

fn most_significant_bit(value: u32) -> u32 {
    32 - value.leading_zeros()
}

fn most_significant_bit_64(value: u64) -> u32 {
    64 - value.leading_zeros()
}

fn correction_bits() -> i32 {
    most_significant_bit(FFT_SIZE as u32) as i32 - 1 - FILTERBANK_BITS / 2
}

pub fn quantize(feature: u16) -> i8 {
    let value = (i32::from(feature) * FEATURE_SCALE + FEATURE_DIVISOR / 2) / FEATURE_DIVISOR + i32::from(i8::MIN);
    value.clamp(i32::from(i8::MIN), i32::from(i8::MAX)) as i8
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Complex16 {
    re: i16,
    im: i16,
}

fn round_q15(value: i32) -> i16 {
    (value.wrapping_add(1 << 14) >> 15) as i16
}

fn product(a: i16, b: i16) -> i32 {
    i32::from(a) * i32::from(b)
}

fn multiply(a: Complex16, b: Complex16) -> Complex16 {
    Complex16 {
        re: round_q15(product(a.re, b.re).wrapping_sub(product(a.im, b.im))),
        im: round_q15(product(a.re, b.im).wrapping_add(product(a.im, b.re))),
    }
}

fn divide(value: Complex16, divisor: i16) -> Complex16 {
    let factor = i16::MAX / divisor;
    Complex16 { re: round_q15(product(value.re, factor)), im: round_q15(product(value.im, factor)) }
}

fn add(a: Complex16, b: Complex16) -> Complex16 {
    Complex16 { re: a.re.wrapping_add(b.re), im: a.im.wrapping_add(b.im) }
}

fn subtract(a: Complex16, b: Complex16) -> Complex16 {
    Complex16 { re: a.re.wrapping_sub(b.re), im: a.im.wrapping_sub(b.im) }
}

fn twiddle(phase: f64) -> Complex16 {
    let scale = f64::from(i16::MAX);
    Complex16 { re: (0.5 + scale * phase.cos()).floor() as i16, im: (0.5 + scale * phase.sin()).floor() as i16 }
}

struct RealFft {
    twiddles: Vec<Complex16>,
    split: Vec<Complex16>,
    stages: Vec<usize>,
    packed: Vec<Complex16>,
    work: Vec<Complex16>,
}

impl RealFft {
    fn new() -> Self {
        let twiddles = (0..HALF).map(|index| twiddle(-2.0 * PI * index as f64 / HALF as f64)).collect();
        let split = (0..HALF / 2).map(|index| twiddle(-PI * ((index + 1) as f64 / HALF as f64 + 0.5))).collect();
        let mut stages = Vec::new();
        let mut remaining = HALF;
        while remaining > 1 {
            assert_eq!(remaining % 4, 0);
            remaining /= 4;
            stages.push(remaining);
        }
        RealFft { twiddles, split, stages, packed: vec![Complex16::default(); HALF], work: vec![Complex16::default(); HALF] }
    }

    fn butterfly(output: &mut [Complex16], twiddles: &[Complex16], stride: usize, span: usize) {
        for index in 0..span {
            let mut values = [output[index], output[index + span], output[index + 2 * span], output[index + 3 * span]];
            for value in &mut values {
                *value = divide(*value, 4);
            }
            let first = multiply(values[1], twiddles[index * stride]);
            let second = multiply(values[2], twiddles[2 * index * stride]);
            let third = multiply(values[3], twiddles[3 * index * stride]);
            let difference = subtract(values[0], second);
            let mut base = add(values[0], second);
            let sum = add(first, third);
            let cross = subtract(first, third);
            output[index + 2 * span] = subtract(base, sum);
            base = add(base, sum);
            output[index] = base;
            output[index + span] =
                Complex16 { re: difference.re.wrapping_add(cross.im), im: difference.im.wrapping_sub(cross.re) };
            output[index + 3 * span] =
                Complex16 { re: difference.re.wrapping_sub(cross.im), im: difference.im.wrapping_add(cross.re) };
        }
    }

    fn work(output: &mut [Complex16], input: &[Complex16], stride: usize, stages: &[usize], twiddles: &[Complex16]) {
        let span = stages[0];
        if span == 1 {
            for (index, value) in output.iter_mut().take(4).enumerate() {
                *value = input[index * stride];
            }
        } else {
            for part in 0..4 {
                Self::work(&mut output[part * span..(part + 1) * span], &input[part * stride..], stride * 4, &stages[1..], twiddles);
            }
        }
        Self::butterfly(output, twiddles, stride, span);
    }

    fn transform(&mut self, input: &[i16; FFT_SIZE], output: &mut [Complex16; SPECTRUM]) {
        for (index, value) in self.packed.iter_mut().enumerate() {
            *value = Complex16 { re: input[2 * index], im: input[2 * index + 1] };
        }
        Self::work(&mut self.work, &self.packed, 1, &self.stages, &self.twiddles);
        let dc = divide(self.work[0], 2);
        output[0] = Complex16 { re: dc.re.wrapping_add(dc.im), im: 0 };
        output[HALF] = Complex16 { re: dc.re.wrapping_sub(dc.im), im: 0 };
        for index in 1..=HALF / 2 {
            let mirror = self.work[HALF - index];
            let upper = divide(self.work[index], 2);
            let lower = divide(Complex16 { re: mirror.re, im: mirror.im.wrapping_neg() }, 2);
            let sum = add(upper, lower);
            let rotated = multiply(subtract(upper, lower), self.split[index - 1]);
            let half = |value: i32| (value >> 1) as i16;
            output[index] = Complex16 {
                re: half(i32::from(sum.re) + i32::from(rotated.re)),
                im: half(i32::from(sum.im) + i32::from(rotated.im)),
            };
            output[HALF - index] = Complex16 {
                re: half(i32::from(sum.re) - i32::from(rotated.re)),
                im: half(i32::from(rotated.im) - i32::from(sum.im)),
            };
        }
    }
}

fn mel(frequency: f32) -> f32 {
    1127.0 * (f64::from(frequency / 700.0).ln_1p() as f32)
}

struct Filterbank {
    start: usize,
    end: usize,
    frequency_starts: Vec<usize>,
    weight_starts: Vec<usize>,
    widths: Vec<usize>,
    weights: Vec<i16>,
    unweights: Vec<i16>,
    work: Vec<u64>,
}

impl Filterbank {
    fn new() -> Self {
        let bands = CHANNELS + 1;
        let low = mel(LOWER_BAND_HZ);
        let spacing = (mel(UPPER_BAND_HZ) - low) / bands as f32;
        let centers: Vec<f32> = (0..bands).map(|band| low + spacing * (band + 1) as f32).collect();
        let hz_per_bin = 0.5 * SAMPLE_RATE as f32 / (SPECTRUM as f32 - 1.0);
        let start = (1.5 + LOWER_BAND_HZ / hz_per_bin) as usize;
        let mut frequency_starts = vec![0; bands];
        let mut weight_starts = vec![0; bands];
        let mut widths = vec![0; bands];
        let mut actual_starts = vec![0; bands];
        let mut actual_widths = vec![0; bands];
        let mut band_start = start;
        let mut weight_start = 0;
        let mut needs_zeros = false;
        for band in 0..bands {
            let mut frequency = band_start;
            while mel(frequency as f32 * hz_per_bin) <= centers[band] {
                frequency += 1;
            }
            let width = frequency - band_start;
            actual_starts[band] = band_start;
            actual_widths[band] = width;
            if width == 0 {
                frequency_starts[band] = 0;
                weight_starts[band] = 0;
                widths[band] = CHANNEL_BLOCK;
                if !needs_zeros {
                    needs_zeros = true;
                    for earlier in &mut weight_starts[..band] {
                        *earlier += CHANNEL_BLOCK;
                    }
                    weight_start += CHANNEL_BLOCK;
                }
            } else {
                let aligned_start = band_start / INDEX_ALIGNMENT * INDEX_ALIGNMENT;
                let aligned_width = band_start - aligned_start + width;
                let padded_width = ((aligned_width - 1) / CHANNEL_BLOCK + 1) * CHANNEL_BLOCK;
                frequency_starts[band] = aligned_start;
                weight_starts[band] = weight_start;
                widths[band] = padded_width;
                weight_start += padded_width;
            }
            band_start = frequency;
        }
        let mut weights = vec![0i16; weight_start];
        let mut unweights = vec![0i16; weight_start];
        let mut end = 0;
        for band in 0..bands {
            let offset = actual_starts[band] - frequency_starts[band];
            let previous = if band == 0 { low } else { centers[band - 1] };
            let mut frequency = actual_starts[band];
            for index in 0..actual_widths[band] {
                let weight = (centers[band] - mel(frequency as f32 * hz_per_bin)) / (centers[band] - previous);
                let position = weight_starts[band] + offset + index;
                let scale = (1 << FILTERBANK_BITS) as f32;
                weights[position] = (weight * scale + 0.5).floor() as i16;
                unweights[position] = ((1.0 - weight) * scale + 0.5).floor() as i16;
                frequency += 1;
            }
            end = end.max(frequency);
        }
        assert!(end < SPECTRUM);
        Filterbank { start, end, frequency_starts, weight_starts, widths, weights, unweights, work: vec![0; bands] }
    }

    fn accumulate(&mut self, spectrum: &[Complex16; SPECTRUM]) {
        let mut energy = [0i32; SPECTRUM];
        for (bin, value) in energy.iter_mut().enumerate().take(self.end).skip(self.start) {
            let real = i32::from(spectrum[bin].re);
            let imaginary = i32::from(spectrum[bin].im);
            *value = (real * real).wrapping_add(imaginary * imaginary);
        }
        let mut weighted = 0u64;
        let mut unweighted = 0u64;
        for band in 0..self.work.len() {
            let magnitudes = &energy[self.frequency_starts[band]..];
            let weights = &self.weights[self.weight_starts[band]..];
            let unweights = &self.unweights[self.weight_starts[band]..];
            for index in 0..self.widths[band] {
                let magnitude = i64::from(magnitudes[index]) as u64;
                weighted = weighted.wrapping_add((i64::from(weights[index]) as u64).wrapping_mul(magnitude));
                unweighted = unweighted.wrapping_add((i64::from(unweights[index]) as u64).wrapping_mul(magnitude));
            }
            self.work[band] = weighted;
            weighted = unweighted;
            unweighted = 0;
        }
    }

    fn square_roots(&self, shift: u32, output: &mut [u32; CHANNELS]) {
        for (value, &work) in output.iter_mut().zip(&self.work[1..]) {
            *value = square_root_64(work) >> shift;
        }
    }
}

fn square_root_32(mut number: u32) -> u16 {
    if number == 0 {
        return 0;
    }
    let mut result = 0u32;
    let top = (32 - most_significant_bit(number)) | 1;
    let mut bit = 1u32 << (31 - top);
    let mut iterations = (31 - top) / 2 + 1;
    while iterations > 0 {
        iterations -= 1;
        if number >= result + bit {
            number -= result + bit;
            result = (result >> 1) + bit;
        } else {
            result >>= 1;
        }
        bit >>= 2;
    }
    if number > result && result != 0xFFFF {
        result += 1;
    }
    result as u16
}

fn square_root_64(mut number: u64) -> u32 {
    if number >> 32 == 0 {
        return u32::from(square_root_32(number as u32));
    }
    let mut result = 0u64;
    let top = (64 - most_significant_bit_64(number)) | 1;
    let mut bit = 1u64 << (63 - top);
    let mut iterations = (63 - top) / 2 + 1;
    while iterations > 0 {
        iterations -= 1;
        if number >= result + bit {
            number -= result + bit;
            result = (result >> 1) + bit;
        } else {
            result >>= 1;
        }
        bit >>= 2;
    }
    if number > result && result != 0xFFFF_FFFF {
        result += 1;
    }
    result as u32
}

struct NoiseReduction {
    even: u32,
    odd: u32,
    floor: u32,
    estimate: [u32; CHANNELS],
}

impl NoiseReduction {
    fn new() -> Self {
        let scale = (1u32 << NOISE_REDUCTION_BITS) as f32;
        NoiseReduction {
            even: u32::from((EVEN_SMOOTHING * scale) as u16),
            odd: u32::from((ODD_SMOOTHING * scale) as u16),
            floor: u32::from((MIN_SIGNAL_REMAINING * scale) as u16),
            estimate: [0; CHANNELS],
        }
    }

    fn apply(&mut self, signal: &mut [u32; CHANNELS]) {
        for (channel, value) in signal.iter_mut().enumerate() {
            let smoothing = if channel % 2 == 0 { self.even } else { self.odd };
            let keep = (1 << NOISE_REDUCTION_BITS) - smoothing;
            let scaled = *value << SMOOTHING_BITS;
            let mut estimate = ((u64::from(scaled) * u64::from(smoothing) + u64::from(self.estimate[channel]) * u64::from(keep))
                >> NOISE_REDUCTION_BITS) as u32;
            self.estimate[channel] = estimate;
            estimate = estimate.min(scaled);
            let floor = ((u64::from(*value) * u64::from(self.floor)) >> NOISE_REDUCTION_BITS) as u32;
            let subtracted = (scaled - estimate) >> SMOOTHING_BITS;
            *value = subtracted.max(floor);
        }
    }
}

struct GainControl {
    table: [i16; WIDE_DYNAMIC_TABLE],
    snr_shift: u32,
}

impl GainControl {
    fn new() -> Self {
        let input_bits = SMOOTHING_BITS as i32 - correction_bits();
        let lookup = |x: u32| -> i16 {
            let scaled = x as f32 / (1u32 << input_bits) as f32;
            let gain = (1u32 << PCAN_GAIN_BITS) as f32 * (f64::from(scaled + PCAN_OFFSET).powf(f64::from(-PCAN_STRENGTH)) as f32);
            if gain > f32::from(i16::MAX) {
                i16::MAX
            } else {
                (gain + 0.5) as i16
            }
        };
        let mut table = [0i16; WIDE_DYNAMIC_TABLE];
        table[0] = lookup(0);
        table[1] = lookup(1);
        for interval in 2..=WIDE_DYNAMIC_BITS {
            let x0 = 1u32 << (interval - 1);
            let x1 = x0 + (x0 >> 1);
            let x2 = if interval == WIDE_DYNAMIC_BITS { x0 + (x0 - 1) } else { 2 * x0 };
            let y0 = lookup(x0);
            let difference1 = i32::from(lookup(x1)) - i32::from(y0);
            let difference2 = i32::from(lookup(x2)) - i32::from(y0);
            let a1 = 4 * difference1 - difference2;
            let a2 = difference2 - a1;
            let base = 4 * interval as usize - 6;
            table[base] = y0;
            table[base + 1] = a1 as i16;
            table[base + 2] = a2 as i16;
        }
        let snr_shift = (PCAN_GAIN_BITS - correction_bits() - PCAN_SNR_BITS as i32) as u32;
        GainControl { table, snr_shift }
    }

    fn gain(&self, x: u32) -> i16 {
        if x <= 2 {
            return self.table[x as usize];
        }
        let interval = most_significant_bit(x);
        let base = 4 * interval as usize - 6;
        let fraction = (if interval < 11 { x << (11 - interval) } else { x >> (interval - 11) } & 0x3FF) as i32;
        let mut result = (i32::from(self.table[base + 2]) * fraction) >> 5;
        result = result.wrapping_add(((i32::from(self.table[base + 1]) as u32) << 5) as i32);
        result = result.wrapping_mul(fraction);
        result = result.wrapping_add(1 << 14) >> 15;
        result = result.wrapping_add(i32::from(self.table[base]));
        result as i16
    }

    fn shrink(x: u32) -> u32 {
        if x < (2 << PCAN_SNR_BITS) {
            x.wrapping_mul(x) >> (2 + 2 * PCAN_SNR_BITS - PCAN_OUTPUT_BITS)
        } else {
            (x >> (PCAN_SNR_BITS - PCAN_OUTPUT_BITS)) - (1 << PCAN_OUTPUT_BITS)
        }
    }

    fn apply(&self, estimate: &[u32; CHANNELS], signal: &mut [u32; CHANNELS]) {
        for (value, &noise) in signal.iter_mut().zip(estimate) {
            let gain = i32::from(self.gain(noise)) as u32;
            let snr = ((u64::from(*value) * u64::from(gain)) >> self.snr_shift) as u32;
            *value = Self::shrink(snr);
        }
    }
}

fn log2_fraction(x: u32, log2: u32) -> u32 {
    let mut fraction = (i64::from(x) - (1i64 << log2)) as i32;
    if log2 < LOG_SCALE_BITS {
        fraction <<= LOG_SCALE_BITS - log2;
    } else {
        fraction >>= log2 - LOG_SCALE_BITS;
    }
    let segment = (fraction as u32 >> (LOG_SCALE_BITS - LOG_SEGMENTS_BITS)) as usize;
    let unit = (1i32 << LOG_SCALE_BITS) >> LOG_SEGMENTS_BITS;
    let c0 = i32::from(LOG_TABLE[segment]);
    let c1 = i32::from(LOG_TABLE[segment + 1]);
    let relative = ((c1 - c0).wrapping_mul(fraction - unit * segment as i32)) >> LOG_SCALE_BITS;
    fraction.wrapping_add(c0).wrapping_add(relative) as u32
}

fn logarithm(x: u32) -> u32 {
    let integer = most_significant_bit(x) - 1;
    let log2 = (integer << LOG_SCALE_BITS).wrapping_add(log2_fraction(x, integer));
    let round = 1u32 << (LOG_SCALE_BITS - 1);
    let natural = ((LOG_COEFFICIENT * u64::from(log2) + u64::from(round)) >> LOG_SCALE_BITS) as u32;
    (natural << LOG_SCALE_SHIFT).wrapping_add(round) >> LOG_SCALE_BITS
}

fn log_scale(signal: &[u32; CHANNELS], output: &mut [u16; CHANNELS]) {
    let correction = correction_bits();
    for (value, &input) in output.iter_mut().zip(signal) {
        let shifted = if correction < 0 { input >> -correction } else { input << correction };
        let logged = if shifted > 1 { logarithm(shifted) } else { 0 };
        *value = logged.min(u32::from(u16::MAX)) as u16;
    }
}

pub struct Frontend {
    window: [i16; WINDOW],
    input: [i16; WINDOW],
    used: usize,
    fft: RealFft,
    filterbank: Filterbank,
    noise_reduction: NoiseReduction,
    gain_control: GainControl,
}

impl Frontend {
    pub fn new() -> Self {
        let argument = std::f32::consts::PI * 2.0 / WINDOW as f32;
        let mut window = [0i16; WINDOW];
        for (index, coefficient) in window.iter_mut().enumerate() {
            let value = 0.5 - 0.5 * (f64::from(argument * (index as f32 + 0.5)).cos() as f32);
            *coefficient = (value * (1 << WINDOW_BITS) as f32 + 0.5).floor() as i16;
        }
        Frontend {
            window,
            input: [0; WINDOW],
            used: 0,
            fft: RealFft::new(),
            filterbank: Filterbank::new(),
            noise_reduction: NoiseReduction::new(),
            gain_control: GainControl::new(),
        }
    }

    pub fn reset(&mut self) {
        self.input = [0; WINDOW];
        self.used = 0;
        self.filterbank.work.fill(0);
        self.noise_reduction.estimate = [0; CHANNELS];
    }

    pub fn push(&mut self, samples: &[i16], mut emit: impl FnMut(&[u16; CHANNELS])) {
        for &sample in samples {
            self.input[self.used] = sample;
            self.used += 1;
            if self.used == WINDOW {
                let features = self.compute();
                self.input.copy_within(STEP.., 0);
                self.used -= STEP;
                emit(&features);
            }
        }
    }

    fn compute(&mut self) -> [u16; CHANNELS] {
        let mut windowed = [0i16; FFT_SIZE];
        let mut largest = 0i16;
        for ((output, &sample), &coefficient) in windowed.iter_mut().zip(&self.input).zip(&self.window) {
            let value = ((i32::from(sample) * i32::from(coefficient)) >> WINDOW_BITS) as i16;
            *output = value;
            let magnitude = if value < 0 { value.wrapping_neg() } else { value };
            largest = largest.max(magnitude);
        }
        let shift = 15 - most_significant_bit(largest as u16 as u32);
        for value in windowed.iter_mut().take(WINDOW) {
            *value = ((*value as u16) << shift) as i16;
        }
        let mut spectrum = [Complex16::default(); SPECTRUM];
        self.fft.transform(&windowed, &mut spectrum);
        self.filterbank.accumulate(&spectrum);
        let mut signal = [0u32; CHANNELS];
        self.filterbank.square_roots(shift, &mut signal);
        self.noise_reduction.apply(&mut signal);
        self.gain_control.apply(&self.noise_reduction.estimate, &mut signal);
        let mut output = [0u16; CHANNELS];
        log_scale(&signal, &mut output);
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_dft(input: &[i16; FFT_SIZE], bin: usize) -> (f64, f64) {
        input.iter().enumerate().fold((0.0, 0.0), |(re, im), (index, &value)| {
            let phase = -2.0 * PI * (bin * index) as f64 / FFT_SIZE as f64;
            (re + f64::from(value) * phase.cos(), im + f64::from(value) * phase.sin())
        })
    }

    #[test]
    fn the_fixed_point_fft_is_a_scaled_dft() {
        let mut input = [0i16; FFT_SIZE];
        let mut state = 12345u32;
        for value in &mut input {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *value = ((state >> 16) as i16) >> 2;
        }
        let mut output = [Complex16::default(); SPECTRUM];
        RealFft::new().transform(&input, &mut output);
        for bin in [0, 1, 7, 64, 128, 200, 256] {
            let (re, im) = reference_dft(&input, bin);
            assert!((f64::from(output[bin].re) - re / FFT_SIZE as f64).abs() < 4.0, "bin {bin}");
            assert!((f64::from(output[bin].im) - im / FFT_SIZE as f64).abs() < 4.0, "bin {bin}");
        }
    }

    #[test]
    fn square_roots_round_like_the_reference() {
        assert_eq!(square_root_32(0), 0);
        assert_eq!(square_root_32(1), 1);
        assert_eq!(square_root_32(2), 1);
        assert_eq!(square_root_32(3), 2);
        assert_eq!(square_root_32(u32::MAX), 0xFFFF);
        assert_eq!(square_root_64(1 << 40), 1 << 20);
        assert_eq!(square_root_64(u64::MAX), 0xFFFF_FFFF);
    }

    #[test]
    fn features_start_after_one_window_and_follow_every_step() {
        let mut frontend = Frontend::new();
        let mut frames = 0;
        frontend.push(&[0; WINDOW - 1], |_| frames += 1);
        assert_eq!(frames, 0);
        frontend.push(&[0; 1 + 3 * STEP], |_| frames += 1);
        assert_eq!(frames, 4);
    }

    #[test]
    fn quantization_matches_the_esphome_scaling() {
        assert_eq!(quantize(0), -128);
        assert_eq!(quantize(666), 128i32.clamp(-128, 127) as i8);
        assert_eq!(quantize(333), 0);
        assert_eq!(quantize(u16::MAX), 127);
    }
}
