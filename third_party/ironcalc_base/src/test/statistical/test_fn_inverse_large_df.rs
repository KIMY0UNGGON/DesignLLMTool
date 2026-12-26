#![allow(clippy::unwrap_used)]

// Excel 16.0 build 10417, numeric cells before display rounding.
use crate::{cell::CellValue, test::util::new_empty_model};
use std::time::{Duration, Instant};

fn check_values(cases: &[(&str, f64)]) {
    let mut model = new_empty_model();
    for (i, (formula, _)) in cases.iter().enumerate() {
        model._set(&format!("A{}", i + 1), formula);
    }
    let start = Instant::now();
    model.evaluate();
    let elapsed = start.elapsed();
    eprintln!("{} formulas evaluated in {elapsed:?}", cases.len());
    assert!(elapsed < Duration::from_millis(100), "{elapsed:?}");
    for (i, (formula, expected)) in cases.iter().enumerate() {
        let value = model
            .get_cell_value_by_ref(&format!("Sheet1!A{}", i + 1))
            .unwrap();
        let CellValue::Number(actual) = value else {
            panic!("{formula}: {value:?}")
        };
        assert!(
            (actual - expected).abs() <= expected.abs() * 1e-10,
            "{formula}: {actual} vs {expected}"
        );
    }
}

#[test]
fn excel16_inverse_distributions_large_df() {
    check_values(&[
        ("=F.INV(0.25,1E10,5)", 0.7546396492132713),
        ("=F.INV(0.25,5,1E10)", 0.534920647090563),
        ("=F.INV.RT(0.25,1E10,5)", 1.8694361592490527),
        ("=F.INV.RT(0.25,5,1E10)", 1.3251357797625958),
        ("=FINV(0.25,1E10,5)", 1.8694361592490527),
        ("=FINV(0.25,5,1E10)", 1.3251357797625958),
        ("=T.INV(0.25,1E10)", -0.6744895023650482),
        ("=T.INV.2T(0.25,1E10)", 1.1503493768631181),
        ("=TINV(0.25,1E10)", 1.1503493768631181),
        ("=T.INV(0.0000001,5)", -39.34181961689959),
        ("=T.INV(0.25,1E6)", -0.6744899955123773),
        ("=T.INV.2T(0.25,1E6)", 1.1503500484886198),
        ("=F.INV(0.25,1E6,5)", 0.7546381826467896),
        ("=F.INV(0.25,5,1E6)", 0.5349204748559521),
        ("=F.INV(0.25,1E10,1E10)", 0.9999865102959825),
        ("=F.INV.RT(1,1E10,1E10)", 0.0),
        ("=CHISQ.INV(0.25,1E10)", 9999904612.381388),
        ("=CHISQ.INV.RT(0.25,1E10)", 10000095386.891861),
        ("=CHISQ.INV(0.25,1E6)", 999045.7644187754),
        ("=BETA.INV(0.25,1E10,1E10)", 0.4999976153186189),
        ("=BETA.INV(0.25,2.5,5E9)", 2.6746032347374664e-10),
        ("=GAMMA.INV(0.25,5E9,2)", 9999904612.381388),
        ("=GAMMA.INV(0.25,1E6,2)", 1998650.6573691743),
    ]);
}

#[test]
fn excel16_distribution_bessel_and_xirr_precision() {
    check_values(&[
        ("=BESSELJ(1.5,0)", 0.5118276712499389),
        ("=BESSELJ(1.5,2)", 0.23208767901744795),
        ("=BESSELJ(-10,2)", 0.25463021437175043),
        ("=BESSELY(1.5,0)", 0.382448924765029),
        ("=BESSELY(10,2)", -0.005868082619352413),
        ("=BESSELI(1.5,0)", 1.6467232021476756),
        ("=BESSELK(1.5,0)", 0.21380556932365397),
        ("=F.DIST.RT(1.5,1E10,5)", 0.35125764132391524),
        ("=F.DIST(1.5,5,1E10,TRUE)", 0.8139701662887353),
        ("=F.DIST(1,1E10,1E10,TRUE)", 0.5),
        ("=F.DIST(1,1E10,1E10,FALSE)", 19947.11401957298),
        ("=BETA.DIST(0.25,1E6,3E6,TRUE)", 0.5000767764806816),
        ("=GAMMA.DIST(1E10,5E9,2,TRUE)", 0.5000018806319452),
        ("=CHISQ.DIST(1E10,1E10,TRUE)", 0.5000018806319452),
        ("=T.DIST(1.5,1E10,FALSE)", 0.12951759566447515),
        ("=T.DIST.2T(1.5,1E10)", 0.13361440256928608),
        ("=GAMMA.INV(0.25,1,2)", 0.5753641449035618),
        ("=NORM.S.INV(0.25)", -0.6744897501960819),
        ("=NORM.DIST(1.5,0,1,TRUE)", 0.9331927987311419),
        ("=POISSON.DIST(3,2,TRUE)", 0.8571234604985469),
        ("=LOGNORM.DIST(2,0,1,TRUE)", 0.7558914042144174),
        ("=NEGBINOM.DIST(2,3,0.25,TRUE)", 0.103515625),
        ("=WEIBULL.DIST(1.5,2,2,TRUE)", 0.430217175269077),
        ("=EXPON.DIST(1.5,2,TRUE)", 0.950212931632136),
        ("=BETA.DIST(0.25,2,2,TRUE)", 0.15625),
        ("=BINOM.DIST(3,8,0.25,TRUE)", 0.8861846923828125),
        ("=HYPGEOM.DIST(2,8,3,8,TRUE)", 0.0),
        (
            "=XIRR({-100;30;40;50},{45351;45535;45716;45900})",
            0.185321444272995,
        ),
        (
            "=XIRR({-100;30;40;50},{45351;45535;45716;45900},0)",
            0.18532145019531254,
        ),
    ]);
}
