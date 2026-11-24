//! What each model call cost, per call and per role. Prices come from the
//! catalog through `moru-llm`, which fills `usage.cost` on every turn.

use std::collections::BTreeMap;
use std::sync::Mutex;

use moru_llm::types::Cost;
use moru_llm::{AssistantMessage, StopReason, Usage};

/// One model call: a conversation turn, a retried attempt or a summary.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageRecord {
    pub role: String,
    /// `turn`, `compaction`, … (omp's `model_usage.purpose`).
    pub purpose: String,
    pub provider: String,
    pub model: String,
    pub usage: Usage,
    pub stop_reason: StopReason,
    pub timestamp_ms: i64,
}

/// Running totals of one role.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoleCost {
    pub calls: u32,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub cost: Cost,
}

impl RoleCost {
    fn add(&mut self, usage: &Usage) {
        self.calls += 1;
        self.input += usage.input;
        self.output += usage.output;
        self.cache_read += usage.cache_read;
        self.cache_write += usage.cache_write;
        add_cost(&mut self.cost, &usage.cost);
    }
}

pub fn add_cost(total: &mut Cost, cost: &Cost) {
    total.input += cost.input;
    total.output += cost.output;
    total.cache_read += cost.cache_read;
    total.cache_write += cost.cache_write;
    total.total += cost.total;
}

/// Every call of an agent and its helpers. Shared between roles.
#[derive(Debug, Default)]
pub struct CostLedger {
    records: Mutex<Vec<UsageRecord>>,
}

impl CostLedger {
    pub fn new() -> Self {
        CostLedger::default()
    }

    pub fn record(&self, role: &str, purpose: &str, message: &AssistantMessage, timestamp_ms: i64) {
        let record = UsageRecord {
            role: role.to_owned(),
            purpose: purpose.to_owned(),
            provider: message.provider.clone(),
            model: message.model.clone(),
            usage: message.usage.clone(),
            stop_reason: message.stop_reason,
            timestamp_ms,
        };
        self.lock().push(record);
    }

    pub fn records(&self) -> Vec<UsageRecord> {
        self.lock().clone()
    }

    pub fn by_role(&self) -> BTreeMap<String, RoleCost> {
        let mut totals: BTreeMap<String, RoleCost> = BTreeMap::new();
        for record in self.lock().iter() {
            totals
                .entry(record.role.clone())
                .or_default()
                .add(&record.usage);
        }
        totals
    }

    pub fn total(&self) -> Cost {
        let mut total = Cost::default();
        for record in self.lock().iter() {
            add_cost(&mut total, &record.usage.cost);
        }
        total
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<UsageRecord>> {
        self.records
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}
