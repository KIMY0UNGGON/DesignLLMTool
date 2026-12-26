//! The keys Word and Hangul users know, in a Word (DOCX) or Hangul (HWP, HWPX) document. Canvas, Slides, Figure and Workbook keep
//! the registry's shortcuts (`commands.rs`) alone.
//!
//! The registry has one shortcut for a command, whatever is open, so the keys that differ by the document's kind are here
//! ([`WORD_KEYS`], [`HANGUL_KEYS`], [`HANGUL_CHORDS`]). They are taken in `raw_input_hook`, before the text editor and the
//! registry's shortcuts see them, with the modifiers exactly as listed, and only while the document has the keyboard: in the AI
//! prompt, a dialog or another field the keys keep their other meaning (`Ctrl+Enter` sends the request there). A key that acts on
//! text needs a caret or a selection; without one it is left to the registry (`Ctrl+E` opens the export menu).
//!
//! An open paragraph edit holds the document at the revision it started from, so a key that changes the document ends the edit,
//! makes its change, and opens the edit again with the same characters selected (`CellEditFollow::Native`). Keys typed meanwhile
//! wait and go to the edit that opens.

use std::collections::HashSet;

use designllm_contracts::{ArtifactBody, ArtifactKind, FlowBlock, FlowDocument, OfficeEdit, Operation, Selection, StylePatch, TextBaseline, TextRange, TextRun, EMU_PER_PT};
use eframe::egui::{self, Context, Event, Key, Modifiers};
use serde_json::{json, Value};

use super::inline_cell_nav::{is_keyboard, CellEditFollow};
use super::ribbon::{NativeDialog, RibbonFocus, Tab};
use super::state::PendingAction;
use super::story::hangul_kind;
use super::story_caret::StoryTarget;
use super::story_range::StoryPoint;
use super::DesktopApp;

const NONE: u8 = 0;
const CTRL: u8 = 1;
const SHIFT: u8 = 2;
const ALT: u8 = 4;

/// How long the first key of a chord waits for the second one, in seconds.
pub(super) const CHORD_TIMEOUT: f64 = 1.5;
/// A press of a key taken less than this many seconds ago and not released since is the keyboard repeating it.
const REPEAT_WITHIN: f64 = 1.1;
/// The font sizes the size keys stay in, in points (Word's limits).
const FONT_SIZE_PT: (f64, f64) = (1.0, 1638.0);

