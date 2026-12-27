use anyhow::{bail, Result};

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_default();
    let args = args.collect::<Vec<_>>();
    match command.as_str() {
        "financial_iteration_probe" | "financial_reopen_probe" => {
            office::excel::run(&command, &args)
        }
        "cell_format_cases"
        | "merged_cell_and_break_cases"
        | "preset_shape_cases"
        | "tracked_note_and_replace_cases"
        | "review_selection_jobs"
        | "review_navigation"
        | "review_geometry"
        | "nts_composite" => office::word::run(&command, &args),
        "author_smoke"
        | "native_edits"
        | "floating_edits"
        | "floating_objects_more"
        | "paragraph_borders" => office::hangul::run(&command, &args),
        _ => bail!("usage: office COMMAND [arguments] (see tools/office/README.md)"),
    }
}
