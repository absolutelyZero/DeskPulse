#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TaskId(pub u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Pending,
    Running,
    Paused,
    Verifying,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn can_transition_to(self, next: Self) -> bool {
        use TaskState::*;

        matches!(
            (self, next),
            (Pending, Running | Cancelled)
                | (Running, Paused | Verifying | Failed | Cancelled)
                | (Paused, Running | Cancelled)
                | (Verifying, Completed | Failed)
                | (Failed, Pending)
        )
    }
}