/// What a native key does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Native {
    /// A registry command without arguments that leaves the document's text alone.
    Command(&'static str),
    /// A registry command without arguments that puts something into the document.
    Insert(&'static str),
    /// A break after which the caret goes on in the text that follows it.
    Break(&'static str),
    Undo,
    Redo,
    /// A character mark (a `text.style_range` argument), turned on, or off when every selected character has it.
    Mark(&'static str),
    Superscript,
    Subscript,
    DeleteParagraphText,
    AppendRow,
    ClearFormatting,
    /// One point larger or smaller, each size on its own.
    FontStep(bool),
    Align(&'static str),
    LineSpacing(u32),
    /// The first line's indent, on or off.
    FirstLine,
    TrackChanges,
    /// Word's Ctrl+Shift+C and Ctrl+Shift+V.
    CopyFormat,
    PasteFormat,
    /// Hangul's Alt+C: puts the copied shape on the selected characters, or copies the shape at the caret.
    CopyShape,
    Dialog(NativeDialog),
    RibbonTab(Tab),
    Focus(RibbonFocus),
}

impl Native {
    /// The command the key stands for: the key is off where the command is.
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Command(id) | Self::Insert(id) | Self::Break(id) => id,
            Self::Undo => "edit.undo",
            Self::Redo => "edit.redo",
            Self::DeleteParagraphText => "text.replace",
            Self::AppendRow => "doc.table.insert_rows_below",
            Self::Mark(_) | Self::Superscript | Self::Subscript | Self::ClearFormatting | Self::FontStep(_) => "text.style_range",
            Self::Align(_) | Self::LineSpacing(_) | Self::FirstLine => "doc.paragraph_format",
            Self::TrackChanges => "doc.track_changes",
            Self::CopyFormat | Self::PasteFormat | Self::CopyShape => "doc.format_painter",
            Self::Dialog(dialog) => dialog.command(),
            Self::RibbonTab(_) | Self::Focus(_) => "nav.ribbon_tab",
        }
    }

    /// Whether the key acts on the characters or the paragraph at the caret.
    fn needs_caret(self) -> bool {
        !matches!(self, Self::Command(_) | Self::Insert(_) | Self::Undo | Self::Redo | Self::TrackChanges | Self::RibbonTab(_) | Self::Focus(_))
    }

    /// Whether an open paragraph edit goes on untouched.
    fn keeps_edit(self) -> bool {
        matches!(self, Self::Command(_) | Self::RibbonTab(_))
    }

    /// Whether the edit the key ended opens again. A dialog and a ribbon control take the keyboard; a picture comes in later.
    fn reopens(self) -> bool {
        !matches!(self, Self::Dialog(_) | Self::Focus(_) | Self::Insert("add.image"))
    }

    /// Whether holding the key down goes on doing it.
    fn repeats(self) -> bool {
        matches!(self, Self::Undo | Self::Redo | Self::FontStep(_))
    }
}

/// Word's keys (Word 365, Korean) that the DOCX engine has a command for.
///
/// Without a caret, `Ctrl+=` stays the window's zoom. `Ctrl+Shift+=` arrives as `+` on most keyboards.
pub(super) const WORD_KEYS: &[(u8, Key, Native)] = &[
    (CTRL, Key::Z, Native::Undo),
    (CTRL, Key::Y, Native::Redo),
    (CTRL, Key::B, Native::Mark("bold")),
    (CTRL, Key::I, Native::Mark("italic")),
    (CTRL, Key::U, Native::Mark("underline")),
    (CTRL | SHIFT, Key::D, Native::Mark("strikethrough")),
    (ALT | SHIFT, Key::Num5, Native::Mark("strikethrough")),
    (CTRL, Key::Equals, Native::Subscript),
    (CTRL | SHIFT, Key::Equals, Native::Superscript),
    (CTRL | SHIFT, Key::Plus, Native::Superscript),
    (CTRL, Key::Space, Native::ClearFormatting),
    (CTRL, Key::CloseBracket, Native::FontStep(true)),
    (CTRL, Key::OpenBracket, Native::FontStep(false)),
    (CTRL, Key::L, Native::Align("left")),
    (CTRL, Key::E, Native::Align("center")),
    (CTRL, Key::R, Native::Align("right")),
    (CTRL, Key::J, Native::Align("justify")),
    (CTRL | SHIFT, Key::J, Native::Align("distribute")),
    (CTRL, Key::Num1, Native::LineSpacing(100)),
    (CTRL, Key::Num2, Native::LineSpacing(200)),
    (CTRL, Key::Num5, Native::LineSpacing(150)),
    (CTRL, Key::Enter, Native::Break("add.page_break")),
    (CTRL, Key::K, Native::Dialog(NativeDialog::Hyperlink)),
    (CTRL | ALT, Key::F, Native::Dialog(NativeDialog::Footnote)),
    (CTRL | ALT, Key::D, Native::Dialog(NativeDialog::Endnote)),
    (CTRL | ALT, Key::M, Native::Dialog(NativeDialog::Comment)),
    (CTRL | SHIFT, Key::E, Native::TrackChanges),
    (CTRL | SHIFT, Key::C, Native::CopyFormat),
    (CTRL | SHIFT, Key::V, Native::PasteFormat),
];

/// Hangul 2020: Ctrl+Y clears the caret's paragraph. Outside text it falls through to Redo.
pub(super) const HANGUL_KEYS: &[(u8, Key, Native)] = &[
    (CTRL, Key::Z, Native::Undo),
    (CTRL | SHIFT, Key::Z, Native::Redo),
    (CTRL, Key::Y, Native::DeleteParagraphText),
    (ALT, Key::N, Native::Command("nav.new")),
    (ALT, Key::O, Native::Command("nav.open_file")),
    (ALT, Key::S, Native::Command("file.save")),
    (CTRL, Key::F2, Native::Command("edit.replace")),
    (CTRL, Key::B, Native::Mark("bold")),
    (CTRL, Key::I, Native::Mark("italic")),
    (CTRL, Key::U, Native::Mark("underline")),
    (ALT | SHIFT, Key::E, Native::FontStep(true)),
    (ALT | SHIFT, Key::R, Native::FontStep(false)),
    (CTRL | SHIFT, Key::L, Native::Align("left")),
    (CTRL | SHIFT, Key::C, Native::Align("center")),
    (CTRL | SHIFT, Key::R, Native::Align("right")),
    (CTRL | SHIFT, Key::M, Native::Align("justify")),
    (CTRL | SHIFT, Key::T, Native::Align("distribute")),
    (CTRL, Key::F6, Native::FirstLine),
    (CTRL, Key::Enter, Native::Break("doc.page_break")),
    (ALT, Key::C, Native::CopyShape),
    (NONE, Key::F7, Native::RibbonTab(Tab::PageLayout)),
    (NONE, Key::F6, Native::Focus(RibbonFocus::Style)),
    (CTRL, Key::F10, Native::Focus(RibbonFocus::Symbols)),
    (ALT, Key::L, Native::Focus(RibbonFocus::Font)),
    (ALT, Key::T, Native::Focus(RibbonFocus::Paragraph)),
];

/// Hangul's 겹글쇠: Ctrl with the first key, then the second key, with or without Ctrl. An entry whose command is off for the
/// document is as good as absent. Both Hangul formats have the note and hyperlink chords.
pub(super) const HANGUL_CHORDS: &[(Key, Key, Native)] = &[
    (Key::N, Key::T, Native::Insert("add.table")),
    (Key::N, Key::I, Native::Insert("add.image")),
    (Key::N, Key::N, Native::Dialog(NativeDialog::Footnote)),
    (Key::N, Key::E, Native::Dialog(NativeDialog::Endnote)),
    (Key::G, Key::Q, Native::Command("view.zoom_100")),
    (Key::G, Key::P, Native::Command("view.zoom_fit")),
    (Key::G, Key::T, Native::Command("view.formatting_marks")),
    (Key::K, Key::H, Native::Dialog(NativeDialog::Hyperlink)),
];

/// What the first key of a chord does alone, once no second key came: the window's own Ctrl+N.
fn chord_alone(first: Key) -> Option<Native> {
    (first == Key::N).then_some(Native::Command("nav.new"))
}

/// The state of the native keys.
#[derive(Default)]
pub(super) struct NativeKeys {
    chord: Option<Chord>,
    /// The key taken last, until it is released, and when it was pressed last.
    held: Option<(Key, f64)>,
    /// Keys pressed while a composition is open, for when it has closed.
    waiting: Vec<Event>,
    /// Ctrl+Shift+V came as a paste, so its release is not the press.
    pasted: bool,
    /// The format Word's Ctrl+Shift+C and Hangul's Alt+C copied, and the document it is of.
    pub(super) format: Option<(String, designllm_flow::painter::DocPaint)>,
}

/// The first key of a chord, waiting for the second.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Chord {
    pub(super) first: Key,
    pub(super) since: f64,
}

/// What a key pressed while a chord waits does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ChordStep {
    Run(Native),
    /// Esc: the chord ends and nothing else happens.
    Cancel,
    /// The key ends no chord with the first one. It is taken: a letter typed for a chord is not text.
    Unknown,
    /// Another shortcut (Ctrl+S): the chord ends and the key goes on.
    Pass,
}

