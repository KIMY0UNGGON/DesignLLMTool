//! Keep the financial sweep independent of the recorded Excel answers.
#[cfg(windows)]
mod automation;
#[cfg(windows)]
pub use automation::run;
#[cfg(not(windows))]
pub fn run(_: &str, _: &[String]) -> anyhow::Result<()> {
    anyhow::bail!("Excel requires Windows")
}

#[cfg(any(test, windows))]
fn formulas() -> Vec<String> {
    let mut out = vec![];
    for p in [
        "0", "1", "90", "99", "99.9", "99.99", "100", "100.01", "100.1", "101", "110",
    ] {
        out.push(format!("=RATE(10,{p},-1000)"));
        let sign = if p == "0" { "" } else { "-" };
        out.push(format!("=RATE(10,{sign}{p},1000)"));
    }
    for guess in [0., 0.01, 0.1, 0.5, -0.5] {
        out.push(format!("=RATE(10,0,-1000,0,0,{guess})"));
    }
    for date in [45291, 45349, 45350, 45351, 45352] {
        for rate in [0., 0.05, 1., 5., 10., 12.] {
            out.push(format!(
                "=ODDFYIELD({date},47361,45275,45535,{rate},98,100,2)"
            ));
        }
    }
    for (date, values) in [
        (45291, ["0.05404301253842912", "0.05404301243443954"]),
        (45350, ["0.054162881096671826", "0.05416288099021853"]),
    ] {
        for y in values {
            out.push(format!(
                "=ODDFPRICE({date},47361,45275,45535,0.05,{y},100,2)"
            ));
        }
    }
    for freq in [1, 2, 4] {
        for basis in 0..5 {
            for rate in [0.05, 1., 5., 12.] {
                for price in [80, 98, 120] {
                    out.push(format!(
                        "=ODDFYIELD(45351,47361,45275,45535,{rate},{price},100,{freq},{basis})"
                    ));
                }
            }
        }
    }
    for (rate, price) in [(0, 500), (1, 300)] {
        out.push(format!(
            "=ODDFYIELD(45474,46630,45444,45535,{rate},{price},100,2)"
        ));
    }
    for issue in [45292, 45444] {
        for basis in 0..5 {
            for rate in [0.05, 1., 5.] {
                for price in [80, 98, 120] {
                    for redemption in [50, 150, 300] {
                        out.push(format!("=ODDFYIELD(45474,46630,{issue},45535,{rate},{price},{redemption},2,{basis})"));
                    }
                }
            }
        }
    }
    out
}

#[cfg(any(test, windows))]
fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    if a.is_f64() && b.is_f64() {
        let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
        (a - b).abs() <= 1e-10 * a.abs().max(b.abs()).max(1.)
    } else {
        a == b
    }
}
#[test]
fn sweep_matches_recorded_inputs() {
    let data: serde_json::Value = serde_json::from_str(include_str!(
        "../../../docs/office/excel-financial-iteration-probe.json"
    ))
    .unwrap();
    let cases = data["cases"].as_array().unwrap();
    assert_eq!(formulas().len(), cases.len());
    for (f, c) in formulas().iter().zip(cases) {
        assert_eq!(*f, c["formula"]);
    }
}
#[test]
fn comparison_keeps_types() {
    use serde_json::json;
    assert!(same(&json!(1.0), &json!(1.00000000001)));
    assert!(!same(&json!(1.0), &json!(1)));
    assert!(!same(&json!(1.0), &json!(1.000000001)));
}
