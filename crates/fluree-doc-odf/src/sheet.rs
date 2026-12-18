//! An OpenDocument spreadsheet's sheets, for the workbook layout.
//!
//! A repeated cell that holds something is a cell, and its text a copy,
//! each time it repeats, across its row or down its rows: the cells are
//! counted against [`MAX_CELLS`], and each cell and its text spent from the
//! document's [`Budget`] once, before it is made. A row's cells are read as
//! the file states them, each with how many columns it repeats across, and
//! only made, each copy, into the sheet.

use crate::tree::Tree;
use crate::{OdfError, Pictures, MAX_CELLS};
use fluree_doc_model::budget::{Budget, TooLarge};
use fluree_doc_model::{Datum, Element};
use fluree_doc_xlsx::{GridCell, GridFigure, GridSheet};
use std::collections::HashSet;

/// Excel's grid: no row or column past these is read. A sheet's trailing
/// empty rows and columns are written as one row repeated to the end of it.
const MAX_ROWS: u64 = 1 << 20;
const MAX_COLUMNS: u64 = 1 << 14;

pub(crate) fn elements(
    content: &Tree,
    pics: &mut Pictures,
    budget: &mut Budget,
) -> Result<Vec<Element>, OdfError> {
    let mut sheets = sheets(content, budget)?;
    // Each sheet's pictures, by the cell each is anchored to, numbered
    // through the workbook.
    if let Some(book) = content.find(0, "spreadsheet") {
        let tables = content
            .elements(book)
            .filter(|&t| content.node(t).name == "table");
        for (page, (t, sheet)) in tables.zip(sheets.iter_mut()).enumerate() {
            sheet.figures = figures(content, t, page, pics, budget)?;
        }
    }
    fluree_doc_xlsx::grid_elements(sheets, "odf", budget).map_err(OdfError::TooLarge)
}

/// The pictures a sheet's frames place, each where it is anchored: to the
/// cell holding it, the first of a repeated cell or row, or, a frame among
/// the sheet's shapes (`table:shapes`), to none, after everything on the
/// sheet. Each figure and its image spent from `budget` as it is made
/// ([`Pictures::figure`]); the rows are walked once, however many times
/// they repeat.
fn figures(
    t: &Tree,
    table: usize,
    page: usize,
    pics: &mut Pictures,
    budget: &mut Budget,
) -> Result<Vec<GridFigure>, OdfError> {
    let mut out = Vec::new();
    let mut place = |at: (u32, u32), frames: Vec<usize>, budget: &mut Budget| {
        for f in frames {
            if let Some(e) = pics.figure(t, f, page, budget)? {
                out.push(GridFigure {
                    at,
                    figure: e.figure.unwrap_or_default(),
                    text: e.text,
                });
            }
        }
        Ok::<(), TooLarge>(())
    };
    let none = (u32::MAX, u32::MAX);
    let mut rows = Vec::new();
    rows_of(t, table, false, &mut rows);
    let mut row = 0u64;
    for (r, _) in rows {
        if row >= MAX_ROWS {
            break;
        }
        let mut col = 0u64;
        for c in t.elements(r) {
            let name = t.node(c).name.as_str();
            if name != "table-cell" && name != "covered-table-cell" {
                continue;
            }
            if col >= MAX_COLUMNS {
                break;
            }
            let mut frames = Vec::new();
            crate::frames_in(t, c, &mut frames);
            place((row as u32, col as u32), frames, budget).map_err(OdfError::TooLarge)?;
            col = col.saturating_add(count(t.attr(c, "number-columns-repeated")));
        }
        row = row.saturating_add(count(t.attr(r, "number-rows-repeated")));
    }
    for shapes in t.elements(table).filter(|&c| t.node(c).name == "shapes") {
        let frames = t
            .elements(shapes)
            .filter(|&f| t.node(f).name == "frame")
            .collect();
        place(none, frames, budget).map_err(OdfError::TooLarge)?;
    }
    Ok(out)
}

