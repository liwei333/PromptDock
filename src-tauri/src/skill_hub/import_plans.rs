use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlanBinding {
    pub source_identity: String,
    pub source_manifest_hash: String,
    pub library_id: String,
    pub library_identity: String,
    pub baseline_hash: String,
    pub plan_hash: String,
}

#[derive(Debug, Clone)]
pub struct IssuedImportPlanToken {
    pub token: String,
    pub expires_at: Instant,
}

#[derive(Debug, Clone)]
struct StoredImportPlan {
    binding: ImportPlanBinding,
    created_at: Instant,
    expires_at: Instant,
}

#[derive(Debug)]
pub struct ImportPlanStore {
    ttl: Duration,
    max_entries: usize,
    plans: HashMap<String, StoredImportPlan>,
}

impl ImportPlanStore {
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(1),
            plans: HashMap::new(),
        }
    }

    pub fn insert_at(&mut self, binding: ImportPlanBinding, now: Instant) -> IssuedImportPlanToken {
        self.prune_at(now);
        while self.plans.len() >= self.max_entries {
            let Some(oldest) = self
                .plans
                .iter()
                .min_by(|left, right| {
                    left.1
                        .created_at
                        .cmp(&right.1.created_at)
                        .then_with(|| left.0.cmp(right.0))
                })
                .map(|(token, _)| token.clone())
            else {
                break;
            };
            self.plans.remove(&oldest);
        }
        let token = Uuid::new_v4().to_string();
        let expires_at = now + self.ttl;
        self.plans.insert(
            token.clone(),
            StoredImportPlan {
                binding,
                created_at: now,
                expires_at,
            },
        );
        IssuedImportPlanToken { token, expires_at }
    }

    pub fn insert(&mut self, binding: ImportPlanBinding) -> IssuedImportPlanToken {
        self.insert_at(binding, Instant::now())
    }

    pub fn get_at(&mut self, token: &str, now: Instant) -> Option<ImportPlanBinding> {
        self.prune_at(now);
        self.plans.get(token).map(|plan| plan.binding.clone())
    }

    pub fn contains_at(&mut self, token: &str, now: Instant) -> bool {
        self.get_at(token, now).is_some()
    }

    pub fn cancel(&mut self, token: &str) -> bool {
        self.plans.remove(token).is_some()
    }

    pub fn len(&self) -> usize {
        self.plans.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plans.is_empty()
    }

    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    fn prune_at(&mut self, now: Instant) {
        self.plans.retain(|_, plan| plan.expires_at > now);
    }
}

impl Default for ImportPlanStore {
    fn default() -> Self {
        Self::new(Duration::from_secs(5 * 60), 32)
    }
}
