use super::*;
use ironcalc::base::cell::CellValue;
use oxivba_core::{
    ast::{ProcKind, Visibility},
    parse_module, Host, Module, ModuleItem, ObjectRef, Runtime, Value as Vba,
};

fn project(pkg: &Package) -> DltResult<Option<ovba::Project>> {
    let rels = opc::parse_rels(pkg.part("xl/_rels/workbook.xml.rels")?)?;
    let Some(rel) =
        rels.iter().find(|r| r.rel_type == "http://schemas.microsoft.com/office/2006/relationships/vbaProject")
    else {
        return Ok(None);
    };
    if rel.external {
        return Err(invalid("external VBA project"));
    }
    let path = opc::resolve_target("xl/workbook.xml", &rel.target)?;
    let bytes = pkg.part(&path)?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err(invalid("VBA project exceeds 16 MiB"));
    }
    ovba::open_project(bytes.to_vec()).map(Some).map_err(|e| invalid(format!("VBA project: {e:?}")))
}

fn module(project: &ovba::Project, name: &str) -> DltResult<Module> {
    let source = project.module_source(name).map_err(|e| invalid(format!("VBA module: {e:?}")))?;
    if source.len() > 1024 * 1024 {
        return Err(invalid("VBA module exceeds 1 MiB"));
    }
    parse_module(&source).map_err(|e| invalid(format!("VBA parse: {e:?}")))
}

fn procedures(module: &Module) -> Vec<String> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            ModuleItem::Procedure(p)
                if p.kind == ProcKind::Sub
                    && p.params.is_empty()
                    && matches!(p.visibility, Visibility::Default | Visibility::Public | Visibility::Global) =>
            {
                Some(p.name.clone())
            }
            _ => None,
        })
        .collect()
}

pub(super) fn list(pkg: &Package) -> DltResult<Vec<OfficeObject>> {
    let Some(project) = project(pkg)? else { return Ok(vec![]) };
    let mut result = Vec::new();
    for m in project.modules.iter().filter(|m| matches!(m.module_type, ovba::ModuleType::Procedural)) {
        let procs = procedures(&module(&project, &m.name)?);
        if !procs.is_empty() {
            result.push(OfficeObject {
                id: m.name.clone(),
                name: m.name.clone(),
                page: None,
                body: OfficeObjectBody::MacroModule { procedures: procs },
            });
        }
    }
    Ok(result)
}

pub(super) struct ResultCells {
    pub writes: BTreeMap<(u32, i32, i32), String>,
    pub messages: Vec<String>,
}

pub(super) fn run(pkg: &Package, name: &str, proc: &str, active: u32) -> DltResult<ResultCells> {
    let project = project(pkg)?.ok_or_else(|| invalid("no VBA project"))?;
    let m = project
        .modules
        .iter()
        .find(|m| m.name.eq_ignore_ascii_case(name) && matches!(m.module_type, ovba::ModuleType::Procedural))
        .ok_or_else(|| invalid("select a standard VBA module"))?;
    let parsed = module(&project, &m.name)?;
    if !procedures(&parsed).iter().any(|n| n.eq_ignore_ascii_case(proc)) {
        return Err(invalid("select a public Sub with no arguments"));
    }
    execute(&parsed, proc, read_model(&pkg.encode()?)?, active)
}

fn execute(module: &Module, proc: &str, model: Model<'static>, active: u32) -> DltResult<ResultCells> {
    let names = model.get_worksheets_properties().into_iter().map(|s| s.name).collect::<Vec<_>>();
    if active as usize >= names.len() {
        return Err(invalid("unknown active worksheet"));
    }
    let mut host = CellsHost {
        model,
        names,
        active,
        ranges: Vec::new(),
        dirty: false,
        result: ResultCells { writes: BTreeMap::new(), messages: Vec::new() },
    };
    Runtime::new(module)
        .with_host(&mut host)
        .with_limits(100_000, 64)
        .call(proc, vec![])
        .map_err(|e| invalid(format!("VBA {proc}: {e:?}")))?;
    Ok(host.result)
}

