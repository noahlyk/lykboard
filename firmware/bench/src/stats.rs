//! Small numeric helpers: online mean/variance, a fixed histogram, a least-squares line.

/// Online mean and variance (Welford); constant memory, so a 5-minute 8 kHz run costs nothing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Online {
    pub n: u64,
    mean: f64,
    m2: f64,
    pub min: f64,
    pub max: f64,
}

impl Online {
    pub fn push(&mut self, x: f64) {
        if self.n == 0 {
            self.min = x;
            self.max = x;
        } else {
            self.min = self.min.min(x);
            self.max = self.max.max(x);
        }
        self.n += 1;
        let d = x - self.mean;
        self.mean += d / self.n as f64;
        self.m2 += d * (x - self.mean);
    }

    pub const fn mean(&self) -> f64 {
        self.mean
    }

    /// Population standard deviation (the data is the whole run, not a sample of a larger one).
    pub fn std(&self) -> f64 {
        if self.n == 0 {
            0.0
        } else {
            (self.m2 / self.n as f64).sqrt()
        }
    }
}

pub fn online(xs: impl IntoIterator<Item = f64>) -> Online {
    let mut o = Online::default();
    xs.into_iter().for_each(|x| o.push(x));
    o
}

/// Histogram with explicit upper edges; the last bucket is open ended.
#[derive(Clone, Debug)]
pub struct Hist {
    pub edges: Vec<f64>,
    pub counts: Vec<u64>,
}

impl Hist {
    pub fn new(edges: &[f64]) -> Self {
        Self {
            edges: edges.to_vec(),
            counts: vec![0; edges.len() + 1],
        }
    }

    pub fn push(&mut self, x: f64) {
        let i = self
            .edges
            .iter()
            .position(|e| x < *e)
            .unwrap_or(self.edges.len());
        self.counts[i] += 1;
    }

    /// Label of bucket `i`, `[lo, hi)`.
    pub fn label(&self, i: usize) -> String {
        match (i.checked_sub(1).map(|j| self.edges[j]), self.edges.get(i)) {
            (None, Some(hi)) => format!("<{hi}"),
            (Some(lo), Some(hi)) => format!("{lo}-{hi}"),
            (Some(lo), None) => format!(">={lo}"),
            (None, None) => "all".into(),
        }
    }
}

/// Least-squares line `y = slope * x + intercept` and its r^2.
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub slope: f64,
    pub intercept: f64,
    pub r2: f64,
}

impl Line {
    pub fn at(&self, x: f64) -> f64 {
        self.slope * x + self.intercept
    }
}

pub fn fit(xs: &[f64], ys: &[f64]) -> Option<Line> {
    let n = xs.len();
    if n < 3 || ys.len() != n {
        return None;
    }
    let (mx, my) = (
        xs.iter().sum::<f64>() / n as f64,
        ys.iter().sum::<f64>() / n as f64,
    );
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for (x, y) in xs.iter().zip(ys) {
        sxx += (x - mx) * (x - mx);
        sxy += (x - mx) * (y - my);
        syy += (y - my) * (y - my);
    }
    if sxx == 0.0 {
        return None;
    }
    let slope = sxy / sxx;
    let r2 = if syy == 0.0 {
        1.0
    } else {
        sxy * sxy / (sxx * syy)
    };
    Some(Line {
        slope,
        intercept: my - slope * mx,
        r2,
    })
}

/// Median of a copy of `xs`.
pub fn median(xs: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        f64::midpoint(v[m - 1], v[m])
    }
}
