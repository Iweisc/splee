//! Uploaded tables, from lead imports and questionnaires: a CSV, or the first sheet of an Excel or OpenDocument file.

use std::borrow::Cow;
use std::io::Cursor;

use calamine::Reader;
use encoding_rs::{Encoding, WINDOWS_1252};

use crate::error::{AppError, AppResult};

/// A table read from a file, a sheet or a database.
pub(super) struct Csv {
    pub(super) headers: Vec<String>,
    /// (line number in the file, cells)
    pub(super) rows: Vec<(usize, Vec<String>)>,
}

pub(super) fn parse_csv(bytes: &[u8]) -> AppResult<Csv> {
    let text = decode(bytes);
    let bytes = text.as_bytes();
    let mut reader = csv::ReaderBuilder::new().delimiter(delimiter(&text)).flexible(true).trim(csv::Trim::All).from_reader(bytes);
    let to_strings = |r: &csv::ByteRecord| r.iter().map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>();
    let invalid = |e: csv::Error| AppError::BadRequest(format!("Couldn't read the CSV: {e}"));
    let headers = to_strings(reader.byte_headers().map_err(invalid)?);
    if headers.iter().all(String::is_empty) {
        return Err(AppError::BadRequest("The CSV has no header row".into()));
    }
    // Line numbers are counted here, not taken from the reader: it counts only \n, so a file saved with \r endings is all
    // line 1, and a record's position is where reading started, before the blank lines it skipped.
    let (mut at, mut line) = (0, 1);
    let mut rows = Vec::new();
    for record in reader.byte_records() {
        let record = record.map_err(invalid)?;
        let start = record.position().map_or(at, |p| p.byte() as usize);
        let start = start + bytes[start..].iter().take_while(|b| matches!(b, b'\r' | b'\n')).count();
        line += (at..start).filter(|&i| bytes[i] == b'\r' || (bytes[i] == b'\n' && (i == 0 || bytes[i - 1] != b'\r'))).count();
        at = start;
        rows.push((line, to_strings(&record)));
    }
    Ok(Csv { headers, rows })
}

/// The file as text. Excel's plain "CSV" is Windows-1252 in Western Europe and the Americas, where its "CSV UTF-8" is UTF-8 with a
/// byte order mark and "Unicode Text" is UTF-16.
fn decode(bytes: &[u8]) -> Cow<'_, str> {
    if let Some((encoding, mark)) = Encoding::for_bom(bytes) {
        return encoding.decode_without_bom_handling(&bytes[mark..]).0;
    }
    let text = String::from_utf8_lossy(bytes);
    // Text in Windows-1252 has next to no valid UTF-8 beyond ASCII, so any other letter means UTF-8 with a few bad bytes.
    let utf8 = !text.contains(char::REPLACEMENT_CHARACTER) || text.chars().any(|c| !c.is_ascii() && c != char::REPLACEMENT_CHARACTER);
    if utf8 { text } else { WINDOWS_1252.decode_without_bom_handling(bytes).0 }
}

/// What separates the columns, by what the header row has most of outside quotes. Excel uses semicolons where the comma is the
/// decimal mark, like in Germany and France.
fn delimiter(text: &str) -> u8 {
    let header = text.split(['\r', '\n']).find(|line| !line.trim().is_empty()).unwrap_or_default();
    let mut quoted = false;
    let (mut commas, mut semicolons, mut tabs) = (0, 0, 0);
    for c in header.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semicolons += 1,
            '\t' if !quoted => tabs += 1,
            _ => {}
        }
    }
    if tabs > commas && tabs > semicolons {
        b'\t'
    } else if semicolons > commas {
        b';'
    } else {
        b','
    }
}

/// How much an .xlsx or .ods may unzip to. Its sheet is read into memory whole, and a small file can unzip to gigabytes.
const MAX_UNZIPPED: u64 = 200 * 1024 * 1024;

/// The first sheet of an Excel or OpenDocument file, read like a CSV: its first row is the header and line numbers are
/// the sheet's row numbers. Blank rows are skipped, as the CSV reader skips blank lines.
pub(super) fn parse_spreadsheet(bytes: Vec<u8>) -> AppResult<Csv> {
    read_sheet(bytes).map(|(_, csv)| csv)
}

/// A spreadsheet's header, and its rows with the blank ones below the header that `parse_spreadsheet` skips put back, for a
/// file that goes back with every row where it was. Only for spreadsheets, since a CSV row can span lines. Errs past `max` rows.
pub(super) fn parse_spreadsheet_with_blank_rows(bytes: Vec<u8>, max: usize) -> AppResult<(Vec<String>, Vec<Vec<String>>)> {
    let (header_line, csv) = read_sheet(bytes)?;
    Ok((csv.headers, with_blank_rows(header_line, csv.rows, max)?))
}

