# ironcalc_base 0.9.1 (DesignLLMTool fork)

Source: crates.io `ironcalc_base` 0.9.1 (https://github.com/ironcalc/ironcalc), MIT OR Apache-2.0 (see LICENSE-MIT,
LICENSE-Apache-2.0, THIRD-PARTY-NOTICES.md). Used through `[patch.crates-io]` in the workspace `Cargo.toml`.

Changes from the published crate:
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
  The cycle through cells is still found by the cell evaluation (`#CIRC!` display and Excel's name-cycle values are not
  changed here).
