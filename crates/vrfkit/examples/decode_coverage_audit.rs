//! Identifier-free aggregate decode/coverage audit; never prints row values or IDs.
//!
//! Usage: cargo run -p vrfkit --example decode_coverage_audit -- <file.vrf>

#![forbid(unsafe_code)]

use std::convert::Infallible;
use vrfkit::{ReplayEvent, ReplayReader, UNRESOLVED_CLASS_NET_CACHE_PAYLOAD_FIELD_NAME};

#[derive(Default)]
struct Coverage {
    rows: u64,
    typed: u64,
    raw_only: u64,
    unnamed: u64,
    unresolved_class_net_cache_rows: u64,
}

impl Coverage {
    fn add(&mut self, fields: &[vrfkit::FieldRecord]) {
        for field in fields {
            self.rows += 1;
            let is_unresolved =
                field.field_name.as_deref() == Some(UNRESOLVED_CLASS_NET_CACHE_PAYLOAD_FIELD_NAME);
            self.unresolved_class_net_cache_rows += u64::from(is_unresolved);
            self.unnamed += u64::from(field.field_name.is_none());
            let has_value = field.value_i64.is_some()
                || field.value_f64.is_some()
                || field.value_bool.is_some()
                || field.value_str.is_some();
            self.typed += u64::from(has_value);
            self.raw_only += u64::from(!has_value && field.raw_bits.is_some());
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let input = std::env::args_os()
        .nth(1)
        .ok_or("usage: decode_coverage_audit <file.vrf>")?;
    if std::env::args_os().nth(2).is_some() {
        return Err("usage: decode_coverage_audit <file.vrf>".into());
    }
    let mut coverage = Coverage::default();
    let summary = ReplayReader::new().read_path(input, |event| {
        if let ReplayEvent::Records(batch) = event {
            coverage.add(batch.fields);
        }
        Ok::<(), Infallible>(())
    })?;
    println!(
        "scope=main_stream block_verdict={:?} content_blocks={} deleted_blocks={} lost_blocks={} field_rows={} typed_value_rows={} raw_only_rows={} unnamed_rows={} unresolved_class_net_cache_rows={} preserved_unresolved_rpc_payloads={} overlay_decode_errors={} movement_rows={} event_chunks={} skipped_checkpoints={}",
        summary.block_verdict(),
        summary.network.content_blocks,
        summary.network.deleted_blocks,
        summary.network.lost_content_blocks(),
        coverage.rows,
        coverage.typed,
        coverage.raw_only,
        coverage.unnamed,
        coverage.unresolved_class_net_cache_rows,
        summary.network.unresolved_rpc_payloads_preserved,
        summary.decode_error_count,
        summary.movement_rows,
        summary.event_chunks,
        summary.skipped_checkpoint_chunks
    );
    println!(
        "semantic_completeness=unknown structural_pass_does_not_imply_all_fields_or_events_decoded=true"
    );
    Ok(())
}
