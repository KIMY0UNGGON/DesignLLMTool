//! Excel 16 RATE with zero future value (docs/office/excel-rate-model.md).

// Model a 64-bit significand followed by binary64. Only an odd result within half an
// extended ULP of the midpoint can change: 1/2 - 2^(-1 - (64 - 53)) = 2047/4096.
// The remainder is (exact result - rounded result) times the divisor.
fn rounded(value: f64, divisor: f64, remainder: impl FnOnce() -> f64) -> f64 {
    if value.to_bits() & 1 == 0 || !value.is_normal() {
        return value;
    }
    let error = remainder();
    let limit = (value.abs() - value.abs().next_down()) * (2047.0 / 4096.0);
    if error == 0.0 || limit.mul_add(divisor.abs(), -error.abs()) > 0.0 {
        value
    } else if error.is_sign_negative() == divisor.is_sign_negative() {
        value.next_up()
    } else {
        value.next_down()
    }
}

fn add(a: f64, b: f64) -> f64 {
    let sum = a + b;
    rounded(sum, 1.0, || {
        if a.abs() >= b.abs() {
            b - (sum - a)
        } else {
            a - (sum - b)
        }
    })
}

fn mul(a: f64, b: f64) -> f64 {
    let product = a * b;
    rounded(product, 1.0, || a.mul_add(b, -product))
}

fn div(a: f64, b: f64) -> f64 {
    let quotient = a / b;
    rounded(quotient, b, || (-quotient).mul_add(b, a))
}

fn growth(mut base: f64, periods: f64) -> f64 {
    if periods.fract() != 0.0 {
        return base.powf(periods);
    }
    let mut n = periods as u32;
    let mut result = 1.0;
    while n != 0 {
        if n & 1 == 1 {
            result = mul(result, base);
        }
        n >>= 1;
        if n != 0 {
            base = mul(base, base);
        }
    }
    result
}

pub(super) fn solve(pv: f64, pmt: f64, periods: f64, due: f64, guess: f64) -> Option<f64> {
    let residual = |rate: f64| {
        if rate == 0.0 {
            return add(pv, mul(pmt, periods));
        }
        let power = growth(add(1.0, rate), periods);
        let power = if power.is_subnormal() { 0.0 } else { power };
        let balance = mul(pv, power);
        if pmt == 0.0 {
            return balance;
        }
        let factor = div(add(power, -1.0), rate);
        add(balance, mul(pmt, mul(factor, add(1.0, rate * due))))
    };

    let mut prev = guess;
    let mut before = residual(prev);
    let mut rate = add(prev, if before > 0.0 { -0.001 } else { 0.001 });
    let mut value = residual(rate);
    for iteration in 1..=200 {
        if value == before {
            // Retry a horizontal secant once by moving its older endpoint.
            prev = add(prev, 0.001_f64.copysign(rate - prev));
            before = residual(prev);
            if value == before {
                return None;
            }
            continue;
        }
        let step = div(mul(value, add(rate, -prev)), add(value, -before));
        let next = add(rate, -step);
        if !next.is_finite() {
            return None;
        }
        let remaining = residual(next);
        // An integer power can cross -1 temporarily and still converge to a valid rate.
        let tolerance = if iteration == 200 && next + 1.0 > 1e-4 {
            1e-4
        } else {
            1e-7
        };
        if (next - rate).abs() < tolerance && remaining.abs() < tolerance {
            return (next + 1.0 > tolerance).then_some(next);
        }
        (prev, before) = (rate, value);
        (rate, value) = (next, remaining);
    }
    None
}