const MAX_CELLS: usize = 4096;
#[derive(Clone, Copy)]
struct Area {
    sheet: u32,
    row: i32,
    col: i32,
    last_row: i32,
    last_col: i32,
}
impl Area {
    fn coords(self) -> impl Iterator<Item = (i32, i32)> {
        (self.row..=self.last_row).flat_map(move |r| (self.col..=self.last_col).map(move |c| (r, c)))
    }
    fn count(self) -> usize {
        ((self.last_row - self.row + 1) as usize).saturating_mul((self.last_col - self.col + 1) as usize)
    }
}
struct CellsHost {
    model: Model<'static>,
    names: Vec<String>,
    active: u32,
    ranges: Vec<Area>,
    dirty: bool,
    result: ResultCells,
}
fn integer(v: &Vba) -> Option<i32> {
    match v {
        Vba::Integer(n) | Vba::LongLong(n) => i32::try_from(*n).ok(),
        Vba::Int16(n) => Some((*n).into()),
        Vba::Byte(n) => Some((*n).into()),
        _ => None,
    }
}
fn obj(kind: &str, handle: u64) -> Vba {
    Vba::Object(ObjectRef { kind: kind.into(), handle })
}
impl CellsHost {
    fn range(&mut self, sheet: u32, (row, col): (i32, i32), (last_row, last_col): (i32, i32)) -> Result<Vba, String> {
        if row < 1
            || col < 1
            || last_row < row
            || last_col < col
            || last_row > 1_048_576
            || last_col > 16_384
            || self.ranges.len() >= 100_000
        {
            return Err("invalid range or macro limit exceeded".into());
        }
        self.ranges.push(Area { sheet, row, col, last_row, last_col });
        Ok(obj("Range", (self.ranges.len() - 1) as u64))
    }
    fn sheet(&self, v: &Vba) -> Result<u32, String> {
        match v {
            Vba::String(name) => self.names.iter().position(|n| n.eq_ignore_ascii_case(name)).map(|i| i as u32),
            _ => integer(v)
                .and_then(|n| n.checked_sub(1))
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| (*n as usize) < self.names.len()),
        }
        .ok_or_else(|| "unknown worksheet".into())
    }
    fn read_value(&self, s: u32, r: i32, c: i32) -> Result<Vba, String> {
        Ok(match self.model.get_cell_value_by_index(s, r, c)? {
            CellValue::Number(n) => Vba::Double(n),
            CellValue::String(t) => Vba::String(t),
            CellValue::Boolean(b) => Vba::Boolean(b),
            CellValue::None => Vba::Empty,
        })
    }
    fn write_value(&mut self, s: u32, r: i32, c: i32, value: &Vba, formula: bool) -> Result<(), String> {
        let input = match value {
            Vba::String(t) if formula => t.clone(),
            Vba::String(t) => format!("'{t}"),
            Vba::Empty => String::new(),
            Vba::Boolean(b) => b.to_string().to_uppercase(),
            Vba::Int16(n) => n.to_string(),
            Vba::Integer(n) | Vba::LongLong(n) => n.to_string(),
            Vba::Byte(n) => n.to_string(),
            Vba::Double(n) | Vba::Date(n) => n.to_string(),
            Vba::Single(n) => n.to_string(),
            Vba::Currency(n) => (*n as f64 / 10000.).to_string(),
            _ => return Err("cannot put that VBA value in one cell".into()),
        };
        if input.encode_utf16().count() > 32767
            || self.result.writes.len() >= MAX_CELLS && !self.result.writes.contains_key(&(s, r, c))
        {
            return Err("macro exceeds cell edit limit".into());
        }
        self.model.set_user_input(s, r, c, input.clone())?;
        self.dirty = true;
        self.result.writes.insert((s, r, c), input);
        Ok(())
    }
}
impl Host for CellsHost {
    fn call(&mut self, recv: Option<&ObjectRef>, name: &str, args: &[Vba]) -> Result<Option<Vba>, String> {
        let name = name.to_ascii_lowercase();
        let s = match recv {
            Some(o) if o.kind == "Worksheet" => o.handle as u32,
            Some(o) if o.kind == "Range" => {
                let a = self.ranges[o.handle as usize];
                match (name.as_str(), args) {
                    ("offset", [dr, dc]) => {
                        let r = integer(dr).ok_or("invalid row offset")?;
                        let c = integer(dc).ok_or("invalid column offset")?;
                        let start = (
                            a.row.checked_add(r).ok_or("row overflow")?,
                            a.col.checked_add(c).ok_or("column overflow")?,
                        );
                        let end = (
                            a.last_row.checked_add(r).ok_or("row overflow")?,
                            a.last_col.checked_add(c).ok_or("column overflow")?,
                        );
                        return self.range(a.sheet, start, end).map(Some);
                    }
                    ("clearcontents", []) => {
                        self.set(o, "Value", Vba::Empty)?;
                        return Ok(Some(Vba::Empty));
                    }
                    _ => return Ok(None),
                }
            }
            Some(o) if o.kind != "Workbook" => return Ok(None),
            _ => self.active,
        };
        match (name.as_str(), args) {
            ("range" | "evaluate", [Vba::String(addr)]) => {
                let addr = addr.replace('$', "").to_ascii_uppercase();
                let (from, to) = addr.split_once(':').unwrap_or((&addr, &addr));
                self.range(
                    s,
                    sheet::coordinate(from).map_err(|e| e.message)?,
                    sheet::coordinate(to).map_err(|e| e.message)?,
                )
                .map(Some)
            }
            ("cells", [r, c]) => {
                let pos = (integer(r).ok_or("invalid row")?, integer(c).ok_or("invalid column")?);
                self.range(s, pos, pos).map(Some)
            }
            ("worksheets" | "sheets", [which]) => Ok(Some(obj("Worksheet", self.sheet(which)?.into()))),
            ("activesheet", []) => Ok(Some(obj("Worksheet", self.active.into()))),
            ("thisworkbook" | "activeworkbook", []) => Ok(Some(obj("Workbook", 0))),
            ("msgbox", [Vba::String(msg), ..]) => {
                if self.result.messages.len() >= 64 {
                    return Err("too many VBA messages".into());
                }
                self.result.messages.push(msg.clone());
                Ok(Some(Vba::Int16(1)))
            }
            _ => Ok(None),
        }
    }
    fn get(&mut self, recv: &ObjectRef, name: &str) -> Result<Option<Vba>, String> {
        if recv.kind == "Workbook" && name.eq_ignore_ascii_case("ActiveSheet") {
            return Ok(Some(obj("Worksheet", self.active.into())));
        }
        if recv.kind == "Worksheet" && name.eq_ignore_ascii_case("Name") {
            return Ok(Some(Vba::String(self.names[recv.handle as usize].clone())));
        }
        if recv.kind != "Range" {
            return Ok(None);
        }
        let a = self.ranges[recv.handle as usize];
        let s = a.sheet;
        match name.to_ascii_lowercase().as_str() {
            "row" => Ok(Some(Vba::Integer(a.row.into()))),
            "column" => Ok(Some(Vba::Integer(a.col.into()))),
            "count" => Ok(Some(Vba::Integer(a.count() as i64))),
            "formula" | "value" | "value2" | "_default" | "" => {
                if a.count() > MAX_CELLS {
                    return Err("macro range exceeds 4096 cells".into());
                }
                if self.dirty {
                    self.model.evaluate();
                    self.dirty = false;
                }
                let mut values = a
                    .coords()
                    .map(|(r, c)| {
                        if name.eq_ignore_ascii_case("formula") {
                            self.model.get_localized_cell_content(s, r, c).map(Vba::String)
                        } else {
                            self.read_value(s, r, c)
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if values.len() == 1 {
                    return Ok(values.pop());
                }
                Ok(Some(Vba::Array(oxivba_core::ArrayValue {
                    dimensions: vec![
                        oxivba_core::ArrayDimension { lower_bound: 1, length: (a.last_row - a.row + 1) as usize },
                        oxivba_core::ArrayDimension { lower_bound: 1, length: (a.last_col - a.col + 1) as usize },
                    ],
                    values,
                    element_default: Box::new(Vba::Empty),
                    resizable: true,
                })))
            }
            _ => Ok(None),
        }
    }
    fn set(&mut self, recv: &ObjectRef, name: &str, value: Vba) -> Result<bool, String> {
        if recv.kind != "Range"
            || !matches!(name.to_ascii_lowercase().as_str(), "formula" | "value" | "value2" | "_default" | "")
        {
            return Ok(false);
        }
        let a = self.ranges[recv.handle as usize];
        if a.count() > MAX_CELLS {
            return Err("macro range exceeds 4096 cells".into());
        }
        if let Vba::Array(arr) = &value {
            let dims = arr.dimensions.iter().map(|d| d.length).collect::<Vec<_>>();
            if dims != [(a.last_row - a.row + 1) as usize, (a.last_col - a.col + 1) as usize]
                || arr.values.len() != a.count()
            {
                return Err("array dimensions must match the destination range".into());
            }
        }
        for (i, (r, c)) in a.coords().enumerate() {
            let v = match &value {
                Vba::Array(arr) => &arr.values[i],
                v => v,
            };
            self.write_value(a.sheet, r, c, v, name.eq_ignore_ascii_case("formula"))?;
        }
        Ok(true)
    }
    fn enumerate(&mut self, recv: &ObjectRef) -> Result<Option<Vec<Vba>>, String> {
        if recv.kind != "Range" {
            return Ok(None);
        }
        let a = self.ranges[recv.handle as usize];
        if a.count() > MAX_CELLS {
            return Err("macro range exceeds 4096 cells".into());
        }
        a.coords().map(|pos| self.range(a.sheet, pos, pos)).collect::<Result<Vec<_>, _>>().map(Some)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn runs_vba_against_the_active_sheet_and_keeps_no_partial_failure() {
        let src="Public Sub Total()\nDim i As Long\nFor i = 1 To 3\nCells(i, 1).Value = i * 2\nNext i\nRange(\"B1\").Formula = \"=SUM(A1:A3)\"\nRange(\"C1:D2\").Value = 7\nRange(\"E1\").Value = Range(\"B1\").Value\nEnd Sub";
        let result = execute(&parse_module(src).unwrap(), "Total", read_model(&blank().unwrap()).unwrap(), 0).unwrap();
        assert_eq!(result.writes[&(0, 3, 1)], "6");
        assert_eq!(result.writes[&(0, 1, 2)], "=SUM(A1:A3)");
        assert_eq!(result.writes[&(0, 2, 4)], "7");
        assert_eq!(result.writes[&(0, 1, 5)], "12");
        let bad = "Sub Bad()\nRange(\"A1\").Value = 9\nUnknownWorkbookMethod\nEnd Sub";
        assert!(execute(&parse_module(bad).unwrap(), "Bad", read_model(&blank().unwrap()).unwrap(), 0).is_err());
    }
}