/// The second key of a chord that began with `first`. `enabled` says whether a command runs in the open document.
pub(super) fn chord_step(first: Key, key: Key, modifiers: u8, enabled: impl Fn(&str) -> bool) -> ChordStep {
    if key == Key::Escape {
        return ChordStep::Cancel;
    }
    let entry = HANGUL_CHORDS.iter().find(|(a, b, native)| *a == first && *b == key && enabled(native.command()));
    match (entry, modifiers) {
        (Some((_, _, native)), NONE | CTRL) => ChordStep::Run(*native),
        (_, NONE | SHIFT) => ChordStep::Unknown,
        _ => ChordStep::Pass,
    }
}

/// Whether `key` with Ctrl begins a chord: some chord with it is on.
pub(super) fn begins_chord(key: Key, enabled: impl Fn(&str) -> bool) -> bool {
    HANGUL_CHORDS.iter().any(|(first, _, native)| *first == key && enabled(native.command()))
}

fn modifier_bits(modifiers: Modifiers) -> u8 {
    let ctrl = if modifiers.ctrl || modifiers.command || modifiers.mac_cmd { CTRL } else { 0 };
    ctrl | if modifiers.shift { SHIFT } else { 0 } | if modifiers.alt { ALT } else { 0 }
}

/// The native key of a document of `kind`.
pub(super) fn native_key(kind: ArtifactKind, modifiers: Modifiers, key: Key) -> Option<Native> {
    let keys = match kind {
        ArtifactKind::Docx => WORD_KEYS,
        ArtifactKind::Hwp | ArtifactKind::Hwpx => HANGUL_KEYS,
        _ => return None,
    };
    let bits = modifier_bits(modifiers);
    keys.iter().find(|(with, of, _)| *with == bits && *of == key).map(|(_, _, native)| *native)
}

/// A key on a table.
#[derive(Clone, Copy, Debug, PartialEq)]
enum TableKey {
    Merge,
    Split,
    /// To the next cell (`true`) or the one before.
    Move(bool),
}

/// A key this module takes out of the input.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Taken {
    ChordBegins,
    Chord(ChordStep),
    Run(Native),
    Table(TableKey),
    /// The keyboard repeats a key that acts once.
    Repeat,
}

/// A key that changes the document or leaves the text, with what it acts on, for when the paragraph's edit has ended.
#[derive(Clone, Debug)]
pub(super) struct NativeRun {
    action: Native,
    /// The selected characters of one paragraph (empty: the caret); `None` with paragraphs selected, or nothing.
    range: Option<TextRange>,
    page: u32,
    reopen: bool,
    revision: u64,
}

/// The characters of `range` by run: (start, end, run), in order.
fn pieces<'a>(flow: &'a FlowDocument, range: &TextRange) -> Vec<(u32, u32, &'a TextRun)> {
    let Some(paragraph) = designllm_flow::tree::find_paragraph(flow, &range.paragraph_id) else { return Vec::new() };
    let logical = designllm_flow::LogicalParagraph::new(paragraph);
    let mut out: Vec<(u32, u32, &TextRun)> = Vec::new();
    for (at, grapheme) in logical.graphemes.iter().enumerate().take(range.end as usize).skip(range.start as usize) {
        let Some(run) = grapheme.pieces.first().filter(|_| !grapheme.protected).and_then(|piece| paragraph.runs.get(piece.run)) else { continue };
        let at = at as u32;
        match out.last_mut() {
            Some((_, end, last)) if *end == at && last.style.font_size == run.style.font_size && std::ptr::eq(*last, run) => *end = at + 1,
            _ => out.push((at, at + 1, run)),
        }
    }
    out
}

/// Every character of `ranges` one point larger (`up`) or smaller, each size on its own, as Word's Ctrl+] and Ctrl+[ do.
pub(super) fn font_steps(flow: &FlowDocument, ranges: &[TextRange], up: bool) -> Vec<Operation> {
    let mut operations: Vec<Operation> = Vec::new();
    for range in ranges {
        for (start, end, run) in pieces(flow, range) {
            let points = run.style.font_size as f64 / EMU_PER_PT as f64 + if up { 1.0 } else { -1.0 };
            let size = (points.clamp(FONT_SIZE_PT.0, FONT_SIZE_PT.1) * EMU_PER_PT as f64).round() as i64;
            if size == run.style.font_size {
                continue;
            }
            // Runs of one size side by side are one change.
            if let Some(Operation::SetTextStyleRange { range: last, patch }) = operations.last_mut() {
                if last.paragraph_id == range.paragraph_id && last.end == start && patch.font_size == Some(size) {
                    last.end = end;
                    continue;
                }
            }
            operations.push(Operation::SetTextStyleRange {
                range: TextRange { paragraph_id: range.paragraph_id.clone(), start, end },
                patch: StylePatch { font_size: Some(size), ..StylePatch::default() },
            });
        }
    }
    operations
}

/// The paragraphs of the cell Tab (`next`) or Shift+Tab goes to from the paragraph `from`: the first and the last one. `None` at the
/// table's first or last cell.
pub(super) fn cell_beside(document: &FlowDocument, from: &str, next: bool) -> Option<(String, String)> {
    let at = super::docx_table::cell_of(document, from)?;
    let cells: Vec<_> = at.table.rows.iter().flatten().collect();
    let here = at.table.rows.iter().take(at.row as usize).map(Vec::len).sum::<usize>() + at.index;
    let ends = |index: usize| {
        let paragraphs: Vec<&String> = cells[index].blocks.iter().filter_map(|block| match block {
            FlowBlock::Paragraph(paragraph) => Some(&paragraph.id),
            _ => None,
        }).collect();
        Some(((*paragraphs.first()?).clone(), (*paragraphs.last()?).clone()))
    };
    if next { (here + 1..cells.len()).find_map(ends) } else { (0..here).rev().find_map(ends) }
}

fn on_range(range: Option<&TextRange>, key: &str, value: Value) -> Value {
    let mut args = match range {
        Some(range) => json!({ "paragraph_id": range.paragraph_id, "start": range.start, "end": range.end }),
        None => json!({}),
    };
    args[key] = value;
    args
}

