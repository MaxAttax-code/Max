use std::{collections::HashMap, sync::Arc};

use max_compiler::{ast::Span, naming::Casing};
use tower_lsp::lsp_types::*;
use crate::{Document, FixKind, occurrences};

/// Creates a quick-fix code action, using the given arguments
/// The `range` will be where the code action takes place, and the
/// `new_text` will replace
pub fn quick_fix(uri: &Url, docs: &HashMap<Url, Arc<Document>>, diag: &Diagnostic, title: String, fix_kind: FixKind) -> Option<CodeActionOrCommand> {
    // We use '?' so that a non-existent fix means no action to be taken
    let edit = fix_to_edit(uri, docs, fix_kind)?;
    
    Some(CodeActionOrCommand::CodeAction(CodeAction {
        title,
        kind: Some(CodeActionKind::QUICKFIX),
        diagnostics: Some(vec![diag.clone()]),     // links the fix to the squiggle
        edit: Some(edit),
        is_preferred: Some(true),
        ..Default::default()
    }))
}

/// Convert a given `FixKind` into a fitted `WorkspaceEdit`
pub fn fix_to_edit(uri: &Url, docs: &HashMap<Url, Arc<Document>>, fix_kind: FixKind) -> Option<WorkspaceEdit> {
    let fix = match fix_kind {
        FixKind::Push { text, position: (line, column) } => {
            let at = Position::new(line, column);
            WorkspaceEdit {
                changes: Some(HashMap::from([
                    (
                        uri.clone(),
                        vec![TextEdit {
                            // Essentially just pushes the new text to the given position
                            range: Range::new(at, at),
                            new_text: text
                        }]
                    )
                ])),
                ..Default::default()
            }
        },

        FixKind::Replace { text, range } => WorkspaceEdit {
            changes: Some(HashMap::from([
                (
                    uri.clone(),
                    vec![TextEdit {
                        range,
                        new_text: text
                    }]
                )
            ])),
            ..Default::default()
        },

        FixKind::RenameEverywhere { old, new } => {
            let mut changes = HashMap::new();
            // Read by awaiting. This is still safe

            for doc_uri in docs.keys() {
                // Get the URL document from the hashmap
                let doc_text = &docs.get(doc_uri)
                    .expect(&format!("Expected a corresponding document to doc URL '{}'", doc_uri.as_str()))
                    .text;
                let edits: Vec<TextEdit> = occurrences(doc_text, &old).into_iter()
                    .map(|range| TextEdit { range, new_text: new.clone() }).collect();
                if !edits.is_empty() { changes.insert(doc_uri.clone(), edits); }
            }
            return Some(WorkspaceEdit { changes: Some(changes), ..Default::default() });
        },
    };
    let fix = Some(fix);
    fix
}

/// Converts a given `Span` into a `Range`, in context of the text content given.
/// The line and column are found by the chars within the span, thus any kind
/// of character within the span is accepted
pub fn span_to_range(text: &str, span: Span) -> Range {
    let col = |line: u32, column: u32| -> u32 {
        let line_text = text.lines().nth(line.saturating_sub(1) as usize).unwrap_or("");
        // Convert it into the length of the chars
        line_text.chars()
            .take(column.saturating_sub(1) as usize)
            .map(char::len_utf16).sum::<usize>() as u32
    };
    Range::new(
        Position::new(span.start_line.saturating_sub(1), col(span.start_line, span.start_column)),
        Position::new(span.end_line.saturating_sub(1), col(span.end_line, span.end_column)),
    )
}

/// Text in an LSP range. Character positions are UTF-16 units, not chars or bytes.
pub fn text_in_range(text: &str, range: Range) -> String {
    let start = position_to_byte(text, range.start);
    let end = position_to_byte(text, range.end);
    text.get(start..end).unwrap_or_default().to_owned()
}

fn position_to_byte(text: &str, position: Position) -> usize {
    let mut line_start = 0;
    for _ in 0..position.line {
        let Some(newline) = text[line_start..].find('\n') else { return text.len() };
        line_start += newline + 1;
    }

    let line_end = text[line_start..]
        .find('\n')
        .map_or(text.len(), |offset| line_start + offset);
    let content_end = if line_end > line_start && text.as_bytes()[line_end - 1] == b'\r' {
        line_end - 1
    } else {
        line_end
    };

    let mut utf16_column = 0;
    for (offset, character) in text[line_start..content_end].char_indices() {
        if utf16_column >= position.character {
            return line_start + offset;
        }
        utf16_column += character.len_utf16() as u32;
    }
    content_end
}

/// Matches the given code to a quick-fix, and pushes it to the `CodeActionResponse`
pub fn match_fix_code(actions: &mut CodeActionResponse, uri: &Url, docs: &HashMap<Url, Arc<Document>>, doc: &Arc<Document>, params: CodeActionParams) {
    // Nice little helper to speed this up!
    let push_quick_fix = |actions: &mut Vec<CodeActionOrCommand>, diag: &Diagnostic, title: String, fix_kind: FixKind| {
        let quick_fix = quick_fix(&uri, &*docs, diag, title, fix_kind);
        if let Some(fixable) = quick_fix {
            actions.push(fixable);
        }
    };

    for diag in &params.context.diagnostics {
        if let Some(fixes) = diag.data.clone().and_then(|data| serde_json::from_value::<Vec<crate::FixData>>(data).ok()) {
            for fix in fixes.into_iter().filter(|f| f.version == doc.version) {
                actions.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title: fix.title,
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![diag.clone()]),
                    is_preferred: Some(fix.preferred),
                    edit: Some(WorkspaceEdit {
                        changes: Some(HashMap::from([(uri.clone(), fix.edits)])), ..Default::default() }),
                    ..Default::default()
                }));
            }
            continue;
        }
        if diag.source.as_deref() != Some("max") { continue; }
        let Some(NumberOrString::String(code)) = &diag.code else { continue };

        // ALLLLLL the codes in the world!
        // Well, wrong. Most codes just send their fixes as data anyways
        match code.as_str() {
            "pascal-case-recommendation" => {
                let old = text_in_range(&doc.text, diag.range);
                let new = Casing::to_pascal_case(&old);
                push_quick_fix(actions, diag, format!("Rename to `{new}`"), FixKind::RenameEverywhere { old, new });
            }
            // ---
            // COMPILER DIAGNOSTICS
            // ---
            // Currently none ;(
            _ => {}
        }
    }
}