use device_hub_domain::{TaskId, TaskState};
use std::collections::{btree_map::Entry, BTreeMap};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskError {
    AlreadyExists(TaskId),
    NotFound(TaskId),
    InvalidTransition { from: TaskState, to: TaskState },
}

#[derive(Default)]
pub struct TaskRegistry {
    tasks: BTreeMap<TaskId, TaskState>,
}

impl TaskRegistry {
    pub fn enqueue(&mut self, id: TaskId) -> Result<(), TaskError> {
        match self.tasks.entry(id) {
            Entry::Vacant(entry) => {
                entry.insert(TaskState::Pending);
                Ok(())
            }
            Entry::Occupied(_) => Err(TaskError::AlreadyExists(id)),
        }
    }

    pub fn transition(&mut self, id: TaskId, to: TaskState) -> Result<(), TaskError> {
        let state = self.tasks.get_mut(&id).ok_or(TaskError::NotFound(id))?;
        if !state.can_transition_to(to) {
            return Err(TaskError::InvalidTransition { from: *state, to });
        }
        *state = to;
        Ok(())
    }

    pub fn state(&self, id: TaskId) -> Option<TaskState> {
        self.tasks.get(&id).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskState::*;

    #[test]
    fn successful_transfer_must_verify_before_completion() {
        let mut tasks = TaskRegistry::default();
        let id = TaskId(1);
        tasks.enqueue(id).unwrap();
        tasks.transition(id, Running).unwrap();
        assert_eq!(
            tasks.transition(id, Completed),
            Err(TaskError::InvalidTransition {
                from: Running,
                to: Completed
            })
        );
        tasks.transition(id, Verifying).unwrap();
        tasks.transition(id, Completed).unwrap();
        assert!(tasks.transition(id, Running).is_err());
        assert_eq!(tasks.state(id), Some(Completed));
    }

    #[test]
    fn retry_and_cancel_preserve_task_identity() {
        let mut tasks = TaskRegistry::default();
        let id = TaskId(1);
        assert_eq!(tasks.transition(id, Running), Err(TaskError::NotFound(id)));
        tasks.enqueue(id).unwrap();
        tasks.transition(id, Running).unwrap();
        tasks.transition(id, Failed).unwrap();
        assert_eq!(tasks.enqueue(id), Err(TaskError::AlreadyExists(id)));
        assert_eq!(tasks.state(id), Some(Failed));
        tasks.transition(id, Pending).unwrap();
        tasks.transition(id, Running).unwrap();
        tasks.transition(id, Paused).unwrap();
        tasks.transition(id, Cancelled).unwrap();
        assert_eq!(tasks.state(id), Some(Cancelled));
        assert!(tasks.transition(id, Running).is_err());
    }
}
