//! The beta distribution: what a few good and bad results say about a success rate.

/// Points for numeric integrals. Enough for two digits, which is all the board shows.
const GRID: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Beta {
    pub good: f64,
    pub bad: f64,
}

impl Beta {
    pub fn new(good: f64, bad: f64) -> Self {
        Self { good: good.max(0.05), bad: bad.max(0.05) }
    }

    /// A belief as strong as `weight` sessions that success happens at `mean`.
    pub fn prior(mean: f64, weight: f64) -> Self {
        Self::new(mean * weight, (1.0 - mean) * weight)
    }

    pub fn with(self, good: f64, bad: f64) -> Self {
        Self::new(self.good + good, self.bad + bad)
    }

    pub fn mean(self) -> f64 {
        self.good / (self.good + self.bad)
    }

    /// The chance that the rate is below `x`.
    pub fn below(self, x: f64) -> f64 {
        let (a, b) = (self.good, self.bad);
        if x <= 0.0 {
            return 0.0;
        }
        if x >= 1.0 {
            return 1.0;
        }
        let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp();
        let share = if x < (a + 1.0) / (a + b + 2.0) {
            front * fraction(a, b, x) / a
        } else {
            1.0 - front * fraction(b, a, 1.0 - x) / b
        };
        share.clamp(0.0, 1.0)
    }

    pub fn quantile(self, share: f64) -> f64 {
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..32 {
            let middle = (low + high) / 2.0;
            if self.below(middle) < share {
                low = middle;
            } else {
                high = middle;
            }
        }
        (low + high) / 2.0
    }

    /// The middle 80 percent.
    pub fn band(self) -> (f64, f64) {
        (self.quantile(0.1), self.quantile(0.9))
    }

    /// The chance that this rate is higher than every other one.
    pub fn beats(self, others: &[Self]) -> f64 {
        self.integrate(|x| others.iter().map(|other| other.below(x)).product())
    }

    /// How far this rate is expected to end up above `bar`, counting nothing when it ends below.
    pub fn upside(self, bar: f64) -> f64 {
        self.integrate(|x| (x - bar).max(0.0))
    }

    fn integrate(self, value: impl Fn(f64) -> f64) -> f64 {
        let mut before = 0.0;
        (0..GRID)
            .map(|step| {
                let (left, right) = (step as f64 / GRID as f64, (step + 1) as f64 / GRID as f64);
                let below = self.below(right);
                let mass = below - before;
                before = below;
                mass * value((left + right) / 2.0)
            })
            .sum()
    }
}

/// Lanczos approximation.
fn ln_gamma(x: f64) -> f64 {
    const TERMS: [f64; 6] = [
        76.180_091_729_471_46,
        -86.505_320_329_416_77,
        24.014_098_240_830_91,
        -1.231_739_572_450_155,
        0.001_208_650_973_866_179,
        -0.000_005_395_239_384_953,
    ];
    let base = x + 5.5;
    let series: f64 = TERMS.iter().enumerate().map(|(ix, term)| term / (x + ix as f64 + 1.0)).sum();
    (x + 0.5) * base.ln() - base + (2.506_628_274_631_000_5 * (1.000_000_000_190_015 + series) / x).ln()
}

/// The continued fraction of the incomplete beta function, by Lentz's method.
fn fraction(a: f64, b: f64, x: f64) -> f64 {
    const TINY: f64 = 1e-30;
    let solid = |value: f64| if value.abs() < TINY { TINY } else { value };
    let mut c = 1.0;
    let mut d = 1.0 / solid(1.0 - (a + b) * x / (a + 1.0));
    let mut total = d;
    for step in 1..200 {
        let m = f64::from(step);
        let even = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        d = 1.0 / solid(1.0 + even * d);
        c = solid(1.0 + even / c);
        total *= d * c;
        let odd = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        d = 1.0 / solid(1.0 + odd * d);
        c = solid(1.0 + odd / c);
        total *= d * c;
        if (d * c - 1.0).abs() < 1e-9 {
            break;
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.005
    }

    #[test]
    fn agrees_with_known_values() {
        assert!(near(Beta::new(1.0, 1.0).below(0.3), 0.3));
        assert!(near(Beta::new(2.0, 3.0).below(0.5), 0.6875));
        assert!(near(Beta::new(8.0, 2.0).below(0.7), 0.196));
        assert!(near(Beta::new(1.0, 1.0).quantile(0.9), 0.9));
        assert!(near(Beta::new(3.0, 3.0).upside(0.0), 0.5));
    }

    #[test]
    fn more_results_mean_less_doubt() {
        let (few, many) = (Beta::new(3.0, 1.0), Beta::new(30.0, 10.0));
        let width = |beta: Beta| beta.band().1 - beta.band().0;
        assert!(near(few.mean(), many.mean()));
        assert!(width(few) > 2.0 * width(many));
        assert!(near(few.beats(&[few]), 0.5));
        assert!(Beta::new(30.0, 5.0).beats(&[many]) > Beta::new(6.0, 1.0).beats(&[few]));
    }
}