fn on_paragraph(range: Option<&TextRange>, key: &str, value: Value) -> Value {
    let mut args = range.map_or_else(|| json!({}), |range| json!({ "paragraph_id": range.paragraph_id }));
    args[key] = value;
    args
}

impl DesktopApp {
    /// The open document's kind, when its keys are these: a Word or Hangul document in the editor, with the keyboard in it or
    /// nowhere, and no dialog open.
    pub(super) fn native_kind(&self, ctx: &Context) -> Option<ArtifactKind> {
        let kind = self.active.as_ref().map(|active| active.kind).filter(|kind| super::story::story_kind(*kind)
            || (self.inline_text_edit.is_some() && matches!(kind, ArtifactKind::Canvas | ArtifactKind::Slides)))?;
        let elsewhere = self.inline_text_edit.is_none()
            && ctx.memory(|memory| memory.focused().is_some_and(|focused| focused != self.text_editor_id))
            && ctx.wants_keyboard_input();
        let ready = self.screen_is_editor()
            && !self.key_dialog_open()
            && !self.board_memo_editor_shown()
            && !super::ribbon::dialog_open(ctx)
            && !elsewhere;
        ready.then_some(kind)
    }

    /// The first key of a chord that waits for the second, for the hint over the board.
    pub(super) fn pending_chord(&self) -> Option<Chord> {
        self.native_keys.chord
    }

    /// Ctrl+Shift+C and Ctrl+Shift+V reach the window as a copy and a paste (egui-winit reads Ctrl+C without its Shift). In a
    /// document that has the key they are put back as keys, before anything holds or reads the input. With no text on the clipboard
    /// a paste does not come at all; the key's release then stands for its press.
    pub(super) fn restore_shifted_clipboard_keys(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        if !input.events.iter().any(|event| matches!(event, Event::Copy | Event::Paste(_) | Event::Key { key: Key::V, pressed: false, .. })) {
            return;
        }
        let shifted = |modifiers: Modifiers| modifier_bits(modifiers) == CTRL | SHIFT;
        let modifiers = input.modifiers;
        let Some(kind) = self.native_kind(ctx) else { return };
        let press = |key: Key| Event::Key { key, physical_key: Some(key), pressed: true, repeat: false, modifiers };
        let mut events = Vec::with_capacity(input.events.len());
        for event in std::mem::take(&mut input.events) {
            match event {
                Event::Copy if shifted(modifiers) && native_key(kind, modifiers, Key::C).is_some() => events.push(press(Key::C)),
                Event::Paste(_) if shifted(modifiers) && native_key(kind, modifiers, Key::V).is_some() => {
                    self.native_keys.pasted = true;
                    events.push(press(Key::V));
                }
                Event::Key { key: Key::V, pressed: false, modifiers: with, .. } => {
                    let seen = std::mem::take(&mut self.native_keys.pasted) || self.native_keys.held.is_some_and(|(key, _)| key == Key::V);
                    if !seen && shifted(with) && native_key(kind, with, Key::V).is_some() {
                        events.push(Event::Key { key: Key::V, physical_key: Some(Key::V), pressed: true, repeat: false, modifiers: with });
                    }
                    events.push(event);
                }
                event => events.push(event),
            }
        }
        input.events = events;
    }

    /// Takes the native keys out of the frame's input and does what they stand for. One key a frame: the keys before it go to the
    /// document first, so it and what follows wait for the next frame.
    pub(super) fn take_native_keys(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        let now = input.time.unwrap_or_else(|| ctx.input(|input| input.time));
        for event in &input.events {
            match event {
                Event::Key { key, pressed: false, .. } if self.native_keys.held.is_some_and(|(held, _)| held == *key) => self.native_keys.held = None,
                Event::WindowFocused(false) => {
                    self.native_keys.held = None;
                    self.end_chord(ctx);
                }
                // A click is another thought than the chord's.
                Event::PointerButton { pressed: true, .. } => {
                    self.end_chord(ctx);
                    self.ribbon_focus = None;
                }
                _ => {}
            }
        }
        // What follows an edit is on its way: the keys wait for it (`route_cell_follow_input`).
        if self.cell_follow_pending() {
            return;
        }
        let Some(kind) = self.native_kind(ctx) else {
            self.end_chord(ctx);
            self.native_keys.waiting.clear();
            return;
        };
        if self.expire_chord(ctx, now) {
            return;
        }
        let composing = self.inline_text_edit.as_ref().is_some_and(|session| session.composing) || self.text_adapter.is_ime_active();
        if composing {
            // The composition's own events close it; a key taken first would cut the letter off.
            let mut index = 0;
            while index < input.events.len() {
                if self.native_match(kind, &input.events[index], now).is_some() {
                    self.native_keys.waiting.push(input.events.remove(index));
                } else {
                    index += 1;
                }
            }
            if !self.native_keys.waiting.is_empty() {
                ctx.request_repaint();
            }
            return;
        }
        let mut waiting = std::mem::take(&mut self.native_keys.waiting);
        if !waiting.is_empty() {
            waiting.append(&mut input.events);
            input.events = waiting;
        }
        let Some((index, taken)) = input.events.iter().enumerate().find_map(|(index, event)| self.native_match(kind, event, now).map(|taken| (index, taken))) else {
            return;
        };
        let typed_before = input.events[..index].iter().any(|event| is_keyboard(event) && !matches!(event, Event::Key { pressed: false, .. }));
        let mut rest = input.events.split_off(index);
        if !typed_before {
            let Event::Key { key, modifiers, .. } = rest.remove(0) else { return };
            // Alt with a letter, and a letter alone, come with the letter as text too.
            if modifier_bits(modifiers) & CTRL == 0 && matches!(rest.first(), Some(Event::Text(_))) {
                rest.remove(0);
            }
            self.native_keys.held = Some((key, now));
            self.take_native(ctx, taken, key, now);
        }
        let (keys, others): (Vec<_>, Vec<_>) = rest.into_iter().partition(is_keyboard);
        input.events.extend(others);
        if self.cell_follow_pending() {
            self.hold_keys(keys);
        } else if !keys.is_empty() {
            self.cell_nav_replay(keys);
            ctx.request_repaint();
        }
    }

