//! Gaussian noise with true tails, fast enough for hours of simulated scans: a table of 4,096 equal-probability bins,
//! uniform inside a bin, the outermost two by Marsaglia's tail method (nothing is cut off at the table's end).

pub struct Gauss {
    seed: u64,
    edge: Vec<f32>,
}

const BINS: usize = 4096;

/// Normal quantile by bisection on the integral of the density (slow, exact enough; only for the table).
fn edges() -> Vec<f32> {
    let mut e = vec![0f32; BINS + 1];
    let step = 1e-4f64;
    let (mut x, mut p, mut next) = (0f64, 0.5f64, BINS / 2 + 1);
    while next < BINS {
        let want = next as f64 / BINS as f64;
        let m = x + step / 2.0;
        p += step * (-m * m / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt();
        x += step;
        while next < BINS && p >= want {
            e[next] = x as f32;
            e[BINS - next] = -x as f32;
            next += 1;
        }
    }
    e
}

impl Gauss {
    pub fn new(seed: u64) -> Self {
        Self {
            seed: seed | 1,
            edge: edges(),
        }
    }

    pub fn bits(&mut self) -> u64 {
        // xorshift64*
        self.seed ^= self.seed >> 12;
        self.seed ^= self.seed << 25;
        self.seed ^= self.seed >> 27;
        self.seed.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in (0, 1].
    pub fn unit(&mut self) -> f32 {
        ((self.bits() >> 40) + 1) as f32 / (1u64 << 24) as f32
    }

    #[inline]
    pub fn next(&mut self) -> f32 {
        let r = self.bits();
        let i = (r >> 52) as usize;
        if i == 0 || i == BINS - 1 {
            let a = self.edge[BINS - 1];
            let x = loop {
                let x = (a * a - 2.0 * self.unit().ln()).sqrt();
                if self.unit() * x < a {
                    break x;
                }
            };
            return if i == 0 { -x } else { x };
        }
        let inside = ((r >> 20) & 0xFFFF_FFFF) as f32 / 4_294_967_296.0;
        let from = self.edge[i];
        from + (self.edge[i + 1] - from) * inside
    }
}
