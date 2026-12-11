use std::fmt::{self};

use crate::ast::Span;

/// Only represents the edit kind
#[derive(Debug)]
pub enum EditKind {
    Replace,
    InsertBefore,
    InsertAfter,
    CutAndMove { place_at: Span },
    Remove
}

/// Represents an edit to make in the workspace
#[derive(Debug)]
pub struct Edit {
    pub span: Span,
    pub new_text: String,
    pub edit_kind: EditKind
}

/// Fix that a `MaxDiagnostic` can hold and send to a quick-fix for info
#[derive(Debug)]
pub struct Fix {
    pub title: String,
    pub edits: Vec<Edit>,
    pub preferred: bool
}

impl Fix {
    /// General, all-purpose method for placing text at the span given.
    pub fn place_at(title: &str, span: Span, text: &str, edit_kind: EditKind) -> Self {
        Self {
            title: title.to_owned(),
            edits: vec![Edit {
                span,
                new_text: text.to_owned(),
                edit_kind
            }],
            preferred: false
        }
    }
    pub fn replace(title: &str, span: Span, text: &str) -> Self {
        Self::place_at(title, span, text, EditKind::Replace)
    }
    /// Zero-width edit at the start of a span
    pub fn insert_before(title: &str, at: Span, text: &str) -> Self {
        let point = Span::new(at.start_line, at.start_column, at.start_line, at.start_column);
        Self::place_at(title, point, text, EditKind::InsertBefore)
    }
    /// Zero-width edit at the end of a span
    pub fn insert_after(title: &str, at: Span, text: &str) -> Self {
        let point = Span::new(at.end_line, at.end_column, at.end_line, at.end_column);
        Self::place_at(title, point, text, EditKind::InsertAfter)
    }
    /// Cuts the `cut_off` span text, and places the cut text at `place_at`
    pub fn cut_and_move(title: &str, cut_off: Span, place_at: Span) -> Self {
        Self {
            title: title.to_owned(),
            edits: vec![Edit {
                span: cut_off,
                new_text: String::new(),
                edit_kind: EditKind::CutAndMove { place_at },
            }],
            preferred: false,
        }
    }
    pub fn prefer(mut self) -> Self {
        self.preferred = true;
        self
    }
}

#[derive(Debug, PartialEq, Default)]
pub enum Severity {
    #[default]
    Error,
    Warning,
    Info,
    Hint
}

#[derive(Debug, Default)]
pub struct MaxDiagnostic {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub fixes: Vec<Fix>
}

impl MaxDiagnostic {
    /// Note that `fixes` are supplied through the `with_fix()` method
    pub fn new(severity: Severity, code: &'static str, message: String, span: Span) -> Self {
        MaxDiagnostic { severity, code, message, span, fixes: Vec::new() }
    }

    /// Creates a self without any real span to identify from
    pub fn not_real(severity: Severity, code: &'static str, message: String) -> Self {
        MaxDiagnostic { severity, code, message, span: Span::char((0, 0)), fixes: Vec::new() }
    }

    /// Pushes a fix into this diagnostics `fixes`
    pub fn with_fix(mut self, fix: Fix) -> Self { self.fixes.push(fix); self }
    /// Pushes a fix with each edit's `span` being this diagnostics own span.
    /// Therefore the user can simply fill in the Fix's `span` field with `Span::default()`.
    pub fn self_fix(mut self, mut fix: Fix) -> Self {
        fix.edits.iter_mut().for_each(
            // Still ensure that the zero widths stay zero width
            |edit| match &edit.edit_kind {
                EditKind::Replace => edit.span = self.span,
                EditKind::InsertBefore =>
                    edit.span = Span::new(self.span.start_line, self.span.start_column, self.span.start_line, self.span.start_line),
                EditKind::InsertAfter =>
                    edit.span = Span::new(self.span.end_line, self.span.end_column, self.span.end_line, self.span.end_column),
                // The place-at span must still be provided. This only changes where to cut
                EditKind::CutAndMove { .. } => edit.span = self.span,
                EditKind::Remove => edit.span = self.span,
            }
        );
        self.fixes.push(fix);
        self
    }
}

impl fmt::Display for MaxDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Max {:?}: {}; at line {}, column {}", self.severity, self.message, self.span.start_line, self.span.start_column)
    }
}

impl std::error::Error for MaxDiagnostic {}

pub struct RuntimeError {
    pub message: String
}

impl RuntimeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into() }
    }
}