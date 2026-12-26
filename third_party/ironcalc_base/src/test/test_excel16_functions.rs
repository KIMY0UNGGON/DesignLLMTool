use super::util::new_empty_model;

fn check(inputs: &[(&str, &str)], cases: &[(&str, &str)]) {
    let mut model = new_empty_model();
    for &(cell, text) in inputs {
        model._set(cell, text);
    }
    for (i, (formula, _)) in cases.iter().enumerate() {
        model._set(&format!("K{}", 1 + i * 3), &format!("={formula}"));
    }
    model.evaluate();
    for (i, (formula, want)) in cases.iter().enumerate() {
        assert_eq!(
            model._get_text(&format!("K{}", 1 + i * 3)),
            *want,
            "{formula}"
        );
    }
}

#[test]
fn domain_and_error_priority() {
    check(
        &[],
        &[
            ("ISNUMBER(SIN(2^27-1))", "TRUE"),
            ("FORECAST.ETS(1E300,{1,2,3},{1,2,3})", "#NUM!"),
            ("SIN(2^27)", "#NUM!"),
            ("COS(-2^27)", "#NUM!"),
            ("COT(0)", "#DIV/0!"),
            ("MOD(1125899999999,1)", "0"),
            ("MOD(1125900000000,1)", "#NUM!"),
            ("MOD(1E300,2)", "#NUM!"),
            ("MOD(3,0)", "#DIV/0!"),
            ("POWER(1E300,2)", "#NUM!"),
            ("IFERROR(1E300*1E300,42)", "42"),
            ("IFERROR(ASIN(2),42)", "42"),
            ("ISERROR(EXP(1000))", "TRUE"),
            ("0^-1", "#DIV/0!"),
            ("BASE(5,16,256)", "#NUM!"),
            ("DECIMAL(\"ff\",10)", "#NUM!"),
            ("ISERROR(FACT(1E300))", "TRUE"),
            ("FACTDOUBLE(1E300)", "#NUM!"),
            ("SUMXMY2(A1:XFD10000,{1,2})", "#N/A"),
            ("MULTINOMIAL(171)", "#NUM!"),
            ("MULTINOMIAL(1E300,2)", "#NUM!"),
            ("COVARIANCE.S({2;\"x\";TRUE;\"\";6},{1;2;3;4;5})", "8"),
            ("COVAR(2.5,{1;2;3;4;5})", "#N/A"),
            ("LINEST(2.5)", "0"),
            ("@TREND({2;4;5;4;5},{3;3;3;3;3})", "4"),
            ("CORREL({1;2;3},{1;2})", "#N/A"),
            ("CHISQ.TEST(2.5,{1,2;3,4})", "#N/A"),
            ("ISODD(1E300)", "FALSE"),
            ("ISEVEN(1E300)", "TRUE"),
        ],
    );
}

#[test]
fn coercion_depends_on_function_and_origin() {
    check(
        &[("A1", "'12"), ("A2", "TRUE")],
        &[
            ("SUMSQ(\"12\")", "144"),
            ("SUMSQ(A1)", "0"),
            ("SUMSQ(TRUE)", "1"),
            ("SUMSQ(A2)", "0"),
            ("VAR.P(\"12\")", "0"),
            ("SQRTPI(TRUE)", "#VALUE!"),
            ("FACTDOUBLE(A2)", "#VALUE!"),
            ("CEILING.MATH(2.5,)", "3"),
            ("FLOOR.PRECISE(2.5,)", "2"),
            ("CEILING.MATH(2.5,0)", "0"),
            ("DECIMAL(\"\",16)", "0"),
            ("SERIESSUM(1.5,2,2,A1)", "27"),
            ("SERIESSUM(0,2,2,{0.05;0.06})", "0"),
            ("RANDBETWEEN(-2.5,-2.5)", "-2"),
            ("ADDRESS(2,2,,,)", "$B$2"),
            ("ADDRESS(2,2,1,TRUE,TRUE)", "'TRUE'!$B$2"),
        ],
    );
}

