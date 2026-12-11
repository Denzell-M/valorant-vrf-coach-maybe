//! Local, identifier-free structural audit of 13.11 FastArray candidate windows.
//!
//! Usage: cargo run -p vrf-export --features parquet --example audit_fastarray_1311 -- \
//!   <fields.parquet> [<fields.parquet> ...]
//! Sources are assigned generic labels. No payload samples, identifiers, or
//! semantic field values are printed.

use arrow_array::cast::AsArray;
use arrow_array::types::{Int32Type, UInt32Type};
use arrow_array::{Array, ArrayAccessor, StringArray};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs::File;
use std::path::Path;

const ROUTES: [(&str, &str, &str); 2] = [
    ("cnc_h1", "AbilitiesAndBuffsComponent", "_cnc_h1"),
    (
        "chained_cnc_h1",
        "/Script/ShooterGame.AresAbilitySystemComponent",
        "__vrfkit_chained_cnc_h1__",
    ),
];

#[derive(Default)]
struct Counts {
    rows: u64,
    missing_raw: u64,
    absent_exact: u64,
    present_exact: u64,
    absent_rejects: BTreeMap<&'static str, u64>,
    present_rejects: BTreeMap<&'static str, u64>,
    changed_items: u64,
    deleted_items: u64,
    raw_fields: u64,
    handles: BTreeMap<u32, u64>,
    widths: BTreeMap<u32, u64>,
    handle_sequences: BTreeMap<Vec<u32>, u64>,
}

#[derive(Clone, Copy)]
enum ChecksumMode {
    Absent,
    Present,
}

struct Reader<'a> {
    raw: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Reader<'a> {
    fn new(raw: &'a [u8], bits: u32) -> Result<Self, &'static str> {
        if raw.len() != (bits as usize).div_ceil(8) {
            return Err("invalid_window");
        }
        Ok(Self {
            raw,
            pos: 0,
            end: bits as usize,
        })
    }

    fn read(&mut self, width: usize) -> Result<u64, &'static str> {
        if width > 64 || width > self.end.saturating_sub(self.pos) {
            return Err("truncated");
        }
        let mut value = 0u64;
        for offset in 0..width {
            let bit = self.pos + offset;
            value |= u64::from((self.raw[bit / 8] >> (bit % 8)) & 1) << offset;
        }
        self.pos += width;
        Ok(value)
    }

    fn i32(&mut self) -> Result<i32, &'static str> {
        Ok(self.read(32)? as u32 as i32)
    }

    fn packed(&mut self) -> Result<u32, &'static str> {
        let mut value = 0u32;
        for index in 0..5 {
            let byte = self.read(8)? as u8;
            if index == 4 && byte >> 1 > 15 {
                return Err("packed_overflow");
            }
            value |= u32::from(byte >> 1) << (7 * index);
            if byte & 1 == 0 {
                return Ok(value);
            }
        }
        Err("packed_unterminated")
    }
}

fn decode(
    raw: &[u8],
    bits: u32,
    mode: ChecksumMode,
) -> Result<(u64, u64, Vec<Vec<(u32, u32)>>), &'static str> {
    let mut r = Reader::new(raw, bits)?;
    if r.read(1)? != 1 {
        return Err("unsupported_support_bit");
    }
    let _array_key = r.i32()?;
    let _base_key = r.i32()?;
    let deletes = r.i32()?;
    let changed = r.i32()?;
    let (deletes, changed) = (
        u32::try_from(deletes).map_err(|_| "negative_count")?,
        u32::try_from(changed).map_err(|_| "negative_count")?,
    );
    let per_changed_min = match mode {
        ChecksumMode::Absent => 40,
        ChecksumMode::Present => 41,
    };
    if u64::from(deletes) * 32 + u64::from(changed) * per_changed_min as u64
        > r.end.saturating_sub(r.pos) as u64
    {
        return Err("count_bounds");
    }
    for _ in 0..deletes {
        r.i32()?;
    }
    let mut items = Vec::new();
    for _ in 0..changed {
        r.i32()?;
        if matches!(mode, ChecksumMode::Present) {
            r.read(1)?;
        }
        let mut fields = Vec::new();
        loop {
            let encoded = r.packed()?;
            if encoded == 0 {
                break;
            }
            let width = r.packed()?;
            if width as usize > r.end.saturating_sub(r.pos) {
                return Err("field_overrun");
            }
            fields.push((encoded - 1, width));
            r.pos += width as usize;
        }
        items.push(fields);
    }
    if r.pos != r.end {
        return Err("unconsumed_suffix");
    }
    Ok((u64::from(deletes), u64::from(changed), items))
}

