# ironcalc_base 0.9.1 (DesignLLMTool fork)

Source: crates.io `ironcalc_base` 0.9.1 (https://github.com/ironcalc/ironcalc), MIT OR Apache-2.0 (see LICENSE-MIT,
LICENSE-Apache-2.0, THIRD-PARTY-NOTICES.md). Used through `[patch.crates-io]` in the workspace `Cargo.toml`.

Changes from the published crate:

- The freeze-state query is compiled only for its test callers. Removed unused FORECAST.ETS stubs in
  `functions/statistical/forecast.rs`. All four variants continue to dispatch to `Model::ets`.
- The workbook adapter supplies the 1900 or 1904 date epoch to the model. `DATE`, `DATEVALUE`, `EDATE`, `EOMONTH`, `TODAY`, `NOW`, `WORKDAY`, date components and weekday calculations use the workbook's serials; calendar fields in cell and `TEXT` formatting use the matching epoch without shifting elapsed-time fields or raw numeric values. Financial functions still require separate 1904 verification. The adapter preserves the source workbook XML.
- build.rs: GIT_VERSION fixed to "unknown" (the published build asks git, which inside this repository would return
  DesignLLMTool's tag and rebuild the engine on every commit).
- Defined names whose formula is an expression, a constant or a relative reference are evaluated in the cell that uses
  them (file: src/model.rs `evaluate_defined_name_expression`, `defined_name_as_reference`, `defined_name_value`; src/new_empty.rs
  `parse_defined_name_formula`). Why: the published crate gave `#NAME?` for every such name, and stored a relative
  reference as absolute. Excel 16 ko-KR (measured in crates/formats/xlsx/testdata/05 and 06 and in a probe) stores a
  relative reference from A1 and applies it to the cell that uses the name (`Sheet1!B2` used in Sheet2!D5 reads
  Sheet1!E6). An absolute cell or range name stays a `CellReference`/`RangeReference`, as before.
- A name's formula sees workbook names only, unqualified (src/expressions/parser/mod.rs `global_names_only`,
  `Parser::set_global_names_only`; src/new_empty.rs `parse_defined_name_body`). Why: measured in Excel, a name formula does
  not see a sheet-scoped name, even on the same sheet (06 L1_Chain `=L1_Q*3` is `#NAME?`; 05 TaxShadow2 `TaxRate*100` on
  Sheet2 uses the workbook TaxRate).
- `Sheet!Name` as a defined name (src/expressions/token.rs `TokenType::QualifiedName`; src/expressions/lexer/mod.rs
  `consume_sheet_qualified`; src/expressions/parser/mod.rs `qualified_name_node`, `Node::QualifiedNameKind`). Why: the lexer
  read `Sheet2!Local_Total` as a failed range and gave `#ERROR!`. Resolution: the sheet's own name first, then the workbook
  name (measured: `Sheet1!TaxRate` with no Sheet1 name reads the workbook TaxRate); a name that is not defined is `#NAME?`.
  The identifier after `Sheet!` is read first: a name that begins like a cell (`Sheet1!L1_Q`) is a name. `R`, `C`, `RC`,
  `R5C`, `R1C` and an identifier followed by `:` or `[` (`Sheet1!A:A`, R1C1 `R1C[2]`) stay references: the formulas
  are stored in R1C1 text, which is re-parsed when the parsed structures are reset (a sheet insert, for example).
  The variant is printed, renamed with its sheet and with its name, and handled by the same arms as `DefinedNameKind` in
  src/expressions/parser/{stringify,move_formula,static_analysis}.rs, src/functions/information/mod.rs and src/units.rs.
- Identifier rules (src/expressions/utils/mod.rs): a name may start with any letter (Excel accepts 세율 as a name;
  `is_valid_a1_identifier` used `is_ascii_alphabetic`), and `column_to_number` rejects a run of more than three letters
  before multiplying it out (a long identifier read as a column, e.g. `Sheet1!TaxRate`, overflowed the i32 multiply and
  panicked in debug builds). The reference forms are checked on the upper-case name (`d4` is a cell, not a name), and
  `is_r1c1_identifier` refuses the bracketless R1C1 forms (`RC`, `R5C`, `R1C`) that `parse_reference_r1c1` does not
  accept (it needs four characters).
- An unqualified cell reference inside an expression name (`=$C$5`) is read on the name's own sheet for a sheet-scoped name,
  and on the first sheet for a workbook name (src/new_empty.rs `name_context_sheet`). Not measured against Excel as a
  stored form: Excel 16 writes such a reference qualified (probe: `Names.Add("WbUnq", "=$C$5")` with Sheet2 active is stored
  `Sheet2!$C$5`), so only a file written by another tool can carry one.
- Name chains: a name evaluated inside another name is pushed on `Model::names_in_progress` by (scope, name, cell). The same
  name in the same cell is a cycle and gives `#NAME?`; a chain deeper than `MAX_DEFINED_NAME_DEPTH` (64) gives `#NAME?` (src/model.rs).
  Why: a name cycle used to be a stack overflow path once expressions could be evaluated. The engine's stack budget
  (`too_deep`) is not used for names: it is for cells, which can be replayed when the recursion unwinds, and names cannot.
  The cycle through cells is found by the cell evaluation; its values are in the loop bullet below (S2-0x2).
