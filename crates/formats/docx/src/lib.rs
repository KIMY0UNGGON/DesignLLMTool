//! Native DOCX engine (designllm-docx).
//!
//! The original package is an immutable asset. The flow model comes from `word/document.xml`, and each
//! native record ties a model node to its original XML. An edit is written back as byte-range changes to the
//! original parts: unchanged blocks are copied verbatim, and unknown XML is never regenerated.
//! `verify_saved` re-parses the written package and compares it with the model before a save is published.
//!
//! Entry point: [`DocxEngine`] (`EngineAdapter`, kind `Docx`).

#![forbid(unsafe_code)]

pub mod diag;
pub mod engine;
mod field_keys;
mod binding;
pub mod guard;
mod chart;
mod copy_text;
mod diagram;
mod drawing;
mod eq_field;
mod fields;
mod footnote;
mod frames;
mod bookmark;
mod caption;
mod text_box;
mod text_box_edit;
mod watermark;
mod shape;
mod cell_lines;
mod column_break;
mod endnote_position;
mod page_border;
mod page_color;
mod format_marks;
mod grid;
mod header_footer;
mod line_metrics;
mod math;
mod notes;
mod page_break;
mod paragraph_split;
mod list_templates;
mod numbering;
mod pitch;
mod review;
mod comment_thread;
#[cfg(test)]
mod comment_thread_tests;
mod review_change;
mod settings;
mod story;
mod strict;
mod table_rows;
mod table_structure;
mod text_frame;
mod toc;
pub mod model;
pub mod ops;
pub mod parse;
pub mod png;
pub mod props;
pub mod styles;
pub mod template;
pub mod theme;
pub mod tree;
pub mod units;
pub mod verify;
pub mod write;

#[cfg(test)]
mod word_axes;
#[cfg(test)]
mod corpus_roundtrip;
#[cfg(test)]
mod word_axes2;
#[cfg(test)]
mod table_row_axes;
#[cfg(test)]
mod text_box_edit_tests;
#[cfg(test)]
mod table_structure_tests;
#[cfg(test)]
mod watermark_tests;
#[cfg(test)]
mod page_border_tests;
#[cfg(test)]
mod page_color_tests;
#[cfg(test)]
mod layout_model_tests;
#[cfg(test)]
mod frames_tests;
#[cfg(test)]
mod float_table_tests;
#[cfg(test)]
mod east_asia_fallback_tests;
#[cfg(test)]
mod composer_clip_tests;
#[cfg(test)]
mod created_docs;
#[cfg(test)]
mod hyperlink_tests;
#[cfg(test)]
mod distribute_tests;
#[cfg(test)]
mod linebreak_tests;
#[cfg(test)]
mod list_line_tests;
#[cfg(test)]
mod paragraph_split_tests;
#[cfg(test)]
mod atom_delete_tests;
#[cfg(test)]
mod cut_paste_tests;
#[cfg(test)]
mod tracked_atom_delete_tests;
#[cfg(test)]
mod tracked_note_delete_tests;
#[cfg(test)]
mod column_break_tests;
#[cfg(test)]
mod shape_preset_tests;
#[cfg(test)]
mod tracked_insert_tests;
#[cfg(test)]
mod copy_text_tests;
#[cfg(test)]
mod bookmark_typing_tests;
#[cfg(test)]
mod review_change_tests;

pub use engine::{DocxEngine, ENGINE_ID};
pub use template::DOCX_MIME;