/// The sheets' cells, each copy of a repeated one a cell, each spent from
/// `budget` once, with its text, before it is made.
fn sheets(content: &Tree, budget: &mut Budget) -> Result<Vec<GridSheet>, OdfError> {
    let bold = bold_styles(content);
    let mut sheets = Vec::new();
    let mut total = 0usize;
    // A repeated cell is its text again each time: spent before each copy,
    // as the cell is.
    let Some(book) = content.find(0, "spreadsheet") else {
        return Ok(Vec::new());
    };
    for t in content
        .elements(book)
        .filter(|&t| content.node(t).name == "table")
    {
        let mut g = GridSheet {
            name: content.attr(t, "name").unwrap_or("").to_string(),
            ..GridSheet::default()
        };
        let mut row = 0u64;
        let mut rows = Vec::new();
        rows_of(content, t, false, &mut rows);
        let mut header = 0u32;
        for (r, is_header) in rows {
            if row >= MAX_ROWS {
                break;
            }
            let repeat = count(content.attr(r, "number-rows-repeated"));
            // The row's text is copied out of the tree to be read.
            crate::room_for_text(content, r, budget).map_err(OdfError::TooLarge)?;
            let cells = cells_of(content, r, &bold);
            if is_header && row == u64::from(header) {
                header += repeat.min(16) as u32;
            }
            if cells.is_empty() {
                row = row.saturating_add(repeat);
                continue;
            }
            for _ in 0..repeat {
                if row >= MAX_ROWS {
                    break;
                }
                for c in &cells {
                    for k in 0..c.columns {
                        total += 1;
                        if total > MAX_CELLS {
                            return Err(OdfError::TooLarge(TooLarge::fixed(format!(
                                "its sheets hold more than {MAX_CELLS} cells"
                            ))));
                        }
                        spend(budget, &c.cell.text)?;
                        let col = c.cell.col + k;
                        g.cells.push(GridCell {
                            row: row as u32,
                            col,
                            ..c.cell.clone()
                        });
                        if let Some((cs, rs)) = c.span {
                            g.merges
                                .push((row as u32, col, row as u32 + rs - 1, col + cs - 1));
                        }
                    }
                }
                row += 1;
            }
        }
        g.frozen_rows = header;
        sheets.push(g);
    }
    Ok(sheets)
}

/// A cell of a row that holds something, as the file states it: at its
/// first column, and how many columns it repeats across.
struct RowCell {
    cell: GridCell,
    columns: u32,
    span: Option<(u32, u32)>,
}

/// A row's cells that hold something, each once however many columns it
/// repeats across, within the sheet's columns: what the row's copies are
/// made from. Each is a cell of the part's tree, spent with it.
fn cells_of(t: &Tree, r: usize, bold: &HashSet<String>) -> Vec<RowCell> {
    let mut out = Vec::new();
    let mut col = 0u64;
    for c in t.elements(r) {
        let name = t.node(c).name.as_str();
        if name != "table-cell" && name != "covered-table-cell" {
            continue;
        }
        if col >= MAX_COLUMNS {
            break;
        }
        let repeat = count(t.attr(c, "number-columns-repeated"));
        let shown = t
            .elements(c)
            .filter(|&p| t.node(p).name == "p")
            .map(|p| shown_text(t, p))
            .collect::<Vec<_>>()
            .join("\n");
        let datum = datum(t, c);
        let text = if shown.trim().is_empty() {
            datum.as_ref().map(|d| d.value.clone()).unwrap_or_default()
        } else {
            shown
        };
        if text.trim().is_empty() || name == "covered-table-cell" {
            col = col.saturating_add(repeat);
            continue;
        }
        let span = |a: &str| {
            t.attr(c, a)
                .and_then(|v| v.parse::<u32>().ok())
                .unwrap_or(1)
                .clamp(1, 1 << 14)
        };
        let (cs, rs) = (span("number-columns-spanned"), span("number-rows-spanned"));
        let is_bold = t.attr(c, "style-name").is_some_and(|s| bold.contains(s));
        let columns = repeat.min(MAX_COLUMNS - col);
        out.push(RowCell {
            cell: GridCell {
                row: 0,
                col: col as u32,
                text,
                datum,
                bold: is_bold,
            },
            columns: columns as u32,
            span: (cs > 1 || rs > 1).then_some((cs, rs)),
        });
        col += columns;
    }
    out
}

