use std::{env, fs};
fn main() {
    let mut args = env::args().skip(1);
    let input = args.next().expect("input workbook");
    let output = args.next().expect("output workbook");
    let bytes = fs::read(input).expect("read input");
    let edited = designllm_xlsx::edit_chart_cell(&bytes, "Main", "Z1", "17").expect("calculate and edit");
    fs::write(output, edited.bytes).expect("write output");
}
