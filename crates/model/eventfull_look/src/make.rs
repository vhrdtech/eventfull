//! What an author writes a [LookOwned](crate::LookOwned) with.

use crate::{ClassOfOwned, LookFieldOwned, LookOwned, LookRowOwned, Severity, SeverityOfOwned};

impl LookOwned {
    /// Items shown as `line`, a text with fields: `{pulses} pulses`.
    pub fn line(line: &str) -> Self {
        Self {
            holds: String::new(),
            about: String::new(),
            line: line.to_owned(),
            label: String::new(),
            title: String::new(),
            like: String::new(),
            key: String::new(),
            classes: Vec::new(),
            severities: Vec::new(),
            rows: Vec::new(),
            fields: Vec::new(),
        }
    }

    /// With what a lane of the items holds, in a word or three and in a sentence.
    #[must_use]
    pub fn holds(self, holds: &str, about: &str) -> Self {
        Self { holds: holds.to_owned(), about: about.to_owned(), ..self }
    }

    /// With the text of an item where the line does not fit.
    #[must_use]
    pub fn label(self, label: &str) -> Self {
        Self { label: label.to_owned(), ..self }
    }

    /// With the title over the details.
    #[must_use]
    pub fn title(self, title: &str) -> Self {
        Self { title: title.to_owned(), ..self }
    }

    /// With the text that items of the same kind share.
    #[must_use]
    pub fn like(self, like: &str) -> Self {
        Self { like: like.to_owned(), ..self }
    }

    /// With the text that tells an item among those at the same time.
    #[must_use]
    pub fn key(self, key: &str) -> Self {
        Self { key: key.to_owned(), ..self }
    }

    /// Items whose `field` is `value` are of `class`, 1 and up.
    #[must_use]
    pub fn class(mut self, field: &str, value: &str, class: u8) -> Self {
        let (field, value) = (field.to_owned(), value.to_owned());
        self.classes.push(ClassOfOwned { field, value, class });
        self
    }

    /// Items whose `field` is `value` are as bad as `severity` says.
    #[must_use]
    pub fn severity(mut self, field: &str, value: &str, severity: Severity) -> Self {
        let (field, value) = (field.to_owned(), value.to_owned());
        self.severities.push(SeverityOfOwned { field, value, severity });
        self
    }

    /// With a row in the details.
    #[must_use]
    pub fn row(mut self, name: &str, text: &str) -> Self {
        self.rows.push(LookRowOwned { name: name.to_owned(), text: text.to_owned() });
        self
    }

    /// With what the field at `path` measures.
    #[must_use]
    pub fn field(mut self, path: &str, name: &str, about: &str) -> Self {
        self.fields.push(LookFieldOwned {
            path: path.to_owned(),
            name: name.to_owned(),
            about: about.to_owned(),
        });
        self
    }
}