/// One cell and its text, spent before they are made.
fn spend(budget: &mut Budget, text: &str) -> Result<(), OdfError> {
    let too_large = |e: TooLarge| OdfError::TooLarge(e);
    budget.spend_cells(1).map_err(too_large)?;
    budget.spend_text(text).map_err(too_large)
}

/// A `number-*-repeated` count; 1 where absent or not a number.
fn count(v: Option<&str>) -> u64 {
    v.and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(1)
        .max(1)
}

/// A sheet's rows in document order, through header rows and groups.
fn rows_of(t: &Tree, n: usize, header: bool, out: &mut Vec<(usize, bool)>) {
    for c in t.elements(n) {
        match t.node(c).name.as_str() {
            "table-row" => out.push((c, header)),
            "table-header-rows" => rows_of(t, c, true, out),
            "table-rows" | "table-row-group" => rows_of(t, c, header, out),
            _ => {}
        }
    }
}

/// What a cell stores, typed, by its value type.
fn datum(t: &Tree, c: usize) -> Option<Datum> {
    match t.attr(c, "value-type")? {
        "float" | "percentage" | "currency" => {
            let v = t.attr(c, "value")?.trim().parse::<f64>().ok()?;
            v.is_finite()
                .then(|| Datum::new("xsd:decimal", format!("{v}")))
        }
        "boolean" => match t.attr(c, "boolean-value")? {
            "true" => Some(Datum::new("xsd:boolean", "true")),
            "false" => Some(Datum::new("xsd:boolean", "false")),
            _ => None,
        },
        "date" => fluree_doc_model::xsd_temporal(t.attr(c, "date-value")?)
            .map(|(ty, v)| Datum::new(ty, v)),
        "time" => duration_time(t.attr(c, "time-value")?).map(|v| Datum::new("xsd:time", v)),
        _ => None,
    }
}

/// `PT13H05M30S` as `13:05:30`, for a time within a day.
fn duration_time(d: &str) -> Option<String> {
    let rest = d.trim().strip_prefix("PT")?;
    let (mut h, mut m, mut s) = (0f64, 0f64, 0f64);
    let mut num = String::new();
    for ch in rest.chars() {
        match ch {
            'H' => h = std::mem::take(&mut num).parse().ok()?,
            'M' => m = std::mem::take(&mut num).parse().ok()?,
            'S' => s = std::mem::take(&mut num).parse().ok()?,
            c => num.push(c),
        }
    }
    let secs = (h * 3600.0 + m * 60.0 + s).round() as i64;
    (0..86_400)
        .contains(&secs)
        .then(|| format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60))
}

/// The cell styles whose text is bold.
fn bold_styles(t: &Tree) -> HashSet<String> {
    let mut out = HashSet::new();
    let Some(auto) = t.find(0, "automatic-styles") else {
        return out;
    };
    for s in t.elements(auto) {
        let bold = t
            .find(s, "text-properties")
            .and_then(|p| t.attr(p, "font-weight"))
            .is_some_and(|w| w == "bold" || w.parse::<u32>().is_ok_and(|n| n >= 600));
        if let (true, Some(name)) = (bold, t.attr(s, "name")) {
            out.insert(name.to_string());
        }
    }
    out
}