#[test]
fn offline_and_reference_functions() {
    check(
        &[("A1", "2.5"), ("A2", "abc"), ("A3", "=#N/A")],
        &[
            ("BAHTTEXT(1234.675)", "หนึ่งพันสองร้อยสามสิบสี่บาทหกสิบแปดสตางค์"),
            ("BAHTTEXT(1.005)", "หนึ่งบาทหนึ่งสตางค์"),
            ("BAHTTEXT(1000000000000000)", "หนึ่งพันล้านล้านบาทถ้วน"),
            ("PHONETIC(A1)", ""),
            ("PHONETIC(A2)", "abc"),
            ("DBCS(\"ABC def\")", "ＡＢＣ　ｄｅｆ"),
            ("SHEET(A3)", "1"),
            ("SHEETS(A1:A3)", "1"),
            ("CELL(\"width\",A1)", "8"),
            ("CELL(\"color\",A1)", "0"),
            ("FORMULATEXT(A1:A3)", "#N/A"),
            ("ISFORMULA(A1:A3)", "FALSE"),
            ("AREAS((A1:A2,C1:C3,E5))", "3"),
            ("AREAS(A1:C3 B2:D4)", "1"),
            ("AREAS(A1:A3 C2:D4)", "#NULL!"),
            ("RATE(10,-100,-1000,0,0,0.1)", "#NUM!"),
            ("RATE(10,-100,-1000,0,0,-1)", "#VALUE!"),
            ("GETPIVOTDATA(\"Age\",A1)", "#REF!"),
            ("RTD(\"missing\",\"\",\"x\")", "#N/A"),
            ("WEBSERVICE(\"\")", "#VALUE!"),
            ("CUBEVALUE(\"Conn\")", "#N/A"),
            ("CUBERANKEDMEMBER(\"c\",\"m\",\"abc\")", "#VALUE!"),
            ("CUBESETCOUNT(#DIV/0!)", "#DIV/0!"),
        ],
    );
}

#[test]
fn inline_constants_keep_positions_and_type_rules() {
    check(
        &[("A1", "2"), ("A2", "x"), ("A3", "TRUE"), ("A5", "6")],
        &[
            ("SUM({1,2,TRUE,\"3\"})", "3"),
            ("AVERAGE({1,2,TRUE,\"3\"})", "1.5"),
            ("COUNT({1,2,TRUE,\"3\"})", "2"),
            ("COUNTA({1,2,TRUE,\"3\"})", "4"),
            ("MIN({1,2,TRUE,\"3\"})", "1"),
            ("MAX({1,2,TRUE,\"3\"})", "2"),
            ("STDEV.P({1,2,TRUE,\"3\"})", "0.5"),
            ("VAR.S({1,2,TRUE,\"3\"})", "0.5"),
            ("MEDIAN({1,2,TRUE,\"3\"})", "1.5"),
            ("PRODUCT({1,2,TRUE,\"3\"})", "2"),
            ("SUMSQ({1,2,TRUE,\"3\"})", "5"),
            ("AVERAGEA({1,TRUE,\"3\"})", "0.5"),
            ("SKEW.P(1,2)", "#DIV/0!"),
            ("SKEW.P(0.1,0.2)", "#DIV/0!"),
            ("NPV(-1,A1:A2)", "#DIV/0!"),
            ("MAXA(C1:C3)", "0"),
            ("MINA(C1:C3)", "0"),
            ("AVERAGE({TRUE;FALSE;TRUE})", "#DIV/0!"),
            ("COUNT({1;#N/A;3})", "2"),
            ("PRODUCT({1;#N/A;3})", "#N/A"),
            ("MAXA({TRUE;FALSE})", "0"),
            ("NPV(0,{-100;30;40;50})", "$20.00"),
            ("SUMXMY2(A1:A5,{1;2;3;4;5})", "2"),
            ("SUMX2PY2({1,2},{3})", "#N/A"),
            ("ISNUMBER({3;1})", "TRUE"),
            ("N({1,2;3,4})", "1"),
        ],
    );
}