    /// What `event` is to a document of `kind`; `None` leaves it to the editor and the registry.
    fn native_match(&self, kind: ArtifactKind, event: &Event, now: f64) -> Option<Taken> {
        let Event::Key { key, pressed: true, repeat, modifiers, .. } = event else { return None };
        let (key, bits) = (*key, modifier_bits(*modifiers));
        let repeated = *repeat || self.native_keys.held.is_some_and(|(held, at)| held == key && now - at < REPEAT_WITHIN);
        let enabled = |id: &str| self.command_enabled_for_current_kind(id);
        if !super::story::story_kind(kind) {
            return match (bits, key) {
                (CTRL, Key::Z) => Some(Taken::Run(Native::Undo)),
                (CTRL, Key::Y) => Some(Taken::Run(Native::Redo)),
                _ => None,
            };
        }
        if let Some(chord) = self.native_keys.chord {
            if repeated {
                return Some(Taken::Repeat);
            }
            match chord_step(chord.first, key, bits, enabled) {
                ChordStep::Pass => {}
                step => return Some(Taken::Chord(step)),
            }
        }
        if let Some(table) = self.table_key(key, bits) {
            return Some(if repeated && !matches!(table, TableKey::Move(_)) { Taken::Repeat } else { Taken::Table(table) });
        }
        if hangul_kind(kind) && bits == CTRL && begins_chord(key, enabled) {
            return Some(if repeated { Taken::Repeat } else { Taken::ChordBegins });
        }
        let native = native_key(kind, *modifiers, key).filter(|native| enabled(native.command()))?;
        if matches!(native, Native::DeleteParagraphText | Native::Subscript) && self.inline_text_edit.is_none() {
            return None;
        }
        if native.needs_caret() && !self.has_text_selection() {
            return None;
        }
        Some(if repeated && !native.repeats() { Taken::Repeat } else { Taken::Run(native) })
    }

    fn take_native(&mut self, ctx: &Context, taken: Taken, key: Key, now: f64) {
        if taken != Taken::Repeat {
            self.end_chord(ctx);
            self.ribbon_focus = None;
        }
        match taken {
            Taken::Repeat | Taken::Chord(ChordStep::Cancel | ChordStep::Pass) => {}
            Taken::ChordBegins => {
                self.native_keys.chord = Some(Chord { first: key, since: now });
                // The Korean input method would keep the second key for a letter.
                ctx.send_viewport_cmd(egui::ViewportCommand::IMEAllowed(false));
                ctx.request_repaint_after(std::time::Duration::from_secs_f64(CHORD_TIMEOUT));
            }
            Taken::Chord(ChordStep::Unknown) => {
                self.notices.info(crate::i18n::tr("이 겹글쇠에는 명령이 없습니다").to_string(), std::time::Instant::now());
            }
            Taken::Chord(ChordStep::Run(native)) | Taken::Run(native) => self.run_native(ctx, native),
            Taken::Table(key) => self.run_table_key(ctx, key),
        }
    }

    fn end_chord(&mut self, ctx: &Context) {
        if self.native_keys.chord.take().is_some() && ctx.wants_keyboard_input() {
            ctx.send_viewport_cmd(egui::ViewportCommand::IMEAllowed(true));
        }
    }

