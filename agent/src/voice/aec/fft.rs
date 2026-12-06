use std::f64::consts::PI;

use num_complex::Complex;
use num_traits::Float;

pub struct Fft<T> {
    size: usize,
    half: usize,
    twiddles: Vec<Complex<T>>,
    split: Vec<Complex<T>>,
    reversed: Vec<usize>,
    work: Vec<Complex<T>>,
}

impl<T: Float + Default> Fft<T> {
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 4);
        let half = size / 2;
        let cast = |value: f64| T::from(value).expect("value fits");
        let twiddles = (0..half / 2).map(|index| Complex::from_polar(cast(1.0), cast(-2.0 * PI * index as f64 / half as f64))).collect();
        let split = (0..=half).map(|index| Complex::from_polar(cast(1.0), cast(-2.0 * PI * index as f64 / size as f64))).collect();
        let bits = half.trailing_zeros();
        let reversed = (0..half).map(|index| if bits == 0 { 0 } else { index.reverse_bits() >> (usize::BITS - bits) }).collect();
        Fft { size, half, twiddles, split, reversed, work: vec![Complex::default(); half] }
    }

    fn transform(&mut self, inverse: bool) {
        for index in 0..self.half {
            let target = self.reversed[index];
            if index < target {
                self.work.swap(index, target);
            }
        }
        let mut length = 2;
        while length <= self.half {
            let stride = self.half / length;
            for start in (0..self.half).step_by(length) {
                for offset in 0..length / 2 {
                    let twiddle = self.twiddles[offset * stride];
                    let twiddle = if inverse { twiddle.conj() } else { twiddle };
                    let even = self.work[start + offset];
                    let odd = self.work[start + offset + length / 2] * twiddle;
                    self.work[start + offset] = even + odd;
                    self.work[start + offset + length / 2] = even - odd;
                }
            }
            length *= 2;
        }
    }

    pub fn forward(&mut self, input: &[T], output: &mut [Complex<T>]) {
        let zero = T::zero();
        let sample = |index: usize| input.get(index).copied().unwrap_or(zero);
        for index in 0..self.half {
            self.work[index] = Complex::new(sample(2 * index), sample(2 * index + 1));
        }
        self.transform(false);
        let half = T::from(0.5).expect("value fits");
        for (bin, value) in output.iter_mut().enumerate().take(self.half + 1) {
            let current = self.work[bin % self.half];
            let mirror = self.work[(self.half - bin) % self.half].conj();
            let even = (current + mirror) * half;
            let odd = (current - mirror) * Complex::new(zero, -half);
            *value = even + self.split[bin] * odd;
        }
        output[0].im = zero;
        output[self.half].im = zero;
    }

    pub fn forward_scaled(&mut self, input: &[T], output: &mut [Complex<T>]) {
        self.forward(input, output);
        let scale = T::from(1.0 / self.size as f64).expect("value fits");
        for value in output.iter_mut() {
            *value = *value * scale;
        }
    }

    pub fn inverse(&mut self, input: &[Complex<T>], output: &mut [T]) {
        let zero = T::zero();
        let real = |bin: usize| if bin == 0 || bin == self.half { Complex::new(input[bin].re, zero) } else { input[bin] };
        for bin in 0..self.half {
            let current = real(bin);
            let mirror = real(self.half - bin).conj();
            let even = current + mirror;
            let odd = (current - mirror) * self.split[bin].conj();
            self.work[bin] = even + odd * Complex::new(zero, T::one());
        }
        self.transform(true);
        for (index, value) in self.work.iter().enumerate() {
            output[2 * index] = value.re;
            output[2 * index + 1] = value.im;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(input: &[f64]) -> Vec<Complex<f64>> {
        let size = input.len();
        (0..=size / 2)
            .map(|bin| input.iter().enumerate().map(|(index, &value)| Complex::from_polar(value, -2.0 * PI * (bin * index) as f64 / size as f64)).sum())
            .collect()
    }

    #[test]
    fn matches_a_direct_transform_and_inverts() {
        for size in [4, 8, 256, 2048] {
            let input: Vec<f64> = (0..size).map(|index| ((index * 7919) % 1000) as f64 / 500.0 - 1.0).collect();
            let mut fft = Fft::<f64>::new(size);
            let mut spectrum = vec![Complex::default(); size / 2 + 1];
            fft.forward(&input, &mut spectrum);
            let expected = reference(&input);
            let error = spectrum.iter().zip(&expected).map(|(a, b)| (a - b).norm()).fold(0.0, f64::max);
            assert!(error < 1e-9 * size as f64, "{size}: {error}");
            let mut back = vec![0.0; size];
            fft.inverse(&spectrum, &mut back);
            let error = back.iter().zip(&input).map(|(a, b)| (a / size as f64 - b).abs()).fold(0.0, f64::max);
            assert!(error < 1e-12, "{size}: {error}");
        }
    }

    #[test]
    fn zero_pads_a_short_input_and_ignores_imaginary_edges() {
        let mut fft = Fft::<f32>::new(8);
        let mut spectrum = vec![Complex::default(); 5];
        fft.forward(&[1.0, 2.0, 3.0], &mut spectrum);
        assert!((spectrum[0].re - 6.0).abs() < 1e-6 && (spectrum[4].re - 2.0).abs() < 1e-6);
        spectrum[0].im = 5.0;
        spectrum[4].im = -3.0;
        let mut back = vec![0.0; 8];
        fft.inverse(&spectrum, &mut back);
        let expected = [8.0, 16.0, 24.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        assert!(back.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-5), "{back:?}");
    }
}