- Loops of ordinary formulas (S2-0x2; replaces the `#CIRC!` rule for cell cycles, also for loops that pass through names).
  Excel 16 ko-KR, own instance, automatic calculation, iteration off (measured in target/agile/s20x2/excel/measurement*.json):
  the cell that closes a loop shows 0; the other cells of the loop keep the value they had; a formula that reads a loop
  computed before the loop was closed keeps its value; a formula entered on a loop shows 0; a file without cached values
  loads the loop cells and their readers as empty text; formulas that are not on a loop are calculated.
  Engine (src/evaluation.rs): a loop is found inside the recursion the way Tarjan finds strongly connected components
  (`Visit`, `Evaluation::visits`, `open`, `next_index`, `self_read`; `evaluate_formula_cell`, `link_to_open`, `run_top`).
  The root of a component, the first of its cells to finish with its own index as lowlink, classifies all of the
  component's cells at once in `close_loop`: scalar formulas that are not on the live sheet are frozen (each
  cell keeps its stored value, and a cell with none stores 0); array components remain circular (`#CIRC!`).
  A scalar formula that reads a frozen cell is frozen (`freeze_reader`); array readers remain circular until individual results can be tracked. Cells that are
  on no loop store as before. `run_pass` clears the bookkeeping for each pass.
- `Model::has_unresolved_fixed_array` reports fixed-array cycle failures after evaluation so the workbook adapter can warn and avoid replacing cached results with dependent guesses.
- `Model::evaluate_with_cse_recovery` recovers one numeric elementwise fixed-array cycle using its input caches and recomputes unaffected outputs. It handles `ABS` and `ROW`/`COLUMN` with direct cell or range references as well as basic arithmetic; other functions, unsupported shapes and workbooks beyond its bounds keep the unresolved result. The size check counts cells without allocating a position list before cloning. `set_cached_formulas` lets the adapter retain manual-mode cached formula values while it recalculates changed formulas.
- `track_uncertain_formulas` follows formula reads and adapter-supplied special-function dependencies so the adapter can preserve only caches affected by an incomplete calculation; if tracking exceeds its bound the adapter preserves all formula caches.
- File references for the S2-0x2 engine changes (src/evaluation.rs): fields `circular` 392, `frozen` 395, `live_sheet` 397,
  `visits` 400, `open` 402, `next_index` 404, `self_read` 406; `Visit` 474; `set_live_sheet` 568; `is_frozen_at` 574;
  `run_pass` 730 (clears the bookkeeping at 741); `evaluate_formula_cell` 876; `run_top` 994; `link_to_open` 1095;
  `close_loop` 1108; `freeze_reader` 1164; `store_frozen` 1181. Test files: src/test/test_circular_excel.rs (new),
  src/test/mod.rs line 8.
- Why the component, not the stack segment where a loop was closed: a verdict taken per cell kind on the segment gave a
  different result for a loop with an array member, depending on the cell the recursion entered it at. Random sheets with
  different depth limits showed it (test/dynamic_evaluation/test_unwind_replay.rs `random_sheets_do_not_depend_on_the_limit`).
- Public for the xlsx layer and the tests: `Model::set_live_sheet` (src/evaluation.rs; the sheet whose formulas are never
  frozen, set by crates/formats/xlsx/src/names.rs around each name evaluation) and `Model::is_frozen_at`.
- Limits, not measured against Excel: a loop that contains an array or spill formula keeps `#CIRC!` for all its cells; a
  loop that contains a formula on the live sheet is circular; a reader that takes a cell's address without reading its
  value (ROWS, COLUMNS, ISFORMULA, CELL) is not frozen (its value does not depend on the loop); a formula whose reads depend
  on a loop cell's value (IF or ISERROR on a loop cell) is covered only by the random sheet tests; batch edits in one
  `evaluate()` and the stale caches of dependents of a loop are not measured; CalculateFull (Excel shows 0 for loaded
  uncached loop readers there) is not modelled.
- Tests changed with this: test/dynamic_evaluation/{oracle, test_history_independence, test_order_independence,
  test_known_gaps, test_unwind_replay}.rs and test/test_circular_references.rs expect the frozen values (0, or the value kept)
  where a loop is scalar, instead of `#CIRC!`; the snapshots mark frozen cells `FROZEN` and the oracle skips them. New:
  test/test_circular_excel.rs (8 tests, the Excel rules above).
- Uncached formula cells: crates/formats/xlsx/src/lib.rs `uncached_formulas_as_empty_text` marks a formula cell with no
  cached value as empty text in the calculation copy before the import, because the published importer gives `#ERROR!` for
  it. The engine is unchanged for this.
- GAMMA.INV and GAMMAINV (src/functions/statistical/gamma.rs `quantile`): the quantile is found by safeguarded Newton steps
  that end only on an exact hit, a Newton step or a bracket of at most 4 units in the last place. statrs' `Gamma::inverse_cdf`
  ended once two iterates were within 1e-9, so a last-place difference in the platform's `exp`, `ln` or `pow` moved the result
  by up to 1e-9 (GAMMA.INV(0.5,2,2): 3.3566939800333215 on Windows 11, 3.356693979317911 on Linux, macOS and Windows Server 2022).
  Test: `functions::statistical::gamma::tests`.
- Complex functions (src/functions/engineering/complex.rs): sin, cos, tan, sinh, cosh, tanh, exp, log, log10, log2, atan2 and pow
  come from the pure-Rust `libm` crate instead of the platform libm, so the 15-digit result text is the same on every platform.
- `RATE` uses the Excel 16 secant and rounding rules measured in `docs/office/excel-rate-model.md` for zero future value,
  nonzero present value and positive integer periods, and for fractional periods with no payments.
  Other cash flows retain the existing solvers and the omitted-guess default.
- Cargo.lock is kept in the repository (CI runs `cargo test --locked` on this crate); it pins the versions of the workspace
  Cargo.lock.
