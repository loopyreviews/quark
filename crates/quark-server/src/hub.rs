//! The change hub: handlers and controllers announce that something changed, and the events
//! stream passes it on to listeners. A change says what to fetch again, not the new state.

use quark_model::Change;
use tokio::sync::broadcast;

/// How many changes a slow listener may fall behind before it is told to fetch everything again.
const CAPACITY: usize = 1024;

#[derive(Clone, Debug)]
pub struct Hub {
    tx: broadcast::Sender<Change>,
}

impl Default for Hub {
    fn default() -> Self {
        let (tx, _) = broadcast::channel(CAPACITY);
        Hub { tx }
    }
}

impl Hub {
    /// Announces a change. Nobody listening is fine.
    pub fn publish(&self, change: Change) {
        let _ = self.tx.send(change);
    }

    /// Announces a change to one thing of `topic`, owned by `owner` (`None` for platform things).
    pub fn changed(&self, topic: &str, id: Option<&str>, owner: Option<&str>) {
        self.publish(Change {
            topic: topic.into(),
            id: id.map(Into::into),
            owner: owner.map(Into::into),
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.tx.subscribe()
    }
}
