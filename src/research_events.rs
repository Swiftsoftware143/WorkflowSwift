//! Per-tenant broadcast for live research arrivals (kanban t_a210cdb0).
//!
//! One `tokio::sync::broadcast` channel per tenant, held in a registry. The push handler publishes
//! the item's SUMMARY (id, record_type, source_domain, indexable title/company/agency — never the
//! decrypted payload) after the row commits; the dashboard's SSE subscription (GET
//! `/bridge/events`) receives it and repaints without a reload.
//!
//! A sender with no subscribers drops its sends (broadcast semantics), so a tenant nobody is
//! watching costs only one tiny registry entry. The registry is in-process: WorkflowSwift runs as
//! ONE container, so in-process fan-out is the whole fleet — there is no cross-instance bus to
//! bridge here.

use std::collections::HashMap;
use std::sync::Mutex;
use tokio::sync::broadcast;
use uuid::Uuid;

/// What is broadcast over SSE. Keep it PII-free: this crosses the wire to the tenant's own
/// browser and nothing else, but the payload column can hold full page text, so only the summary
/// of what we indexable_meta carries is ever published.
pub type ResearchSummary = serde_json::Value;

/// Per-tenant broadcast registry. Cheap to clone; one shared map behind a mutex.
#[derive(Clone, Default)]
pub struct ResearchEvents {
    channels: std::sync::Arc<Mutex<HashMap<Uuid, broadcast::Sender<ResearchSummary>>>>,
}

impl ResearchEvents {
    pub fn new() -> Self {
        Self::default()
    }

    /// The channel for `tenant`, creating it on first use. A sender is held in the map for the
    /// life of the process, so subscribers can always attach.
    fn channel(&self, tenant: Uuid) -> broadcast::Sender<ResearchSummary> {
        let mut map = self
            .channels
            .lock()
            .expect("research event registry poisoned");
        map.entry(tenant)
            .or_insert_with(|| broadcast::channel(64).0)
            .clone()
    }

    /// Publish a summary to `tenant`'s subscribers. No-op when nobody is listening.
    pub fn publish(&self, tenant: Uuid, summary: ResearchSummary) {
        let _ = self.channel(tenant).send(summary);
    }

    /// Attach a subscriber to `tenant`'s stream.
    pub fn subscribe(&self, tenant: Uuid) -> broadcast::Receiver<ResearchSummary> {
        self.channel(tenant).subscribe()
    }
}
