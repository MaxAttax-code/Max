use std::{collections::HashMap, path::PathBuf, sync::{Arc, OnceLock, RwLock}, time::SystemTime};

use max_compiler::{ast::{Declaration, ModelDefinition, Statement, StatementKind}, compiler::SymbolTable, lexer::Lexer, parser::Parser, token::{Token, TokenKind as K}};

use crate::completion::scope::{EnumMembs, Interfaces, Modules, ObjectLikes, Pos, Reprs, Scope, ScopeLocals, symbols_at};

/// Builds the [`DocAnalysis`] for a document, using a [`Lexer`] to provide the statements to collect.
///
/// `cursor_line` is **1-based**, to match the spans in the AST; callers convert from LSP's
/// 0-based lines with `+ 1`.
///
/// It lexes and parses the whole document on every call. The lexer preserves tokens around
/// recoverable errors, and the parser's error recovery returns whatever statements it managed
/// to read, so a half-typed line costs only itself. An unterminated string or block comment
/// consumes the rest of the document, so declarations after it are naturally unavailable.
pub fn analyse(text: &str) -> DocAnalysis {
    let mut doc = DocAnalysis { ..Default::default() };

    // Keep partial tokens so declarations outside a recoverable lexer error remain available.
    let (tokens, _) = Lexer::new(text).tokenise();
    
    // Tokens is what helps us find the declarations
    for (i, token) in tokens.iter().enumerate() {
        if token.kind == K::Decl {
            if let Some(parsed) = parse_declaration_at(&tokens, i) {
                doc.declarations.insert(i, parsed);
            }
        }
    }
    doc.tokens = tokens;

    doc.statements = Parser::new(doc.tokens.clone()).parse().0;

    for s in &doc.statements {
        match &s.kind {
            StatementKind::Enum(e) => { Arc::make_mut(&mut doc.enums).insert(e.identifier.clone(), e.members.clone()); }
            StatementKind::Model(m) => {
                match m {
                    ModelDefinition::ObjectLike(obj) => {
                        if obj.is_struct {
                            Arc::make_mut(&mut doc.structs).insert(obj.name.node.clone(), obj.clone());
                        } else {
                            Arc::make_mut(&mut doc.objects).insert(obj.name.node.clone(), obj.clone());
                        }
                    }
                    ModelDefinition::Interface(interf) =>
                        { Arc::make_mut(&mut doc.interfaces).insert(interf.name.node.clone(), interf.clone()); }
                    ModelDefinition::Repr(repr) =>
                        { Arc::make_mut(&mut doc.reprs).insert(repr.name.node.clone(), repr.clone()); }
                }
            }
            StatementKind::Using(u) => { doc.using.push(u.module.clone()); }

            _ => {}
        }
    }
    doc
}

pub fn scope_at(doc_analysis: &DocAnalysis, modules: Modules, cursor: Pos) -> Scope {
    // The scope local types within are Arcs themselves
    let locals: ScopeLocals = (&doc_analysis.enums, &doc_analysis.objects,
                                &doc_analysis.structs, &modules);
    let symbols = symbols_at(&doc_analysis, cursor, locals);
    let scope = Scope {
        symbols,
        enums: Arc::clone(&doc_analysis.enums),
        objects: Arc::clone(&doc_analysis.objects),
        structs: Arc::clone(&doc_analysis.structs),
        interfaces: Arc::clone(&doc_analysis.interfaces),
        reprs: Arc::clone(&doc_analysis.reprs),
        modules,
    };
    scope
}

/// Runs the real parser on the tokens from `index`; returns the declaration and how many tokens it used
fn parse_declaration_at(tokens: &[Token], index: usize) -> Option<(Declaration, usize)> {
    let mut parser = Parser::new(tokens[index..].to_vec());
    let declaration = parser.parse_declaration().ok()?;
    Some((declaration, parser.position()))
}

