//! Read selected cells from a workbook without applying the standard Auler template rules.

use std::collections::BTreeMap;
use std::io::Cursor;

use calamine::{
    DataRef, Dimensions, ExcelDateTime, Reader, SheetType, SheetVisible, Xlsx, XlsxError,
};
use serde_json::{Value, json};

use super::column_name;

pub fn visible_sheets(input: &[u8]) -> Result<Vec<String>, XlsxError> {
    let workbook = Xlsx::new(Cursor::new(input))?;
    Ok(workbook
        .sheets_metadata()
        .iter()
        .filter(|sheet| sheet.visible == SheetVisible::Visible && sheet.typ == SheetType::WorkSheet)
        .map(|sheet| sheet.name.clone())
        .collect())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area(Dimensions);

impl Area {
    pub fn parse(range: &str) -> Option<Self> {
        let (start, end) = range.trim().split_once(':').unwrap_or((range, range));
        let (start, end) = (coordinate(start)?, coordinate(end)?);
        if start.0 > end.0 || start.1 > end.1 || end.0 - start.0 >= 1000 || end.1 - start.1 >= 128 {
            return None;
        }
        let dimensions = Dimensions::new(start, end);
        (dimensions.len() <= 16_384).then_some(Self(dimensions))
    }

    pub fn columns(self) -> std::ops::RangeInclusive<u32> {
        self.0.start.1..=self.0.end.1
    }

    pub fn includes(self, position: (u32, u32)) -> bool {
        self.0.contains(position.0, position.1)
    }

    pub fn label(self) -> String {
        span_name(self.0)
    }
}

fn coordinate(text: &str) -> Option<(u32, u32)> {
    let text = text.trim().strip_prefix('$').unwrap_or(text.trim());
    let boundary = text.find(|ch: char| !ch.is_ascii_alphabetic())?;
    if boundary == 0 || boundary > 3 {
        return None;
    }
    let (letters, row) = text.split_at(boundary);
    let row = row.strip_prefix('$').unwrap_or(row);
    if row.is_empty() || !row.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let row: u32 = row.parse().ok()?;
    let column = letters.bytes().fold(0u32, |sum, b| {
        sum * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    if !(1..=1_048_576).contains(&row) || !(1..=16_384).contains(&column) {
        return None;
    }
    Some((row - 1, column - 1))
}

pub fn cell_name((row, col): (u32, u32)) -> String {
    format!("{}{row}", column_name(col), row = row + 1)
}

pub fn field_name(column: u32) -> String {
    column_name(column)
}

fn span_name(area: Dimensions) -> String {
    let start = cell_name(area.start);
    if area.start == area.end {
        start
    } else {
        format!("{start}:{}", cell_name(area.end))
    }
}

#[derive(Default)]
pub struct Cells {
    pub values: BTreeMap<(u32, u32), Value>,
    pub merges: Vec<(Area, String)>,
    pub skipped: usize,
    pub partial_merges: usize,
}

#[derive(Debug)]
pub enum CellsError {
    Workbook(XlsxError),
    Size,
}

impl From<XlsxError> for CellsError {
    fn from(error: XlsxError) -> Self {
        Self::Workbook(error)
    }
}

pub fn selected_cells(input: &[u8], sheet_name: &str, area: Area) -> Result<Cells, CellsError> {
    let mut workbook = Xlsx::new(Cursor::new(input))?;
    let mut cells = Cells::default();
    let mut values = workbook.worksheet_cells_reader(sheet_name)?;
    let mut numeric = false;
    let mut size = 0usize;
    while let Some(cell) = values.next_cell_with_formula_metadata()? {
        if !area.includes(cell.pos) {
            continue;
        }
        if cell.formula.is_some() || matches!(cell.value, DataRef::Error(_)) {
            cells.skipped += 1;
            continue;
        }
        let value = match cell.value {
            DataRef::Empty => continue,
            DataRef::Int(value) => {
                numeric = true;
                json!(value)
            }
            DataRef::Float(value) => {
                numeric = true;
                if value.fract() == 0.0 && value.abs() < 1e15 {
                    json!(value as i64)
                } else {
                    json!(value)
                }
            }
            DataRef::Bool(value) => json!(value),
            DataRef::DateTime(date) if date.is_datetime() => Value::String(date_text(date)),
            value => Value::String(calamine::Data::from(value).to_string()),
        };
        size = size.saturating_add(value.as_str().map_or(32, |text| text.len() + 32));
        if size > 1024 * 1024 {
            return Err(CellsError::Size);
        }
        cells.values.insert(cell.pos, value);
    }
    drop(values);
    if numeric {
        let mut styles = workbook.worksheet_cells_reader(sheet_name)?;
        while let Some((row, col, style)) = styles.next_style_id()? {
            let Some(number) = cells
                .values
                .get_mut(&(row, col))
                .filter(|value| value.is_number())
            else {
                continue;
            };
            let Some(format) = styles
                .styles()
                .get(style)
                .and_then(|style| style.number_format.as_ref())
            else {
                continue;
            };
            let code = &format.format_code;
            if (2..=12).contains(&code.len())
                && code.bytes().all(|b| b == b'0')
                && let Some(integer) = number
                    .as_f64()
                    .filter(|n| *n >= 0.0 && n.fract() == 0.0 && *n < 1e15)
            {
                *number = Value::String(format!("{:0width$}", integer as u64, width = code.len()));
            }
        }
    }
    for bounds in workbook.merge_cells_by_sheet_name(sheet_name)? {
        if area.includes(bounds.start) && area.includes(bounds.end) {
            cells.merges.push((Area(bounds), span_name(bounds)));
        } else if bounds.start.0 <= area.0.end.0
            && bounds.end.0 >= area.0.start.0
            && bounds.start.1 <= area.0.end.1
            && bounds.end.1 >= area.0.start.1
        {
            cells.partial_merges += 1;
        }
    }
    Ok(cells)
}

fn date_text(date: ExcelDateTime) -> String {
    let serial = date.as_f64();
    if !(0.0..2_958_466.0).contains(&serial) || serial == 0.0 {
        return date.to_string();
    }
    let (year, month, day, hour, minute, second, millis) = date.to_ymd_hms_milli();
    let day = format!("{year:04}-{month:02}-{day:02}");
    if serial >= 1.0 && hour == 0 && minute == 0 && second == 0 && millis == 0 {
        return day;
    }
    let mut time = format!("{hour:02}:{minute:02}");
    if second != 0 || millis != 0 {
        use std::fmt::Write;
        let _ = write!(time, ":{second:02}");
        if millis != 0 {
            let _ = write!(time, ".{millis:03}");
        }
    }
    if serial < 1.0 {
        time
    } else {
        format!("{day}T{time}")
    }
}
