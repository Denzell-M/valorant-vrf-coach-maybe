//! Aggregate semantic-coverage signals from vrfkit Parquet exports.
//!
//! This Rust-only utility avoids the Python `pyarrow`/`duckdb` analysis stack.
//! It prints counts and top raw-only (group, field-name) identities, never raw
//! values or actor/player identifiers.
//!
//! Usage: cargo run -p vrf-export --features parquet --example audit_export_coverage -- \
//!   <fields.parquet> <checkpoint_fields.parquet> [...]

use arrow_array::cast::AsArray;
use arrow_array::types::{Float64Type, Int32Type, Int64Type};
use arrow_array::{Array, ArrayAccessor, StringArray};
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::path::Path;

#[derive(Default)]
struct Counts {
    rows: u64,
    named_rows: u64,
    unnamed_rows: u64,
    raw_rows: u64,
    typed_rows: u64,
    raw_only_rows: u64,
    neither_raw_nor_typed: u64,
    integer_values: u64,
    float_values: u64,
    boolean_values: u64,
    string_values: u64,
    raw_only_identities: BTreeMap<(String, String), u64>,
}

fn scan(path: &Path) -> Result<Counts, Box<dyn Error>> {
    let reader = ParquetRecordBatchReaderBuilder::try_new(File::open(path)?)?.build()?;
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
        let raw = batch
            .column_by_name("raw_bits")
            .ok_or("missing raw_bits")?
            .as_binary::<i32>();
        let integer = batch
            .column_by_name("value_i64")
            .ok_or("missing value_i64")?
            .as_primitive::<Int64Type>();
        let float = batch
            .column_by_name("value_f64")
            .ok_or("missing value_f64")?
            .as_primitive::<Float64Type>();
        let boolean = batch
            .column_by_name("value_bool")
            .ok_or("missing value_bool")?
            .as_boolean();
        let string = batch
            .column_by_name("value_str")
            .ok_or("missing value_str")?
            .as_dictionary::<Int32Type>();

        for row in 0..batch.num_rows() {
            counts.rows += 1;
            let named = !names.is_null(row);
            if named {
                counts.named_rows += 1;
            } else {
                counts.unnamed_rows += 1;
            }
            let has_raw = !raw.is_null(row);
            let has_integer = !integer.is_null(row);
            let has_float = !float.is_null(row);
            let has_boolean = !boolean.is_null(row);
            let has_string = !string.is_null(row);
            let has_typed_value = has_integer || has_float || has_boolean || has_string;

            counts.raw_rows += u64::from(has_raw);
            counts.typed_rows += u64::from(has_typed_value);
            counts.integer_values += u64::from(has_integer);
            counts.float_values += u64::from(has_float);
            counts.boolean_values += u64::from(has_boolean);
            counts.string_values += u64::from(has_string);

            if has_raw && !has_typed_value {
                counts.raw_only_rows += 1;
                if named && !groups.is_null(row) {
                    *counts
                        .raw_only_identities
                        .entry((
                            group_values.value(row).to_owned(),
                            name_values.value(row).to_owned(),
                        ))
                        .or_default() += 1;
                }
            } else if !has_raw && !has_typed_value {
                counts.neither_raw_nor_typed += 1;
            }
        }
    }
    Ok(counts)
}

fn add(into: &mut Counts, other: Counts) {
    into.rows += other.rows;
    into.named_rows += other.named_rows;
    into.unnamed_rows += other.unnamed_rows;
    into.raw_rows += other.raw_rows;
    into.typed_rows += other.typed_rows;
    into.raw_only_rows += other.raw_only_rows;
    into.neither_raw_nor_typed += other.neither_raw_nor_typed;
    into.integer_values += other.integer_values;
    into.float_values += other.float_values;
    into.boolean_values += other.boolean_values;
    into.string_values += other.string_values;
    for (identity, n) in other.raw_only_identities {
        *into.raw_only_identities.entry(identity).or_default() += n;
    }
}

fn safe_group_name(group: &str) -> String {
    match group.split_once("_UAID_") {
        Some((stable, _)) => format!("{stable}_UAID_[redacted]"),
        None => group.to_owned(),
    }
}

fn print(label: &str, stream: &str, counts: Counts) {
    println!(
        "source={label} stream={stream} rows={} named={} unnamed={} raw={} typed={} raw_only={} neither_raw_nor_typed={}",
        counts.rows,
        counts.named_rows,
        counts.unnamed_rows,
        counts.raw_rows,
        counts.typed_rows,
        counts.raw_only_rows,
        counts.neither_raw_nor_typed
    );
    println!(
        "  typed_column_rows integer={} float={} boolean={} string={}",
        counts.integer_values, counts.float_values, counts.boolean_values, counts.string_values
    );
    let mut top = counts.raw_only_identities.into_iter().collect::<Vec<_>>();
    top.sort_by(|(identity_a, count_a), (identity_b, count_b)| {
        count_b
            .cmp(count_a)
            .then_with(|| identity_a.cmp(identity_b))
    });
    for ((group, name), n) in top.into_iter().take(20) {
        println!(
            "  raw_only_identity count={n} group={:?} field={name:?}",
            safe_group_name(&group)
        );
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.is_empty() || args.len() % 2 != 0 {
        return Err(
            "usage: audit_export_coverage <fields.parquet> <checkpoint_fields.parquet> [...]"
                .into(),
        );
    }
    for (index, pair) in args.chunks_exact(2).enumerate() {
        let label = format!("export{}", index + 1);
        let mut main = Counts::default();
        let mut checkpoints = Counts::default();
        add(&mut main, scan(Path::new(&pair[0]))?);
        add(&mut checkpoints, scan(Path::new(&pair[1]))?);
        print(&label, "main", main);
        print(&label, "checkpoint", checkpoints);
    }
    Ok(())
}
