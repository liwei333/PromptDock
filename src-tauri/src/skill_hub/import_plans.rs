use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use uuid::Uuid;

use super::domain::ImportPreviewPlanCore;

#[derive(Debug, Clone)]
pub struct IssuedImportPlanToken {
    pub token: String,
    pub expires_at: Instant,
}

#[derive(Debug, Clone)]
pub struct AuthoritativeImportPlan {
    pub plan: ImportPreviewPlanCore,
    pub created_at: Instant,
    pub expires_at: Instant,
}

#[derive(Debug)]
pub struct ImportPlanStore {
    ttl: Duration,
    max_entries: usize,
    plans: HashMap<String, AuthoritativeImportPlan>,
}

impl ImportPlanStore {
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            ttl,
            max_entries: max_entries.max(1),
            plans: HashMap::new(),
        }
    }

    pub fn insert_at(
        &mut self,
        plan: ImportPreviewPlanCore,
        now: Instant,
    ) -> IssuedImportPlanToken {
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
            AuthoritativeImportPlan {
                plan,
                created_at: now,
                expires_at,
            },
        );
        IssuedImportPlanToken { token, expires_at }
    }

    pub fn insert(&mut self, plan: ImportPreviewPlanCore) -> IssuedImportPlanToken {
        self.insert_at(plan, Instant::now())
    }

    pub fn take_at(&mut self, token: &str, now: Instant) -> Option<AuthoritativeImportPlan> {
        self.prune_at(now);
        self.plans.remove(token)
    }

    pub fn take(&mut self, token: &str) -> Option<AuthoritativeImportPlan> {
        self.take_at(token, Instant::now())
    }

    pub fn contains_at(&mut self, token: &str, now: Instant) -> bool {
        self.prune_at(now);
        self.plans.contains_key(token)
    }

    pub fn cancel_at(&mut self, token: &str, now: Instant) -> bool {
        self.prune_at(now);
        self.plans.remove(token).is_some()
    }

    pub fn cancel(&mut self, token: &str) -> bool {
        self.cancel_at(token, Instant::now())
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