/// The sheet as `parse_spreadsheet` reads it, and the header's row number.
fn read_sheet(bytes: Vec<u8>) -> AppResult<(usize, Csv)> {
    let unreadable = |e: &dyn std::fmt::Display| AppError::BadRequest(format!("Couldn't read the spreadsheet: {e}"));
    // .xls isn't a zip, and only a zip can unzip to more than it is.
    if let Ok(mut zip) = zip::ZipArchive::new(Cursor::new(&bytes)) {
        let unzipped: u64 = (0..zip.len()).filter_map(|i| zip.by_index_raw(i).ok().map(|f| f.size())).sum();
        if unzipped > MAX_UNZIPPED {
            return Err(AppError::BadRequest("The spreadsheet is too big. Save its first sheet as a CSV and import that.".into()));
        }
    }
    let mut book = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|e| unreadable(&e))?;
    let sheet = book.worksheet_range_at(0).ok_or_else(|| AppError::BadRequest("The spreadsheet has no sheets".into()))?;
    let sheet = sheet.map_err(|e| unreadable(&e))?;
    let first_row = sheet.start().map_or(0, |(row, _)| row as usize);
    let mut rows = sheet
        .rows()
        .enumerate()
        .map(|(i, cells)| (first_row + i + 1, cells.iter().map(|c| c.to_string().trim().to_string()).collect::<Vec<_>>()))
        .filter(|(_, cells)| cells.iter().any(|c| !c.is_empty()));
    let (header_line, headers) = rows.next().ok_or_else(|| AppError::BadRequest("The spreadsheet has no header row".into()))?;
    Ok((header_line, Csv { headers, rows: rows.collect() }))
}

/// The rows below the header with blank ones in the gaps of their row numbers, so each lands where it was in the file.
fn with_blank_rows(header_line: usize, rows: Vec<(usize, Vec<String>)>, max: usize) -> AppResult<Vec<Vec<String>>> {
    let span = rows.last().map_or(0, |(last, _)| last - header_line);
    if span > max {
        return Err(AppError::BadRequest(format!("It has {span} rows. Split it into parts of up to {max}")));
    }
    let mut out = Vec::with_capacity(span);
    for (line, cells) in rows {
        out.resize(line - header_line - 1, Vec::new());
        out.push(cells);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_rows_keep_their_line_numbers_past_blank_lines() {
        let csv = parse_csv(b"\xEF\xBB\xBFemail\na@x.example\n\n\nb@x.example\r\n\r\nc@x.example\n  \nd@x.example").unwrap();
        let lines: Vec<_> = csv.rows.iter().map(|(line, cells)| (*line, cells[0].as_str())).collect();
        assert_eq!(lines, [(2, "a@x.example"), (5, "b@x.example"), (7, "c@x.example"), (8, ""), (9, "d@x.example")]);

        // \r endings, as Excel's CSV (Macintosh) saves, with a blank line and a quoted field running over two lines.
        let csv = parse_csv(b"\nemail\ra@x.example\r\rb@x.example\r\"c\r\nd\"\re@x.example\r\r").unwrap();
        let lines: Vec<_> = csv.rows.iter().map(|(line, cells)| (*line, cells[0].as_str())).collect();
        assert_eq!(lines, [(3, "a@x.example"), (5, "b@x.example"), (6, "c\r\nd"), (8, "e@x.example")]);
    }

    #[test]
    fn a_csv_from_excel_keeps_its_columns_and_accents() {
        let read = |bytes: &[u8]| {
            let csv = parse_csv(bytes).unwrap();
            (csv.headers, csv.rows.into_iter().map(|(_, cells)| cells).collect::<Vec<_>>())
        };
        let want = (vec!["email".to_string(), "first_name".to_string()], vec![vec!["a@x.example".to_string(), "J\u{fc}rgen".to_string()]]);
        // German Excel's CSV: semicolons and Windows-1252.
        assert_eq!(read(b"email;first_name\r\na@x.example;J\xFCrgen\r\n"), want);
        assert_eq!(read("\u{feff}email;first_name\na@x.example;J\u{fc}rgen".as_bytes()), want);
        assert_eq!(read("email,first_name\na@x.example,J\u{fc}rgen".as_bytes()), want);
        // Unicode Text: tabs and UTF-16.
        let utf16: Vec<u8> = "\u{feff}email\tfirst_name\r\na@x.example\tJ\u{fc}rgen\r\n".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(read(&utf16), want);
        // Semicolons in a quoted header and in the cells don't count, and one bad byte doesn't turn UTF-8 into something else.
        let (headers, rows) = read("email,\"tags; notes; more\"\na@x.example,x;y;z".as_bytes());
        assert_eq!((headers.len(), rows[0][1].as_str()), (2, "x;y;z"));
        assert_eq!(read(b"email,first_name\na@x.example,J\xC3\xBCrgen \xFF").1[0][1], "J\u{fc}rgen \u{fffd}");
    }

    #[test]
    fn a_blank_row_between_two_comes_back_in_its_place() {
        // The fixture has a blank row 1, the header on row 2, rows 3 and 5, and a blank row 4.
        let (_, rows) = parse_spreadsheet_with_blank_rows(include_bytes!("testdata/leads.xlsx").to_vec(), 10).unwrap();
        assert_eq!(rows.iter().map(|r| r.first().map_or("", String::as_str)).collect::<Vec<_>>(), ["ada@acme.com", "", "bob@acme.com"]);
    }

    #[test]
    fn a_blank_row_under_the_header_comes_back_and_counts() {
        let first = |rows: Vec<Vec<String>>| rows.iter().map(|r| r.first().cloned().unwrap_or_default()).collect::<Vec<_>>();
        assert_eq!(first(with_blank_rows(1, vec![(3, vec!["q".into()])], 10).unwrap()), ["", "q"]);
        assert_eq!(with_blank_rows(1, vec![(11, vec![])], 10).unwrap().len(), 10);
        assert!(with_blank_rows(1, vec![(12, vec![])], 10).is_err(), "11 rows below the header");
    }
}