/// A cell paragraph's text as the sheet shows it: a tab (`text:tab`) and a
/// run of spaces (`text:s`) each a space, a line break a line, a comment
/// (`office:annotation`) left out. Read node by node as the paragraph's
/// whole text would be, these written as nothing, `Total` and `42` either
/// side of a tab read as `Total42`.
fn shown_text(t: &Tree, id: usize) -> String {
    let mut s = String::new();
    let mut stack = vec![id];
    while let Some(n) = stack.pop() {
        let node = t.node(n);
        match node.name.as_str() {
            "tab" | "s" => s.push(' '),
            "line-break" => s.push('\n'),
            "annotation" => continue,
            _ => {}
        }
        s.push_str(&node.text);
        stack.extend(node.children.iter().rev().copied());
    }
    s
}

#[cfg(test)]
mod tests {
    use crate::tests::package;
    use crate::{parse, OdfError};

    fn sheet(rows: &str) -> Vec<u8> {
        package(
            "spreadsheet",
            &format!("<office:spreadsheet><table:table table:name=\"S\">{rows}</table:table></office:spreadsheet>"),
            &[],
        )
    }

    #[test]
    fn a_repeated_cell_counts_its_text_each_time() {
        // A 96 KiB cell repeated 3,000 times across one row: 288 MiB of
        // copies for the row, and as much again for the sheet, from a few
        // hundred bytes compressed, within the bound on cells.
        let big = "y".repeat(96 << 10);
        let row = format!(
            "<table:table-row><table:table-cell table:number-columns-repeated=\"3000\"><text:p>{big}</text:p></table:table-cell></table:table-row>"
        );
        assert!(
            matches!(parse(&sheet(&row)), Err(OdfError::TooLarge(ref m)) if m.to_string().contains("text")),
            "{:?}",
            parse(&sheet(&row)).map(|e| e.len())
        );
        // The same cell a few times reads.
        let row = row.replace("3000", "3");
        assert!(parse(&sheet(&row)).is_ok());
    }

    #[test]
    fn each_cell_and_each_copy_of_a_repeated_one_is_spent_once() {
        use fluree_doc_model::budget::{Budget, CELL_BYTES, MAX_MEMORY, TEXT_BYTES};
        // As LibreOffice writes a number; a row of three, one cell repeated
        // across two columns; the row repeated down three rows.
        let cell = |v: &str, repeat: u32| {
            format!(
                "<table:table-cell table:number-columns-repeated=\"{repeat}\" office:value-type=\"float\" \
                 office:value=\"{v}\"><text:p>{v}</text:p></table:table-cell>"
            )
        };
        let rows = format!(
            "<table:table-row table:number-rows-repeated=\"3\">{}{}</table:table-row>\
             <table:table-row>{}</table:table-row>",
            cell("12", 1),
            cell("345", 2),
            cell("6", 1)
        );
        let pkg = sheet(&rows);
        let mut p = fluree_doc_ooxml::Package::open(&pkg).unwrap();
        let content = crate::tree(&mut p, "content.xml", &mut Budget::new(MAX_MEMORY, 0))
            .unwrap()
            .unwrap();
        let mut b = Budget::new(MAX_MEMORY, 0);
        let got = super::sheets(&content, &mut b).unwrap();
        assert_eq!(got[0].cells.len(), 3 * 3 + 1);
        // Ten cells and their text, each once.
        let text = 3 * (2 + 2 * 3) + 1;
        assert_eq!(
            MAX_MEMORY - b.memory_left(),
            10 * CELL_BYTES + text * TEXT_BYTES
        );
    }

    #[test]
    fn a_cell_spanning_the_grid_is_laid_out_as_far_as_the_cells_reach() {
        // Spanned over 16,384 columns and rows: 268 million cells laid out
        // from one.
        let row = "<table:table-row><table:table-cell table:number-columns-spanned=\"16384\" table:number-rows-spanned=\"16384\"><text:p>x</text:p></table:table-cell></table:table-row>";
        let els = parse(&sheet(row)).unwrap();
        assert!(els.iter().any(|e| e.text == "x"), "{els:#?}");
    }
}
