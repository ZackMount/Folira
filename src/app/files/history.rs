use super::Files;
use crate::unified::{EditError, SearchState, Store};
use egui::Context;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(900);

#[derive(Default)]
pub(super) struct Pending {
    entry: Option<(Instant, SearchState)>,
}

impl Pending {
    fn stage(&mut self, store: &Store, state: &SearchState, now: Instant) {
        let (enabled, limit) = store.data().history_settings();
        self.entry = (enabled
            && limit > 0
            && state.recordable()
            && store.data().history().first() != Some(state))
        .then(|| (now + QUIET, state.clone()));
    }
    fn commit(&mut self, store: &mut Store) -> Result<(), EditError> {
        let Some((_, state)) = self.entry.take() else {
            return Ok(());
        };
        store.record_query(&state)
    }
    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.entry
            .as_ref()
            .map(|(at, _)| at.saturating_duration_since(now))
    }
}

impl Files {
    pub(super) fn query_edited(&mut self, ctx: &Context) -> anyhow::Result<()> {
        self.query()?;
        self.history_edited(ctx);
        Ok(())
    }

    pub(in crate::app) fn history_edited(&mut self, ctx: &Context) {
        self.history
            .stage(&self.searches, &self.model.filter.state, Instant::now());
        if self.history.entry.is_some() {
            ctx.request_repaint_after(QUIET);
        }
    }
    pub(in crate::app) fn discard_pending_history(&mut self) {
        self.history.entry = None;
    }
    pub(in crate::app) fn finish_history(&mut self) -> Result<(), EditError> {
        self.history.commit(&mut self.searches)
    }
    pub(in crate::app) fn history_ready(&self, ctx: &Context) -> bool {
        let Some(delay) = self.history.remaining(Instant::now()) else {
            return false;
        };
        if delay.is_zero() {
            return true;
        }
        ctx.request_repaint_after(delay);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::unified::{Edit, FilterId};
    #[test]
    fn settled_edits_record_only_the_final_state_and_survive_restart() {
        let home = tempfile::tempdir().unwrap();
        let mut store = Store::open(home.path());
        let mut pending = Pending::default();
        let mut state = SearchState::default();
        let start = Instant::now();
        for (i, text) in ["r", "re", "rep", "report"].into_iter().enumerate() {
            state.text = text.into();
            pending.stage(
                &store,
                &state,
                start + Duration::from_millis(i as u64 * 100),
            );
        }
        store
            .data()
            .activate(&mut state, FilterId::Documents)
            .unwrap();
        pending.stage(&store, &state, start + Duration::from_millis(400));
        assert!(!pending.remaining(start + QUIET).unwrap().is_zero());
        assert_eq!(
            pending.remaining(start + QUIET + Duration::from_millis(400)),
            Some(Duration::ZERO)
        );
        pending.commit(&mut store).unwrap();
        assert_eq!(
            Store::open(home.path()).data().history(),
            std::slice::from_ref(&state)
        );
        pending.stage(&store, &state, start);
        assert!(pending.entry.is_none());
        state.options.regex = true;
        state.text = "[".into();
        pending.stage(&store, &state, start);
        pending.commit(&mut store).unwrap();
        assert_eq!(store.data().history().len(), 1);
        store
            .apply(Edit::History {
                enabled: false,
                limit: 100,
            })
            .unwrap();
        pending.stage(
            &store,
            &SearchState {
                text: "private".into(),
                ..Default::default()
            },
            start,
        );
        assert!(pending.entry.is_none());
        store.apply(Edit::ClearHistory).unwrap();
        assert_eq!(Store::open(home.path()).data().history(), []);
    }
}