    /// Ends a chord whose second key did not come in time, and does what its first key does alone. Whether it did something.
    fn expire_chord(&mut self, ctx: &Context, now: f64) -> bool {
        let Some(chord) = self.native_keys.chord else { return false };
        let left = CHORD_TIMEOUT - (now - chord.since);
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
            return false;
        }
        self.end_chord(ctx);
        let Some(native) = chord_alone(chord.first) else { return false };
        self.run_native(ctx, native);
        true
    }

    /// The characters selected in one paragraph (an empty range: the caret), as this window last chose them.
    fn native_range(&self, ctx: &Context) -> Option<TextRange> {
        if self.inline_text_edit.is_some() {
            return self.edit_selection(ctx);
        }
        let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|context| &context.selection));
        selection.and_then(|selection| selection.text_range.clone())
    }

    fn has_text_selection(&self) -> bool {
        let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|context| &context.selection));
        self.inline_text_edit.is_some() || selection.is_some_and(|selection| selection.text_range.is_some()) || self.story_selected()
    }

    /// Whether a change of the document is on its way to the host.
    fn change_pending(&self) -> bool {
        self.pending.values().any(|pending| pending.apply.is_some() || matches!(pending.action, PendingAction::History))
    }

    pub(super) fn ui_history(&mut self, ctx: &Context, redo: bool) {
        if self.inline_text_edit.is_none() && self.active.as_ref().is_none_or(|a| !super::story::story_kind(a.kind)) {
            self.invoke_ui(if redo { "edit.redo" } else { "edit.undo" }, json!({}));
        } else {
            self.run_native(ctx, if redo { Native::Redo } else { Native::Undo });
        }
    }

    /// Does `action` now, or once the open paragraph edit has ended and the document is current.
    pub(super) fn run_native(&mut self, ctx: &Context, action: Native) {
        if action.keeps_edit() {
            return self.perform_native(ctx, action, None);
        }
        let Some((artifact_id, revision)) = self.active.as_ref().map(|active| (active.id.clone(), active.revision)) else { return };
        let session = self.inline_text_edit.as_ref();
        if self.text_adapter.is_ime_active() || session.is_some_and(|session| session.conflict.is_some() || session.composing) {
            return self.set_error("텍스트 편집을 끝낸 뒤 이 단축키를 사용하세요".into());
        }
        let page = session.map(|session| session.page_index);
        let range = self.native_range(ctx);
        let range_is_office = self.active.as_ref().is_some_and(|a| super::story::story_kind(a.kind));
        let run = NativeRun { action, range, page: page.unwrap_or(self.page_index), reopen: page.is_some() && range_is_office && action.reopens(), revision };
        self.finish_inline_text_edit();
        if self.native_ready(&artifact_id) {
            self.start_native(ctx, run);
        } else {
            self.set_cell_follow(ctx, CellEditFollow::Native { artifact_id, run });
        }
    }

    /// Whether a change can be made now: no edit is open, no change is on its way, and the document shown is current.
    pub(super) fn native_ready(&self, artifact_id: &str) -> bool {
        self.inline_text_edit.is_none() && !self.change_pending() && self.synced_revision(artifact_id).is_some()
    }

    /// Does the run's action; the edit it ended opens again once the action's changes are in (`native_applied`).
    pub(super) fn start_native(&mut self, ctx: &Context, mut run: NativeRun) {
        let Some((artifact_id, revision)) = self.active.as_ref().map(|active| (active.id.clone(), active.revision)) else { return };
        run.revision = revision;
        let before: HashSet<u64> = self.pending.keys().copied().collect();
        self.perform_native(ctx, run.action, run.range.as_ref());
        if !run.reopen {
            return self.release_held_keys();
        }
        let tickets = self.pending.iter()
            .filter(|(ticket, pending)| !before.contains(ticket) && (pending.apply.is_some() || matches!(pending.action, PendingAction::History)))
            .map(|(ticket, _)| *ticket)
            .collect();
        self.set_cell_follow(ctx, CellEditFollow::NativeApplied { artifact_id, tickets, run });
    }

    /// The changes of `run` are answered: where its paragraph's edit opens again.
    pub(super) fn native_applied(&self, artifact_id: String, run: &NativeRun) -> Option<CellEditFollow> {
        let range = run.range.as_ref()?;
        let made = self.active.as_ref().is_some_and(|active| active.revision > run.revision);
        if made && run.action == Native::AppendRow {
            let (first, _) = cell_beside(self.native_flow().ok()?, &range.paragraph_id, true)?;
            let target = StoryTarget::Paragraph { paragraph_id: first, at: Some(0), near_page: run.page };
            return Some(CellEditFollow::Story { artifact_id, target });
        }
        let after_break = matches!(run.action, Native::Break(_)).then(|| self.after_break(range)).flatten().filter(|_| made);
        let (anchor, focus) = match after_break {
            Some(paragraph_id) => (StoryPoint { paragraph_id, at: 0 }, 0),
            None => (StoryPoint { paragraph_id: range.paragraph_id.clone(), at: range.start }, range.end),
        };
        let target = StoryTarget::Paragraph { paragraph_id: anchor.paragraph_id.clone(), at: Some(focus), near_page: run.page };
        Some(CellEditFollow::StoryExtend { artifact_id, anchor, target })
    }

    /// The paragraph after a page break just made at `range`: in Hangul the paragraph the split made, which has the selection; in
    /// Word the one after the break's own paragraph.
    fn after_break(&self, range: &TextRange) -> Option<String> {
        if self.active.as_ref().is_some_and(|active| hangul_kind(active.kind)) {
            return self.local_selection.as_ref()?.text_range.as_ref().map(|caret| caret.paragraph_id.clone());
        }
        let ArtifactBody::Flow(document) = &self.artifact.as_ref()?.body else { return None };
        let ids = super::story::body_paragraph_ids(document);
        let from = ids.iter().position(|id| *id == range.paragraph_id)?;
        let is_break = |id: &String| designllm_flow::tree::find_paragraph(document, id).is_some_and(|paragraph| paragraph.runs.iter().any(|run| run.text == "\u{000C}"));
        let at = (from + 1..ids.len()).find(|index| is_break(&ids[*index]))?;
        ids.get(at + 1).cloned()
    }

    fn perform_native(&mut self, ctx: &Context, action: Native, range: Option<&TextRange>) {
        if let Err(message) = self.try_native(ctx, action, range) {
            self.set_error(message);
        }
    }

    fn native_flow(&self) -> Result<&FlowDocument, String> {
        match self.artifact.as_ref().map(|artifact| &artifact.body) {
            Some(ArtifactBody::Flow(document)) => Ok(document),
            _ => Err("문서를 아직 읽는 중입니다".into()),
        }
    }

    /// The characters a character key acts on: the selected ones, else the word at the caret; every one of them with paragraphs
    /// selected.
    fn native_characters(&self, range: Option<&TextRange>) -> Result<Vec<TextRange>, String> {
        let ranges = match range {
            Some(range) => super::ribbon::docx_characters(self.native_flow()?, range).into_iter().collect(),
            None => self.story_text_ranges(),
        };
        if ranges.iter().all(|range| range.start >= range.end) { Err("글자를 먼저 고르세요".into()) } else { Ok(ranges) }
    }

    /// Sends a `text.style_range` with one argument for the characters at `range`.
    fn native_style(&mut self, range: Option<&TextRange>, key: &str, value: Value) -> Result<(), String> {
        let characters = self.native_characters(range)?;
        self.invoke("text.style_range", on_range(range.and(characters.first()), key, value))
    }

    fn try_native(&mut self, ctx: &Context, action: Native, range: Option<&TextRange>) -> Result<(), String> {
        let every = |app: &Self, has: &dyn Fn(&TextRun) -> bool| -> Result<bool, String> {
            let ranges = app.native_characters(range)?;
            let flow = app.native_flow()?;
            Ok(ranges.iter().flat_map(|range| pieces(flow, range)).all(|(_, _, run)| has(run)))
        };
        match action {
            Native::Command(id) | Native::Insert(id) => self.invoke(id, json!({})),
            Native::Break(id) => {
                let args = match range {
                    Some(range) if id == "doc.page_break" => json!({ "paragraph_id": range.paragraph_id, "offset": range.end }),
                    _ => json!({}),
                };
                self.invoke(id, args)
            }
            Native::Undo | Native::Redo => self.invoke(action.command(), json!({})),
            Native::Mark(key) => {
                let on = every(self, &|run| match key {
                    "bold" => run.style.bold,
                    "italic" => run.style.italic,
                    "underline" => run.style.underline == Some(true),
                    _ => run.style.strikethrough == Some(true),
                })?;
                self.native_style(range, key, json!(!on))
            }
            Native::AppendRow => {
                let from = range.ok_or("표 안에 커서를 놓으세요")?;
                let cell = super::docx_table::cell_of(self.native_flow()?, &from.paragraph_id).ok_or("표 안에 커서를 놓으세요")?;
                if cell.row as usize + 1 != cell.table.rows.len() || cell.index + 1 != cell.table.rows[cell.row as usize].len() {
                    return Err("표의 마지막 셀에 커서를 놓으세요".into());
                }
                let object_id = cell.table.id.clone();
                let edit = OfficeEdit::InsertRows { row: cell.row + 1, count: 1, above: false };
                self.kind_change(vec![Operation::EditOfficeObject { object_id, edit }])
            }
            Native::DeleteParagraphText => {
                let from = range.ok_or("문단에 커서를 놓으세요")?;
                let paragraph = designllm_flow::tree::find_paragraph(self.native_flow()?, &from.paragraph_id).ok_or("문단에 커서를 놓으세요")?;
                let end = designllm_flow::LogicalParagraph::new(paragraph).graphemes.len();
                if end == 0 { return Ok(()); }
                self.invoke("text.replace", json!({ "paragraph_id": from.paragraph_id, "start": 0, "end": end, "text": "" }))
            }
            Native::Subscript => {
                let on = every(self, &|run| run.style.baseline == Some(TextBaseline::Subscript))?;
                self.native_style(range, "baseline", json!(if on { "none" } else { "subscript" }))
            }
            Native::Superscript => {
                let on = every(self, &|run| run.style.baseline == Some(TextBaseline::Superscript))?;
                self.native_style(range, "baseline", json!(if on { "none" } else { "superscript" }))
            }
            Native::ClearFormatting => self.native_style(range, "clear_formatting", json!(true)),
            Native::FontStep(up) => {
                let operations = font_steps(self.native_flow()?, &self.native_characters(range)?, up);
                if operations.is_empty() { Ok(()) } else { self.kind_change(operations) }
            }
            Native::Align(align) => self.invoke("doc.paragraph_format", on_paragraph(range, "align", json!(align))),
            Native::LineSpacing(percent) => self.invoke("doc.paragraph_format", on_paragraph(range, "line_spacing_percent", json!(percent))),
            Native::FirstLine => {
                let first = range.map(|range| range.paragraph_id.clone()).or_else(|| self.selected_paragraphs().first().cloned()).ok_or("문단을 고르세요")?;
                let indented = designllm_flow::tree::find_paragraph(self.native_flow()?, &first).is_some_and(|paragraph| paragraph.format.indent != 0);
                self.invoke("doc.paragraph_format", on_paragraph(range, "indent", json!(if indented { 0.0 } else { super::ribbon::FIRST_LINE_MM })))
            }
            Native::TrackChanges => {
                let on = !self.tracks_changes();
                self.invoke("doc.track_changes", json!({ "on": on }))
            }
            Native::CopyFormat => self.copy_format(range),
            Native::PasteFormat => self.paste_format(range),
            Native::CopyShape => {
                let selected = range.map_or_else(|| self.story_selected(), |range| range.start < range.end);
                let copied = self.native_keys.format.as_ref().is_some_and(|(id, _)| self.active.as_ref().is_some_and(|active| active.id == *id));
                if selected && copied { self.paste_format(range) } else { self.copy_format(range) }
            }
            Native::Dialog(dialog) => {
                self.keep_range_selected(range);
                super::ribbon::open_native_dialog(ctx, dialog);
                Ok(())
            }
            Native::RibbonTab(tab) => self.show_ribbon_tab(tab),
            Native::Focus(focus) => {
                self.keep_range_selected(range);
                self.show_ribbon_tab(if focus == RibbonFocus::Symbols { Tab::Insert } else { Tab::Home })?;
                self.ribbon_focus = Some(focus);
                Ok(())
            }
        }
    }

    fn show_ribbon_tab(&mut self, tab: Tab) -> Result<(), String> {
        self.invoke("nav.ribbon_tab", json!({ "tab": tab.id() }))?;
        if !self.view_ref().ribbon_open {
            self.invoke("nav.toggle_ribbon", json!({}))?;
        }
        Ok(())
    }

    /// The characters of an ended edit stay the selection, for the dialog or the ribbon control that acts on them.
    fn keep_range_selected(&mut self, range: Option<&TextRange>) {
        if let Some(range) = range {
            self.set_selection(Selection { node_ids: Vec::new(), text_range: Some(range.clone()) });
        }
    }

    fn copy_format(&mut self, range: Option<&TextRange>) -> Result<(), String> {
        let artifact_id = self.active.as_ref().map(|active| active.id.clone()).ok_or("문서가 열려 있지 않습니다")?;
        let range = range.cloned().or_else(|| self.story_first_range()).ok_or("서식을 복사할 곳을 고르세요")?;
        let paint = designllm_flow::painter::copy_paint(self.native_flow()?, &range).map_err(str::to_owned)?;
        self.native_keys.format = Some((artifact_id, paint));
        Ok(())
    }

    fn paste_format(&mut self, range: Option<&TextRange>) -> Result<(), String> {
        let active = self.active.as_ref().map(|active| active.id.clone());
        let paint = self.native_keys.format.as_ref().filter(|(id, _)| active.as_ref() == Some(id)).map(|(_, paint)| paint.clone());
        let paint = paint.ok_or("먼저 서식을 복사하세요")?;
        let targets = match range {
            Some(range) => vec![range.clone()],
            None => self.story_text_ranges(),
        };
        self.paint_ranges(&paint, &targets)
    }

    /// The key as one on a table: M and S on selected cells (they are text while a cell is typed in), Tab in any cell. In a Hangul
    /// document S is for one cell that is not merged too, when it is selected: at a bare caret the letter is typed.
    fn table_key(&self, key: Key, modifiers: u8) -> Option<TableKey> {
        match (key, modifiers) {
            (Key::Tab, NONE | SHIFT) => {
                let from = self.table_caret()?;
                let document = self.native_flow().ok()?;
                super::docx_table::cell_of(document, &from).map(|_| TableKey::Move(modifiers == NONE))
            }
            (Key::M | Key::S, NONE) if self.inline_text_edit.is_none() => {
                let covered = self.word_table_cells()?;
                let one = key == Key::S && self.active.as_ref().is_some_and(|active| hangul_kind(active.kind)) && self.cell_selected();
                (covered.cells.len() > 1 || covered.merged_cell().is_some() || one).then_some(if key == Key::M { TableKey::Merge } else { TableKey::Split })
            }
            _ => None,
        }
    }

    /// Whether the selection is something of a cell, a paragraph or characters, and not a caret.
    fn cell_selected(&self) -> bool {
        let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|context| &context.selection));
        selection.is_some_and(|selection| selection.text_range.as_ref().map_or(!selection.node_ids.is_empty(), |range| range.start < range.end))
    }

    /// The paragraph Tab goes on from: the edited one, the end of a selection across paragraphs, or the caret's.
    fn table_caret(&self) -> Option<String> {
        if let Some(session) = self.inline_text_edit.as_ref() {
            return Some(session.node_id.clone());
        }
        if let Some(range) = self.story_range() {
            return Some(range.focus.paragraph_id);
        }
        let selection = self.local_selection.as_ref().or(self.context.as_ref().map(|context| &context.selection))?;
        selection.text_range.as_ref().map(|range| range.paragraph_id.clone())
    }

    fn run_table_key(&mut self, ctx: &Context, key: TableKey) {
        let done = match key {
            TableKey::Merge => self.invoke("doc.table.merge_cells", json!({})),
            TableKey::Split => self.split_selected_cells(ctx),
            TableKey::Move(next) => {
                self.move_to_cell(ctx, next);
                Ok(())
            }
        };
        if let Err(message) = done {
            self.set_error(message);
        }
    }

    /// S on selected cells: a merged cell goes back to the cells it was merged from; every one of them with several selected. One
    /// cell of a Hangul document that is not merged opens 셀 나누기, as in Hangul.
    fn split_selected_cells(&mut self, ctx: &Context) -> Result<(), String> {
        let covered = self.word_table_cells().ok_or("표 안에 커서를 놓으세요")?;
        let hangul = self.active.as_ref().is_some_and(|active| hangul_kind(active.kind));
        let merged: Vec<_> = covered.cells.iter().filter(|cell| cell.row_span > 1 || cell.column_span > 1).copied().collect();
        match merged.as_slice() {
            [] if hangul && covered.cells.len() == 1 => {
                super::ribbon::open_split_dialog(ctx);
                Ok(())
            }
            [] => Err("선택한 칸에 병합된 셀이 없습니다".into()),
            [cell] if !hangul && covered.cells.len() == 1 => {
                self.invoke("doc.table.split_cell", json!({ "rows": cell.row_span, "columns": cell.column_span }))
            }
            _ if !hangul => Err("나눌 칸을 하나만 고르세요".into()),
            cells => {
                let split = |cell: &super::docx_table::GridCell| Operation::EditOfficeObject {
                    object_id: covered.table_id.clone(),
                    edit: OfficeEdit::Split { row: cell.row, column: cell.column, into: None },
                };
                self.kind_change(cells.iter().map(split).collect())
            }
        }
    }

    /// Tab and Shift+Tab in a table: Word selects the text of the next or previous cell, Hangul puts the caret at its start. Past
    /// the table's last cell Tab inserts one row after pending text commits.
    fn move_to_cell(&mut self, ctx: &Context, next: bool) {
        let Some(kind) = self.active.as_ref().map(|active| active.kind) else { return };
        let Some(artifact_id) = self.active.as_ref().map(|active| active.id.clone()) else { return };
        let Some((first, last)) = self.table_caret().and_then(|from| cell_beside(self.native_flow().ok()?, &from, next)) else {
            if next { self.run_native(ctx, Native::AppendRow); }
            return;
        };
        let page = self.inline_text_edit.as_ref().map_or(self.page_index, |session| session.page_index);
        let follow = if hangul_kind(kind) {
            CellEditFollow::Story { artifact_id, target: StoryTarget::Paragraph { paragraph_id: first, at: Some(0), near_page: page } }
        } else {
            let target = StoryTarget::Paragraph { paragraph_id: last, at: None, near_page: page };
            CellEditFollow::StoryExtend { artifact_id, anchor: StoryPoint { paragraph_id: first, at: 0 }, target }
        };
        self.set_cell_follow(ctx, follow);
        self.finish_inline_text_edit();
        ctx.request_repaint();
    }

    /// The chord that waits for its second key, at the board's lower left: `Ctrl+N, …`.
    pub(super) fn draw_chord_hint(&self, ctx: &Context, palette: &crate::theme::Palette, board: egui::Rect) {
        let Some(chord) = self.pending_chord() else { return };
        let text = format!("Ctrl+{}, …", chord.first.name());
        egui::Area::new(egui::Id::new("chord-hint"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(board.left_bottom() + egui::vec2(12.0, -12.0))
            .show(ctx, |ui| {
                let frame = egui::Frame::new()
                    .fill(palette.surface)
                    .stroke(egui::Stroke::new(1.0, palette.line))
                    .corner_radius(crate::theme::RADIUS_SMALL)
                    .inner_margin(egui::Margin::symmetric(8, 4));
                let label = frame.show(ui, |ui| ui.label(egui::RichText::new(&text).color(palette.ink))).inner;
                crate::ui_record::note(ui, &text, &label);
            });
    }
}