#[test]
fn conditional_dimensions_and_criteria() {
    check(
        &[
            ("A1", "2"),
            ("A2", "'2"),
            ("A3", "x"),
            ("A4", "=\"\""),
            ("A6", "*"),
            ("B1", "10"),
            ("B2", "20"),
            ("B3", "30"),
        ],
        &[
            ("COUNTIF(A5,\">2\")", "0"),
            ("SUMIF(A1,2,B1)", "10"),
            ("COUNTIF(A1:A6,\"\")", "2"),
            ("COUNTIF(A1:A6,\"=\")", "1"),
            ("COUNTIFS(A1:A6,\"<>\")", "5"),
            ("COUNTIF(A1:A6,\"<>x\")", "5"),
            ("COUNTIF(A1:A6,\"~*\")", "1"),
            ("COUNTIF(A1:A6,\"2\")", "2"),
            ("SUMIF(A1:A6,2,B1)", "30"),
            ("AVERAGEIF(A1:A6,2,B1)", "15"),
            ("SUMIFS(B1:B3,A1:A6,2)", "#VALUE!"),
            ("AVERAGEIFS(B1:B3,A1:A2,2)", "#VALUE!"),
            ("MAXIFS(B1:B3,A1:A2,2)", "#VALUE!"),
            ("MINIFS(B1:B3,A1:A2,2)", "#VALUE!"),
            ("COUNTIFS(A1:A2,2,B1:B3,10)", "#VALUE!"),
            ("DSUM(A1:B3,2,A2)", "#VALUE!"),
        ],
    );
}

#[test]
fn scalar_intersection_and_fixed_arrays() {
    let mut model = new_empty_model();
    model._set("A1", "=@IF(TRUE,{1,2;3,4})");
    model._set("A2", "=@IFERROR({1,2;3,4},2.5)");
    model._set("A3", "=@TRANSPOSE({1,2;3,4})");
    model
        .set_user_array_formula(0, 1, 3, 3, 3, "=MUNIT(2)")
        .unwrap();
    model
        .set_user_array_formula(0, 5, 3, 2, 3, "={1,2}")
        .unwrap();
    model
        .set_user_array_formula(0, 9, 3, 2, 2, "=MINVERSE({2.5})")
        .unwrap();
    model
        .set_user_array_formula(0, 12, 3, 2, 3, "={1;2}")
        .unwrap();
    model.evaluate();
    for (cell, want) in [
        ("A1", "1"),
        ("A2", "1"),
        ("A3", "1"),
        ("D2", "1"),
        ("E2", "#N/A"),
        ("C3", "#N/A"),
        ("D7", "2"),
        ("D10", "0.4"),
        ("D13", "2"),
        ("D14", "#N/A"),
    ] {
        assert_eq!(model._get_text(cell), want, "{cell}");
    }
}

#[test]
fn independent_ets_series() {
    for (values, expected) in [
        (
            [20, 24, 9, 17, 24, 20, 9, 5, 32, 30, 8, 24],
            29.8439929791711,
        ),
        ([5, 6, 8, 7, 6, 8, 11, 8, 6, 9, 10, 14], 9.865330169527615),
    ] {
        let mut m = new_empty_model();
        for (i, y) in values.iter().enumerate() {
            m._set(&format!("A{}", i + 1), &(i + 1).to_string());
            m._set(&format!("B{}", i + 1), &y.to_string());
        }
        m._set("D1", "=FORECAST.ETS(13,B1:B12,A1:A12,4)");
        m._set("D2", "=FORECAST.ETS.STAT(B1:B12,A1:A12,8)");
        m._set("D3", "=FORECAST.ETS(13,B1:B11,A1:A12)");
        m._set("D4", "=FORECAST.ETS.CONFINT(13,B1:B12,A1:A12,1)");
        m.evaluate();
        let crate::cell::CellValue::Number(got) = m.get_cell_value_by_index(0, 1, 4).unwrap()
        else {
            panic!("Expected a forecast")
        };
        assert!((got - expected).abs() < 1e-10, "{got} != {expected}");
        assert_eq!(m._get_text("D2"), "1");
        assert_eq!(m._get_text("D3"), "#N/A");
        assert_eq!(m._get_text("D4"), "#NUM!");
    }
}