fn add_route_file(
    label: &str,
    path: &Path,
    route: &'static str,
    group: &str,
    field: &str,
) -> Result<Counts, Box<dyn Error>> {
    let file = File::open(path)?;
    let reader = ParquetRecordBatchReaderBuilder::try_new(file)?.build()?;
    let mut counts = Counts::default();
    for batch in reader {
        let batch = batch?;
        let groups = batch
            .column_by_name("group_path")
            .ok_or("missing group_path")?
            .as_dictionary::<Int32Type>();
        let group_values = groups
            .downcast_dict::<StringArray>()
            .ok_or("unexpected group_path dictionary")?;
        let names = batch
            .column_by_name("field_name")
            .ok_or("missing field_name")?
            .as_dictionary::<Int32Type>();
        let name_values = names
            .downcast_dict::<StringArray>()
            .ok_or("unexpected field_name dictionary")?;
        let bit_counts = batch
            .column_by_name("bit_count")
            .ok_or("missing bit_count")?
            .as_primitive::<UInt32Type>();
        let raw = batch
            .column_by_name("raw_bits")
            .ok_or("missing raw_bits")?
            .as_binary::<i32>();
        for row in 0..batch.num_rows() {
            if groups.is_null(row)
                || names.is_null(row)
                || group_values.value(row) != group
                || name_values.value(row) != field
            {
                continue;
            }
            counts.rows += 1;
            if raw.is_null(row) || bit_counts.is_null(row) {
                counts.missing_raw += 1;
                continue;
            }
            let bits = bit_counts.value(row);
            let window = raw.value(row);
            match decode(window, bits, ChecksumMode::Absent) {
                Ok((deleted, changed, items)) => {
                    counts.absent_exact += 1;
                    counts.deleted_items += deleted;
                    counts.changed_items += changed;
                    for fields in items {
                        counts.raw_fields += fields.len() as u64;
                        let sequence = fields.iter().map(|(handle, _)| *handle).collect::<Vec<_>>();
                        *counts.handle_sequences.entry(sequence).or_default() += 1;
                        for (handle, width) in fields {
                            *counts.handles.entry(handle).or_default() += 1;
                            *counts.widths.entry(width).or_default() += 1;
                        }
                    }
                }
                Err(reason) => *counts.absent_rejects.entry(reason).or_default() += 1,
            }
            match decode(window, bits, ChecksumMode::Present) {
                Ok(_) => counts.present_exact += 1,
                Err(reason) => *counts.present_rejects.entry(reason).or_default() += 1,
            }
        }
    }
    println!(
        "source={label} route={route} rows={} absent_exact={} present_exact={} missing_raw={}",
        counts.rows, counts.absent_exact, counts.present_exact, counts.missing_raw
    );
    Ok(counts)
}

fn add_counts(to: &mut Counts, from: Counts) {
    to.rows += from.rows;
    to.missing_raw += from.missing_raw;
    to.absent_exact += from.absent_exact;
    to.present_exact += from.present_exact;
    to.changed_items += from.changed_items;
    to.deleted_items += from.deleted_items;
    to.raw_fields += from.raw_fields;
    for (reason, n) in from.absent_rejects {
        *to.absent_rejects.entry(reason).or_default() += n;
    }
    for (reason, n) in from.present_rejects {
        *to.present_rejects.entry(reason).or_default() += n;
    }
    for (handle, n) in from.handles {
        *to.handles.entry(handle).or_default() += n;
    }
    for (width, n) in from.widths {
        *to.widths.entry(width).or_default() += n;
    }
    for (sequence, n) in from.handle_sequences {
        *to.handle_sequences.entry(sequence).or_default() += n;
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        return Err("usage: audit_fastarray_1311 <fields.parquet> [<fields.parquet> ...]".into());
    }
    let mut totals = BTreeMap::<&'static str, Counts>::new();
    for (index, path) in args.iter().enumerate() {
        let label = format!("export{}", index + 1);
        for (route, group, field) in ROUTES {
            let counts = add_route_file(&label, Path::new(path), route, group, field)?;
            add_counts(totals.entry(route).or_default(), counts);
        }
    }
    for (route, counts) in totals {
        println!(
            "total route={route} rows={} absent_exact={} present_exact={} changed_items={} deleted_items={} raw_fields={}",
            counts.rows,
            counts.absent_exact,
            counts.present_exact,
            counts.changed_items,
            counts.deleted_items,
            counts.raw_fields
        );
        println!("  absent_rejects={:?}", counts.absent_rejects);
        println!("  present_rejects={:?}", counts.present_rejects);
        println!(
            "  observed_handles={:?}",
            counts.handles.keys().collect::<BTreeSet<_>>()
        );
        println!("  handle_observations={:?}", counts.handles);
        println!(
            "  distinct_item_handle_sequences={}",
            counts.handle_sequences.len()
        );
        println!(
            "  item_handle_sequence_observations={:?}",
            counts.handle_sequences
        );
        println!("  width_observations={:?}", counts.widths);
    }
    Ok(())
}
