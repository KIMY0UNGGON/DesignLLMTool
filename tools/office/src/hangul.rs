//! Local Hangul measurement tools. Fixture building and validation also run on Unix.
use anyhow::{bail, Result};
#[cfg(windows)]
use anyhow::{ensure, Context};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
mod automation;
#[cfg(windows)]
mod edits;
mod inputs;
mod layout;
#[cfg(windows)]
mod native;
#[cfg(any(windows, test))]
mod object_spec;
#[cfg(any(windows, test))]
mod records;
#[cfg(windows)]
mod refresh;

fn work_dir(name: &str) -> Result<PathBuf> {
    let path = std::path::absolute(name)?;
    fs::create_dir_all(&path)?;
    Ok(path)
}

pub fn run(command: &str, args: &[String]) -> Result<()> {
    match (command, args) {
        ("floating_objects_more", [action, out]) if action == "specs" => {
            layout::specs(Path::new(out))
        }
        ("floating_objects_more", [action, part, work]) if action == "build" => {
            layout::build(&work_dir(work)?, Some(part), &[]).map(|_| ())
        }
        ("paragraph_borders", [action, work, names @ ..]) if action == "--build" => {
            layout::build(&work_dir(work)?, None, names).map(|_| ())
        }
        #[cfg(windows)]
        _ => {
            let _lock = automation::Lock::acquire()?;
            match (command, args) {
                ("author_smoke", []) => native::author(Path::new(
                    &std::env::var_os("DLT_HWP_AUTHOR_OUT")
                        .context("set DLT_HWP_AUTHOR_OUT to the author_tests output directory")?,
                )),
                ("native_edits", [work]) => native::measure(&work_dir(work)?),
                ("native_edits", [work, action]) if action == "hwp" => {
                    native::verify(&work_dir(work)?)
                }
                ("native_edits", [work, fixture, prefixes @ ..]) => {
                    refresh::update(&work_dir(work)?, Path::new(fixture), prefixes)
                }
                ("floating_edits", [action, paths @ ..]) if action == "--open" => {
                    ensure!(!paths.is_empty(), "--open requires at least one HWPX path");
                    edits::reopen(paths)
                }
                ("floating_edits", [work]) => edits::run(&work_dir(work)?),
                ("floating_objects_more", [action, part, work, out]) if action == "measure" => {
                    layout::measure(&work_dir(work)?, Some(part), &[], Path::new(out))
                }
                ("paragraph_borders", [work, out, names @ ..]) => {
                    layout::measure(&work_dir(work)?, None, names, Path::new(out))
                }
                _ => bail!("invalid arguments for {command}"),
            }
        }
        #[cfg(not(windows))]
        _ => bail!("{command} requires Windows with Hangul installed"),
    }
}
