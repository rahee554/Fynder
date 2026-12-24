//! Generation based cancellation: every keystroke bumps the generation, which cancels all older work.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

#[derive(Clone, Default, Debug)]
pub struct CancelSource(Arc<AtomicU64>);

/// Cheap to poll (one relaxed load). Workers must poll at least every few thousand records.
#[derive(Clone, Debug)]
pub struct CancelToken {
    current: Arc<AtomicU64>,
    mine: u64,
}

impl CancelSource {
    /// Cancels every token issued before and returns the token of the new generation.
    pub fn next(&self) -> CancelToken {
        let mine = self.0.fetch_add(1, Ordering::Relaxed) + 1;
        CancelToken { current: self.0.clone(), mine }
    }
}

impl CancelToken {
    /// A token that is never cancelled.
    pub fn never() -> Self {
        CancelToken { current: Arc::new(AtomicU64::new(0)), mine: 0 }
    }
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.current.load(Ordering::Relaxed) != self.mine
    }
    pub fn generation(&self) -> u64 {
        self.mine
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newer_generation_cancels_older() {
        let s = CancelSource::default();
        let a = s.next();
        assert!(!a.is_cancelled());
        let b = s.next();
        assert!(a.is_cancelled() && !b.is_cancelled());
        assert!(!CancelToken::never().is_cancelled());
    }
}