/// Do not confuse with the [`max_compiler::project::Analysis`]. This is
/// used to keep a cache of info from a document.
#[derive(Default)]
pub struct DocAnalysis {
    pub tokens: Vec<Token>,
    pub statements: Vec<Statement>,
    pub enums: EnumMembs,
    pub objects: ObjectLikes,
    pub structs: ObjectLikes,
    pub interfaces: Interfaces,
    pub reprs: Reprs,
    /// Module names we are using
    pub using: Vec<String>,
    /// Holds the token index of the `decl` start, and keeps a value
    /// of (`Declaration` parsed, no. tokens used)
    pub declarations: HashMap<usize, (Declaration, usize)>
}

/// A document that holds info about it's version,
/// text, and `DocAnalysis`
pub struct Document {
    pub text: String,
    pub version: i32,
    pub(crate) analysis: OnceLock<Option<Arc<DocAnalysis>>>
}

impl Document {
    pub fn analysis(&self) -> Option<Arc<DocAnalysis>> {
        self.analysis.get_or_init(|| Some(Arc::new(analyse(&self.text)))).clone()
    }
}

/// Type representative of the creation-time and size of the file
type Stamp = (SystemTime, u64);

/// Holds the cache to modules, and their:
/// - Path Source (*Singular* Root Directory)
/// - Dependencies
/// - Symbol Tables
pub struct ModuleCache {
    roots: Vec<PathBuf>,
    index: RwLock<HashMap<String, PathBuf>>,
    tables: RwLock<HashMap<PathBuf, (Stamp, Arc<SymbolTable>)>>
}

impl ModuleCache {
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self { roots, index: RwLock::new(Default::default()), tables: RwLock::new(Default::default()) }
    }

    pub fn tables_for(&self, using: &[String], open: &HashMap<PathBuf, Arc<Document>>) -> Modules {
        using.iter().filter_map(
            |module| self.create_table(module, open).map(
                |table| (module.clone(), table)
            )
        ).collect()
    }

    fn create_table(&self, module: &str, open: &HashMap<PathBuf, Arc<Document>>) -> Option<Arc<SymbolTable>> {
        let path = self.path_of(module)?;
        let normalised_path = max_compiler::project::normalise(&path);

        // The unsaved editor takes priority
        if let Some(doc) = open.get(&normalised_path) {
            let analysis = doc.analysis()?;
            return Some(Arc::new(SymbolTable::completion_statements(module, &analysis.statements)));
        }

        // Read from the Disk otherwise if it has changed
        let meta_data = std::fs::metadata(&normalised_path).ok()?;
        let stamp = (meta_data.modified().ok()?, meta_data.len());
        if let Some((s, t)) = self.tables.read().unwrap().get(&normalised_path)
        {
            if *s == stamp { return Some(Arc::clone(t)); }
        }

        // Just create an analysis and get the table from there
        let analysis = analyse(&std::fs::read_to_string(&normalised_path).ok()?);
        let table = Arc::new(SymbolTable::completion_statements(module, &analysis.statements));
        self.tables.write().unwrap().insert(normalised_path, (stamp, Arc::clone(&table)));
        Some(table)
    }

    fn path_of(&self, module: &str) -> Option<PathBuf> {
        if let Some(attempted) = self.index.read().unwrap().get(module)
        {
            return Some(attempted.clone());
        }
        // Try to reread the files (from *all* root dirs)
        let found = self.roots.iter().find_map(|r| Self::search(r, module).ok().flatten())?;
        self.index.write().unwrap().insert(module.to_owned(), found.clone());
        Some(found)
    }

    fn search(path: &PathBuf, target: &str) -> std::io::Result<Option<PathBuf>> {
        for entry in path.read_dir()? {
            let entry = entry?;
            let path = entry.path();

            if path.is_file() && path.extension().is_some_and(|c| c == "max") && path.file_name().is_some_and(|n| n == target) {
                return Ok(Some(path));
            }

            if path.is_dir() {
                if let Ok(Some(found)) = Self::search(&path, target) {
                    return Ok(Some(found));
                }
            }
        }
        Ok(None)
    }
}