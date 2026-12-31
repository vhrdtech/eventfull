//! What a driver answered that is left out, in words, bounded.

/// Most notes kept of one camera.
const NOTES_MAX: usize = 64;

/// Notes on what is left out; past [NOTES_MAX] only that there are more.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    notes: Vec<String>,
}

impl Notes {
    pub(crate) fn add(&mut self, note: String) {
        if self.notes.len() < NOTES_MAX {
            self.notes.push(note);
        } else if self.notes.len() == NOTES_MAX {
            self.notes.push(format!("more than {NOTES_MAX} answers are left out"));
        }
    }

    pub(crate) fn take(self) -> Vec<String> {
        self.notes
    }
}
