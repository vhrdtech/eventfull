//! Edit commands and the keys bound to them: what a review binds its decisions to.

/// One edit a key or a palette asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditCommand {
    /// A marker at the target: the selected range as a span, else the hovered item, else the cursor (MRK-1).
    Marker,
    /// A flag at the target.
    Flag,
    /// A note at the target.
    Note,
    /// A label at the target.
    Label,
    /// The selected item's grade one up, or a grade of +1 at the target.
    GradeUp,
    /// The selected item's grade one down, or a grade of -1 at the target.
    GradeDown,
    /// The selected item's text edited in place.
    Rename,
    /// The selected item deleted; of a clip, a lift that leaves its gap (TL-165).
    Delete,
    /// The selected clip deleted and its gap closed: every later clip of its tracks and of the sync-locked tracks
    /// moves back by its length (TL-165). Another item is deleted.
    RippleDelete,
    /// Every clip under the cursor, the playhead, cut there (TL-164).
    Split,
    /// The selected item copied with its children (TL-167).
    Copy,
    /// The selected item copied and deleted with its children (TL-167).
    Cut,
    /// What was copied pasted at the cursor, the playhead, on the tracks it came from (TL-167).
    Paste,
    /// The selected item copied in place: a clip's copy right after it, on its tracks (TL-167).
    Duplicate,
    /// The blade picked: a click on a clip cuts it and every clip linked to it at the click, until the tool is dropped
    /// (TL-164).
    Blade,
    /// The widget's actor's newest edit undone.
    Undo,
    /// The widget's actor's newest undo redone.
    Redo,
    /// The next drag on a row draws a free stroke.
    DrawStroke,
    /// The next drag on a row draws a rectangle.
    DrawRect,
    /// A drag, a drawing tool or a text edit dropped.
    Cancel,
    /// The composer opened on the target for a new comment thread (MRK-5); the widget opens it, no call is made.
    Comment,
    /// A host's own command, by its stable id: the widget reports it and the host makes its edit (a review's decision).
    Host(&'static str),
}

/// An edit command as a palette and a key map list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditCommandSpec {
    /// The command.
    pub command: EditCommand,
    /// Stable id, kept across versions.
    pub id: &'static str,
    /// What a palette shows.
    pub title: &'static str,
    /// The key bound unless the host binds another, as [KeyChord::parse] reads it.
    pub key: Option<&'static str>,
}

/// Every edit command of eventfull with its default key.
///
/// The defaults keep clear of the view's commands and the transport keys, except Ctrl+Z and Ctrl+Shift+Z, which the
/// view binds to its layout undo: a host that edits binds that elsewhere; and Escape, which also clears the view's
/// selection.
pub const EDIT_COMMANDS: &[EditCommandSpec] = &[
    spec(EditCommand::Marker, "edit.marker", "Marker", Some("M")),
    spec(EditCommand::Flag, "edit.flag", "Flag", Some("F")),
    spec(EditCommand::Note, "edit.note", "Note", Some("Shift+M")),
    spec(EditCommand::Label, "edit.label", "Label", Some("Shift+L")),
    spec(EditCommand::GradeUp, "edit.grade_up", "Grade up", Some("G")),
    spec(EditCommand::GradeDown, "edit.grade_down", "Grade down", Some("Shift+G")),
    spec(EditCommand::Rename, "edit.rename", "Rename", Some("F2")),
    spec(EditCommand::Delete, "edit.delete", "Delete", Some("Delete")),
    spec(EditCommand::RippleDelete, "edit.ripple_delete", "Ripple delete", Some("Shift+Delete")),
    spec(EditCommand::Split, "edit.split", "Split at playhead", Some("Ctrl+B")),
    spec(EditCommand::Blade, "edit.blade", "Blade", Some("B")),
    spec(EditCommand::Copy, "edit.copy", "Copy", Some("Ctrl+C")),
    spec(EditCommand::Cut, "edit.cut", "Cut", Some("Ctrl+X")),
    spec(EditCommand::Paste, "edit.paste", "Paste at playhead", Some("Ctrl+V")),
    spec(EditCommand::Duplicate, "edit.duplicate", "Duplicate", Some("Ctrl+D")),
    spec(EditCommand::Undo, "edit.undo", "Undo edit", Some("Ctrl+Z")),
    spec(EditCommand::Redo, "edit.redo", "Redo edit", Some("Ctrl+Shift+Z")),
    spec(EditCommand::DrawStroke, "edit.draw_stroke", "Draw a stroke", Some("D")),
    spec(EditCommand::DrawRect, "edit.draw_rect", "Draw a rectangle", Some("R")),
    spec(EditCommand::Cancel, "edit.cancel", "Cancel edit", Some("Escape")),
    spec(EditCommand::Comment, "edit.comment", "Comment", Some("C")),
];

const fn spec(command: EditCommand, id: &'static str, title: &'static str, key: Option<&'static str>) -> EditCommandSpec {
    EditCommandSpec { command, id, title, key }
}

/// A key with its modifiers, by the key's name (`Z`, `Delete`, `F2`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KeyChord {
    /// Ctrl, or Cmd on a Mac.
    pub command: bool,
    /// Shift.
    pub shift: bool,
    /// Alt.
    pub alt: bool,
    /// The key's name as egui names it.
    pub key: String,
}

impl KeyChord {
    /// `text` as modifiers and a key joined by `+`: `Ctrl+Shift+Z`. None for an empty key or an unknown modifier.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts: Vec<&str> = text.split('+').collect();
        let key = parts.pop().filter(|k| !k.is_empty())?;
        let mut chord = Self { command: false, shift: false, alt: false, key: key.to_owned() };
        for m in parts {
            match m {
                "Ctrl" | "Cmd" => chord.command = true,
                "Shift" => chord.shift = true,
                "Alt" => chord.alt = true,
                _ => return None,
            }
        }
        Some(chord)
    }
}

impl core::fmt::Display for KeyChord {
    /// As [KeyChord::parse] reads it: `Ctrl+Alt+Shift+Z`.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (held, name) in [(self.command, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if held {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)
    }
}

/// The keys bound to edit commands; a host rebinds them (IX-11) and binds its own [EditCommand::Host] commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditKeys {
    bindings: Vec<(KeyChord, EditCommand)>,
}

impl Default for EditKeys {
    fn default() -> Self {
        let bindings = EDIT_COMMANDS.iter().filter_map(|s| Some((KeyChord::parse(s.key?)?, s.command))).collect();
        Self { bindings }
    }
}

impl EditKeys {
    /// No key bound.
    pub fn none() -> Self {
        Self { bindings: Vec::new() }
    }

    /// `chord` runs `command`, in place of what it ran before.
    pub fn bind(&mut self, chord: KeyChord, command: EditCommand) {
        self.bindings.retain(|(c, _)| *c != chord);
        self.bindings.push((chord, command));
    }

    /// No key runs `command` any more.
    pub fn unbind(&mut self, command: EditCommand) {
        self.bindings.retain(|(_, c)| *c != command);
    }

    /// The command `chord` runs.
    pub fn command(&self, chord: &KeyChord) -> Option<EditCommand> {
        self.bindings.iter().find(|(c, _)| c == chord).map(|(_, cmd)| *cmd)
    }

    /// Every binding, in the order made.
    pub fn bindings(&self) -> &[(KeyChord, EditCommand)] {
        &self.bindings
    }
}
