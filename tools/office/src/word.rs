#[cfg(windows)]
mod automation;
#[cfg(windows)]
mod cases;
mod input;
mod jobs;
#[cfg(windows)]
mod navigation;
mod nts;
#[cfg(windows)]
mod reopen;
mod review;

#[cfg(windows)]
use crate::session::{App, Session};
use anyhow::{bail, Result};
use std::path::Path;

pub fn run(command: &str, args: &[String]) -> Result<()> {
    match (command, args) {
        ("nts_composite", [dir]) => nts::run(Path::new(dir), false),
        ("nts_composite", [dir, flag]) if flag == "--compare" => nts::run(Path::new(dir), true),
        ("review_selection_jobs", [dir]) => jobs::write(Path::new(dir)),
        ("review_geometry", [dir]) => review::check_geometry(Path::new(dir)),
        ("review_selection_jobs", [dir, flag]) if flag == "--check" => {
            review::compare::check(Path::new(dir))
        }
        #[cfg(windows)]
        ("review_selection_jobs", [dir, flag, extra @ ..]) if flag == "--open" => {
            Session::run(App::Word, 900, |word| {
                reopen::run(word, Path::new(dir), extra)
            })
        }
        #[cfg(windows)]
        ("review_selection_jobs", [dir, flag]) if flag == "--check-fields" => {
            Session::run(App::Word, 120, |word| review::fields(word, Path::new(dir)))
        }
        #[cfg(windows)]
        ("review_navigation", []) => Session::run(App::Word, 90, |word| navigation::check(word)),
        #[cfg(windows)]
        (
            "cell_format_cases"
            | "merged_cell_and_break_cases"
            | "preset_shape_cases"
            | "tracked_note_and_replace_cases",
            [_, extra @ ..],
        ) if command == "cell_format_cases" || extra.is_empty() => {
            Session::run(App::Word, 240, |word| cases::run(word, command, args))
        }
        _ => bail!("invalid arguments for {command} or Word unavailable on this platform"),
    }
}
